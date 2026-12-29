//! What is asked of the wirings of the whole machine, once everything in it is placed: a wiring's own clause knows only
//! the assembly it is written in, and none of what stands beside that.
use super::*;
use crate::ports::{TakesWire, Within, nearest};
use crate::wiring::{End, Met, Size, Stretch, Wiring};
use ink_core::exact::Ratio;
use ink_core::v3::{direction, norm, sub};

/// A wiring where its assembly is placed.
struct Placed {
    /// `root/m/loom`
    path: String,
    /// Its assembly's path and place.
    under: String,
    at: Xf,
    wiring: Arc<Wiring>,
}

/// One end of one conductor, by the paths of a placed machine.
pub struct WireEnd {
    /// `root/m/loom/red`, and of a cable `root/m/loom/motor.A+`.
    pub wire: String,
    /// The bodies of that wire.
    pub bodies: Vec<String>,
    /// The part it is wired to, and the port and pin of that.
    pub part: String,
    pub at: String,
    /// The crimp the wiring puts on it; and whether its size picked that, where nobody named one.
    pub crimp: Option<String>,
    pub picked: bool,
    /// Nothing settles its contact.
    unpicked: Option<crate::wiring::Unpicked>,
    pub size: Option<Size>,
    /// Over its insulation, mm: at least and at most.
    pub over: [f64; 2],
    /// Who makes it, and their number: the wire's own, and of a cable nobody is named for, this core's. And how long it is, mm.
    pub made_by: Option<[String; 2]>,
    pub length: f64,
    wiring: Arc<Wiring>,
}

impl WireEnd {
    /// What takes it: the crimp on it, else the pin.
    pub fn contact(&self) -> String {
        self.crimp.clone().unwrap_or_else(|| format!("{}/{}", self.part, self.at))
    }
}

/// A body of a wiring: a stretch of a wire, or a loose core past its jacket.
struct Body<'a> {
    path: String,
    /// Which wire it is of, and past which end of that a core is.
    wire: usize,
    core: Option<usize>,
    stretch: Option<&'a Stretch>,
}

/// Is what is at `path` in what is at `of`, or that itself? (No name has a `/`: a path is the list of its names.)
pub(crate) fn within(path: &str, of: &str) -> bool {
    path.strip_prefix(of).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// A wire and what holds it (`Doc::wires_held`).
pub struct WireHeld {
    pub wire: String,
    pub by: Vec<String>,
    /// Its bodies, each with what it alone goes along with (`Wiring::rides`): none said of one in a cable chain.
    pub bodies: Vec<(String, Vec<String>)>,
    /// What it weighs from end to end, g: none where it was not laid, or its make says nothing of it.
    pub grams: Option<f64>,
}

#[derive(Default)]
struct FerruleFit {
    no: Vec<String>,
    open: std::collections::BTreeMap<(String, String, String), std::collections::BTreeSet<String>>,
    notes: Vec<String>,
    checked: usize,
    terminals: std::collections::BTreeMap<String, (String, String)>,
}

struct WireFit {
    value: NodeId,
    text: String,
    terms: Vec<(String, NodeId)>,
    failed: bool,
}

impl Doc {
    /// The wires of the design that run farther than `HELD_EVERY` with nothing holding them, the longest first, by their
    /// paths. Not those of a wiring that says how far they may.
    pub fn wires_unheld(&self) -> Vec<(String, crate::wiring::Unheld)> {
        fn under(doc: &Doc, def: &str, path: &str, out: &mut Vec<(String, crate::wiring::Unheld)>) {
            let Some(a) = doc.assembly(def) else { return };
            for w in a.wirings.iter().filter(|w| w.held_every.is_none()) {
                let far = w.wires.iter().filter_map(|x| Some((format!("{path}/{}/{}", w.name, x.name), x.unheld.clone()?)));
                out.extend(far.filter(|(_, u)| u.mm > crate::wiring::HELD_EVERY));
            }
            a.instances.iter().for_each(|i| under(doc, &i.child, &format!("{path}/{}", i.name), out));
        }
        let mut out = Vec::new();
        if let Some(root) = self.default_target_name() {
            under(self, root, root, &mut out);
        }
        out.sort_by(|a, b| b.1.mm.total_cmp(&a.1.mm).then_with(|| a.0.cmp(&b.0)));
        out
    }

    /// Every wire under an assembly, by its path, with the parts that hold it: those its ends and cores go to, and those it is held by on the way. Its
    /// bodies too.
    pub fn wires_held(&self, target: &str) -> Vec<WireHeld> {
        fn under(doc: &Doc, def: &str, path: &str, out: &mut Vec<WireHeld>) {
            let Some(a) = doc.assembly(def) else { return };
            for w in &a.wirings {
                let rides: std::collections::HashMap<&str, Vec<&str>> = w.rides().into_iter().collect();
                for (k, x) in w.wires.iter().enumerate() {
                    let ends = x.on.iter().chain(x.cores.iter().flat_map(|c| c.ends.iter().flatten())).map(|e| e.part.as_str());
                    let held = w.holds.iter().filter(|h| h.wires.contains(&k)).filter_map(|h| h.part.as_deref());
                    let mut by: Vec<String> = ends.chain(held).filter(|p| !p.is_empty()).map(|p| format!("{path}/{p}")).collect();
                    by.sort_unstable();
                    by.dedup();
                    let on = |b: &str| rides.get(b).into_iter().flatten().map(|p| format!("{path}/{p}")).collect::<Vec<_>>();
                    let bodies = x.bodies().map(|b| (format!("{path}/{}/{b}", w.name), on(b))).collect();
                    // A cable's loose cores may have a different linear density.
                    // A refused route or unknown make supplies no usable mass.
                    let runs = x.stretches.iter().map(|s| (s.length, x.make.weight)).chain(x.loose.iter().map(|l| (l.length, l.make.weight)));
                    let grams = runs
                        .map(|(mm, per_m)| (mm >= 0.0 && per_m > 0.0).then_some(mm * per_m / 1000.0))
                        .sum::<Option<f64>>()
                        .filter(|g| x.refused.is_none() && g.is_finite() && *g > 0.0);
                    out.push(WireHeld { grams, wire: format!("{path}/{}/{}", w.name, x.name), by, bodies });
                }
            }
            a.instances.iter().for_each(|i| under(doc, &i.child, &format!("{path}/{}", i.name), out));
        }
        let mut out = Vec::new();
        under(self, target, target, &mut out);
        out
    }

    /// The wires with next to no slack between parts that move apart, over t and every slider's travel, the straightest first. Looked for at the ends and
    /// middles of those: one found is a fact, and none found no proof. One too short to reach is not of these, for its claim says so.
    pub fn wires_taut(&self) -> Vec<crate::wiring::Taut> {
        let ctx = self.load_ctx();
        let mut out: Vec<crate::wiring::Taut> = self
            .placed_wires
            .iter()
            .flat_map(|g| &g.wires)
            .filter_map(|w| {
                let mut poses = vec![ctx.clone()];
                if let Some((a, b)) = self.t_span.filter(|_| w.timed) {
                    poses.extend((0..=64).map(|k| crate::Ctx { t: a + (b - a) * f64::from(k) / 64.0, ..ctx.clone() }));
                }
                for &(k, (lo, hi)) in w.sliders.iter().take(4) {
                    let each = [lo, 0.5 * (lo + hi), hi];
                    poses = poses
                        .iter()
                        .flat_map(|c| {
                            each.map(|v| {
                                let mut c = c.clone();
                                c.params[k] = v;
                                c
                            })
                        })
                        .collect();
                }
                let ends = w.ports(self);
                let tip = |e: &ink_route::moving::End, c: &crate::Ctx| {
                    let p = e.port(c);
                    ink_core::v3::add(p.point, ink_core::v3::scale(p.exit, p.lead))
                };
                let apart = poses.iter().map(|c| ink_core::v3::norm(ink_core::v3::sub(tip(&ends[1], c), tip(&ends[0], c)))).fold(0.0, f64::max);
                let free = w.length - w.ends[0].1 - w.ends[1].1;
                let needs = (w.length - free + apart / crate::wiring::SLACK).ceil();
                (apart > crate::wiring::SLACK * free && apart <= free).then(|| crate::wiring::Taut { wire: w.path.clone(), apart, free, length: w.length, needs })
            })
            .collect();
        out.sort_by(|a, b| (b.apart / b.free).total_cmp(&(a.apart / a.free)).then_with(|| a.wire.cmp(&b.wire)));
        out
    }

    /// A selected placement outside the machine whose contacts, wire sizes and clearance lack the machine's checks.
    pub fn unasked_machine_wiring(&mut self, target: &str) -> Result<Option<String>, String> {
        let targets = if target.contains('*') { self.targets_like(target)? } else { vec![target.to_owned()] };
        let root = self.default_target_name().map(str::to_owned);
        let wired = |a: &Assembly| a.unlaid || !a.free_wires.is_empty() || a.wirings.iter().any(|w| !w.wires.is_empty() || !w.mates.is_empty());
        for path in targets {
            let top = path.split('/').next().unwrap_or_default();
            if Some(top) == root.as_deref() {
                continue;
            }
            let Some(selected) = self.target(&path) else { continue };
            if selected.above.iter().filter_map(|(_, def, _)| self.assembly(def)).any(wired) {
                return Ok(Some(top.into()));
            }
            let mut left: Vec<_> = self.assembly(&selected.def).into_iter().collect();
            let mut seen = std::collections::HashSet::new();
            while let Some(a) = left.pop() {
                if wired(a) {
                    return Ok(Some(top.into()));
                }
                left.extend(a.instances.iter().filter_map(|i| self.assembly(&i.child)).filter(|child| seen.insert(&child.name)));
            }
        }
        Ok(None)
    }

    /// The claims on every wiring under the design's root, and none where nothing is wired.
    pub(super) fn machine_asked(&mut self) -> R<()> {
        let Some(root) = self.default_target_name().map(str::to_string).filter(|r| self.assembly(r).is_some()) else { return Ok(()) };
        let at = self.identity();
        let mut all = Vec::new();
        self.wirings_under(&root, &root, &at, &mut all)?;
        if self.drawing.is_some() || all.iter().all(|w| w.wiring.wires.is_empty() && w.wiring.mates.is_empty()) {
            return Ok(());
        }
        // By their paths: no answer turns on what is written first.
        all.sort_by(|a, b| a.path.cmp(&b.path));
        self.contacts_seated(&root, &all)?;
        self.wires_fit(&root, &all)?;
        let clear: Vec<&Placed> = all.iter().filter(|w| w.wiring.clearance.is_some_and(|mm| mm > 0.0) && !w.wiring.wires.is_empty()).collect();
        let chained = all.iter().flat_map(|w| &w.wiring.wires).any(|x| x.stretches.len() > 1);
        if chained || !clear.is_empty() {
            let items = self.items(&root).map_err(InkError::msg)?;
            let placed: Vec<(String, NodeId)> = items.iter().map(|i| (i.label.clone(), self.placed_field(i))).collect();
            for w in clear {
                self.kept_clear(&root, w, &all, &placed)?;
            }
            self.clear_in_chains(&root, &all, &placed)?;
        }
        Ok(())
    }

    fn wirings_under(&mut self, def: &str, path: &str, at: &Xf, out: &mut Vec<Placed>) -> R<()> {
        let Some(a) = self.assembly(def) else { return Ok(()) };
        let groups = a.free_wires.clone();
        out.extend(a.wirings.iter().map(|w| Placed { path: format!("{path}/{}", w.name), under: path.into(), at: *at, wiring: w.clone() }));
        for (name, child, there) in a.instances.iter().map(|i| (i.name.clone(), i.child.clone(), i.at)).collect::<Vec<_>>() {
            let there = self.compose(&there, at);
            self.wirings_under(&child, &format!("{path}/{name}"), &there, out)?;
        }
        for mut group in groups {
            // The load followed time in the parent's frame, with its
            // sliders held. These parameters may be declared only after
            // the wired assembly itself has been built.
            let axes = self.gravity_at(at, self.world_down());
            let params = self.params_read(&axes);
            if !params.is_empty() {
                let site = Sexp::new(SK::Sym(path.into()), 0, 0);
                let why = format!("gravity in '{path}' was followed with the sliders at their load values");
                let guard = self.rest_guard(&site, &self.load_ctx_for(&axes), &params, false, why)?;
                group.guard = self.g.add(group.guard, guard);
                for wire in &group.wires {
                    let bend = format!("wiring:{def}/{}/motion/bend", wire.path);
                    for a in &mut self.asserts {
                        if a.name == bend
                            && let Claim::Value(v, ..) = &mut a.claim
                        {
                            *v = self.g.add(*v, guard);
                        }
                    }
                }
            }
            self.place_wires(group, path, at);
        }
        Ok(())
    }

    /// Where a claim on a machine is written: with the wiring it is of, where that is the design's own.
    fn machine_claim(&mut self, root: &str, of: &Placed, name: String, claim: Claim, text: String, terms: Vec<(String, NodeId)>) -> R<()> {
        let own = of.wiring.site.clone().filter(|(file, ..)| self.is_own_file(file));
        let (file, line, scope) = own.unwrap_or_else(|| {
            let root = self.assembly(root).expect("the design's root");
            (root.file.clone(), 1, root.scope)
        });
        if self.asserts.iter().any(|x| x.name == name) {
            return Err(InkError { file: file.to_string(), line, ..InkError::msg(format!("'{name}' is claimed already")) });
        }
        self.asserts.push(AssertDef { name, claim, text, bound: None, res: None, accuracy: None, quantity: None, file, scope, line, terms, fixed: Vec::new() });
        Ok(())
    }

    /// No contact of the machine has more on it than its port seats: a wire's end each, and a plug or a crimp as one, which
    /// takes its own number of wires.
    fn contacts_seated(&mut self, root: &str, all: &[Placed]) -> R<()> {
        // A contact is one of a part, whichever wiring says it from wherever: by the part's path from the root, and which it is there.
        type Contact = (String, String);
        let full = |w: &Placed, e: &End| -> Contact { (format!("{}/{}", w.under, e.part), e.at.clone()) };
        let plugs = || all.iter().flat_map(|w| w.wiring.plugs.iter().map(move |p| (w, p)));
        let of_plugs = plugs().flat_map(|(w, p)| p.ways.iter().map(move |(e, ways)| (full(w, e), *ways)));
        let crimps: Vec<(Contact, u32)> = of_plugs
            .chain(all.iter().flat_map(|w| w.wiring.crimps.iter().map(move |c| (full(w, &c.on), c.ways))))
            .chain(all.iter().flat_map(|w| w.wiring.unpicked.iter().map(move |u| (full(w, &u.on), u.from.ways))))
            .collect();
        let cores = all.iter().flat_map(|w| w.wiring.wires.iter().flat_map(move |x| x.cores.iter().map(move |c| (w, x, c))));
        let wires = cores.flat_map(|(w, x, c)| {
            c.ends.iter().flatten().map(move |e| (full(w, e), if c.name.is_empty() { format!("{}/{}", w.path, x.name) } else { format!("{}/{}.{}", w.path, x.name, c.name) }))
        });
        let fitted = plugs().flat_map(|(w, p)| p.on.iter().map(move |e| (full(w, e), format!("{}/{}", w.path, p.name))));
        // An explicitly mated pair occupies one seat on each side, even when named through several ports.
        // A plug fitted by a wire lives under that wiring's instance. It is counted above, with its own crimp capacity.
        let mut pairs = std::collections::BTreeSet::new();
        for w in all {
            for [a, b] in &w.wiring.mates {
                if b.part.split('/').next() == Some(w.wiring.name.as_str()) {
                    continue;
                }
                let mut pair = [full(w, a), full(w, b)];
                pair.sort();
                pairs.insert(pair);
            }
        }
        let said = |(part, at): &Contact| format!("{part}/{at}");
        let mated = pairs.into_iter().flat_map(|[a, b]| {
            let (left, right) = (said(&a), said(&b));
            [(a, right), (b, left)]
        });
        let mut on = std::collections::BTreeMap::<Contact, Vec<String>>::new();
        for (contact, what) in wires.chain(fitted).chain(mated) {
            on.entry(contact).or_default().push(what);
        }
        let mut counted = Vec::new();
        let mut shared = Vec::new();
        for (contact, ends) in &on {
            let (part, at) = contact;
            let name = format!("{part}/{at}");
            let port = at.split('/').next().unwrap_or_default();
            // A crimp takes its own number. A plain frame can take one wire, but says nothing about a second.
            let ways = crimps.iter().find(|c| c.0 == *contact).map(|c| c.1);
            let seats = ways.or_else(|| self.target(part).and_then(|t| Some(self.part_places(&t.def)?.1.port(port)?.seats)));
            if let Some(seats) = seats {
                counted.push((i64::from(seats) - ends.len() as i64, name, ends, seats));
            } else if ends.len() > 1 {
                shared.push(format!("{name} has {} connections and does not say how many it takes", ends.len()));
            }
        }
        counted.sort();
        let name = format!("wiring:{root}/seats");
        // A known overload settles the question even when another contact has no stated capacity.
        if !shared.is_empty() && counted.first().is_none_or(|c| c.0 >= 0) {
            let text = shared.join("; ");
            let site = Sexp::new(SK::Sym(name.clone()), 0, 0);
            let zero = self.g.constant(0.);
            let value = crate::estimate::marker(self, &site, zero, text.clone())?;
            return self.machine_claim(root, &all[0], name, Claim::Value(value, Cmp::Ge, 0.), text, Vec::new());
        }
        let Some((room, contact, ends, seats)) = counted.first() else {
            if on.is_empty() {
                return Ok(());
            }
            let zero = self.g.constant(0.);
            return self.machine_claim(root, &all[0], name, Claim::Value(zero, Cmp::Ge, 0.), "each contact has one connection".into(), Vec::new());
        };
        let value = self.g.constant(*room as f64);
        let terms = vec![("wires".into(), self.g.constant(ends.len() as f64)), ("room".into(), self.g.constant(f64::from(*seats)))];
        let text = if *room < 0 {
            counted
                .iter()
                .take_while(|c| c.0 < 0)
                .map(|(_, at, ends, seats)| format!("{at} takes {seats} and has {}", ends.join(", ")))
                .chain(shared)
                .collect::<Vec<_>>()
                .join("; ")
        } else if counted.len() < on.len() {
            "each contact without a stated capacity has one connection and the others have room for theirs".into()
        } else {
            format!(
                "no contact in the machine has more on it than its port seats, a wire each and a plug or a crimp as one, nor a crimp more wires than it takes: the fullest is {contact}"
            )
        };
        self.machine_claim(root, &all[0], name, Claim::Value(value, Cmp::Ge, 0.0), text, terms)
    }

    /// The frame or PORT/PIN of another part that what is at `path` is placed on, by that part's path, followed in through the
    /// assemblies that pass it on: `(instance contact C (frame-of plug terminal-1))` is on `root/plug`, `terminal-1`.
    pub fn seat(&self, path: &str) -> Option<(String, String)> {
        let def_at = |path: &str| {
            let mut segments = path.split('/');
            let first = segments.next()?.to_string();
            segments.try_fold(first, |def, name| Some(self.assembly(&def)?.instances.iter().find(|i| i.name == name)?.child.clone()))
        };
        let (under, name) = path.rsplit_once('/')?;
        let (part, mut there) = self.assembly(&def_at(under)?)?.instances.iter().find(|i| i.name == name)?.seat.clone()?;
        let mut part = format!("{under}/{part}");
        while let Some(a) = self.assembly(&def_at(&part)?) {
            let pin = there.split_once('/').and_then(|(port, pin)| a.ports.port(port)?.pins.iter().find(|p| p.name == pin)?.of.clone());
            let frame = || {
                let (_, read, its, _) = a.frame_on.iter().find(|f| f.0 == there)?;
                let [from] = &read[..] else { return None };
                Some((from.clone(), self.part_places(&def_at(&format!("{part}/{from}"))?)?.0.get((*its)? as usize)?.0.clone()))
            };
            let Some((inner, of)) = pin.or_else(frame) else { break };
            (part, there) = (format!("{part}/{inner}"), of);
        }
        Some((part, there))
    }

    /// Every end of every wire of the assembly `root`: where it is wired, and what goes in there.
    pub fn wire_ends(&self, root: &str) -> Vec<WireEnd> {
        let mut out = Vec::new();
        let mut left = vec![(root.to_string(), root.to_string())];
        while let Some((def, under)) = left.pop() {
            let Some(a) = self.assembly(&def) else { continue };
            left.extend(a.instances.iter().map(|i| (i.child.clone(), format!("{under}/{}", i.name))));
            for w in &a.wirings {
                for (x, core) in w.wires.iter().flat_map(|x| x.cores.iter().map(move |c| (x, c))) {
                    for end in core.ends.iter().flatten() {
                        let crimp = a.wirings.iter().find_map(|o| Some((&o.name, o.crimps.iter().find(|c| c.on == *end)?)));
                        let make = core.make.as_ref().unwrap_or(&x.make);
                        let (size, over) = core.at_contact(&x.make);
                        out.push(WireEnd {
                            wire: if core.name.is_empty() { format!("{under}/{}/{}", w.name, x.name) } else { format!("{under}/{}/{}.{}", w.name, x.name, core.name) },
                            bodies: x.stretches.iter().map(|s| format!("{under}/{}/{}", w.name, s.body)).collect(),
                            part: format!("{under}/{}", end.part),
                            at: end.at.clone(),
                            crimp: crimp.map(|(by, c)| format!("{under}/{}", c.path(by))),
                            picked: crimp.is_some_and(|c| c.1.picked),
                            unpicked: a.wirings.iter().find_map(|o| o.unpicked.iter().find(|u| u.on == *end).cloned()),
                            size,
                            over,
                            made_by: x.make.part.clone().or_else(|| make.part.clone()),
                            length: core.length,
                            wiring: w.clone(),
                        });
                    }
                }
            }
        }
        out.sort_by(|a, b| (&a.wire, &a.part, &a.at).cmp(&(&b.wire, &b.part, &b.at)));
        out
    }

    /// A wire end seats at mate. Only the metal between tip and collar enters the clamp.
    /// Neither the overall length nor a routing lead is a substitute for a missing frame.
    fn ferrule_pin_squared(&self, part: &str) -> Option<Option<Ratio>> {
        let (frames, ports) = self.part_places(part)?;
        ports.port("wire")?;
        let frame = |name| frames.iter().find(|(n, _)| n == name).map(|(_, f)| f);
        match (frame("tip"), frame("collar")) {
            (None, None) => None,
            (Some(a), Some(b)) => {
                let coord = |n| self.g.real_value(n)?.ratio;
                let square = a.t.into_iter().zip(b.t).try_fold(Ratio { n: 0, d: 1 }, |sum, (x, y)| {
                    let delta = coord(x)?.minus(coord(y)?)?;
                    sum.plus(delta.times(delta)?)
                });
                Some(square.filter(|v| v.n > 0))
            }
            _ => Some(None),
        }
    }

    fn ferrules(&mut self, all: &[Placed]) -> FerruleFit {
        use crate::ports::Ferrule;
        let mut fit = FerruleFit::default();
        for w in all {
            for plug in &w.wiring.plugs {
                let Some(square) = self.ferrule_pin_squared(&plug.part) else { continue };
                for end in &plug.on {
                    let part = format!("{}/{}", w.under, end.part);
                    let name = end.at.split('/').next().unwrap_or_default();
                    let def = self.target(&part).map_or_else(|| part.clone(), |t| t.def);
                    let terminal = self.part_places(&def).and_then(|(_, ports)| ports.port(name));
                    let at = format!("{part}/{}", end.at);
                    for (wire, _) in &plug.ways {
                        fit.terminals.insert(format!("{}/{}/{}", w.under, wire.part, wire.at), (part.clone(), end.at.clone()));
                    }
                    let limits = terminal.map(|p| &p.termination);
                    let spec = self.body(&def).and_then(|b| {
                        b.attrs.iter().find_map(|(k, v)| match v {
                            Value::Data(record) if k == "spec" => Some(record.value()),
                            _ => None,
                        })
                    });
                    let source = |key: &str| spec?.get(key)?.as_str();
                    let note = match limits.and_then(|l| l.ferrule.as_ref()) {
                        Some(Ferrule::Forbidden) => {
                            let why = source("ferrule-advice").unwrap_or("the maker rules out ferrules");
                            fit.no.push(format!("{at}: {why}"));
                            continue;
                        }
                        Some(Ferrule::Discouraged) => format!(" Warning: {}", source("ferrule-advice").unwrap_or("the maker advises against ferrules.")),
                        _ => String::new(),
                    };
                    let strip = limits.and_then(|l| l.strip);
                    let family = strip.and_then(|_| source("strip-family"));
                    let hard = family.is_none() && limits.is_some_and(|l| l.maximum);
                    let mut ask = |why: String| {
                        fit.open.entry((def.clone(), family.unwrap_or(name).to_string(), why)).or_default().insert(at.clone());
                    };
                    let pin = square.map(|s| (s.n as f64 / s.d as f64).sqrt());
                    let order = square.zip(limits.and_then(|l| l.longest)).and_then(|(s, hi)| s.cmp_to(hi.times(hi)?));
                    match (pin, strip) {
                        (Some(mm), Some([_, hi])) if order.is_none() => ask(format!("cannot resolve the {mm} mm pin length against the {hi} mm strip length exactly.{note}")),
                        (Some(mm), Some([_, hi])) if hard && order == Some(1) => {
                            fit.no.push(format!("{at}: {mm} mm ferrule pin exceeds the maker's {hi} mm maximum. Use a pin at most {hi} mm long.{note}"))
                        }
                        (Some(mm), Some([lo, hi])) => {
                            let mut why = String::new();
                            if let Some(family) = family {
                                why = format!("{family} gives a {lo} to {hi} mm strip length for the family. Verify the exact terminal with the maker for this {mm} mm pin. ");
                            }
                            if order == Some(1) {
                                why += &format!(
                                    "{mm} mm ferrule pin exceeds the longest printed strip length of {hi} mm. Bare metal may be exposed. Check the terminal depth with the maker or use a pin at most {hi} mm long."
                                );
                            } else if mm < lo {
                                why += &format!("{mm} mm ferrule pin is shorter than the {lo} mm strip length. Check that the clamp grips the pin.");
                            } else if family.is_none() {
                                fit.checked += 1;
                            }
                            if family.is_some() || order == Some(1) {
                                ask(format!("{}{note}", why.trim_end()));
                            } else if !why.is_empty() || !note.is_empty() {
                                why.push_str(&note);
                                fit.notes.push(format!("{at}: {}", why.trim()));
                            }
                        }
                        _ => {
                            let missing = match (pin, strip) {
                                (None, None) => "the ferrule pin length and the terminal strip length or depth",
                                (None, _) => "the ferrule pin length",
                                _ => "the terminal strip length or depth",
                            };
                            ask(format!("can't tell whether the ferrule fits. Ask the maker for {missing}.{note}"));
                        }
                    }
                }
            }
        }
        fit
    }

    /// Every wire that ends in a contact whose port says what wire it takes (`takes-wire`) is one it takes: a crimp's, where one is
    /// on it, else the pin's own. Those one crimp takes go in together; on a pin each stands alone.
    fn wires_fit(&mut self, root: &str, all: &[Placed]) -> R<()> {
        let name = format!("wiring:{root}/fits");
        let ferrules = self.ferrules(all);
        let WireFit { mut value, mut text, terms, failed } = match self.wire_sizes(root, all, &ferrules.terminals)? {
            Some(gauge) => gauge,
            None if ferrules.no.is_empty() && ferrules.open.is_empty() && ferrules.notes.is_empty() && ferrules.checked == 0 => return Ok(()),
            None => WireFit { value: self.g.constant(0.), text: String::new(), terms: Vec::new(), failed: false },
        };
        let mut lines = ferrules.no;
        if !lines.is_empty() {
            value = self.g.constant(-1.);
        } else if !failed && !ferrules.open.is_empty() {
            let site = Sexp::new(SK::Sym(name.clone()), 0, 0);
            let zero = self.g.constant(0.);
            value = crate::estimate::marker(self, &site, zero, "the terminal may leave bare ferrule metal exposed".into())?;
        }
        for ((_, _, why), paths) in ferrules.open {
            lines.push(format!("{}: {why}", paths.into_iter().collect::<Vec<_>>().join(", ")));
        }
        lines.extend(ferrules.notes);
        if ferrules.checked > 0 {
            lines.push(format!("Ferrule pins within the printed length: {}", ferrules.checked));
        }
        if !lines.is_empty() {
            if !text.is_empty() {
                text.push_str(". ");
            }
            text.push_str(&lines.join(" "));
        }
        self.machine_claim(root, &all[0], name, Claim::Value(value, Cmp::Ge, 0.), text, terms)
    }

    fn wire_sizes(&mut self, root: &str, all: &[Placed], terminals: &std::collections::BTreeMap<String, (String, String)>) -> R<Option<WireFit>> {
        struct In {
            contact: String,
            /// The part that the wires picked for it.
            picked: Option<String>,
            takes: Option<Vec<TakesWire>>,
            /// What the housing it is in says of the same wires.
            housing: Option<Vec<TakesWire>>,
            /// That they do not fit stands whatever else is there: each contact it may be is too full already, or each wire stands alone.
            full: bool,
            wires: Vec<String>,
            within: Within,
        }
        let (mut full, mut silent): (Vec<In>, Vec<String>) = Default::default();
        let ways = all.iter().flat_map(|w| w.wiring.plugs.iter().flat_map(|p| &p.ways).map(move |(e, ways)| (format!("{}/{}/{}", w.under, e.part, e.at), *ways)));
        // A lug takes its wires in one barrel, as a crimp does.
        let barrels: Vec<String> = ways.filter(|x| x.1 > 1).map(|x| x.0).collect();
        for x in self.wire_ends(root) {
            let contact = x.contact();
            let mut of = |part: &String, port: Option<&str>| {
                let def = self.target(part)?.def;
                self.part_places(&def)?.1.ports.iter().find(|p| port.is_none_or(|n| n == p.name) && p.takes_wire.is_some())?.takes_wire.clone()
            };
            let its = of(&x.part, x.at.split('/').next());
            let missing_size = |contact: &str| {
                let (file, line) = x.wiring.site.as_ref().map_or_else(Default::default, |(file, line, _)| (file.to_string(), *line));
                let msg = format!("{contact} says what wire it takes, and the make of '{}' does not say its conductor: a gauge, or (vec \"mm2\" 0.5), in its make", x.wire);
                InkError { file, line, ..InkError::msg(msg) }
            };
            // (The terminal a ferrule goes in takes the wire too, by its own range.)
            if let Some((part, at)) = terminals.get(&contact) {
                let behind = format!("{part}/{at}");
                if let Some(takes) = of(part, at.split('/').next()) {
                    let size = x.size.ok_or_else(|| missing_size(&behind))?;
                    let shared = barrels.contains(&behind);
                    let k = full.iter().position(|c| c.contact == behind && shared).unwrap_or_else(|| {
                        full.push(In { contact: behind, picked: None, takes: Some(takes), housing: None, full: !shared, wires: Vec::new(), within: Within::default() });
                        full.len() - 1
                    });
                    full[k].within.with(size, x.over);
                    full[k].wires.push(x.wire.clone());
                } else if !silent.contains(&behind) {
                    silent.push(behind);
                }
            }
            // What is in the way takes the wire, and what its housing says of it may refuse it all the same.
            let (takes, housing) = match (&x.crimp, &x.unpicked) {
                (Some(crimp), _) => (of(crimp, None), its),
                (_, Some(u)) => (u.refused.clone().map(|t| vec![t]), its),
                _ => (its, None),
            };
            let picked = x.crimp.as_ref().filter(|_| x.picked).and_then(|c| Some(self.target(c)?.def));
            // (Of a wire that does not say its size nothing is asked of a contact that no one named: that it is not settled is said of
            // its end. Nor is anything where none says what it takes.)
            let Some(size) = x.size.filter(|_| takes.is_some() || housing.is_some()) else {
                if takes.is_some() {
                    return Err(missing_size(&contact));
                }
                if !silent.contains(&contact) {
                    silent.push(contact);
                }
                continue;
            };
            let shared = x.crimp.is_some() || x.unpicked.is_some() || barrels.contains(&contact);
            let k = full.iter().position(|c| c.contact == contact && shared).unwrap_or_else(|| {
                full.push(In { contact, picked, takes, housing, full: !shared, wires: Vec::new(), within: Within::default() });
                full.len() - 1
            });
            full[k].within.with(size, x.over);
            full[k].wires.push(x.wire);
        }
        for c in &mut full {
            c.wires.sort();
            // Of the contacts that either may be, the one that takes these wires best speaks for it, by both their copper and what is over it.
            c.full |= [&c.takes, &c.housing].into_iter().flatten().any(|all| all.iter().all(|t| t.full(&c.within)));
            let best = |all: Option<Vec<TakesWire>>| all.and_then(|all| nearest(&all, &c.within).cloned());
            let (its, housing) = (best(c.takes.take()), best(c.housing.take()));
            // The housing's word stands where it is a no, and where it is open and the contact's is not a no.
            let no = |t: &TakesWire| t.takes(&c.within) == Some(false);
            let housing = housing.filter(|h| no(h) || h.takes(&c.within).is_none() && !its.as_ref().is_some_and(no));
            c.takes = housing.or(its).map(|t| vec![t]);
        }
        // One that does not fit first, then one not settled, then the nearest to its limits.
        // (A contact with a wire of no size said is not settled by the others in it, but where they do not fit all the same.)
        let sure_no = |c: &In| c.full && c.takes.iter().flatten().all(|t| t.takes(&c.within) == Some(false));
        let (full, open): (Vec<In>, Vec<In>) = full.into_iter().partition(|c| c.takes.is_some() && (!silent.contains(&c.contact) || sure_no(c)));
        silent.extend(open.into_iter().map(|c| c.contact).filter(|c| !silent.contains(c)).collect::<Vec<_>>());
        let takes = |c: &In| c.takes.as_ref().expect("those that say")[0].clone();
        let room = |c: &In| takes(c).room(&c.within);
        let of = |c: &In| room(c).0;
        let rank = |[least, most]: [f64; 2]| if most < 0.0 { (0, most) } else { (1 + i32::from(least >= 0.0), least) };
        let order = |a: &In, b: &In| rank(of(a)).partial_cmp(&rank(of(b))).expect("numbers").then_with(|| a.contact.cmp(&b.contact));
        let Some(worst) = full.iter().min_by(|a, b| order(a, b)) else { return Ok(None) };
        let r3 = |x: f64| (x * 1e3).round() / 1e3;
        let ([least, most], why) = room(worst);
        let worst_takes = takes(worst);
        let (sizes, limits) = worst_takes.said(&worst.within);
        let x = &worst.within;
        let over = worst_takes.over.map_or(String::new(), |[a, b]| {
            let from = if a > 0.0 { format!("{} to ", r3(a)) } else { "at most ".into() };
            let to = if x.over[1] > x.over[0] + 1e-9 { format!(" to {}", r3(x.over[1])) } else { String::new() };
            format!(", {}{to} mm over its insulation where it takes {from}{}", r3(x.over[0]), r3(b))
        });
        let unsaid = if silent.is_empty() { String::new() } else { format!(" ({} without limits)", silent.len()) };
        let asked = full.iter().map(|c| &c.contact).collect::<std::collections::BTreeSet<_>>().len();
        let noun = if asked == 1 { "contact" } else { "contacts" };
        let result = if most < 0.0 {
            "wire does not fit"
        } else if least < 0.0 {
            "fit not settled"
        } else {
            "nearest its limits"
        };
        let text = format!(
            "checked wire sizes at {asked} {noun}{unsaid}, {result} at {}{} with {} in it, {} mm2 where it takes {sizes}{over}{}",
            worst.contact,
            worst.picked.as_ref().map_or(String::new(), |part| format!(" ({part}, the first listed that takes it)")),
            worst.wires.join(" and "),
            r3(x.mm2),
            why.as_ref().map_or(String::new(), |why| format!(". Not settled: {why}. Check the maker’s accepted gauges or use a conductor in the stated range and unit"))
        );
        let value = self.g.constant(if most < 0.0 { most } else { least });
        // (Room there may be and may not: neither holds.)
        let value = if why.is_some() { self.g.real_constant(value, ink_core::exact::Exact { ratio: None, band: ink_core::interval::I { lo: least, hi: most } }) } else { value };
        let terms = [("conductor", x.mm2), ("least", limits[0]), ("most", limits[1]), ("over", x.over[0])];
        let terms = terms.map(|(name, x)| (name.to_string(), self.g.constant(x))).to_vec();
        Ok(Some(WireFit { value, text, terms, failed: most < 0.0 }))
    }

    /// Each of its wires keeps the clearance it says from everything placed: an ordinary claim of two shapes, over whatever
    /// motion and tolerances the design has. What a wire goes into or is held by is there without the place where it is.
    fn kept_clear(&mut self, root: &str, w: &Placed, all: &[Placed], placed: &[(String, NodeId)]) -> R<()> {
        let mm = w.wiring.clearance.expect("it says one");
        let path = |name: &str| format!("{}/{name}", w.path);
        let place = |part: &str| format!("{}/{part}", w.under);
        // Its bodies, each wire's stretches and then the loose cores past its jacket, and what each meets.
        let beside: Vec<&Wiring> = all.iter().filter(|o| o.under == w.under).map(|o| &*o.wiring).collect();
        let meets: Vec<Met> = w.wiring.met(&beside, crate::wiring::MetIn::Assembly).into_iter().map(|m| Met { body: place(&m.body), part: place(&m.part), ..m }).collect();
        let mut own: Vec<Body> = Vec::new();
        for (n, x) in w.wiring.wires.iter().enumerate() {
            own.extend(x.stretches.iter().map(|s| Body { path: path(&s.body), wire: n, core: None, stretch: Some(s) }));
            own.extend(x.loose.iter().map(|c| Body { path: path(&c.name), wire: n, core: Some(c.side), stretch: None }));
        }
        // How bodies lie in a cable chain, off its links and off each other, is a claim of its own (`clear_in_chains`).
        let mut lying: Vec<(String, String)> = Vec::new();
        for o in all {
            for s in o.wiring.wires.iter().flat_map(|x| &x.stretches) {
                lying.extend(s.chain.as_ref().map(|(chain, _)| (format!("{}/{}", o.path, s.body), format!("{}/{chain}", o.under))));
            }
        }
        let in_chain = |body: &str| lying.iter().find(|(b, _)| b == body).map(|(_, chain)| chain.as_str());
        // (The ties round it lie on it all along.)
        let ties: Vec<(String, Vec<String>)> = all
            .iter()
            .flat_map(|o| o.wiring.ties.iter().map(move |t| (o, t)))
            .map(|(o, t)| (format!("{}/{}", o.path, t.name), t.wires.iter().map(|x| format!("{}/{x}", o.under)).collect()))
            .collect();
        let tied = |label: &str, body: &String| ties.iter().any(|(t, wires)| t == label && wires.contains(body));
        let of_chain = |label: &str, chain: &str| within(label, chain) || in_chain(label) == Some(chain);
        // What no body of it meets is the same to them all.
        let apart = |label: &str| {
            let of = |b: &Body| b.path == label || tied(label, &b.path) || in_chain(&b.path).is_some_and(|c| of_chain(label, c));
            own.iter().any(of) || meets.iter().any(|m| within(label, &m.part))
        };
        let (some, rest): (Vec<_>, Vec<_>) = placed.iter().partition(|(label, _)| apart(label));
        let rest = self.reduce(BinOp::Min, &rest.iter().map(|p| p.1).collect::<Vec<_>>());
        for (k, b) in own.iter().enumerate() {
            let wire = placed.iter().find(|(label, _)| *label == b.path).expect("a wire's body is an instance").1;
            let mut others = vec![rest];
            for (label, part) in &some {
                // (Two of its own bodies are asked of once, but by each where the other does not lie: neither is then known to be clear. Those of one wire go on as each other, and the cores past one end of
                // a jacket leave it side by side, and may lie so.)
                let mine = own.iter().position(|o| o.path == *label);
                let of_one = |j: usize| (own[j].wire, own[j].core) == (b.wire, b.core);
                let lies = |j: usize| w.wiring.wires[own[j].wire].refused.is_none();
                if mine.is_some_and(|j| j <= k && lies(j) || of_one(j)) || tied(label, &b.path) || in_chain(&b.path).is_some_and(|c| of_chain(label, c)) {
                    continue;
                }
                let mut part = *part;
                for m in meets.iter().filter(|m| m.body == b.path && within(label, &m.part)) {
                    let at = m.on.map_or(w.at, |on| self.compose(&on, &w.at));
                    let place = self.met_there(m, mm, &at, Some(wire));
                    let beyond = self.g.neg(place);
                    part = self.g.max(part, beyond);
                }
                others.push(part);
            }
            let others = self.reduce(BinOp::Min, &others);
            let x = &w.wiring.wires[b.wire];
            let (chain, body) = (b.stretch.and_then(|s| s.chain.as_ref()), &b.path[w.path.len() + 1..]);
            let what = match chain {
                Some((chain, _)) => format!(" where it lies in '{chain}'"),
                None if b.stretch.is_some_and(|s| s.ends.is_some_and(|ends| ends[0].1.is_some())) && !self.g.depends_on_t(wire) => " at the load pose".into(),
                None if b.core.is_none() && x.stretches.len() > 1 => format!(" along '{body}'"),
                None => String::new(),
            };
            let but = match (chain, b.core) {
                (Some(_), _) => "that chain and what lies in it with it, which is asked apart",
                (_, None) => "what it goes into and what holds it, there",
                (_, Some(_)) => "what it goes into and what holds it, there, and for the cores that leave their jacket beside it",
            };
            let name = if b.core.is_some() { body } else { &x.name };
            let text = format!("wire '{name}' keeps {mm} mm from everything in the machine{what}, but for {but}");
            self.machine_claim(root, w, format!("wiring:{}/clear", b.path), Claim::Clearance(wire, others, mm), text, Vec::new())?;
        }
        Ok(())
    }

    /// Each wire in a cable chain keeps off its links, dividers and all, and off the others in it: by the clearance its wiring
    /// says, there or of everywhere, and by none where it says none. An ordinary claim of the very shapes.
    fn clear_in_chains(&mut self, root: &str, all: &[Placed], placed: &[(String, NodeId)]) -> R<()> {
        let mut chains: std::collections::BTreeMap<String, Vec<(f64, String, usize, &str)>> = Default::default();
        for (k, w) in all.iter().enumerate() {
            for (x, s) in w.wiring.wires.iter().flat_map(|x| x.stretches.iter().map(move |s| (x, s))) {
                if let Some((chain, _)) = &s.chain {
                    chains.entry(format!("{}/{chain}", w.under)).or_default().push((s.keeps.unwrap_or(0.0), format!("{}/{}", w.path, s.body), k, &x.name));
                }
            }
        }
        for (chain, mut lying) in chains {
            // Two that ask different distances are asked of by the one that asks more.
            lying.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            for (i, (mm, body, k, name)) in lying.iter().enumerate() {
                let wire = placed.iter().find(|(label, _)| label == body).expect("a wire's body is an instance").1;
                let others = placed.iter().filter(|(label, _)| within(label, &chain) || lying[i + 1..].iter().any(|o| o.1 == *label));
                let others = self.reduce(BinOp::Min, &others.map(|p| p.1).collect::<Vec<_>>());
                let beside = if i + 1 < lying.len() { " and the wires beside it" } else { "" };
                let (text, claim) = if *mm > 0.0 {
                    let how = "(within CHAIN (clearance MM)) says how near is near enough in a chain";
                    (format!("wire '{name}' keeps {mm} mm from the links of '{chain}'{beside}, all through the travel. {how}"), Claim::Clearance(wire, others, *mm))
                } else {
                    (format!("wire '{name}' is clear of the links of '{chain}'{beside}, all through the travel"), Claim::Disjoint(wire, others))
                };
                self.machine_claim(root, &all[*k], format!("wiring:{body}/in-chain"), claim, text, Vec::new())?;
            }
        }
        Ok(())
    }

    /// Only the straight lead is stripped. Its terminal may overlap the drawn insulation there, and the copper
    /// only at the tip. A clearance allows contact at the rim, never metal in the insulated wire beyond the lead.
    pub(super) fn met_there(&mut self, m: &Met, gap: f64, at: &Xf, wire: Option<NodeId>) -> NodeId {
        let place =
            |me: &mut Self, shape| me.placed_field(&Item { label: String::new(), shape, attrs: Default::default(), instance: Some((String::new(), *at)), links: Vec::new() });
        let [a, b] = m.at;
        let long = norm(sub(b, a));
        let dir = direction(sub(b, a)).unwrap_or([0.0; 3]);
        // (A flat cable is clamped as it is in its plug, whose contacts go through it: in the hole it was laid out of, and no
        // more. One that wraps back over its plug is clear of that as of anything.)
        if let Some((axes, section)) = m.flat {
            let hole = self.flat_hole(a, &axes, section, long, gap);
            return place(self, hole);
        }
        let off: [NodeId; 3] = std::array::from_fn(|i| {
            let (x, a) = (self.g.var([Var::X, Var::Y, Var::Z][i]), self.g.constant(a[i]));
            self.g.sub(x, a)
        });
        let mut along = self.g.constant(0.0);
        for i in 0..3 {
            let d = self.g.constant(dir[i]);
            let d = self.g.mul(off[i], d);
            along = self.g.add(along, d);
        }
        let from = |me: &mut Self, along: NodeId| {
            let to = std::array::from_fn(|i| {
                let d = me.g.constant(dir[i]);
                me.g.mul(along, d)
            });
            me.apart_of(off, to)
        };
        let (none, long) = (self.g.constant(0.0), self.g.constant(long));
        let within = self.g.max(along, none);
        let within = self.g.min(within, long);
        let (far, reach) = (from(self, within), self.g.constant(ink_route::rim(m.radius).max(m.radius + 1.5 * gap)));
        let mut shape = self.g.sub(far, reach);
        if let Some(copper) = m.copper {
            let (copper, aside) = (self.g.constant(copper), from(self, along));
            let (in_it, past_tip) = (self.g.sub(copper, aside), self.g.sub(along, copper));
            let bare = self.g.min(in_it, past_tip);
            shape = self.g.max(shape, bare);
            let past = self.g.sub(along, long);
            if gap == 0. {
                shape = self.g.max(shape, past);
            } else {
                let rim = self.g.constant(ink_route::rim(m.radius) + gap);
                let beyond = self.g.sub(past, rim);
                shape = self.g.max(shape, beyond);
                // Before the wire is laid, the ball at the end of its straight is already fixed.
                // The claim on the finished wire keeps the whole bend out of the terminal.
                let inside = match wire {
                    Some(wire) => self.g.neg(wire),
                    None => {
                        let radius = self.g.constant(m.radius);
                        let ball = self.g.sub(radius, far);
                        place(self, ball)
                    }
                };
                let past = place(self, past);
                let jacket = self.g.min(past, inside);
                let air = place(self, shape);
                return self.g.max(air, jacket);
            }
        }
        place(self, shape)
    }
}
