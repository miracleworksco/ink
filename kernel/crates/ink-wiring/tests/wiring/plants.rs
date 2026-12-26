//! Whole machines wired right, by how they are built: mains with neutral and earth, a breaker, a contactor that holds itself in behind an
//! emergency stop, supplies, an inverter and its motor, loads between phases, sensors, limit switches, inputs that enable. Nothing is
//! wrong with them, so every `no` is a false one. Then each gets one mistake, and every `no` has to be a fault by another reckoning: what the
//! potentials are, with each pin a node, each wire and contact its ohms, each input and out what it is made of, and mains and the inverter's
//! phases as phasors.
use crate::build::*;
use crate::machines::Dice;
use ink_claims::{Fact, Verdict};
use ink_wiring::*;
use std::collections::HashSet;

/// Plain wires for mains and for 24 V, each good for what may come to it.
fn thick() -> Core {
    awg(14, 400.0)
}

fn red() -> Core {
    awg(18, 300.0)
}

pub struct Plant {
    pub b: Bench,
    /// Parts with something to kill when the stop is pressed.
    stops: Vec<String>,
}

impl Plant {
    fn wire(&mut self, make: Core, from: &str, to: &str) {
        let name = format!("w{:02}", self.b.w.cores.len());
        self.b.wire(&name, from, to, &make);
    }

    fn dc_load(&mut self, name: &str, amps: f64) {
        self.b.port(name, "in", "+ -");
        self.b.takes(&format!("{name}/in/+ -"), Some(Volts::of(24.0)), Some(amps));
        self.wire(red(), "t24", &format!("{name}/in/+"));
        self.wire(red(), "t0", &format!("{name}/in/-"));
    }
}

fn plant(dice: &mut Dice) -> Plant {
    let mut p = Plant { b: Bench::default(), stops: vec![] };
    let b = &mut p.b;
    b.port("wall", "in", "l n pe");
    let amps = dice.one(&[None, Some(16.0)]);
    let wall = b.gives("wall/in/l n", 230.0, 16.0);
    (wall.ac, wall.amps) = (true, amps);
    b.earth("wall/in/pe", true);
    b.port("qf", "", "1 2");
    b.join("qf/1", "qf/2", How::Opens { hold: Some(16.0.into()), trip: Some(23.2.into()), volts: Figure::one(277.0) }, vec![]);
    b.port("bar", "", "");
    for t in ["t24", "t0", "tl", "tn"] {
        b.port(t, "", "");
    }
    for (from, to) in [("wall/in/l", "qf/1"), ("qf/2", "tl"), ("wall/in/n", "tn"), ("wall/in/pe", "bar")] {
        p.wire(thick(), from, to);
    }
    // The control supply, its 0 V on the earth or not.
    let b = &mut p.b;
    b.port("psu", "ac", "l n pe");
    b.port("psu", "dc", "+ -");
    b.takes("psu/ac/l n", Some(Volts(85.0, 264.0)), Some(0.8)).ac = true;
    b.earth("psu/ac/pe", false);
    let ac = b.pins("psu/ac/l n");
    let gives = b.gives("psu/dc/+ -", 24.0, 5.0);
    (gives.trip, gives.when) = (Some(6.5), vec![powered(&ac)]);
    for (from, to) in [("tl", "psu/ac/l"), ("tn", "psu/ac/n"), ("bar", "psu/ac/pe")] {
        p.wire(thick(), from, to);
    }
    p.wire(red(), "psu/dc/+", "t24");
    p.wire(red(), "psu/dc/-", "t0");
    if dice.roll(2) == 0 {
        p.wire(red(), "t0", "bar");
    }
    // Behind the stop: a contactor, held in by itself or by its switch, that parts both poles or, of three phases, all.
    let b = &mut p.b;
    b.port("estop", "", "1 2");
    b.states("estop", &["released", "pressed"]);
    b.join("estop/1", "estop/2", How::Copper, vec![Condition::State { part: "estop".into(), state: "released".into() }]);
    // On the same part a jumper goes past it, that the wiring fixes where it does not.
    b.states("estop", &["normal", "service"]);
    b.w.states.push(("estop".into(), "normal".into()));
    b.join("estop/1", "estop/2", How::Copper, vec![Condition::State { part: "estop".into(), state: "service".into() }]);
    b.port("start", "", "3 4");
    let held = dice.roll(2) == 0;
    b.states("start", if held { &["released", "pressed"] } else { &["pressed", "released"] });
    b.join("start/3", "start/4", How::Copper, vec![Condition::State { part: "start".into(), state: "pressed".into() }]);
    b.port("k", "coil", "a1 a2");
    b.takes("k/coil/a1 a2", Some(Volts::of(24.0)), Some(0.3)).either_way = true;
    let coil = b.pins("k/coil/a1 a2");
    b.port("k", "main", "1 2 3 4 5 6");
    b.limit("k/main", 25.0);
    b.port("k", "aux", "13 14 21 22");
    for (x, y) in [("main/1", "main/2"), ("main/3", "main/4"), ("main/5", "main/6"), ("aux/13", "aux/14")] {
        b.join(&format!("k/{x}"), &format!("k/{y}"), How::Copper, vec![powered(&coil)]);
    }
    b.join("k/aux/21", "k/aux/22", How::Copper, vec![Condition::Unpowered(coil)]);
    for (from, to) in [("t24", "estop/1"), ("estop/2", "start/3"), ("start/4", "k/coil/a1"), ("k/coil/a2", "t0")] {
        p.wire(red(), from, to);
    }
    if held {
        p.wire(red(), "estop/2", "k/aux/13");
        p.wire(red(), "k/aux/14", "k/coil/a1");
    } else {
        unused(&mut p.b, &["k/aux/13", "k/aux/14"]);
    }
    // A lamp for "stopped" on the break contact.
    if dice.roll(2) == 0 {
        p.b.port("off", "in", "+ -");
        p.b.takes("off/in/+ -", Some(Volts::of(24.0)), Some(0.05));
        for (from, to) in [("t24", "k/aux/21"), ("k/aux/22", "off/in/+"), ("off/in/-", "t0")] {
            p.wire(red(), from, to);
        }
    } else {
        unused(&mut p.b, &["k/aux/21", "k/aux/22"]);
    }
    if dice.roll(2) == 0 {
        inverter(&mut p, dice);
    } else {
        grid(&mut p, dice);
    }
    controller(&mut p, dice);
    // A lamp of 3 V behind its resistor.
    if dice.roll(2) == 0 {
        p.b.port("led", "in", "+ -");
        p.b.takes("led/in/+ -", Some(Volts::of(3.0)), Some(0.02));
        p.b.port("r", "", "a b");
        p.b.join("r/a", "r/b", How::Ohms(1100.0), vec![]);
        for (from, to) in [("t24", "r/a"), ("r/b", "led/in/+"), ("led/in/-", "t0")] {
            p.wire(red(), from, to);
        }
    }
    p
}

fn unused(b: &mut Bench, pins: &[&str]) {
    for pin in pins {
        let at = b.pin(pin);
        b.w.pins[at].unused = true;
    }
}

/// An inverter on mains and its motor, the phases in any order; it runs while its input is high.
fn inverter(p: &mut Plant, dice: &mut Dice) {
    let b = &mut p.b;
    b.port("vfd", "in", "r s pe");
    b.port("vfd", "out", "u v w");
    b.port("vfd", "ctl", "run com");
    b.takes("vfd/in/r s", Some(Volts(170.0, 250.0)), Some(6.0)).ac = true;
    b.earth("vfd/in/pe", false);
    // What its control is made of: 24 V of its own is nobody's, so its input stands against `com`.
    b.takes("vfd/ctl/run com", None, None);
    b.w.loads.pop();
    let (input, run) = (b.pins("vfd/in/r s"), b.pin("vfd/ctl/run"));
    let out = b.gives("vfd/out/u v w", 220.0, 7.0);
    (out.ac, out.when) = (true, vec![powered(&input), Condition::High(run)]);
    let s = b.signal("vfd/ctl/run", Way::In);
    (s.volts, s.stands, s.undriven, s.name) = (Some(Volts::of(24.0)), Some(30.0), Some(Level::Low), Some("run".into()));
    b.port("m", "in", "u v w pe");
    b.takes("m/in/u v w", Some(Volts::of(220.0)), Some(5.0)).ac = true;
    b.earth("m/in/pe", false);
    // Its electronics take 24 V, which says what its input stands against.
    b.port("vfd", "aux", "+ -");
    b.takes("vfd/aux/+ -", Some(Volts::of(24.0)), Some(0.1));
    b.join("vfd/aux/-", "vfd/ctl/com", How::Copper, vec![]);
    for (from, to) in [("tl", "k/main/1"), ("k/main/2", "vfd/in/r"), ("tn", "k/main/3"), ("k/main/4", "vfd/in/s"), ("bar", "vfd/in/pe"), ("bar", "m/in/pe")] {
        p.wire(thick(), from, to);
    }
    unused(&mut p.b, &["k/main/5", "k/main/6"]);
    let mut to = ["u", "v", "w"];
    to.swap(0, dice.roll(3));
    to.swap(1, 1 + dice.roll(2));
    for (from, to) in ["u", "v", "w"].iter().zip(to) {
        p.wire(thick(), &format!("vfd/out/{from}"), &format!("m/in/{to}"));
    }
    for (from, to) in [("t24", "vfd/aux/+"), ("t0", "vfd/aux/-"), ("t0", "vfd/ctl/com")] {
        p.wire(red(), from, to);
    }
    p.stops.extend(["vfd/in".into(), "m".into()]);
}

/// Three phases of 400 V through the contactor, heaters between them and a motor.
fn grid(p: &mut Plant, dice: &mut Dice) {
    let b = &mut p.b;
    b.port("grid", "", "u v w");
    let g = b.gives("grid/u v w", 400.0, 16.0);
    (g.ac, g.trip) = (true, Some(16.0));
    for (i, phase) in ["u", "v", "w"].iter().enumerate() {
        p.b.port(&format!("t{phase}"), "", "");
        p.wire(thick(), &format!("grid/{phase}"), &format!("k/main/{}", 2 * i + 1));
        p.wire(thick(), &format!("k/main/{}", 2 * i + 2), &format!("t{phase}"));
    }
    for i in 0..1 + dice.roll(3) {
        let name = format!("h{i}");
        p.b.port(&name, "", "1 2");
        let heats = p.b.takes(&format!("{name}/1 2"), Some(Volts::of(400.0)), Some(dice.one(&[1.0, 2.0, 4.0])));
        (heats.ac, heats.either_way) = (true, true);
        let on = dice.one(&[["tu", "tv"], ["tv", "tw"], ["tw", "tu"]]);
        p.wire(thick(), on[0], &format!("{name}/1"));
        p.wire(thick(), on[1], &format!("{name}/2"));
        p.stops.push(name);
    }
    if dice.roll(2) == 0 {
        p.b.port("m", "in", "u v w pe");
        p.b.takes("m/in/u v w", Some(Volts::of(400.0)), Some(3.0)).ac = true;
        p.b.earth("m/in/pe", false);
        for (from, to) in [("tu", "u"), ("tv", "v"), ("tw", "w")] {
            p.wire(thick(), from, &format!("m/in/{to}"));
        }
        p.wire(thick(), "bar", "m/in/pe");
        p.stops.push("m".into());
    }
}

/// A controller, what it listens to and what it tells.
fn controller(p: &mut Plant, dice: &mut Dice) {
    p.dc_load("mcu", 0.3);
    let (b, has) = (&mut p.b, |b: &Bench, part: &str| b.w.pins.iter().any(|p| p.part == part));
    if has(b, "vfd") {
        b.port("mcu", "run", "");
        let s = b.signal("mcu/run", Way::Out);
        (s.volts, s.name) = (Some(Volts::of(24.0)), Some("run".into()));
        // By the controller, or by a switch to 24 V.
        if dice.roll(3) > 0 {
            p.wire(red(), "mcu/run", "vfd/ctl/run");
        } else {
            p.b.w.signals.pop();
            unused(&mut p.b, &["mcu/run"]);
            p.b.port("sw", "", "1 2");
            p.b.states("sw", &["on", "off"]);
            p.b.join("sw/1", "sw/2", How::Copper, vec![Condition::State { part: "sw".into(), state: "on".into() }]);
            p.wire(red(), "t24", "sw/1");
            p.wire(red(), "sw/2", "vfd/ctl/run");
        }
    }
    for i in 0..1 + dice.roll(3) {
        let (pin, name) = (format!("mcu/in{i}"), format!("x{i}"));
        p.b.port("mcu", &format!("in{i}"), "");
        let s = p.b.signal(&pin, Way::In);
        match dice.roll(4) {
            // A limit switch to 0 V on an input of 3.3 V that is held up.
            0 => {
                (s.volts, s.stands, s.pull) = (Some(Volts::of(3.3)), Some(3.6), Some(Level::High));
                p.b.port(&name, "", "1 2");
                p.b.states(&name, &["open", "closed"]);
                p.b.join(&format!("{name}/1"), &format!("{name}/2"), How::Copper, vec![Condition::State { part: name.clone(), state: "closed".into() }]);
                p.wire(red(), &pin, &format!("{name}/1"));
                p.wire(red(), &format!("{name}/2"), "t0");
            }
            // NPN on an input held up, PNP on one held down, and one that drives both ways.
            kind => {
                let (volts, pull, drive) = [(3.3, Some(Level::High), Drive::Sinks), (24.0, Some(Level::Low), Drive::Sources), (24.0, None, Drive::PushPull)][kind - 1];
                (s.volts, s.stands, s.pull, s.undriven) = (Some(Volts::of(volts)), Some(30.0), pull, None);
                p.dc_load(&name, 0.05);
                p.b.port(&name, "q", "");
                let q = p.b.signal(&format!("{name}/q"), Way::Out);
                (q.volts, q.drive) = (Some(Volts::of(24.0)), drive);
                p.wire(red(), &format!("{name}/q"), &pin);
            }
        }
    }
}

/// The plant as brute force has it.
struct Reckoned<'a> {
    w: &'a Wiring,
    /// What moves by itself: each set of pins and each input a condition asks for.
    moves: Vec<Condition>,
}

/// One state: each part's, what moves, and each out on or off.
#[derive(Clone, PartialEq, Eq, Hash)]
struct State {
    set: Vec<usize>,
    is: Vec<bool>,
    outs: usize,
}

const INNER: f64 = 1e-3;
/// Dc; mains and the grid; an inverter.
const PARTS: usize = 5;

impl<'a> Reckoned<'a> {
    fn new(w: &'a Wiring) -> Self {
        let mut moves: Vec<Condition> = vec![];
        for c in w.joins.iter().flat_map(|j| &j.when).chain(w.sources.iter().flat_map(|s| &s.when)) {
            let c = match c {
                Condition::State { .. } => continue,
                Condition::Unpowered(p) => Condition::Powered(p.clone()),
                Condition::Low(p) => Condition::High(*p),
                c => c.clone(),
            };
            if !moves.contains(&c) {
                moves.push(c);
            }
        }
        Reckoned { w, moves }
    }

    fn holds(&self, c: &Condition, s: &State) -> bool {
        let is = |c: Condition| s.is[self.moves.iter().position(|m| *m == c).unwrap()];
        match c {
            Condition::State { part, state } => {
                let i = self.w.parts.iter().position(|p| p.path == *part && p.states.contains(state)).unwrap();
                self.w.parts[i].states[s.set[i]] == *state
            }
            Condition::Powered(p) => is(Condition::Powered(p.clone())),
            Condition::Unpowered(p) => !is(Condition::Powered(p.clone())),
            Condition::High(p) => is(Condition::High(*p)),
            Condition::Low(p) => !is(Condition::High(*p)),
            Condition::Elsewhere(_) => false,
        }
    }

    fn all(&self, when: &[Condition], s: &State) -> bool {
        when.iter().all(|c| self.holds(c, s))
    }

    /// The pin a part's signals stand against.
    fn back(&self, pin: usize) -> Option<usize> {
        let part = &self.w.pins[pin].part;
        self.w.loads.iter().find(|l| !l.ac && l.volts.is_some() && l.pins.len() == 2 && self.w.pins[l.pins[0]].part == *part).map(|l| l.pins[1])
    }

    fn ohms(c: &Core) -> f64 {
        // Copper of 14, 18 and 28 AWG, a metre.
        c.length_mm.unwrap() / 1e3
            * match c.size.unwrap() {
                Size::Awg(14) => 0.00829,
                Size::Awg(18) => 0.02095,
                _ => 0.2129,
            }
    }

    /// The potentials, each as dc, mains' phasor and an inverter's.
    fn volts(&self, s: &State) -> Vec<[f64; PARTS]> {
        let w = self.w;
        let mut nodes = w.pins.len();
        let mut lets: Vec<(usize, usize, f64)> = w.cores.iter().map(|c| (c.ends[0].unwrap(), c.ends[1].unwrap(), 1.0 / Self::ohms(c))).collect();
        let mut drives: Vec<(usize, usize, [f64; PARTS])> = vec![];
        for j in w.joins.iter().filter(|j| self.all(&j.when, s)) {
            lets.push((j.a, j.b, if let How::Ohms(r) = j.how { 1.0 / r } else { 1e3 }));
        }
        for l in &w.loads {
            let (volts, amps) = (l.volts.unwrap(), l.amps.unwrap());
            let r = if volts.0 == volts.1 { volts.0 } else { 230.0 } / amps;
            if let [a, b] = l.pins[..] {
                lets.push((a, b, 1.0 / r));
            } else {
                l.pins.iter().for_each(|&p| lets.push((p, nodes, 3f64.sqrt() / r)));
                nodes += 1;
            }
        }
        for o in w.sources.iter().filter(|o| self.all(&o.when, s)) {
            let volts = o.volts.unwrap().0;
            let at = if !o.ac {
                0
            } else if w.pins[o.pins[0]].part == "vfd" {
                3
            } else {
                1
            };
            let mut one = |hot: usize, back: usize, volts: f64, turn: f64| {
                let mut v = [0.0; PARTS];
                (v[at], v[(at + 1).min(PARTS - 1)]) = if o.ac { (volts * turn.cos(), -volts * turn.sin()) } else { (volts, 0.0) };
                lets.push((hot, back, 1.0 / INNER));
                drives.push((hot, back, v.map(|v| v / INNER)));
            };
            if let [hot, back] = o.pins[..] {
                one(hot, back, volts, 0.0);
            } else {
                o.pins.iter().enumerate().for_each(|(k, &p)| one(p, nodes, volts / 3f64.sqrt(), std::f64::consts::TAU * k as f64 / 3.0));
                nodes += 1;
            }
        }
        // An input is ten kilohm to where it is pulled, or ten megohm to nowhere; an out fifty ohm to its supply or its return.
        for (i, x) in w.signals.iter().enumerate() {
            let Some(back) = self.back(x.pin) else { continue };
            let mut to = |volts: f64, ohms: f64| {
                lets.push((x.pin, back, 1.0 / ohms));
                drives.push((x.pin, back, [volts / ohms, 0.0, 0.0, 0.0, 0.0]));
            };
            if x.way == Way::In {
                match x.pull.or(x.undriven) {
                    Some(Level::High) => to(x.volts.unwrap().0, 1e4),
                    Some(Level::Low) => to(0.0, 1e4),
                    None => to(0.0, 1e7),
                }
            } else {
                let on = s.outs >> i & 1 == 1;
                match x.drive {
                    Drive::PushPull => to(if on { x.volts.unwrap().0 } else { 0.0 }, 50.0),
                    Drive::Sinks if on => to(0.0, 50.0),
                    Drive::Sources if on => to(24.0, 50.0),
                    _ => {}
                }
            }
        }
        let mut m = vec![vec![0.0; nodes + PARTS]; nodes];
        for (a, b, g) in lets {
            m[a][a] += g;
            m[b][b] += g;
            m[a][b] -= g;
            m[b][a] -= g;
        }
        for (a, b, amps) in drives {
            (0..PARTS).for_each(|c| (m[a][nodes + c], m[b][nodes + c]) = (m[a][nodes + c] + amps[c], m[b][nodes + c] - amps[c]));
        }
        for i in 0..nodes {
            m[i][i] += 1e-9;
            let p = (i..nodes).max_by(|&a, &b| m[a][i].abs().total_cmp(&m[b][i].abs())).unwrap();
            m.swap(i, p);
            let top = m[i].clone();
            for r in m.iter_mut().skip(i + 1).filter(|r| r[i] != 0.0) {
                let f = r[i] / top[i];
                (i..nodes + PARTS).for_each(|c| r[c] -= f * top[c]);
            }
        }
        let mut v = vec![[0.0; PARTS]; nodes];
        for i in (0..nodes).rev() {
            for c in 0..PARTS {
                v[i][c] = (m[i][nodes + c] - (i + 1..nodes).map(|k| m[i][k] * v[k][c]).sum::<f64>()) / m[i][i];
            }
        }
        v
    }

    /// Dc volts with their sign, and all of it as heat has it.
    fn between(v: &[[f64; PARTS]], a: usize, b: usize) -> (f64, f64) {
        let d: Vec<f64> = (0..PARTS).map(|c| v[a][c] - v[b][c]).collect();
        (d[0], d.iter().map(|d| d * d).sum::<f64>().sqrt())
    }

    /// Whether some source gives more than it can: then nobody knows what comes of it.
    fn sags(&self, s: &State, v: &[[f64; PARTS]]) -> bool {
        let short = |o: &Source| (0..o.pins.len()).any(|i| (0..i).any(|j| Self::between(v, o.pins[i], o.pins[j]).1 < 0.9 * o.volts.unwrap().0));
        self.w.sources.iter().any(|o| self.all(&o.when, s) && short(o))
    }

    /// Where it may go from a state: what must move, and what may.
    fn moves(&self, s: &State) -> Vec<(usize, bool)> {
        let v = self.volts(s);
        let sags = self.sags(s, &v);
        let of = |(i, c): (usize, &Condition)| {
            // Low, high, and between them either.
            let (low, high) = match c {
                Condition::Powered(p) => {
                    let wants = self.w.loads.iter().find(|l| l.pins.len() == p.len() && l.pins.iter().all(|x| p.contains(x))).unwrap().volts.unwrap();
                    let has = Self::between(&v, p[0], p[1]).1;
                    (has <= 0.095 * wants.0, has >= if wants.0 == wants.1 { 0.87 * wants.0 } else { wants.0 })
                }
                Condition::High(p) => {
                    let x = self.w.signals.iter().find(|x| x.pin == *p).unwrap();
                    let has = self.back(*p).map_or(0.0, |b| Self::between(&v, *p, b).0) / x.volts.unwrap().0;
                    (has < 0.2, (0.9..1.3).contains(&has))
                }
                _ => unreachable!(),
            };
            let must = !sags && if s.is[i] { low } else { high };
            let may = sags || !(if s.is[i] { high } else { low });
            (must || may).then_some((i, must))
        };
        self.moves.iter().enumerate().filter_map(of).collect()
    }

    /// Every state it may rest in or come back to, each part in each of its states, one at a time, each out on and off.
    fn states(&self, from: Vec<State>, set: bool) -> HashSet<State> {
        let (mut seen, mut next): (HashSet<State>, Vec<State>) = (from.iter().cloned().collect(), from);
        while let Some(s) = next.pop() {
            let mut to: Vec<State> = vec![];
            for (i, _) in self.moves(&s) {
                let mut t = s.clone();
                t.is[i] = !s.is[i];
                to.push(t);
            }
            for i in (0..self.w.signals.len()).filter(|&i| self.w.signals[i].way == Way::Out) {
                to.push(State { outs: s.outs ^ 1 << i, ..s.clone() });
            }
            if set {
                // (What the wiring fixes is as it says, the first of its states here.)
                let fixed = |i: usize| self.w.states.iter().any(|(part, state)| self.w.parts[i].path == *part && self.w.parts[i].states.contains(state));
                for i in (0..s.set.len()).filter(|&i| !fixed(i)) {
                    let base = s.set.iter().all(|x| *x == 0);
                    for k in (0..self.w.parts[i].states.len()).filter(|&k| k != s.set[i] && (base || k == 0 && s.set[i] != 0)) {
                        let mut t = s.clone();
                        t.set[i] = k;
                        to.push(t);
                    }
                }
            }
            for t in to {
                if seen.insert(t.clone()) {
                    next.push(t);
                }
            }
        }
        seen
    }

    /// Whether two pins hang together by wires, and by contacts, fuses and solid copper `with` that.
    fn joined(&self, a: usize, b: usize, with: &dyn Fn(&Join) -> bool) -> bool {
        let (mut seen, mut next) = (HashSet::from([a]), vec![a]);
        while let Some(p) = next.pop() {
            let cores = self.w.cores.iter().map(|c| (c.ends[0].unwrap(), c.ends[1].unwrap()));
            let joins = self.w.joins.iter().filter(|j| with(j)).map(|j| (j.a, j.b));
            for (x, y) in cores.chain(joins) {
                for (x, y) in [(x, y), (y, x)] {
                    if x == p && seen.insert(y) {
                        next.push(y);
                    }
                }
            }
        }
        seen.contains(&b)
    }

    /// Whether a fault that was told is one.
    fn real(&self, f: &Fact, states: &[(State, Vec<[f64; PARTS]>)]) -> bool {
        let w = self.w;
        let copper = |s: &State, a: usize, b: usize| self.joined(a, b, &|j| !matches!(j.how, How::Ohms(_)) && self.all(&j.when, s));
        let hot =
            |s: &State| w.sources.iter().filter(|o| self.all(&o.when, s)).flat_map(|o| if o.pins.len() == 2 { o.pins[..1].to_vec() } else { o.pins.clone() }).collect::<Vec<_>>();
        let named = |pins: &[usize]| {
            pins.iter().all(|&p| f.about.on.contains(w.pins[p].name.rsplit('/').next().unwrap()) && f.about.on.starts_with(&w.pins[p].part)) && f.about.on.contains('(')
        };
        let earth = |p: usize| {
            let solid = |j: &Join| j.when.is_empty() && j.how == How::Copper;
            // By wires that carry nothing: one that a supply returns by is no bond.
            let carries = |c: &Core| states.iter().any(|(_, v)| Self::between(v, c.ends[0].unwrap(), c.ends[1].unwrap()).1 / Self::ohms(c) > 0.01);
            let idle = Wiring { cores: w.cores.iter().filter(|c| !carries(c)).cloned().collect(), ..w.clone() };
            let bonded = w.earths.iter().any(|e| e.origin && Reckoned::new(&idle).joined(p, e.pin, &solid));
            !bonded || states.iter().any(|(s, _)| hot(s).iter().any(|&h| copper(s, p, h)))
        };
        match &*f.about.what {
            "unwired" => true,
            "power" => {
                if let Some(o) = w.sources.iter().find(|o| named(&o.pins)) {
                    return states.iter().any(|(s, v)| {
                        self.all(&o.when, s)
                            && ((0..o.pins.len()).any(|i| (0..i).any(|j| copper(s, o.pins[i], o.pins[j]) || Self::between(v, o.pins[i], o.pins[j]).1 < 0.9 * o.volts.unwrap().0))
                                || hot(s).iter().any(|h| !o.pins.contains(h) && o.pins.iter().any(|&p| copper(s, p, *h)))
                                // Mains' live side on any pin of another.
                                || w.sources.iter().any(|x| x.pins != o.pins && (x.ac || o.ac) && hot(s).iter().any(|h| (x.pins.contains(h) || o.pins.contains(h)) && x.pins.iter().chain(&o.pins).any(|p| x.pins.contains(p) != x.pins.contains(h) && copper(s, *p, *h))))
                                || w.earths.iter().any(|e| o.pins[..if o.pins.len() == 2 { 1 } else { 3 }].iter().any(|&h| copper(s, h, e.pin))))
                    });
                }
                if let Some(l) = w.loads.iter().find(|l| named(&l.pins)) {
                    let (lo, hi) = (l.volts.unwrap().0, l.volts.unwrap().1);
                    let of =
                        |v: &[[f64; PARTS]]| (0..l.pins.len()).flat_map(|i| (0..i).map(move |j| (l.pins[j], l.pins[i]))).map(|(a, b)| Self::between(v, a, b)).collect::<Vec<_>>();
                    // Volts it does not bear, the wrong way round, of the wrong kind; or never what it needs, whatever closes.
                    let wrong = states.iter().any(|(_, v)| {
                        of(v).iter().any(|&(dc, all)| {
                            all > 1.05 * hi
                                || (!l.ac && !l.either_way && dc < -0.1 * lo)
                                || (all > 0.5 * lo && (dc.abs() > 0.7 * all) == l.ac)
                                || (all > 0.1 * lo && all < 0.93 * lo)
                        })
                    });
                    // Whatever it gets, by way of other loads: it is fed where each pin stands on another pin of one source.
                    let on = |s: &State, p: usize, q: usize| self.joined(p, q, &|j| self.all(&j.when, s));
                    let fed = |(s, v): &(State, Vec<[f64; PARTS]>)| {
                        let whole = w.sources.iter().filter(|o| self.all(&o.when, s)).any(|o| {
                            let at: Vec<Option<usize>> = l.pins.iter().map(|&p| o.pins.iter().position(|&q| on(s, p, q))).collect();
                            at.iter().all(Option::is_some) && (0..at.len()).all(|i| !at[..i].contains(&at[i]))
                        });
                        whole && of(v).iter().all(|(_, all)| *all >= 0.85 * lo)
                    };
                    return wrong || !states.iter().any(fed);
                }
                w.earths.iter().find(|e| w.pins[e.pin].name == f.about.on).is_none_or(|e| earth(e.pin))
            }
            "earthed" => earth(w.pins.iter().position(|p| p.name.starts_with(&f.about.on) && p.name.ends_with("pe")).unwrap()),
            "current" | "protected" => {
                let Some(c) = w.cores.iter().find(|c| c.wire == f.about.on) else { return true };
                // (An earth that is too thin carries nothing.)
                let Some(limit) = f.terms.first().map(|t| t.1) else { return true };
                states.iter().any(|(_, v)| Self::between(v, c.ends[0].unwrap(), c.ends[1].unwrap()).1 / Self::ohms(c) > 0.95 * limit)
            }
            "unpowered" => {
                let pins: Vec<usize> = w.loads.iter().filter(|l| l.pins.iter().all(|&p| w.pins[p].name.starts_with(&f.about.on))).flat_map(|l| l.pins.clone()).collect();
                let i = w.parts.iter().position(|p| p.path == "estop" && p.states.contains(&"pressed".to_string())).unwrap();
                let pressed = states.iter().filter(|s| s.0.set[i] == 1);
                let mut live = pressed.map(|(s, v)| pins.iter().any(|&p| hot(s).iter().any(|&h| copper(s, p, h))) || Self::between(v, pins[0], pins[1]).1 > 2.0);
                live.any(|l| l) || f.notes[0].contains("so there is nothing for")
            }
            "signal" => self.signal(f, states),
            other => unreachable!("{other}"),
        }
    }

    /// A line on the mains, or that brings a pin more than it stands, on which two outs fight, or that never moves what listens whatever its outs and contacts
    /// do.
    fn signal(&self, f: &Fact, states: &[(State, Vec<[f64; PARTS]>)]) -> bool {
        let w = self.w;
        let x = w.signals.iter().find(|x| w.pins[x.pin].name == f.about.on).unwrap();
        let Some(back) = self.back(x.pin) else { return false };
        // Only what it reads while its part has power is read at all.
        let power = w.loads.iter().find(|l| l.pins.len() == 2 && l.pins[1] == back).unwrap();
        let awake = states.iter().filter(|(_, v)| Self::between(v, power.pins[0], back).0 > 0.85 * power.volts.unwrap().0);
        let has: Vec<f64> = awake.map(|(_, v)| Self::between(v, x.pin, back).0).collect();
        let copper = |s: &State, a: usize, b: usize| self.joined(a, b, &|j| !matches!(j.how, How::Ohms(_)) && self.all(&j.when, s));
        let mains = states.iter().any(|(s, _)| w.sources.iter().filter(|o| o.ac && self.all(&o.when, s)).any(|o| o.pins.iter().any(|&h| copper(s, x.pin, h))));
        let kills = x.stands.is_some_and(|most| states.iter().any(|(_, v)| Self::between(v, x.pin, back).0 > 1.02 * most)) || mains;
        let (least, most) = has.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, m), v| (l.min(*v), m.max(*v)));
        let high = x.volts.map_or(1.0, |v| v.0);
        let still = !(most > 0.45 * high && least < 0.3 * high);
        let ohms = |j: &Join| !matches!(j.how, How::Ohms(_));
        let pushes = |o: &&Signal| o.way == Way::Out && o.drive == Drive::PushPull;
        let on: Vec<&Signal> = w.signals.iter().filter(|o| self.joined(x.pin, o.pin, &ohms)).collect();
        // Two outs with power on one conductor in one state, of which one may pull up while the other pulls down.
        let fights = states.iter().any(|(s, v)| {
            let runs = |o: &Signal| {
                self.back(o.pin).is_some_and(|b| w.loads.iter().any(|l| l.pins.len() == 2 && l.pins[1] == b && Self::between(v, l.pins[0], b).0 > 0.85 * l.volts.unwrap().0))
            };
            let outs: Vec<&&Signal> = on.iter().filter(|o| o.way == Way::Out && copper(s, x.pin, o.pin) && runs(o)).collect();
            outs.len() > 1 && outs.iter().any(|o| pushes(o) || o.drive != outs[0].drive)
        });
        // What it talks to in some state, a part or a supply, returns by a net that no wire and no contact ever brings to its own.
        let meets = |p: usize| states.iter().any(|(s, _)| copper(s, x.pin, p));
        let others = on.iter().filter(|o| w.pins[o.pin].part != w.pins[x.pin].part && meets(o.pin)).filter_map(|o| self.back(o.pin));
        let rails = w.sources.iter().filter(|o| o.pins.iter().any(|&p| meets(p))).map(|o| *o.pins.last().unwrap());
        let apart = others.chain(rails).any(|b| !self.joined(b, back, &ohms));
        let railed = on.iter().any(pushes) && w.sources.iter().any(|o| o.pins.iter().any(|&p| self.joined(x.pin, p, &ohms)));
        kills || still || fights || apart || railed || on.iter().all(|o| o.way == Way::Out)
    }

    fn reckon(&self) -> Vec<(State, Vec<[f64; PARTS]>)> {
        let first = State { set: vec![0; self.w.parts.len()], is: vec![false; self.moves.len()], outs: 0 };
        self.states(vec![first], true).into_iter().map(|s| (s.clone(), self.volts(&s))).collect()
    }
}

/// One mistake, as people make them.
pub fn mistake(p: &mut Plant, dice: &mut Dice) -> String {
    let w = &mut p.b.w;
    let (c, d, pin) = (dice.roll(w.cores.len()), dice.roll(w.cores.len()), dice.roll(w.pins.len()));
    let name = |w: &Wiring, p: usize| w.pins[p].name.clone();
    let end = dice.roll(2);
    match dice.roll(6) {
        0 | 1 => {
            let was = w.cores[c].ends[end].unwrap();
            w.cores[c].ends[end] = Some(pin);
            format!("{} goes to {} in place of {}", w.cores[c].wire, name(w, pin), name(w, was))
        }
        2 => {
            let gone = w.cores.remove(c);
            format!("{} is left out, from {} to {}", gone.wire, name(w, gone.ends[0].unwrap()), name(w, gone.ends[1].unwrap()))
        }
        3 => {
            let (a, b) = (w.cores[c].ends[end], w.cores[d].ends[end]);
            (w.cores[c].ends[end], w.cores[d].ends[end]) = (b, a);
            format!("{} and {} are swapped at one end", w.cores[c].wire, w.cores[d].wire)
        }
        4 => {
            w.cores[c].size = Some(Size::Awg(28));
            format!("{} is thin", w.cores[c].wire)
        }
        _ => {
            let outs: Vec<usize> = (0..w.signals.len()).filter(|&i| w.signals[i].way == Way::Out).collect();
            let Some(&i) = outs.get(dice.roll(outs.len().max(1))) else { return mistake(p, dice) };
            w.signals[i].drive = dice.one(&[Drive::Sinks, Drive::Sources, Drive::PushPull]);
            format!("{} is of another kind", name(w, w.signals[i].pin))
        }
    }
}

fn faults(p: &Plant) -> Vec<Fact> {
    let mut facts = check(&p.b.w);
    facts.extend(p.stops.iter().map(|part| unpowered(&p.b.w, part, &state("estop", "pressed"))));
    facts.extend(["psu", "vfd", "m"].iter().filter(|x| p.b.w.pins.iter().any(|p| p.name.starts_with(*x) && p.name.ends_with("pe"))).map(|part| earthed(&p.b.w, part)));
    facts.retain(|f| f.held == Some(Verdict::No));
    facts
}

fn wires(p: &Plant) -> String {
    let name = |e: Option<usize>| &*p.b.w.pins[e.unwrap()].name;
    p.b.w.cores.iter().map(|c| format!("{} {} - {}", c.wire, name(c.ends[0]), name(c.ends[1]))).collect::<Vec<_>>().join("\n")
}

/// `each` of so many plants, from a throw of its own, and what it says of them. SEED and MACHINES in the environment try others, and more.
pub fn plants(seed: u64, many: u64, each: impl Fn(u64, Plant, &mut Dice) -> String + Sync) -> Vec<String> {
    let env = |name: &str, or: u64| std::env::var(name).map_or(or, |s| s.parse().unwrap());
    let (seed, many) = (env("SEED", seed), env("MACHINES", many));
    let some = |from: u64| -> Vec<String> {
        let one = |k: u64| {
            let mut dice = Dice((seed * 1_000_003 + k).wrapping_mul(0x9e3779b97f4a7c15));
            let p = plant(&mut dice);
            each(k, p, &mut dice)
        };
        (from..many).step_by(8).map(one).filter(|s| !s.is_empty()).collect()
    };
    std::thread::scope(|s| {
        let all: Vec<_> = (0..8).map(|k| s.spawn(move || some(k))).collect();
        all.into_iter().flat_map(|t| t.join().unwrap()).collect()
    })
}

/// Good wiring is never accused.
#[test]
fn nothing_wrong_with_these() {
    let accused = plants(3, 120, |k, p, _| {
        // (Nor is anything told as one unless something is otherwise.)
        let mut said = faults(&p);
        said.extend(check(&p.b.w).into_iter().filter(|f| f.held == Some(HANGS)));
        if said.is_empty() { String::new() } else { format!("plant {k} is right\n{}\n{}", said.iter().map(show).collect::<Vec<_>>().join("\n"), wires(&p)) }
    });
    assert!(accused.is_empty(), "{} of them, such as {}", accused.len(), accused[0]);
}

/// With one mistake in it, what it is accused of is so.
#[test]
fn one_mistake_and_no_false_accusation() {
    let said = plants(4, 60, |k, mut p, dice| {
        let what = mistake(&mut p, dice);
        let said = faults(&p);
        let by_hand = Reckoned::new(&p.b.w);
        let states = if said.is_empty() { vec![] } else { by_hand.reckon() };
        let lies: Vec<String> = said.iter().filter(|f| !by_hand.real(f, &states)).map(show).collect();
        if lies.is_empty() {
            format!("{} {what}", if said.is_empty() { "quiet:" } else { "told:" })
        } else {
            format!("plant {k}, where {what}: no such fault\n{}\n{}", lies.join("\n"), wires(&p))
        }
    });
    let lies: Vec<&String> = said.iter().filter(|s| s.starts_with("plant")).collect();

    assert!(lies.is_empty(), "{} of them, such as {}", lies.len(), lies[0]);
    // Most mistakes are told; the rest do no harm that shows.
    let told = said.iter().filter(|s| s.starts_with("told")).count();
    println!("told of {told} of {}\n{}", said.len(), said.iter().filter(|s| s.starts_with("quiet")).cloned().collect::<Vec<_>>().join("\n"));
    assert!(told * 2 > said.len(), "{said:#?}");
}

/// Wires and contacts of any volts, some held together, in plants with a mistake: what is at too many by the check is so by the potentials,
/// between two of what lies there, or to the return or the earth of what it hangs on; and a wire that is at too many against its own supply's
/// is told.
#[test]
fn more_volts_than_it_is_made_for() {
    let said = plants(5, 60, |k, mut p, dice| {
        let what = mistake(&mut p, dice);
        let volts = [12.0, 20.0, 30.0, 100.0, 200.0, 240.0, 300.0, 450.0];
        p.b.w.cores.iter_mut().for_each(|c| c.volts = Some(dice.one(&volts)));
        for i in 0..p.b.w.pins.len() {
            if dice.roll(3) == 0 {
                p.b.w.pins[i].limits = vec![Contact { duty: None, amps: Some(25.0.into()), volts: Some(dice.one(&volts)), ac: None }];
            }
        }
        for _ in 0..4 {
            let cores = (0..3).map(|_| dice.roll(p.b.w.cores.len())).collect::<HashSet<_>>().into_iter().collect();
            p.b.w.bundles.push(Bundle { cores, length_mm: Some(100.0) });
        }
        let w = &p.b.w;
        let by_hand = Reckoned::new(w);
        let states = by_hand.reckon();
        let facts = check(w);
        // What hangs together by its supplies, and, where it is on none, by the loads too.
        let of = |pins: &[usize]| pins.windows(2).map(|p| Join { a: p[0], b: p[1], ..Join::default() }).collect::<Vec<_>>();
        let with = |s: &State, loads: bool| {
            let mut all = Wiring { joins: w.joins.iter().filter(|j| by_hand.all(&j.when, s)).cloned().collect(), ..w.clone() };
            all.joins.extend(w.sources.iter().filter(|o| by_hand.all(&o.when, s)).flat_map(|o| of(&o.pins)));
            all.joins.extend(w.loads.iter().filter(|_| loads).flat_map(|l| of(&l.pins)));
            all
        };
        // What may stand for earth, with the middles of three phases put behind the pins, and a pin that it hangs on.
        let earths = |s: &State, v: &[[f64; PARTS]]| {
            let (mut v, mut earths) = (v.to_vec(), w.earths.iter().filter(|e| e.origin).map(|e| (e.pin, e.pin)).collect::<Vec<_>>());
            for o in w.sources.iter().filter(|o| by_hand.all(&o.when, s)) {
                if let [_, back] = o.pins[..] {
                    earths.push((back, back));
                } else {
                    v.push([0, 1, 2, 3, 4].map(|c| o.pins.iter().map(|&p| v[p][c]).sum::<f64>() / 3.0));
                    earths.push((o.pins[0], v.len() - 1));
                }
            }
            (v, earths)
        };
        // The most between one of `near` and another, or what stands for earth to it.
        let most = |s: &State, v: &[[f64; PARTS]], near: &[usize]| {
            let (v, earths) = earths(s, v);
            let (supplied, all) = (with(s, false), with(s, true));
            let (supplied, all) = (Reckoned::new(&supplied), Reckoned::new(&all));
            let on = |x: usize| earths.iter().any(|e| supplied.joined(x, e.0, &|_| true));
            let to = near.iter().map(|&p| (p, p)).chain(earths.iter().copied()).collect::<Vec<_>>();
            let hangs = |x: usize, y: usize| if on(x) && on(y) { &supplied } else { &all }.joined(x, y, &|_| true);
            near.iter().flat_map(|&x| to.iter().map(move |&y| (x, y))).filter(|&(x, y)| hangs(x, y.0)).map(|(x, y)| Reckoned::between(&v, x, y.1).1).fold(0.0, f64::max)
        };
        let mut lies = vec![];
        for f in facts.iter().filter(|f| f.about.what == "insulated" && f.held == Some(Verdict::No)) {
            let near: Vec<usize> = match w.cores.iter().position(|c| c.wire == f.about.on) {
                Some(i) => {
                    let with = w.bundles.iter().filter(|b| b.cores.contains(&i)).flat_map(|b| &b.cores);
                    with.chain([&i]).map(|&j| w.cores[j].ends[0].unwrap()).collect()
                }
                None => {
                    let pin = w.pins.iter().find(|p| p.name == f.about.on).unwrap();
                    (0..w.pins.len()).filter(|&q| w.pins[q].port == pin.port).collect()
                }
            };
            // (A few volts are lost on the way to it.)
            if !states.iter().any(|(s, v)| most(s, v, &near) > 0.93 * f.value.unwrap()) {
                lies.push(show(f));
            }
        }
        // By itself, in a machine without a short, whichever return of its own supplies is at earth. (Not where the check says that two supplies
        // meet only through a load: what a relay does between them is no more known than the volts.)
        let meet = facts.iter().any(|f| f.left_out.iter().any(|l| l.contains("they meet only through")));
        let least = |s: &State, v: &[[f64; PARTS]], x: usize| {
            let ((v, earths), supplied) = (earths(s, v), with(s, false));
            let supplied = Reckoned::new(&supplied);
            let own: Vec<_> = earths.into_iter().filter(|e| supplied.joined(x, e.0, &|_| true)).collect();
            let bonded = own.iter().any(|e| w.earths.iter().any(|o| o.origin && o.pin == e.1));
            let of = own.iter().filter(|e| !bonded || w.earths.iter().any(|o| o.origin && o.pin == e.1));
            of.map(|e| Reckoned::between(&v, x, e.1).1).reduce(f64::min).unwrap_or(0.0)
        };
        let short = |(s, v): &(State, Vec<[f64; PARTS]>)| by_hand.sags(s, v);
        let (mut real, mut missed) = (0, 0);
        for c in w.cores.iter().filter(|_| !meet && !states.iter().any(short)) {
            if states.iter().any(|(s, v)| least(s, v, c.ends[0].unwrap()) > 1.1 * c.volts.unwrap()) {
                real += 1;
                // (No answer is a miss too.)
                let told = |f: &Fact| f.about.what == "insulated" && f.about.on == c.wire && [Some(Verdict::No), Some(HANGS)].contains(&f.held);
                missed += !facts.iter().any(told) as usize;
            }
        }
        if lies.is_empty() { format!("{real} {missed}") } else { format!("plant {k}, where {what}: no such fault\n{}\n{}", lies.join("\n"), wires(&p)) }
    });
    let lies: Vec<&String> = said.iter().filter(|s| s.starts_with("plant")).collect();
    assert!(lies.is_empty(), "{} of them, such as {}", lies.len(), lies[0]);
    let sum = |at: usize| said.iter().map(|s| s.split(' ').nth(at).unwrap().parse::<usize>().unwrap()).sum::<usize>();
    println!("wires at too many volts by themselves: {}, of them not told {}", sum(0), sum(1));
    // (Of 300 at each of the seeds 5 to 10 it is 176 of 12,917: wires no supply reaches in a state the check comes to rest in, a contactor
    // that chatters, and a coil on an output or on one pole of a supply that nothing else holds.)
    assert!(sum(0) > 100 && sum(1) * 50 < sum(0), "{} {}", sum(0), sum(1));
}

/// Takes one fact that somebody said out of it, and says which. (What is no fact but a wish, as `unused`, stays, and what a thing is.)
fn less_said(w: &mut Wiring, dice: &mut Dice) -> Option<String> {
    fn gone<T>(what: &mut Option<T>) -> bool {
        what.take().is_some()
    }
    let name = |w: &Wiring, p: usize| w.pins[p].name.clone();
    let kind = dice.roll(20);
    let (what, on, was) = match kind {
        0..=2 => {
            let i = dice.roll(w.sources.len());
            let s = &mut w.sources[i];
            let (what, was) =
                [("volts", &mut s.volts.map(|_| ())), ("amps", &mut s.amps.map(|_| ())), ("trip", &mut s.trip.map(|_| ()))].map(|(what, was)| (what, was.is_some()))[kind];
            match kind {
                0 => s.volts = None,
                1 => s.amps = None,
                _ => s.trip = None,
            }
            let p = s.pins[0];
            (format!("{what} of the source"), name(w, p), was)
        }
        3..=5 => {
            let i = dice.roll(w.loads.len());
            let l = &mut w.loads[i];
            let (what, was) = match kind {
                3 => ("volts", gone(&mut l.volts)),
                4 => ("amps", gone(&mut l.amps)),
                _ => ("peak", gone(&mut l.peak)),
            };
            let p = l.pins[0];
            (format!("{what} of the load"), name(w, p), was)
        }
        6..=10 => {
            let i = dice.roll(w.cores.len());
            let c = &mut w.cores[i];
            let (what, was) = match kind {
                6 => ("size", gone(&mut c.size)),
                7 => ("length", gone(&mut c.length_mm)),
                8 => ("insulation's degC", gone(&mut c.insulation_c)),
                9 => ("volts", gone(&mut c.volts)),
                _ => ("volts between two", gone(&mut c.between_volts)),
            };
            (format!("{what} of the wire"), w.cores[i].wire.clone(), was)
        }
        11..=13 => {
            let fuses: Vec<usize> = (0..w.joins.len()).filter(|&j| matches!(w.joins[j].how, How::Opens { .. })).collect();
            let j = *fuses.get(dice.roll(fuses.len().max(1)))?;
            let How::Opens { hold, trip, volts } = &mut w.joins[j].how else { unreachable!("it is a fuse") };
            let (what, was) = match kind {
                11 => ("hold", gone(hold)),
                12 => ("trip", gone(trip)),
                _ => ("volts", gone(&mut volts.ac) | gone(&mut volts.dc)),
            };
            let p = w.joins[j].a;
            (format!("{what} of the fuse"), name(w, p), was)
        }
        14 => {
            let limited: Vec<usize> = (0..w.pins.len()).filter(|&p| !w.pins[p].limits.is_empty()).collect();
            let p = *limited.get(dice.roll(limited.len().max(1)))?;
            // (All of them: a sheet with a row left out says another thing, not less.)
            w.pins[p].limits.clear();
            ("limits of the contact".into(), name(w, p), true)
        }
        _ => {
            let i = dice.roll(w.signals.len().max(1));
            let s = w.signals.get_mut(i)?;
            let (what, was) = match kind {
                15 => ("volts", gone(&mut s.volts)),
                16 => ("what it stands", gone(&mut s.stands)),
                17 => ("pull", gone(&mut s.pull)),
                18 => ("undriven", gone(&mut s.undriven)),
                _ => ("name", gone(&mut s.name)),
            };
            let p = s.pin;
            (format!("{what} of the signal"), name(w, p), was)
        }
    };
    was.then(|| format!("the {what} {on}"))
}

/// Some of what the insulation and the contacts bear, some of it too little, and wires of other sizes.
pub fn mixed_up(p: &mut Plant, dice: &mut Dice) {
    let volts = [30.0, 100.0, 300.0, 450.0];
    p.b.w.cores.iter_mut().filter(|_| dice.roll(2) == 0).for_each(|c| c.volts = Some(volts[(c.wire.len() + c.ends[0].unwrap()) & 3]));
    for i in 0..p.b.w.pins.len() {
        if dice.roll(5) == 0 {
            p.b.w.pins[i].limits =
                vec![Contact { duty: None, amps: Some(dice.one(&[5.0, 25.0]).into()), volts: Some(dice.one(&volts)), ac: dice.one(&[None, Some(true), Some(false)]) }];
            if dice.roll(2) == 0 {
                p.b.w.pins[i].limits.push(Contact {
                    duty: None,
                    amps: Some(dice.one(&[5.0, 25.0]).into()),
                    volts: Some(dice.one(&volts)),
                    ac: dice.one(&[None, Some(true), Some(false)]),
                });
            }
        }
    }
    for _ in 0..3 {
        let c = dice.roll(p.b.w.cores.len());
        p.b.w.cores[c].size = Some(dice.one(&[Size::Awg(28), Size::Awg(20), Size::Awg(16), Size::Awg(12)]));
    }
}

/// Less said is never more fault: from any plant, whatever is wrong with it, one fact after another is taken out, and nothing is accused that
/// was not before. (Of one thing the claim may be another: a contact at volts it does not bear is told of its amps where nobody says the volts.)
#[test]
fn less_said_is_no_more_fault() {
    let said = plants(9, 120, |k, mut p, dice| {
        let what = if dice.roll(4) > 0 { mistake(&mut p, dice) } else { "nothing".into() };
        mixed_up(&mut p, dice);
        let names = |p: &Plant| faults(p).iter().map(|f| f.about.on.clone()).collect::<HashSet<_>>();
        let (mut had, mut gone, mut more) = (names(&p), vec![], vec![]);
        for _ in 0..12 {
            let Some(less) = less_said(&mut p.b.w, dice) else { continue };
            gone.push(less);
            let has = faults(&p);
            more.extend(
                has.iter().filter(|f| !had.contains(&*f.about.on)).map(|f| format!("LESS {k} without {} | {what} | {}", gone.join(", without "), show(f).replace('\n', " "))),
            );
            had = has.iter().map(|f| f.about.on.clone()).collect();
        }
        more.join("\n")
    });
    said.iter().for_each(|s| eprintln!("{s}"));
    assert!(said.is_empty(), "{} of them, such as\n{}", said.len(), said[0]);
}

/// A state by another name, so that the order of them turns round.
fn other(state: &str) -> String {
    state.bytes().map(|b| (b'a' + b'z' - b) as char).collect()
}

/// The same plant with every part, wire and state called something else and all of it said in another order.
fn renamed(w: &Wiring, dice: &mut Dice) -> (Wiring, impl Fn(&str) -> String) {
    let mut names: Vec<String> = w.pins.iter().map(|p| p.part.clone()).chain(w.parts.iter().map(|p| p.path.clone())).chain(w.cores.iter().map(|c| c.wire.clone())).collect();
    names.sort();
    names.dedup();
    let mut to: Vec<usize> = (0..names.len()).collect();
    (1..to.len()).rev().for_each(|i| to.swap(i, dice.roll(i + 1)));
    let call = move |name: &str| {
        let part = name.split('/').next().unwrap();
        names.iter().position(|n| n == part).map_or(name.to_string(), |i| format!("z{:03}{}", to[i], &name[part.len()..]))
    };
    let mut r = shuffled(w, dice.0);
    for p in &mut r.pins {
        (p.name, p.port, p.part) = (call(&p.name), call(&p.port), call(&p.part));
    }
    r.parts.iter_mut().for_each(|p| p.path = call(&p.path));
    r.cores.iter_mut().for_each(|c| c.wire = call(&c.wire));
    r.parts.iter_mut().flat_map(|p| &mut p.states).for_each(|s| *s = other(s));
    r.states.iter_mut().for_each(|s| *s = (call(&s.0), other(&s.1)));
    for c in r.joins.iter_mut().flat_map(|j| &mut j.when).chain(r.sources.iter_mut().flat_map(|s| &mut s.when)) {
        if let Condition::State { part, state } = c {
            (*part, *state) = (call(part), other(state));
        }
    }
    (r, call)
}

/// What things are called, and in what order they are said, changes no verdict and no number.
#[test]
fn names_change_nothing() {
    let said = plants(11, 60, |k, mut p, dice| {
        let what = mistake(&mut p, dice);
        mixed_up(&mut p, dice);
        (0..dice.roll(3)).for_each(|_| _ = less_said(&mut p.b.w, dice));
        let (r, call) = renamed(&p.b.w, dice);
        // (A join says its two ends in the order of their names.)
        let words = |on: String| {
            let mut words: Vec<String> = on.split([' ', '(', ')', '/']).map(str::to_string).collect();
            words.sort();
            words.join(" ")
        };
        let of = |w: &Wiring, call: &dyn Fn(&str) -> String, stops: Vec<Fact>| -> HashSet<String> {
            let line = |f: &Fact| {
                let on: String = f.about.on.split_inclusive([' ', '(']).map(call).collect();
                format!("{} {}: {:?} {:?}", f.about.what, words(on), f.held, f.value.map(|v| (v * 1e6).round()))
            };
            check(w).iter().chain(&stops).map(line).collect()
        };
        let stops = |w: &Wiring, pressed: &[(String, String)], call: &dyn Fn(&str) -> String| p.stops.iter().map(|part| unpowered(w, &call(part), pressed)).collect();
        let was = of(&p.b.w, &call, stops(&p.b.w, &state("estop", "pressed"), &|n| n.to_string()));
        let is = of(&r, &|n| n.to_string(), stops(&r, &state(&call("estop"), &other("pressed")), &call));
        let mut other: Vec<&String> = was.symmetric_difference(&is).collect();
        other.sort();
        if other.is_empty() { String::new() } else { format!("NAMES {k} {what} | {other:?} | {}", wires(&p).replace('\n', "; ")) }
    });
    said.iter().for_each(|s| eprintln!("{s}"));
    assert!(said.is_empty(), "{} of them, such as\n{}", said.len(), said[0]);
}

/// A buzzer on a supply of its own, tied to nothing, never rests; and whatever is asked of the plant beside it has the answer it had.
#[test]
fn a_buzzer_beside_it_changes_nothing() {
    let said = plants(13, 80, |k, mut p, dice| {
        let what = if dice.roll(4) > 0 { mistake(&mut p, dice) } else { "nothing".into() };
        mixed_up(&mut p, dice);
        (0..dice.roll(4)).for_each(|_| _ = less_said(&mut p.b.w, dice));
        let all = |p: &Plant| -> Vec<String> {
            let asked = p.stops.iter().map(|part| unpowered(&p.b.w, part, &state("estop", "pressed"))).chain(p.stops.iter().map(|part| earthed(&p.b.w, part)));
            let facts = check(&p.b.w).into_iter().chain(asked).filter(|f| !f.about.on.contains("buzz"));
            facts.map(|f| format!("{}: {:?} {:?}", f.about, f.held, f.value.map(|v| (v * 1e6).round()))).collect()
        };
        let was = all(&p);
        p.b.port("buzz", "out", "+ -");
        p.b.gives("buzz/out/+ -", 24.0, 5.0);
        p.b.port("buzzer", "coil", "+ -");
        p.b.takes("buzzer/coil/+ -", Some(Volts::of(24.0)), Some(0.1));
        p.b.port("buzzer", "nc", "1 2");
        let coil = p.b.pins("buzzer/coil/+ -");
        p.b.join("buzzer/nc/1", "buzzer/nc/2", How::Copper, vec![Condition::Unpowered(coil)]);
        for (name, from, to) in [("buzz1", "buzz/out/+", "buzzer/nc/1"), ("buzz2", "buzzer/nc/2", "buzzer/coil/+"), ("buzz3", "buzzer/coil/-", "buzz/out/-")] {
            p.b.wire(name, from, to, &red());
        }
        let is = all(&p);
        let other: Vec<&String> = was.iter().filter(|f| !is.contains(f)).chain(is.iter().filter(|f| !was.contains(f))).collect();
        if other.is_empty() { String::new() } else { format!("BUZZ {k} {what} | {other:?}") }
    });
    assert!(said.is_empty(), "{} of them, such as\n{}", said.len(), said[0]);
}

/// Whatever is asked together, each answer and each claim is what it is alone.
#[test]
fn a_question_changes_no_other_answer() {
    let said = plants(14, 60, |k, mut p, dice| {
        let what = if dice.roll(4) > 0 { mistake(&mut p, dice) } else { "nothing".into() };
        (0..dice.roll(4)).for_each(|_| _ = less_said(&mut p.b.w, dice));
        let mut asked: Vec<Asked> = p.stops.iter().map(|s| Asked::Unpowered { path: s.clone(), states: state("estop", "pressed") }).collect();
        asked.extend(p.stops.iter().map(|s| Asked::Earthed { path: s.clone() }));
        let claims = ink_wiring::answers(&p.b.w, &[]).0;
        let alone: Vec<Fact> = asked.iter().map(|a| ink_wiring::answers(&p.b.w, std::slice::from_ref(a)).1.remove(0)).collect();
        let is = ink_wiring::answers(&p.b.w, &asked);
        if is == (claims, alone) { String::new() } else { format!("BATCH {k} {what}") }
    });
    assert!(said.is_empty(), "{} of them, such as\n{}", said.len(), said[0]);
}
