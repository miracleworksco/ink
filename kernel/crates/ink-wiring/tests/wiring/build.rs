//! A wiring put together by pin names, as the language will say it.
use ink_claims::{Fact, Unavailable, Unsettled, Verdict};
use ink_wiring::*;

#[derive(Default)]
pub struct Bench {
    pub w: Wiring,
}

pub const RED: Core = Core {
    part: None,
    guarded: false,
    wire: String::new(),
    core: String::new(),
    ends: [None, None],
    size: None,
    loose_size: None,
    amps: None,
    insulation_c: Some(80.0),
    volts: None,
    between_volts: None,
    color: None,
    ambient_c: None,
    loose_volts: None,
    ohm_per_m: None,
    length_mm: Some(300.0),
};

pub fn awg(size: u8, mm: f64) -> Core {
    Core { size: Some(Size::Awg(size)), length_mm: Some(mm), ..RED }
}

pub fn mm2(size: f64, mm: f64) -> Core {
    Core { size: Some(Size::Mm2(size)), insulation_c: None, length_mm: Some(mm), ..RED }
}

pub fn powered(pins: &[usize]) -> Condition {
    Condition::Powered(pins.to_vec())
}

impl Bench {
    /// `PART/PORT` and its pins; a port of one unnamed pin is the port itself.
    pub fn port(&mut self, part: &str, port: &str, pins: &str) {
        let port = if port.is_empty() { part.to_string() } else { format!("{part}/{port}") };
        let names: Vec<String> = if pins.is_empty() { vec![port.clone()] } else { pins.split(' ').map(|p| format!("{port}/{p}")).collect() };
        self.w.pins.extend(names.into_iter().map(|name| PinAt { name, port: port.clone(), part: part.into(), ..PinAt::default() }));
    }

    pub fn limit(&mut self, port: &str, amps: f64) {
        self.w.pins.iter_mut().filter(|p| p.port == port).for_each(|p| p.limits.push(Contact { amps: Some(amps.into()), ..Contact::default() }));
    }

    pub fn pin(&self, name: &str) -> usize {
        self.w.pins.iter().position(|p| p.name == name).unwrap_or_else(|| panic!("no pin {name}"))
    }

    /// `PATH/PORT/a b c`: the pins a, b and c of one port.
    pub fn pins(&self, names: &str) -> Vec<usize> {
        let (port, pins) = names.rsplit_once('/').expect("a port and its pins");
        pins.split(' ').map(|p| self.pin(&format!("{port}/{p}"))).collect()
    }

    pub fn join(&mut self, a: &str, b: &str, how: How, when: Vec<Condition>) {
        let (a, b) = (self.pin(a), self.pin(b));
        self.w.joins.push(Join { a, b, how, when, opening: None });
    }

    pub fn wire(&mut self, name: &str, a: &str, b: &str, make: &Core) {
        let (wire, core) = name.split_once(':').unwrap_or((name, ""));
        let end = |e: &str| (e != "open").then(|| self.pin(e));
        let ends = [end(a), end(b)];
        self.w.cores.push(Core { wire: wire.into(), core: core.into(), ends, ..make.clone() });
    }

    pub fn gives(&mut self, pins: &str, volts: f64, amps: f64) -> &mut Source {
        let pins = self.pins(pins);
        self.w.sources.push(Source { pins, volts: Some(Volts::of(volts)), amps: Some(amps), ..Source::default() });
        self.w.sources.last_mut().expect("just put there")
    }

    pub fn takes(&mut self, pins: &str, volts: Option<Volts>, amps: Option<f64>) -> &mut Load {
        let pins = self.pins(pins);
        self.w.loads.push(Load { pins, volts, amps, ..Load::default() });
        self.w.loads.last_mut().expect("just put there")
    }

    pub fn signal(&mut self, pin: &str, way: Way) -> &mut Signal {
        let pin = self.pin(pin);
        self.w.signals.push(Signal { pin, way, ..Signal::default() });
        self.w.signals.last_mut().expect("just put there")
    }

    pub fn earth(&mut self, pin: &str, origin: bool) {
        let pin = self.pin(pin);
        self.w.earths.push(Earth { pin, origin });
    }

    pub fn states(&mut self, part: &str, states: &[&str]) {
        self.w.parts.push(Part { path: part.into(), states: states.iter().map(|s| s.to_string()).collect() });
    }

    pub fn set(&mut self, path: &str, amps: f64, peak: Option<f64>) {
        self.w.sets.push(Set { path: path.into(), amps, peak, max_volts: None });
    }

    pub fn core(&mut self, name: &str) -> &mut Core {
        let (wire, core) = name.split_once(':').unwrap_or((name, ""));
        self.w.cores.iter_mut().find(|c| c.wire == wire && c.core == core).unwrap_or_else(|| panic!("no wire {name}"))
    }

    pub fn cut(&mut self, wire: &str) {
        let before = self.w.cores.len();
        self.w.cores.retain(|c| c.wire != wire);
        assert!(self.w.cores.len() < before, "no wire {wire}");
        self.w.bundles.clear();
    }

    pub fn check(&self) -> Said {
        let facts = check(&self.w);
        says_what_it_lacks(&facts);
        // It finds faults. It never says that anything is right.
        let sure = facts.iter().find(|f| f.held == Some(Verdict::Yes) || (f.strength.is_some() && f.held != Some(Verdict::No)));
        assert!(sure.is_none(), "{}", show(sure.unwrap()));
        Said(facts)
    }
}

/// `estop pressed`.
pub fn state(part: &str, state: &str) -> Vec<(String, String)> {
    vec![(part.into(), state.into())]
}

/// The same machine, said in another order.
pub fn shuffled(w: &Wiring, seed: u64) -> Wiring {
    let mut roll = seed;
    let mut order = |n: usize| -> Vec<usize> {
        let mut order: Vec<usize> = (0..n).collect();
        for i in (1..n).rev() {
            roll = roll.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            order.swap(i, (roll >> 33) as usize % (i + 1));
        }
        order
    };
    fn pick<T: Clone>(from: &[T], order: &[usize]) -> Vec<T> {
        order.iter().map(|&i| from[i].clone()).collect()
    }
    let (pins, cores) = (order(w.pins.len()), order(w.cores.len()));
    let at = |p: usize| pins.iter().position(|&q| q == p).unwrap();
    let all = |ps: &mut Vec<usize>| ps.iter_mut().for_each(|p| *p = at(*p));
    let when = |cs: &mut Vec<Condition>| {
        cs.iter_mut().for_each(|c| match c {
            Condition::Powered(ps) | Condition::Unpowered(ps) => all(ps),
            Condition::High(p) | Condition::Low(p) => *p = at(*p),
            Condition::State { .. } | Condition::Elsewhere(_) => {}
        })
    };
    let mut s = Wiring {
        pins: pick(&w.pins, &pins),
        parts: pick(&w.parts, &order(w.parts.len())),
        cores: pick(&w.cores, &cores),
        joins: pick(&w.joins, &order(w.joins.len())),
        sources: pick(&w.sources, &order(w.sources.len())),
        loads: pick(&w.loads, &order(w.loads.len())),
        signals: pick(&w.signals, &order(w.signals.len())),
        earths: pick(&w.earths, &order(w.earths.len())),
        limits: pick(&w.limits, &order(w.limits.len())),
        bundles: pick(&w.bundles, &order(w.bundles.len())),
        sets: pick(&w.sets, &order(w.sets.len())),
        ..w.clone()
    };
    for c in &mut s.cores {
        c.ends = c.ends.map(|e| e.map(at));
        c.ends.reverse();
    }
    for j in &mut s.joins {
        (j.a, j.b) = (at(j.b), at(j.a));
        when(&mut j.when);
    }
    for pair in s.flybacks.iter_mut().chain(&mut s.clamps) {
        *pair = pair.map(at);
    }
    for c in &mut s.capacitance {
        c.pins = c.pins.map(at);
    }
    for x in &mut s.sources {
        all(&mut x.pins);
        when(&mut x.when);
    }
    s.loads.iter_mut().for_each(|x| all(&mut x.pins));
    s.signals.iter_mut().for_each(|x| x.pin = at(x.pin));
    s.earths.iter_mut().for_each(|x| x.pin = at(x.pin));
    s.limits.iter_mut().for_each(|x| all(&mut x.pins));
    s.bundles.iter_mut().flat_map(|b| &mut b.cores).for_each(|c| *c = cores.iter().position(|d| d == c).unwrap());
    s
}

/// What is open for want of a fact says which. (That not all was looked at, or that colours are swapped, wants none.)
fn says_what_it_lacks(facts: &[Fact]) {
    let mute = |f: &&Fact| {
        f.held == Some(Verdict::NotAvailable(Unavailable::NoSource)) && f.lacks.is_empty() && !["rest", "colours"].contains(&&*f.about.what) && !f.notes[0].contains("not followed")
    };
    assert_eq!(facts.iter().find(mute), None);
}

/// What is said of what, how it is answered and how strongly, and the number to a millionth.
fn answers(w: &Wiring, asked: &[(&str, Vec<(String, String)>)]) -> Vec<String> {
    let told = check(w);
    says_what_it_lacks(&told);
    let facts = told.into_iter().chain(asked.iter().map(|(path, states)| unpowered(w, path, states)));
    // Whether a join is said from a to b or from b to a is in its name.
    let name = |f: &Fact| {
        let mut words: Vec<String> = f.about.to_string().split([' ', '(', ')']).map(str::to_string).collect();
        words.sort();
        words.join(" ")
    };
    let mut all: Vec<String> = facts.map(|f| format!("{}: {:?} {:?} {:?}", name(&f), f.held, f.strength, f.value.map(|v| (v * 1e6).round()))).collect();
    all.sort();
    all
}

#[track_caller]
pub fn same_in_any_order(w: &Wiring, asked: &[(&str, Vec<(String, String)>)]) {
    let first = answers(w, asked);
    for seed in 1..=2 {
        let then = answers(&shuffled(w, seed), asked);
        let changed: Vec<_> = first.iter().filter(|f| !then.contains(f)).chain(then.iter().filter(|f| !first.contains(f))).collect();
        assert!(changed.is_empty(), "order {seed} changes {changed:#?}");
    }
}

pub struct Said(pub Vec<Fact>);

impl Said {
    pub fn of(&self, what: &str, on: &str) -> &Fact {
        let of = || self.0.iter().filter(|f| f.about.what == what);
        of().find(|f| f.about.on == on).unwrap_or_else(|| panic!("no {what} on {on}, only on {:?}", of().map(|f| &f.about.on).collect::<Vec<_>>()))
    }

    /// Looked at, and no fault found.
    #[track_caller]
    pub fn fine(&self, what: &str, on: &str) -> &Fact {
        is(self.of(what, on), NO_FAULT, "")
    }

    /// A no whose words hold `why`.
    #[track_caller]
    pub fn no(&self, what: &str, on: &str, why: &str) -> &Fact {
        is(self.of(what, on), Verdict::No, why)
    }

    /// A fault unless something is otherwise, whose words hold `why`.
    #[track_caller]
    pub fn unless(&self, what: &str, on: &str, why: &str) -> &Fact {
        is(self.of(what, on), HANGS, why)
    }

    #[track_caller]
    pub fn open(&self, what: &str, on: &str, why: &str) -> &Fact {
        let f = self.of(what, on);
        assert!(f.open(), "{}", show(f));
        is(f, f.held.expect("open"), why)
    }

    /// The names of what is answered no.
    pub fn nos(&self) -> Vec<String> {
        self.0.iter().filter(|f| f.held == Some(Verdict::No)).map(|f| f.about.to_string()).collect()
    }

    /// Nothing accused, and nothing left to burn.
    #[track_caller]
    pub fn clean(&self) {
        let bad: Vec<String> = self.0.iter().filter(|f| f.held == Some(Verdict::No) || f.held == Some(HANGS) && f.notes[0].contains("once something shorts")).map(show).collect();
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}

pub const NO_FAULT: Verdict = Verdict::NotSettled(Unsettled::NoFault);
/// No fault so far, and there is more to look at.
pub const SO_FAR: Verdict = Verdict::NotSettled(Unsettled::Undecided);
/// A fault, unless what nobody said is otherwise.
pub const HANGS: Verdict = Verdict::NotSettled(Unsettled::Hangs);
pub const NOT_SAID: Verdict = Verdict::NotAvailable(Unavailable::NoSource);

pub fn show(f: &Fact) -> String {
    format!(
        "{}: {}\n    {}{}",
        f.about,
        f.held.expect("a claim is answered"),
        f.notes.join("\n    "),
        f.left_out.iter().map(|l| format!("\n    left out: {l}")).collect::<String>()
    )
}

#[track_caller]
pub fn is<'f>(f: &'f Fact, held: Verdict, why: &str) -> &'f Fact {
    assert!(f.held == Some(held) && f.notes.iter().chain(&f.left_out).any(|n| n.contains(why)), "wanted {held} saying {why:?}\n{}", show(f));
    f
}
