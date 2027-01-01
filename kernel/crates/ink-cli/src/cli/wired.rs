//! A placed machine's wiring as the electrical check reads it (ink-wiring): what every part says of its pins, and what
//! every `(wiring ...)` in it came to, put together by the pins' full paths.
use ink::graph::NodeId;
use ink::lang::ports::{self, By, Pin, Ports, Says, When};
use ink::lang::wiring::{self as solved, End};
use ink::view::ModelView;
use ink_claims::Fact;
use ink_wiring::*;
use serde_json::{Value as J, json};
use std::collections::HashMap;
use std::sync::Arc;

fn contact_loading(table: &J, path: &str, record: &J) -> Option<ContactLoading> {
    let source = table["source"].as_str()?.to_owned();
    let wire_port = format!("{path}/{}", table["wire-port"].as_str()?);
    if let Some(gauge) = table.get("at-awg") {
        let gauge = u8::try_from(gauge.as_u64()?).ok()?;
        if table.get("loaded").is_some() || table.get("awg").is_some() || table.get("single").is_some() {
            return None;
        }
        let contacts = record["needs"].as_array().into_iter().flatten().filter(|n| n["what"] == "crimp contact").flat_map(|n| n["parts"].as_array().into_iter().flatten());
        let max_mm2 = contacts.clone().filter_map(|p| p["takes-wire"]["mm2"][1].as_f64()).fold(0., f64::max);
        let thickest = contacts.filter_map(|p| u8::try_from(p["takes-wire"]["awg"][1].as_u64()?).ok()).min().unwrap_or(gauge);
        let mut leads = vec![];
        for lead in table["rated-leads"].as_array().into_iter().flatten() {
            let part = [lead["manufacturer"].as_str()?.to_owned(), lead["mpn"].as_str()?.to_owned()];
            leads.push((part, u8::try_from(lead["awg"].as_u64()?).ok()?, lead["source"].as_str()?.to_owned()));
        }
        let rating = WireRating { gauge, thickest, max_mm2, leads };
        return Some(ContactLoading { source, wire_port, at_awg: Some(rating), single: vec![], awg: vec![], loaded: vec![] });
    }
    let mut single = vec![];
    if let Some(ratings) = table.get("single") {
        for (name, amps) in ratings.as_object()? {
            single.push((name.clone(), amps.as_f64().filter(|a| *a > 0.)?));
        }
    }
    let awg: Vec<_> = table["awg"].as_array()?.iter().map(|v| u8::try_from(v.as_u64()?).ok()).collect::<Option<_>>()?;
    let mut loaded = vec![];
    for row in table["loaded"].as_array()? {
        let (count, values) = row.as_array()?.split_first()?;
        let amps: Vec<_> = values.iter().map(|v| v.as_f64().filter(|a| *a > 0.)).collect::<Option<_>>()?;
        if amps.len() != awg.len() {
            return None;
        }
        loaded.push((usize::try_from(count.as_u64()?).ok()?, amps));
    }
    if !awg.windows(2).all(|g| g[0] < g[1]) || !loaded.windows(2).all(|r| r[0].0 < r[1].0) {
        return None;
    }
    Some(ContactLoading { source, wire_port, at_awg: None, single, awg, loaded })
}

struct Machine<'a> {
    view: &'a ModelView,
    out: Wiring,
    barrels: HashMap<usize, (Vec<ports::TakesWire>, ports::Within)>,
    /// Each pin by its part's path and what it is there.
    at: HashMap<(String, String), usize>,
}

/// What is asked of the wiring of one machine, on its own: the search of it can run beside whatever else is asked of the view.
pub(crate) struct Search {
    root: String,
    wiring: Wiring,
    wired: bool,
    asked: Vec<(String, Asked)>,
}

impl Search {
    /// None where nothing is wired and nothing is asked.
    pub(crate) fn of(view: &ModelView, root: &str) -> Option<Search> {
        let asked: Vec<_> = view.doc.requires.iter().filter_map(|r| Some((&r.name, r.wired.as_ref()?))).collect();
        let (w, wired) = wiring(view, root);
        if !wired && asked.is_empty() {
            return None;
        }
        let put = |asked: &solved::Asked| match asked {
            solved::Asked::Unpowered { path, states } => {
                Asked::Unpowered { path: path.clone(), states: states.iter().map(|(part, state)| (stands_in(&w, part, state), state.clone())).collect() }
            }
            solved::Asked::Earthed { path } => Asked::Earthed { path: path.clone() },
            solved::Asked::PinMap(pairs) => Asked::PinMap(pairs.clone()),
        };
        let asked = asked.iter().map(|(name, a)| ((*name).clone(), put(a))).collect();
        Some(Search { root: root.to_owned(), wiring: w, wired, asked })
    }

    /// The name of each thing asked.
    pub(crate) fn asked(&self) -> impl Iterator<Item = &String> {
        self.asked.iter().map(|(name, _)| name)
    }

    /// The faults of the wiring, and what each thing asked comes to. This is what takes the time.
    pub(crate) fn run(&self) -> (Vec<Fact>, Vec<Fact>) {
        let (faults, answers) = ink_wiring::findings(&self.wiring, &self.asked.iter().map(|(_, a)| a.clone()).collect::<Vec<_>>());
        (if self.wired { faults } else { vec![] }, answers)
    }

    /// What `run` found, as it is told.
    pub(crate) fn answers(&self, view: &ModelView, (mut faults, answers): (Vec<Fact>, Vec<Fact>)) -> Vec<(Option<String>, Fact)> {
        // A missing switching rating is a fact of a part definition, however many times it is fitted.
        let mut seen = std::collections::HashSet::new();
        faults.retain(|f| {
            if f.about.what != "switching-voltage" {
                return true;
            }
            let path = f.about.on.strip_prefix(&self.root).unwrap_or(&f.about.on);
            view.doc.part_at(&self.root, path).is_none_or(|def| {
                let file = view.doc.body(def).map(|b| view.doc.home_of(b)).or_else(|| view.doc.written_in(def));
                seen.insert((file.unwrap_or(def), def.rsplit('.').next().unwrap_or(def)))
            })
        });
        ink_wiring::wait(&ink_wiring::unsaid(&self.wiring), &mut faults);
        let faults = faults.into_iter().map(|f| (None, f));
        faults.chain(self.asked.iter().zip(answers).map(|((name, _), f)| (Some(name.clone()), f))).collect()
    }
}

/// The solved circuit of the machine `root`, for a reader that must not solve one of its own: each load in each state that feeds it
/// another way, the state the machine runs in first, with what lies between it and its source in order. None where nothing is wired.
pub(crate) fn circuit(view: &ModelView, root: &str) -> Option<J> {
    let (w, wired) = wiring(view, root);
    let n = |x: f64| json!((x * 1e6).round() / 1e6);
    let step = |s: &Step| {
        let mut one = match &s.what {
            What::Wire { wire, core } if core.is_empty() => json!({"wire": wire}),
            What::Wire { wire, core } => json!({"wire": wire, "core": core}),
            What::Fuse { pins, hold, trip, volts } => {
                json!({"fuse": pins, "hold": hold.as_ref().map(ByHeat::rated), "trip": trip.as_ref().map(ByHeat::rated), "breaks_volts": volts})
            }
            What::Contact { pins } => json!({"contact": pins}),
            What::Resistor { pins, ohms } => json!({"resistor": pins, "ohms": ohms}),
        };
        (one["amps"], one["peak"]) = (json!(s.amps.map(|a| n(a.0))), json!(s.amps.map(|a| n(a.1))));
        if s.part != Some(1.0) {
            one["part"] = json!(s.part.map(n));
        }
        one
    };
    let fed = |f: Fed| {
        let ways: Vec<Vec<J>> = f.ways.iter().map(|way| way.iter().map(step).collect()).collect();
        let mut one = json!({"load": f.load, "source": f.source, "volts": f.volts.map(n), "amps": f.amps.0.map(n), "peak": f.amps.1.map(n), "ways": ways});
        if !f.set.is_empty() {
            one["set"] = json!(f.set);
        }
        if !f.how.is_empty() {
            one["after"] = json!(f.how);
        }
        one
    };
    wired.then(|| ink_wiring::circuit(&w).into_iter().map(fed).collect())
}

/// What only its designer can say of the machine `root` and has not.
pub(crate) fn unsaid(view: &ModelView, root: &str) -> Vec<Ask> {
    let (w, wired) = wiring(view, root);
    if wired { ink_wiring::unsaid(&w) } else { vec![] }
}

/// What a machine that is wired has to be asked and nobody asked, each in words: what each emergency stop takes the power from,
/// or why that cannot be asked of it, and what metal is earthed where it is wired to the mains. No fault of the wiring can
/// tell that a wire past the stop, or an earth left out, was not meant.
pub(crate) fn unasked(view: &ModelView, root: &str) -> Vec<String> {
    let (w, wired) = wiring(view, root);
    if !wired {
        return vec![];
    }
    let asked: Vec<_> = view.doc.requires.iter().filter_map(|r| r.wired.as_ref()).collect();
    let within = |path: &str, of: &str| path.strip_prefix(of).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    let mut bought = Bought::default();
    bought.read(view, root, root);
    let stops = |stop: &str| asked.iter().any(|a| matches!(a, solved::Asked::Unpowered { states, .. } if states.iter().any(|(part, _)| within(part, stop) || within(stop, part))));
    let state = |stop: &str| w.parts.iter().filter(|p| within(&p.path, stop)).find_map(|p| p.states.get(1));
    // A wire's end on it, or a plug.
    let reached = |stop: &str| {
        let on = |p: usize| within(&w.pins[p].name, stop);
        w.cores.iter().flat_map(|c| c.ends).flatten().any(on) || w.joins.iter().any(|j| on(j.a) != on(j.b))
    };
    let mut said = w.pack_warnings();
    for stop in &bought.stops {
        let mut pins = w.pins.iter().filter(|p| within(&p.name, stop)).peekable();
        if pins.peek().is_some() && pins.all(|p| p.unused) {
            continue;
        }
        said.extend(match state(stop) {
            None if reached(stop) => Some(format!(
                "WHAT THE EMERGENCY STOP {stop} STOPS CANNOT BE CHECKED: wires go to it, and its part says no contacts. Give it \
                 (states released pressed), and its port (joins PIN PIN (when released))"
            )),
            _ if stops(stop) => None,
            Some(state) if reached(stop) => Some(format!(
                "THE EMERGENCY STOP {stop} IS NOT ASKED WHAT IT STOPS: a wire that leads power past it would not be told. For each motor, \
                 heater and tool it has to stop, (require NAME (unpowered PART (state {stop} {state})))"
            )),
            _ => Some(format!(
                "NO WIRE GOES TO THE EMERGENCY STOP {stop}: as this is wired it stops nothing. (Where its contacts are a part of their own, \
                 ask by that: (require NAME (unpowered PART (state CONTACTS pressed))))"
            )),
        });
    }
    // Mains is what may hurt who touches it: over 50 V ac (IEC 60364-4-41, 411), on a pin that a wire here goes to.
    let has_wire = |pins: &[usize]| pins.iter().any(|p| w.cores.iter().any(|c| c.ends.contains(&Some(*p))));
    let live = |volts: Option<Volts>, ac: bool| ac && volts.is_some_and(|v| v.1 > 50.0);
    let mains = w.sources.iter().map(|s| (&s.pins, live(s.volts, s.ac))).chain(w.loads.iter().map(|l| (&l.pins, live(l.volts, l.ac)))).find(|(pins, live)| *live && has_wire(pins));
    if let Some((pins, _)) = mains
        && bought.metal > 0
        && !asked.iter().any(|a| matches!(a, solved::Asked::Earthed { .. }))
    {
        let (n, of) = if bought.metal == 1 { ("one part".into(), "is") } else { (format!("{} parts", bought.metal), "are") };
        said.push(format!(
            "NOTHING HERE IS ASKED TO BE EARTHED: mains is wired in ({}) and {n} {of} of metal, so an earth wire left out would not be told. For \
             each metal part that can be touched and that a live wire could come to lie on, (require NAME (earthed PART))",
            w.pins[pins[0]].name
        ));
    }
    if w.signals.iter().any(|s| s.way != Way::Out && has_wire(&[s.pin])) && w.joins.iter().any(|j| matches!(j.how, How::Ohms(_))) {
        said.push("Signal levels under load are not checked. For a pull resistor, multiply its resistance by the sum of the inputs’ worst leakage currents and check the resulting voltage against each input threshold.".into());
    }
    said
}

/// What the parts of a machine say they are, by their catalog records and materials.
#[derive(Default)]
struct Bought {
    /// The path of each whose record's family is an emergency stop's.
    stops: Vec<String>,
    metal: usize,
}

fn part_record<'a>(view: &'a ModelView, def: &str) -> Option<&'a J> {
    let doc = &view.doc;
    let (body, whole) = (doc.body(def), doc.assembly(def));
    let own = body.and_then(|b| {
        b.attrs.iter().find_map(|(k, v)| match v {
            ink::lang::Value::Data(d) if k == "spec" => Some(d.value()),
            _ => None,
        })
    });
    own.or_else(|| doc.record_of(body.map(|b| b.scope()).or_else(|| whole.map(|a| a.scope()))?))
}

fn family(view: &ModelView, def: &str) -> String {
    part_record(view, def).and_then(|r| r["family"].as_str()).unwrap_or_default().to_lowercase().replace('-', " ")
}

impl Bought {
    fn read(&mut self, view: &ModelView, def: &str, path: &str) {
        let doc = &view.doc;
        let (body, whole) = (doc.body(def), doc.assembly(def));
        let family = family(view, def);
        // (Its legend is a plate round it, and no stop.)
        let is_stop = family.contains("emergency stop") && !family.contains("legend");
        if is_stop {
            self.stops.push(path.into());
        }
        if let Some(b) = body {
            use ink::lang::materials::{lookup, stock_class};
            let metal = b.attrs.iter().filter(|(k, _)| k == "material").any(|(_, v)| match v {
                ink::lang::Value::Str(name) => lookup(name).map_or(stock_class(name) == Some("metal"), |m| m["class"] == "metal"),
                ink::lang::Value::Data(d) => d.value()["class"] == "metal",
                _ => false,
            });
            self.metal += usize::from(metal);
        }
        for i in whole.into_iter().flat_map(|a| &a.instances).filter(|_| !is_stop) {
            self.read(view, &i.child, &format!("{path}/{}", i.name));
        }
    }
}

/// The wiring of the assembly `root` and all under it, and whether there is any.
pub(crate) fn wiring(view: &ModelView, root: &str) -> (Wiring, bool) {
    let mut m = Machine { view, barrels: HashMap::new(), out: Wiring::default(), at: HashMap::new() };
    m.read(root, root, &mut vec![]);
    let wired = m.wired(root, root, None);
    for (p, (takes, within)) in m.barrels {
        if within.mm2 > 0.0 && takes.iter().any(|t| t.takes(&within) == Some(true)) {
            m.out.pins[p].termination = Termination::AsWire;
        }
    }
    (m.out, wired)
}

/// The very part at `path` or under it that has the state, which the language sees to that there is one of: a bought part's states are its
/// body's, inside the assembly it is.
fn stands_in(w: &Wiring, path: &str, state: &str) -> String {
    let under = |p: &&Part| p.path == path || p.path.strip_prefix(path).is_some_and(|rest| rest.starts_with('/'));
    w.parts.iter().filter(under).filter(|p| p.states.iter().any(|s| s == state)).min_by_key(|p| p.path != path).map_or(path.into(), |p| p.path.clone())
}

fn load_kind(kind: ports::LoadKind) -> LoadKind {
    match kind {
        ports::LoadKind::Coil => LoadKind::Coil,
        ports::LoadKind::Resistive => LoadKind::Resistive,
        ports::LoadKind::Motor => LoadKind::Motor,
    }
}

fn level(l: ports::Level) -> Level {
    if l == ports::Level::Low { Level::Low } else { Level::High }
}

impl Machine<'_> {
    fn number(&self, n: NodeId) -> f64 {
        self.view.doc.scalar(n, &self.view.ctx)
    }

    fn maybe(&self, n: Option<NodeId>) -> Option<f64> {
        n.map(|n| self.number(n))
    }

    fn by_heat(&self, amps: &Option<ports::ByHeat>) -> Option<ByHeat> {
        Some(match amps.as_ref()? {
            ports::ByHeat::One(a) => ByHeat::One(self.number(*a)),
            ports::ByHeat::Points { rated, at } => ByHeat::Points { rated: self.number(*rated), at: self.points(at) },
        })
    }

    fn points(&self, curve: &[[NodeId; 2]]) -> Vec<(f64, f64)> {
        curve.iter().map(|[volts, amps]| (self.number(*volts), self.number(*amps))).collect()
    }

    /// A pin by the full path of its part, `at` its PORT/PIN there or a plain frame.
    fn pin(&mut self, end: &End, under: &str) -> usize {
        let part = if end.part.is_empty() { under.to_string() } else { format!("{under}/{}", end.part) };
        let at = end.pin_name();
        let key = (part.clone(), at.to_string());
        if let Some(&k) = self.at.get(&key) {
            return k;
        }
        let port = format!("{part}/{}", end.at.split('/').next().unwrap_or_default());
        self.out.pins.push(PinAt { name: format!("{part}/{at}"), port, part, ..PinAt::default() });
        self.at.insert(key, self.out.pins.len() - 1);
        self.out.pins.len() - 1
    }

    /// Every pin a part has and what it says they do, and its parts' in turn.
    fn read(&mut self, def: &str, path: &str, parents: &mut Vec<Option<ink::rigid::Rigid>>) {
        let view = self.view;
        let doc = &view.doc;
        let (ports, inside): (Arc<Ports>, Vec<_>) = match (doc.body(def), doc.assembly(def)) {
            (Some(b), _) => (b.ports.clone(), vec![]),
            (_, Some(a)) => (a.ports.clone(), a.instances.iter().map(|i| (i.name.clone(), i.child.clone(), i.at)).collect()),
            _ => return,
        };
        if !ports.ports.is_empty() && matches!(family(view, def).as_str(), "residual current device" | "rcd" | "rccb" | "rcbo") {
            self.out.rcds.push(path.into());
        }
        for (name, child, at) in inside {
            parents.push(view.numbers(&at));
            self.read(&child, &format!("{path}/{name}"), parents);
            parents.pop();
        }
        // A pin passed on is the pin of the part inside, which has it already.
        let mut pins: Vec<Vec<usize>> = vec![];
        for port in &ports.ports {
            let here: Vec<_> = port.pins.iter().map(|pin| self.pin(&doc.end_of(def, &format!("{}/{}", port.name, pin.name)), path)).collect();
            for (&p, pin) in here.iter().zip(&port.pins) {
                self.out.pins[p].position = view.numbers(&pin.at).and_then(|at| parents.iter().rev().try_fold(at.t, |point, parent| Some(parent.as_ref()?.apply(point))));
                if port.leads.is_some() {
                    self.out.pins[p].termination = Termination::FixedLead;
                } else if port.unknown_leads {
                    self.out.pins[p].termination = Termination::UnknownLead;
                } else if let Some(takes) = port.takes_wire.as_ref().filter(|_| port.as_wire) {
                    self.barrels.insert(p, (takes.clone(), ports::Within::default()));
                }
            }
            pins.push(here);
        }
        if doc.body(def).is_some()
            && let Some(record) = part_record(view, def)
        {
            let role = match family(view, def).as_str() {
                "soaring lipo" | "lipo" | "hardcase lipo" | "lipo pouch" | "cylindrical cell" => {
                    if record["electrical"]["protection"].as_str().is_some_and(|s| s.starts_with("Built-in board:")) { PackRole::BuiltIn } else { PackRole::Lithium }
                }
                "round cell" | "sla" | "nine volt" => PackRole::OtherCell,
                name if name.ends_with("gearmotor integrated encoder")
                    || matches!(name.split_whitespace().last(), Some("motor" | "heater" | "converter" | "supply" | "charger" | "servo" | "gearmotor" | "regulator")) =>
                {
                    PackRole::Power
                }
                _ if record["electrical"]["switched-line"] == "not stated" => PackRole::UnknownCutoutLine,
                _ if record["cell-side"].as_str().is_some_and(|s| !s.trim().is_empty()) => PackRole::CellSide,
                _ => PackRole::Unknown,
            };
            // A computed figure (e.g. the 4S cutout's assumed volts per cell) cannot establish a mismatch.
            let rated = |key: &str| {
                let v = record["electrical"][key].as_f64()?;
                (v > 0.0 && record["estimated"][format!("electrical.{key}")].is_null()).then_some(v)
            };
            let target = rated("charge-voltage-V");
            let tolerance = target.and_then(|_| rated("charge-voltage-tolerance-percent"));
            let charge = target.or_else(|| rated("max-charge-voltage-V"));
            for (port, here) in ports.ports.iter().zip(&pins) {
                let battery = if port.name == "battery" { rated("battery-charge-voltage-V") } else { None };
                for &p in here {
                    self.out.pins[p].pack_role = role;
                    self.out.pins[p].charge_volts = battery.or(charge);
                    if battery.is_none() {
                        self.out.pins[p].charge_tolerance_percent = tolerance;
                    }
                }
            }
        }
        if let Some(record) = doc.body(def).and_then(|b| doc.body_record(b)) {
            let pin = |name: &J| {
                let (port, pin) = name.as_str()?.split_once('/')?;
                let i = ports.ports.iter().position(|p| p.name == port)?;
                let j = ports.ports[i].pins.iter().position(|p| p.name == pin)?;
                Some(pins[i][j])
            };
            let read = |entry: &J, kind| {
                let [a, b] = entry["pins"].as_array()?.as_slice() else { return None };
                let pins = [pin(a)?, pin(b)?];
                let uf = entry["uF"].as_f64()?;
                (pins[0] != pins[1] && uf > 0.0).then_some(Capacitance { pins, uf, kind })
            };
            if let Some(table) = record.get("contact-current") {
                let loading = Arc::new(contact_loading(table, path, record).unwrap_or_else(|| ContactLoading {
                    source: "incomplete contact-current table".into(),
                    wire_port: String::new(),
                    at_awg: None,
                    single: vec![],
                    awg: vec![],
                    loaded: vec![],
                }));
                for &p in pins.iter().flatten() {
                    self.out.pins[p].loading = Some(loading.clone());
                }
            }
            let part = &record["electrolytic"];
            if let Some(volts) = part["V"].as_f64().filter(|v| *v > 0.0) {
                self.out.capacitance.extend(read(part, Capacitor::Electrolytic { volts }));
            }
            let want = &record["supply-bypass"];
            if let Some(advice) = want["advice"].as_str() {
                self.out.capacitance.extend(read(want, Capacitor::Recommendation { advice: advice.into() }));
            }
        }
        self.out.parts.extend(ports.states.iter().map(|states| Part { path: path.into(), states: states.clone() }));
        let at = |(port, pin): Pin| pins[port][pin];
        let all = |set: &[Pin]| set.iter().map(|p| at(*p)).collect::<Vec<usize>>();
        let one = |w: &When| match w {
            When::State(s) => Condition::State { part: path.into(), state: s.clone() },
            When::Powered(set) => Condition::Powered(all(set)),
            When::Unpowered(set) => Condition::Unpowered(all(set)),
            When::Input(pin, l) if *l == ports::Level::High => Condition::High(at(*pin)),
            When::Input(pin, _) => Condition::Low(at(*pin)),
            When::Elsewhere(said) => Condition::Elsewhere(said.clone()),
        };
        let when = |all: &[When]| all.iter().map(one).collect::<Vec<_>>();
        for fact in &ports.facts {
            match &fact.says {
                Says::Flyback(pair) => self.out.flybacks.push(pair.map(at)),
                Says::Clamp { pins, either_way } => {
                    let [a, b] = pins.map(at);
                    self.out.clamps.push([a, b]);
                    if *either_way {
                        self.out.clamps.push([b, a]);
                    }
                }
                Says::UnknownPolarity(pair) => self.out.unknown_polarity.push(pair.map(at)),
                Says::Gives { pins, volts, nominal, amps, curve, share, share_when, trip, most, ac, shared, when: w } => {
                    let source = Source {
                        pins: all(pins),
                        volts: volts.filter(|_| nominal.is_none()).map(|[lo, hi]| Volts(self.number(lo), self.number(hi))),
                        nominal: nominal.as_ref().zip(*volts).map(|((why, v), [lo, _])| Nominal { volts: self.number(lo), why: why.clone(), example: self.maybe(*v) }),
                        amps: self.maybe(*amps),
                        curve: self.points(curve),
                        share: (!share.is_empty()).then(|| ByHeat::Points { rated: 1.0, at: self.points(share) }),
                        share_when: share_when.first().map(one),
                        ac: *ac,
                        when: when(w),
                        trip: self.maybe(*trip),
                        most: self.maybe(*most),
                        shared: *shared,
                    };
                    self.out.sources.push(source);
                }
                Says::Takes { pins, known, either_way, alone, volts, amps, curve, peak, typical, typical_peak, duration, load, ac, when: w } => {
                    let volts = volts.map(|[lo, hi]| Volts(self.number(lo), self.number(hi)));
                    let load = Load {
                        load: load.map(load_kind),
                        pins: all(pins),
                        known: *known,
                        volts,
                        amps: self.maybe(*amps),
                        curve: self.points(curve),
                        peak: self.maybe(*peak),
                        typical: typical.as_ref().map(|(maker, v)| (maker.clone(), self.maybe(*v))),
                        typical_peak: *typical_peak,
                        duration: self.maybe(*duration),
                        ac: *ac,
                        either_way: *either_way,
                        alone: *alone,
                        when: when(w),
                    };
                    self.out.loads.push(load);
                }
                Says::Signal(s) => {
                    let signal = Signal {
                        pin: at(s.pin),
                        way: match s.way {
                            ports::Way::In => Way::In,
                            ports::Way::Out => Way::Out,
                            ports::Way::Both => Way::Both,
                        },
                        volts: self.maybe(s.volts).map(Volts::of),
                        high: s.high.map(|[lo, hi]| Volts(self.number(lo), self.number(hi))),
                        name: s.name.clone(),
                        drive: match s.drives {
                            None => Drive::PushPull,
                            Some(ports::Drives::Sinks) => Drive::Sinks,
                            Some(ports::Drives::Sources) => Drive::Sources,
                        },
                        pull: s.pulled.map(level),
                        pull_ohms: self.maybe(s.pull_ohms),
                        leakage: self.maybe(s.leakage),
                        no_pull: s.no_pull,
                        can_pull_up: s.can_pull_up,
                        stands: self.maybe(s.stands),
                        undriven: s.undriven.map(level),
                    };
                    self.out.signals.push(signal);
                }
                Says::Earth { pin, origin } => self.out.earths.push(Earth { pin: at(*pin), origin: *origin }),
                Says::Limit { pins, each, amps, volts, of, duty } => {
                    let duty = duty.map(|(d, exact)| (load_kind(d), exact));
                    let (amps, volts) = (self.by_heat(amps), self.maybe(*volts));
                    if *each {
                        for pin in all(pins) {
                            self.out.pins[pin].limits.push(Contact { duty, amps: amps.clone(), volts, ac: of.map(|c| c == ports::Current::Ac) });
                        }
                    } else {
                        // Amps are of them together, volts of each.
                        let amps = if let Some(ByHeat::One(amps)) = amps { Some(amps) } else { None };
                        self.out.limits.extend(amps.map(|amps| Limit { duty, pins: all(pins), amps, volts, ac: of.map(|c| c == ports::Current::Ac) }));
                        for pin in all(pins).into_iter().filter(|_| volts.is_some()) {
                            self.out.pins[pin].limits.push(Contact { duty: None, amps: None, volts, ac: of.map(|c| c == ports::Current::Ac) });
                        }
                    }
                }
                Says::Joins { pins, by, when: w } => {
                    let mut opening = None;
                    let how = match by {
                        By::Copper => How::Copper,
                        By::Ohms(r) => How::Ohms(self.number(*r)),
                        By::Opens { hold, trip, opening: point, ac, dc } => {
                            opening = point.map(|p| p.map(|n| self.number(n)));
                            How::Opens { hold: self.by_heat(hold), trip: self.by_heat(trip), volts: Figure { ac: self.maybe(*ac), dc: self.maybe(*dc) } }
                        }
                    };
                    let when = when(w);
                    self.out.joins.extend(all(pins).windows(2).map(|p| Join { a: p[0], b: p[1], how: how.clone(), opening, when: when.clone() }));
                }
                Says::Unused { pins } => all(pins).into_iter().for_each(|p| self.out.pins[p].unused = true),
            }
        }
    }

    /// What every wiring under `path` came to. Whether there is any.
    fn wired(&mut self, def: &str, path: &str, around: Option<[f64; 2]>) -> bool {
        let Some(a) = self.view.doc.assembly(def) else { return false };
        let (wirings, inside): (Vec<_>, Vec<_>) = (a.wirings.clone(), a.instances.iter().map(|i| (i.name.clone(), i.child.clone())).collect());
        let mut any = !wirings.is_empty();
        self.out.written_in.extend(any.then(|| path.to_string()));
        // How warm it is holds for all of this assembly and what stands in it, but where a wiring there says its own.
        // (Of two wirings here that say it otherwise nobody says which it is for what says nothing.)
        let said: Vec<_> = wirings.iter().filter_map(|w| w.ambient_c).collect();
        let around = said.first().map_or(around, |&a| said.iter().all(|&b| a == b).then_some(a));
        for w in &wirings {
            self.one(w, def, path, around);
        }
        // A tie goes round wires of any wiring here, each by the name of its body: of one laid in stretches, WIRE-1 and on. (How far they lie
        // together is not said.)
        for tie in wirings.iter().flat_map(|w| &w.ties) {
            let is = |body: &String, wire: &str| {
                let stretch = || body.strip_prefix(wire)?.strip_prefix('-')?.parse::<usize>().ok();
                let another = || wirings.iter().any(|w| w.wires.iter().any(|o| *body == format!("{}/{}", w.name, o.name)));
                body == wire || stretch().is_some() && !another()
            };
            let round = |c: &Core| c.wire.strip_prefix(path).and_then(|w| w.strip_prefix('/')).is_some_and(|wire| tie.wires.iter().any(|body| is(body, wire)));
            let cores = (0..self.out.cores.len()).filter(|&i| round(&self.out.cores[i])).collect();
            self.out.bundles.push(Bundle { cores, length_mm: None });
        }
        for (name, child) in inside {
            any |= self.wired(&child, &format!("{path}/{name}"), around);
        }
        any
    }

    /// A part or a port of one, by the very part it is of: a bought part passes on what its body has.
    fn very(&self, def: &str, path: &str, of: &str) -> String {
        let doc = &self.view.doc;
        let (mut def, mut path, mut rest) = (def.to_string(), path.to_string(), of);
        while !rest.is_empty() {
            let (first, then) = rest.split_once('/').unwrap_or((rest, ""));
            let Some(child) = doc.assembly(&def).and_then(|a| a.instances.iter().find(|i| i.name == first)).map(|i| i.child.clone()) else {
                let end = doc.end_of(&def, rest);
                return [path, end.part, end.at].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/");
            };
            (def, path, rest) = (child, format!("{path}/{first}"), then);
        }
        path
    }

    fn one(&mut self, w: &solved::Wiring, def: &str, path: &str, around: Option<[f64; 2]>) {
        let mut of = vec![];
        for wire in &w.wires {
            of.push(self.out.cores.len()..self.out.cores.len() + wire.cores.len());
            for core in &wire.cores {
                let ends = [0, 1].map(|k| core.ends[k].as_ref().map(|e| self.pin(e, path)));
                for p in ends.into_iter().flatten() {
                    if let Some((_, within)) = self.barrels.get_mut(&p) {
                        if let (Some(size), over) = core.at_contact(&wire.make) {
                            within.with(size, over);
                        } else {
                            self.barrels.remove(&p);
                        }
                    }
                }
                let size = |s| match s {
                    solved::Size::Awg(n) => Size::Awg(n as u8),
                    solved::Size::Mm2(a) => Size::Mm2(a),
                };
                self.out.cores.push(Core {
                    part: core.make.as_ref().unwrap_or(&wire.make).part.clone(),
                    wire: format!("{path}/{}/{}", w.name, wire.name),
                    guarded: wire.guarded,
                    core: core.name.clone(),
                    ends,
                    size: wire.make.size.map(size),
                    loose_size: core.make.as_ref().and_then(|m| m.size).map(size),
                    amps: wire.make.amps,
                    insulation_c: wire.make.insulation_c,
                    volts: wire.make.volts.or(core.make.as_ref().and_then(|m| m.volts)),
                    between_volts: wire.make.between_volts,
                    // (Where the jacket is off it has its own insulation alone.)
                    loose_volts: core.make.as_ref().and_then(|m| m.volts),
                    ohm_per_m: wire.make.ohms,
                    color: core.color.clone(),
                    // (Of one that was refused it is a guess.)
                    length_mm: wire.refused.is_none().then_some(wire.length),
                    ambient_c: w.ambient_c.or(around),
                });
            }
        }
        for end in &w.pull_ups {
            let pin = self.pin(end, path);
            for signal in self.out.signals.iter_mut().filter(|s| s.pin == pin && s.can_pull_up) {
                signal.pull = Some(Level::High);
                signal.way = Way::In;
            }
        }
        for end in &w.unused {
            let pin = self.pin(end, path);
            self.out.pins[pin].unused = true;
        }
        for [a, b] in &w.mates {
            // A plug put on a port is mated at its wire end, unlike an explicit face-to-face mate.
            let mut path_to_pin = b.part.split('/');
            let fitted = path_to_pin.next() == Some(w.name.as_str()) && path_to_pin.next().is_some_and(|name| w.plugs.iter().any(|plug| plug.name == name && plug.on.contains(a)));
            let (a, b) = (self.pin(a, path), self.pin(b, path));
            self.out.pins[b].fitted |= fitted;
            self.out.joins.push(Join { a, b, ..Join::default() });
        }
        for hold in &w.holds {
            // Those that go through one hold lie together no longer than the shortest of them is; without it, than the next.
            let mut on: Vec<usize> = hold.wires.clone();
            on.sort_by(|a, b| w.wires[*a].length.total_cmp(&w.wires[*b].length));
            for k in 0..on.len().saturating_sub(1) {
                let cores = on[k..].iter().flat_map(|&i| of[i].clone()).collect();
                let lie = on[k..].iter().all(|&i| w.wires[i].refused.is_none());
                self.out.bundles.push(Bundle { cores, length_mm: lie.then_some(w.wires[on[k]].length) });
            }
        }
        for (part, state) in &w.states {
            let part = stands_in(&self.out, &format!("{path}/{part}"), state);
            self.out.states.push((part, state.clone()));
        }
        let sets: Vec<Set> = w.sets.iter().map(|s| Set { path: self.very(def, path, &s.path), amps: s.amps, peak: s.peak, max_volts: s.max_volts }).collect();
        self.out.sets.extend(sets);
        self.out.ambient_c = match (self.out.ambient_c, w.ambient_c) {
            (Some(a), Some(b)) => Some([a[0].min(b[0]), a[1].max(b[1])]),
            (a, b) => a.or(b),
        };
    }
}
