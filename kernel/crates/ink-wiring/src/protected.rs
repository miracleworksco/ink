//! `protected`: a conductor or a contact that nothing keeps from burning.
//!
//! A device protects what comes after it where it holds no more than that carries, and surely opens by 1.45 times it:
//! IEC 60364-4-43, 433.1, which IEC 60204-1 D.3 repeats for the wiring of machines, thin wires among it. So a device lets
//! through for ever the more of what it holds and its trip over 1.45; and what can reach a wire for ever is the most that flows to
//! it from the sources through such devices: fuses in a row let the least through, side by side their sum, and one that two sources
//! share lets through what it lets once. Of ways side by side without a device in one, each is let its part by their ohms.
//!
//! A wire may do without: IEC 60204-1:2016, 7.2.1, and NFPA 79, 7.2.1.1, ask for a device where the current can exceed what a wire carries, and
//! IEC 60364-4-43:2008, 433.3.1 b lets one go without that is not likely to carry an overload, has no branch and no socket behind it, and on
//! which a dead short is broken in time (434.5.2). What a load can draw when it fails, and how fast a device or a supply cuts a short, no
//! wiring list says. So it is a `no` only where the wire carries too much as it runs, and else a fault unless those hold, with what would settle
//! it. That a contact is a socket for whatever is plugged in is no fact a part can say: a pin with nothing on it may as well have a load nobody
//! told of. The taps of NFPA 79,
//! 7.2.8, are not looked for: what they allow is allowed here already, or ends in a device, and that is looked for.
//! Before a device, and no more than 3 m from it, IEC 60204-1 7.2.8 lets a thinner wire go where a short is made
//! unlikely, which no wiring list shows.

use crate::current::{Contacts, at_pin, at_pins, on_edge, on_wire, rated, thick_enough, times, warmth};
use crate::flow::{Draw, Edge, Flows, Share, Split};
use crate::heat::Heat;
use crate::world::{Copper, World};
use crate::{ByHeat, Core, HANGS, How, NO_FAULT, NOT_SAID, NotSaid, Pin, also, amperes, at_most, change, fact, lacking, n, same_pins};
use ink_claims::{About, Fact, Verdict, Whose, lack};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const WAY: &str = "the length of the wires on the way to {}";
pub const OVER: f64 = 1.45;
/// A resettable fuse opens at twice what it holds, in every size (Bourns MF-R, www.bourns.com/docs/product-datasheets/mf-r.pdf); a blade fuse
/// by 1.35 times what it says (Littelfuse MINI 297 and FK1).
pub const RESETS: f64 = 2.0;
const BLADE: f64 = 1.35;
const NEAR_MM: f64 = 3000.0;
/// What would make a wire right that nothing protects against an overload.
const UNLESS: &str = "a fault, unless nothing behind it can draw more than it bears, and a dead short on it is broken before it is too hot (IEC 60204-1, 7.2.1; IEC 60364-4-43, 433.3.1 b and 434.5.2)";
/// How each finding begins: nothing is wrong with it as the machine runs, which `current` answers.
const ONCE: &str = "once something shorts or draws too much";
/// What stands for all that comes, past which no net is.
const ALL: f64 = f64::INFINITY;

pub fn protected(world: &World, flows: &Flows) -> Vec<Fact> {
    let w = world.w;
    let guards = Guards::new(world, flows);
    let mut facts = vec![];
    let mut shorts = BTreeMap::<usize, Vec<(String, String)>>::new();
    for i in 0..w.cores.len() {
        let [Some(a), Some(_)] = w.cores[i].ends else { continue };
        let on: Vec<(usize, Share)> = flows.on.get(&Edge::Core(i)).into_iter().flatten().copied().collect();
        let comes = guards.comes(a, &on);
        if comes.is_empty() {
            continue;
        }
        let edge = Some(Edge::Core(i));
        let protection = match on_wire(world, flows, i, |iz| guards.worst(&w.core_name(i), &comes, iz.amps, &iz.from, edge, a)) {
            Ok(mut f) => {
                // A downstream device may settle overload, but a short on this lead bypasses it.
                if f.held == Some(NO_FAULT)
                    && let [(_, amps)] = f.terms.as_slice()
                    && let Some(c) = comes.iter().find(|c| !c.back && !at_most(c.most, *amps))
                    && let Some((s, h)) = world.hot().find(|&(_, h)| guards.net.same(a, h))
                    && let Some((d, Some(_))) = guards.after(edge, a, Some((*amps, c.volts, c.ac)))
                    && let Some(mm) = w.cores[i].length_mm.filter(|mm| *mm > 0.0)
                {
                    let core = &w.cores[i];
                    if core.guarded {
                        f.notes.push("guarded against a short as the design says".into());
                    } else {
                        let size = core.size.map_or(String::new(), |size| format!(" of {}", crate::copper::size_name(size)));
                        let rating = w.sources[s].rated().map_or(String::new(), |a| format!(" rated for {}", amperes(a)));
                        let why = format!(
                            "{} mm{size} on {} bears {}. {}{rating} feeds it. {} cannot break a short before it",
                            n(mm),
                            w.core_name(i),
                            amperes(*amps),
                            w.name(h),
                            w.join_name(d)
                        );
                        shorts.entry(guards.net.net(h)).or_default().push((w.core_name(i), why));
                    }
                }
                f.notes.insert(1, w.core_said(i));
                f
            }
            Err(why) => {
                let mut f =
                    lacking("protected", w.core_name(i), [lack(Whose::Maker, crate::current::CONDUCTOR, &w.core_name(i))], format!("what it is good for is not known: {why}"));
                // Follow bare copper through mates and splices, but never through a fuse.
                let live = world.hot().filter(|&(s, _)| w.sources[s].trip.is_none() && w.sources[s].most.is_none()).map(|(s, h)| (h, Ok(s)));
                let unmarked = w.unknown_polarity.iter().flat_map(|pair| pair.iter().map(move |&h| (h, Err(pair))));
                if let Some((hot, supply)) = live.chain(unmarked).find(|&(h, _)| guards.net.same(a, h)) {
                    let name = w.name(hot);
                    if supply.is_err() {
                        f.notes.push(format!("{name} may be the live lead. Check its polarity first"));
                    }
                    if let Some((d, _)) = guards.after(Some(Edge::Core(i)), a, None) {
                        f.notes.push(format!("{} is further on. It cannot break a short between {name} and that fuse", w.join_name(d)));
                    } else {
                        match supply {
                            Ok(s) => f.lacks.extend(guards.said(s).unsaid.map(|u| u.lack)),
                            Err(pair) => f.lacks.push(lack(Whose::Maker, "which of {} is + and which is -, and the current it gives or stops at", &w.names(pair))),
                        }
                        let source = if w.cells.iter().any(|cell| guards.net.same(cell.pins[0], hot)) { "battery" } else { "source" };
                        f.notes.push(format!("nothing shown between {name} and this wire opens on a short, and nothing says what {name} stops at"));
                        f = change(f, format!("put a fuse at the {source} on the live lead, or say what cuts a short there"));
                    }
                }
                f
            }
        };
        facts.push(protection);
    }
    for mut leads in shorts.into_values() {
        leads.sort();
        let (wires, reasons): (Vec<_>, Vec<_>) = leads.into_iter().unzip();
        let name = wires.join(", ");
        let q = lacking("short", &name, [lack(Whose::Design, "whether conductive objects can reach {}", &name)], reasons.join(". "));
        facts.push(change(q, "put the fuse at the source, or add (guarded) to each listed wire only if nothing conductive can reach it along its whole length"));
    }
    let rated = rated(w, flows);
    for contact in rated.alone {
        let p = contact.pins[0];
        let comes = guards.comes(p, &guards.shares(p));
        if comes.is_empty() {
            continue;
        }
        match contact.rating(world, flows, true) {
            Ok(r) => facts.extend(r.judge("protected", w.name(p), |amps| {
                let mut f = crate::current::loaded_contact(world, flows, p, amps, r.from(amps), |a, from| guards.worst(w.name(p), &comes, a, from, None, p));
                if f.about.what == "current" {
                    if f.used.first().is_some_and(|u| u.what == "contact wire") {
                        f.about.what = "protected".into();
                    } else {
                        f = lacking("protected", w.name(p), f.lacks, "check the loaded contact’s current rating first");
                    }
                }
                Some(f)
            })),
            Err(why) if why.about.what == "protected" => facts.push(why),
            Err(why) if w.pins[p].loading.is_some() => facts.push(lacking("protected", w.name(p), why.lacks, "check the loaded contact’s current rating first")),
            // (`current` asks for it, and says that this hangs on it too.)
            Err(_) => {}
        }
    }
    let outputs = crate::current::outputs(world, flows);
    for p in rated.nobody {
        let Some(&(edge, amps)) = outputs.get(&p) else { continue };
        let comes = guards.comes(p, &guards.shares(p));
        if !comes.is_empty() {
            facts.push(guards.worst(w.name(p), &comes, amps, "what the source gives through this terminal", Some(edge), p));
        }
    }
    facts.extend(rated.together.into_iter().filter_map(|limit| {
        let name = w.names(&limit.pins);
        match limit.rating(world, flows, true) {
            Ok(r) => r.judge("protected", &name, |amps| guards.together(&limit, amps)),
            Err(why) => (why.about.what == "protected").then_some(why),
        }
    }));
    facts
}

/// The nets with every fuse and resistor out, and the devices between them.
struct Guards<'a> {
    world: &'a World<'a>,
    flows: &'a Flows,
    net: Copper,
    /// Which of those nets have any path between them, even through a resistor.
    connected: Copper,
    devices: Vec<usize>,
    /// How warm it is around those that go by it.
    heat: BTreeMap<usize, Heat>,
}

/// What a device lets through for ever: surely, and the most it may; in words; and what is not said of it.
struct Lets {
    amps: f64,
    most: f64,
    says: String,
    unsaid: Option<NotSaid>,
}

/// What can surely come to a wire for ever, and whether something that would stop it, or what there is, is not said.
#[derive(Clone)]
struct Comes {
    amps: f64,
    /// The most that can, where what is not said lets everything through.
    most: f64,
    /// What lets it through, by what it is and does; and what is not known of that.
    by: BTreeSet<String>,
    unsaid: BTreeSet<NotSaid>,
    rests: BTreeSet<String>,
    /// The most that one of its sources says it gives while all is well.
    rated: f64,
    volts: f64,
    ac: bool,
    /// What the devices on the way from an unmarked source let through, if they can break its voltage.
    device_limit: Option<f64>,
    /// It only comes back through here.
    back: bool,
    /// The part of it that goes this way, of ways side by side; none where nothing says how they divide.
    part: Option<f64>,
    /// Where several contacts have one limit: how often it goes through them, out and back. The fuses after each of them are counted in it already.
    times: Option<f64>,
}

/// What a source gives for ever: what is sure, and the most it may be; in words; what is not said of it, and the `(set ...)` it rests on.
struct Gives {
    amps: f64,
    most: f64,
    by: String,
    unsaid: Option<NotSaid>,
    rests: Option<String>,
}

/// What a replacement must break, including the supplies that did not determine the current.
fn breaking<'a>(supplies: impl Iterator<Item = &'a Comes>) -> Option<crate::Figure> {
    let mut need = crate::Figure { ac: None, dc: None };
    for c in supplies {
        if c.volts <= 0.0 {
            return None;
        }
        let v = if c.ac { &mut need.ac } else { &mut need.dc };
        *v = Some(c.volts.max(v.unwrap_or_default()));
    }
    Some(need)
}

/// The most of any one draw that goes through a place: all, where it has no other way.
fn part(on: &[(usize, Share)]) -> Option<f64> {
    let whole = on.is_empty() || on.iter().any(|s| s.1.how == Split::Whole);
    let known = on.iter().all(|s| s.1.how != Split::Unknown);
    if whole { Some(1.0) } else { known.then(|| on.iter().map(|s| s.1.part.abs()).fold(0.0, f64::max).min(1.0)) }
}

impl<'a> Guards<'a> {
    fn new(world: &'a World<'a>, flows: &'a Flows) -> Guards<'a> {
        let w = world.w;
        let guard = |j: usize| w.joins[j].how != How::Copper && world.closed[j];
        let net = Copper::new(w, |j| world.closed[j] && !guard(j));
        let devices: Vec<usize> = (0..w.joins.len()).filter(|&j| guard(j)).collect();
        let by_heat = |j: usize| matches!(&w.joins[j].how, How::Opens { hold, trip, .. } if [hold, trip].iter().any(|a| matches!(a, Some(ByHeat::Points { .. }))));
        let heat = devices.iter().filter(|&&j| by_heat(j)).map(|&j| (j, Heat::at(world, &[w.joins[j].a, w.joins[j].b]))).collect();
        let links = devices.iter().map(|&j| (Edge::Join(j), net.net(w.joins[j].a), net.net(w.joins[j].b))).collect();
        let connected = Copper::of(w.pins.len(), links, vec![]);
        Guards { world, flows, net, connected, devices, heat }
    }

    /// The draws that go through a contact.
    fn shares(&self, p: Pin) -> Vec<(usize, Share)> {
        self.flows.at[p].iter().flat_map(|(e, _)| &self.flows.on[e]).copied().collect()
    }

    /// A contact on no net of a live pin: what goes through it comes back.
    fn returns(&self, p: Pin) -> bool {
        !self.world.hot().any(|(_, h)| self.world.copper.same(h, p))
    }

    /// Equal currents can need different breaking voltages. Keep each supply until the fuse after the wire has been checked too.
    fn comes(&self, p: Pin, feeds: &[(usize, Share)]) -> Vec<Comes> {
        let mut found = self.of_each(&[p], feeds, self.returns(p));
        found.extend(self.between(p, feeds));
        found
    }

    /// Of each string that a draw here is fed by, what it sends through what lies between two of its sources, which a short across it goes through
    /// too. The one next to it brings only its own volts, and what breaks those may not break the string's.
    fn between(&self, p: Pin, feeds: &[(usize, Share)]) -> Vec<Comes> {
        let w = self.world.w;
        let here = BTreeSet::from([self.net.net(p)]);
        let fed = |s: usize| feeds.iter().any(|f| self.flows.feeds[f.0].by.iter().any(|b| b.0 == s));
        let strings = (w.sources.len()..w.sources.len() + self.world.rows.len()).filter(|&s| self.world.gives(s) && fed(s));
        let of = |s: usize| {
            let row = self.world.row(s)?;
            let (gives, volts, ac) = (self.source(s), row.as_one.volts.map_or(0.0, |v| v.1), row.as_one.ac);
            row.of.windows(2).find_map(|two| {
                let [from, to] = [w.sources[two[0]].pins[1], w.sources[two[1]].pins[0]].map(|p| BTreeSet::from([self.net.net(p)]));
                let ways = [self.flood(&[(ALL, from)], &here, volts, ac), self.flood(&[(ALL, here.clone())], &to, volts, ac)];
                if ways.iter().any(|way| way.3 == 0.0) {
                    return None;
                }
                let mut comes = Comes {
                    amps: gives.amps,
                    most: gives.most,
                    by: [gives.by.clone()].into(),
                    unsaid: gives.unsaid.iter().cloned().collect(),
                    rests: gives.rests.iter().cloned().collect(),
                    rated: row.as_one.rated().unwrap_or(0.0),
                    volts,
                    ac,
                    device_limit: None,
                    back: false,
                    part: part(feeds),
                    times: None,
                };
                for (amps, by, unsaid, most) in ways {
                    (comes.amps, comes.most) = (comes.amps.min(amps), comes.most.min(most));
                    // (What cannot break its volts is told with the string.)
                    comes.by.extend(by.into_iter().filter(|_| amps.is_finite()));
                    comes.unsaid.extend(unsaid);
                }
                Some(comes)
            })
        };
        strings.filter_map(of).collect()
    }

    /// Of several contacts that say what they carry together. What is sure is what comes to the one of them that most comes to; what may go through
    /// them all at once is counted as `current` does, out and back. A fuse after a contact lets no more through that than it holds.
    fn together(&self, limit: &Contacts, amps: f64) -> Option<Fact> {
        let w = self.world.w;
        let used: Vec<Pin> = limit.pins.iter().copied().filter(|&p| !self.flows.at[p].is_empty()).collect();
        let each: Vec<(Pin, Comes)> = used.iter().flat_map(|&p| self.comes(p, &self.shares(p)).into_iter().map(move |c| (p, c))).collect();
        let after: Vec<Option<(usize, Option<f64>)>> = each.iter().map(|(p, c)| self.after(None, *p, Some((amps, c.volts, c.ac)))).collect();
        let device = |k: usize| after[k].map(|(d, _)| self.device(d, each[k].1.volts, each[k].1.ac));
        let known = |k: usize| after[k].is_some_and(|(_, mm)| mm.is_some()) && device(k).is_some_and(|d| d.most.is_finite());
        let sure = |k: usize| each[k].1.amps * each[k].1.part.unwrap_or(0.0);
        let first = (0..each.len()).reduce(|a, b| if sure(b) > sure(a) { b } else { a })?;
        let mut all = Comes { amps: sure(first), most: 0.0, part: Some(1.0), ..each[first].1.clone() };
        // With the fuses after them, each once; none where one of them has none, or nobody knows how far on that is.
        let (mut goes, mut held) = (0.0, 0.0);
        for back in [true, false] {
            let of: Vec<Pin> = used.iter().copied().filter(|&p| self.returns(p) == back).collect();
            let feeds: Vec<(usize, Share)> = of.iter().flat_map(|&p| self.shares(p)).collect();
            let found = if of.is_empty() { vec![] } else { self.of_each(&of, &feeds, back) };
            if found.is_empty() {
                continue;
            }
            let (times, most) = (times(self.world, self.flows, &of), found.iter().map(|c| c.most).sum::<f64>());
            let mine = || (0..each.len()).filter(|&k| of.contains(&each[k].0));
            let fuses: BTreeMap<usize, f64> = mine().filter_map(|k| Some((after[k]?.0, device(k)?.most))).collect();
            goes += times;
            all.most += times * most;
            held += times * if mine().all(known) { most.min(fuses.values().sum()) } else { most };
            for c in found {
                all.by.extend(c.by);
                all.unsaid.extend(c.unsaid);
                all.rests.extend(c.rests);
            }
        }
        all.times = Some(goes);
        let fused = !at_most(all.most, amps) && after.iter().any(Option::is_some);
        if fused {
            all.most = held;
            all.amps = (0..each.len()).map(|k| sure(k).min(device(k).map_or(ALL, |d| d.amps))).fold(0.0, f64::max);
            let all_known = (0..each.len()).all(known);
            for (k, (d, mm)) in after.iter().enumerate().filter_map(|(k, step)| Some((k, step.as_ref()?))) {
                let lets = self.device(*d, each[k].1.volts, each[k].1.ac);
                all.unsaid.extend(lets.unsaid);
                if lets.most.is_infinite() {
                    continue;
                }
                let name = w.join_name(*d);
                match mm {
                    Some(_) if !all_known || !at_most(held, amps) => continue,
                    Some(mm) => all.by.insert(format!("{name}, {} mm further on, stops an overload, but not a short before it", n(*mm))),
                    None => all.unsaid.insert(NotSaid { why: format!("how far on {name} is: a wire on the way says no length"), lack: lack(Whose::Design, WAY, &name) }),
                };
            }
        }
        if all.most.is_finite() && !at_most(all.most, amps) {
            all.unsaid.insert(NotSaid {
                why: format!("how much goes through them all at once: it may be {}, each time it goes through counted", amperes(all.most)),
                lack: lack(Whose::Design, "how much goes through all of {} at once", &w.names(&limit.pins)),
            });
        }
        let runs = at_pins(self.flows, &limit.pins).surely();
        let mut f = self.judge(w.names(&limit.pins), &all, amps, "their limit together", None, each[first].0, runs, breaking(each.iter().map(|(_, c)| c)));
        if fused && f.held == Some(NO_FAULT) {
            f.left_out.extend(after.iter().flatten().filter_map(|(_, mm)| Some(before_the_fuse((*mm)?))).collect::<BTreeSet<_>>());
        }
        Some(f)
    }

    /// Of the sources that reach these contacts, or that what comes back through them comes from, what each brings, by its volts.
    fn of_each(&self, pins: &[Pin], feeds: &[(usize, Share)], back: bool) -> Vec<Comes> {
        let w = self.world.w;
        let here: BTreeSet<usize> = pins.iter().map(|&p| self.net.net(p)).collect();
        // Sources of one volts, together: what they share on the way they share once. Of several ratings on the same pins, one. One that nobody
        // says the volts of is by itself.
        let mut of: BTreeMap<(u64, bool, usize), Vec<usize>> = BTreeMap::new();
        for s in (0..w.sources.len() + self.world.rows.len()).filter(|&s| self.world.gives(s)) {
            let source = self.world.source(s);
            let all = of.entry(source.volts.map_or((0, source.ac, s), |v| (v.1.to_bits(), source.ac, 0))).or_default();
            if !all.iter().any(|&t| same_pins(&self.world.source(t).pins, &source.pins)) {
                all.push(s);
            }
        }
        let mut found: Vec<Comes> = vec![];
        // Either lead may feed a fault. Follow the devices from this one pack
        // without assigning it a live side, a current limit or a voltage.
        for pair in &w.unknown_polarity {
            let nets = pair.iter().map(|&p| self.net.net(p)).collect();
            let (limit, mut by, mut unsaid, most) = self.flood(&[(ALL, nets)], &here, 0.0, false);
            if most > 0.0 {
                let name = w.names(pair);
                let device_limit = (!by.is_empty()).then_some(limit);
                by.insert(format!("{name} may feed either way"));
                unsaid.insert(NotSaid {
                    why: format!("which lead of {name} is positive or what it gives or stops at"),
                    lack: lack(Whose::Maker, "which of {} is + and which is -, and the current it gives or stops at", &name),
                });
                found.push(Comes {
                    amps: 0.0,
                    most,
                    by,
                    unsaid,
                    rests: BTreeSet::new(),
                    rated: 0.0,
                    volts: 0.0,
                    ac: false,
                    device_limit,
                    back: false,
                    part: Some(1.0),
                    times: None,
                });
            }
        }
        for ((volts, ac, _), sources) in of {
            let volts = f64::from_bits(volts);
            let hot = |s: usize| self.world.source(s).hot().iter().map(|&h| self.net.net(h)).collect::<BTreeSet<_>>();
            let from: Vec<(usize, BTreeSet<usize>)> = sources.iter().map(|&s| (s, hot(s))).collect();
            let mut ways = vec![(self.through(&from, &here, volts, ac), false)];
            if back {
                // A return: what comes back through it went out to the live end of a load it serves, by whatever opens there. Of several
                // sources the most that one of them alone sends is sure.
                for (s, hot) in &from {
                    let ends: BTreeSet<usize> = feeds.iter().flat_map(|f| self.live_ends(f.0, *s)).collect();
                    let back: BTreeSet<usize> = self.world.source(*s).pins.iter().filter(|p| !self.world.source(*s).hot().contains(p)).map(|&p| self.net.net(p)).collect();
                    if !ends.is_empty() {
                        let out = self.through(&[(*s, hot.clone())], &ends, volts, ac);
                        let home = self.flood(&[(ALL, here.clone())], &back, volts, ac);
                        let most = home.3.min(out.most);
                        let less = if home.0 < out.amps {
                            Comes { amps: home.0, most, by: home.1, unsaid: home.2, ..out }
                        } else if home.3 < out.most {
                            Comes { most, by: &out.by | &home.1, ..out }
                        } else {
                            out
                        };
                        ways.push((less, true));
                    }
                }
            }
            for (mut comes, back) in ways {
                (comes.back, comes.part) = (back, part(feeds));
                if comes.amps.max(comes.most) > 0.0 {
                    found.push(comes);
                }
            }
        }
        found
    }

    /// Of all that comes to it. What may come from one source, for all that is said of that, is told where the rest is no fault.
    fn worst(&self, on: &str, comes: &[Comes], amps: f64, from: &str, edge: Option<Edge>, p: Pin) -> Fact {
        let runs = match edge {
            Some(e @ Edge::Core(_)) => on_edge(self.flows, e).running_min(),
            Some(e) => on_edge(self.flows, e).surely(),
            None => at_pin(self.flows, p).surely(),
        };
        let need = breaking(comes.iter());
        let judged = comes.iter().map(|c| (c.volts, self.judge(on.into(), c, amps, from, edge, p, runs, need)));
        // At equal current show the full string voltage, which a fuse between cells must break.
        let worst = judged.min_by(|(v, a), (u, b)| if a.held == b.held && a.value == b.value && v != u { u.total_cmp(v) } else { crate::worse(a, b) });
        worst.expect("something comes to it").1
    }

    /// The nets at the live end of what draw `f` takes from source `s`.
    fn live_ends(&self, f: usize, s: usize) -> Vec<usize> {
        let feed = &self.flows.feeds[f];
        let (Some((_, on)), source) = (feed.by.iter().find(|b| b.0 == s), self.world.source(s)) else { return vec![] };
        match feed.draw {
            Draw::Load(_) | Draw::Line(_) => {
                let hot = |k: Option<usize>| k.is_some_and(|k| source.hot().contains(&source.pins[k]));
                on.iter().filter(|(_, k)| hot(*k)).map(|(p, _)| self.net.net(*p)).collect()
            }
            Draw::Ohms(_) => vec![],
        }
    }

    /// What a source gives. Said twice of the same pins it is one or the other: the least is sure, and the most may be.
    fn source(&self, s: usize) -> Gives {
        if let Some(row) = self.world.row(s) {
            // What goes through all of them is held back by the one that lets least through.
            let mut of: Vec<Gives> = row.of.iter().map(|&s| self.source(s)).collect();
            of.sort_by(|a, b| (a.most, a.amps).partial_cmp(&(b.most, b.amps)).expect("amps"));
            let amps = of.iter().map(|g| g.amps).fold(ALL, f64::min);
            let unsaid = of.iter_mut().find_map(|g| g.unsaid.take());
            let least = of.swap_remove(0);
            // A fuse between two of them helps no wire that the one before it feeds by itself. That it cannot break the volts of all is told.
            let (w, volts) = (self.world.w, row.as_one.volts.map_or(0.0, |v| v.1));
            let fails = row.of.windows(2).filter_map(|two| {
                let [from, to] = [w.sources[two[0]].pins[1], w.sources[two[1]].pins[0]].map(|p| BTreeSet::from([self.net.net(p)]));
                let (amps, by, ..) = self.flood(&[(ALL, from)], &to, volts, row.as_one.ac);
                amps.is_infinite().then_some(by)
            });
            let by: Vec<String> = [least.by].into_iter().chain(fails.flatten()).collect();
            return Gives { amps, by: format!("{}: {}", row.name(self.world), by.join("; ")), unsaid, ..least };
        }
        let w = self.world.w;
        let same = |t: &usize| {
            let (a, b) = (&w.sources[*t], &w.sources[s]);
            *t == s || self.world.gives(*t) && a.ac == b.ac && a.volts == b.volts && same_pins(&a.pins, &b.pins)
        };
        let mut of: Vec<Gives> = (0..w.sources.len()).filter(same).map(|t| self.said(t)).collect();
        of.sort_by(|a, b| b.most.total_cmp(&a.most).then(b.amps.total_cmp(&a.amps)));
        let least = of.iter().map(|g| g.amps).fold(f64::INFINITY, f64::min);
        let mut g = of.swap_remove(0);
        if least < g.amps {
            let name = w.names(&w.sources[s].pins);
            g.unsaid.get_or_insert(NotSaid { why: format!("which of the amps said of {name} it gives"), lack: lack(Whose::Maker, "which of the amps said of {} it gives", &name) });
        }
        Gives { amps: least, ..g }
    }

    /// What is said of it once.
    fn said(&self, s: usize) -> Gives {
        let w = self.world.w;
        let source = &w.sources[s];
        let name = w.names(&source.pins);
        let known = |amps: f64, by: String| Gives { amps, most: amps, by, unsaid: None, rests: None };
        let gives = crate::curve::gives(self.world, s);
        let by = gives.as_ref().and_then(|g| g.by.as_ref()).map_or(String::new(), |by| format!(" {by}"));
        if let Some(set) = w.set_of(&source.pins) {
            let most = set.peak.unwrap_or(set.amps).max(set.amps);
            let least = gives.as_ref().map_or(most, |a| a.least.min(most));
            let most = gives.as_ref().map_or(most, |a| a.most.min(most));
            let mut g = known(least, format!("{name} gives {}", amperes(least)));
            g.rests = Some(format!("(set {} {}A)", set.path, set.amps));
            if most > least {
                g.most = most;
                g.by = format!("{name} gives {} to {}{by}", if least < 0.1 { amperes(least) } else { n(least) }, amperes(most));
                g.unsaid = Some(NotSaid { why: format!("what {name} gives at its actual input voltage"), lack: lack(Whose::Design, "the voltage that feeds {}", &name) });
            }
            return g;
        }
        let least = gives.map(|g| g.least);
        let amps = least.unwrap_or(0.0).max(source.trip.map_or(0.0, |t| t / OVER));
        if let Some(most) = source.most {
            let gives = least.map_or(String::new(), |a| format!(" gives {}{by} and", amperes(a)));
            return known(amps.max(most), format!("{name}{gives} goes on feeding {} into more", amperes(most)));
        }
        let open = |by: String, why: String, figure: &str| Gives { most: ALL, unsaid: Some(NotSaid { why, lack: lack(Whose::Maker, figure, &name) }), ..known(amps, by) };
        match (least, source.trip) {
            (Some(a), Some(t)) => known(amps, format!("{name} gives {}{by} and stops by {}", amperes(a), amperes(t))),
            (None, Some(t)) => known(amps, format!("{name} stops by {}", amperes(t))),
            (Some(a), None) => open(
                format!("{name} gives {}{by}", amperes(a)),
                format!("what {name} stops at"),
                "the current {} surely cuts off at, or else the most it goes on giving into a short",
            ),
            (None, None) => open(
                format!("{name} gives all it can"),
                format!("what {name} gives or stops at"),
                "the current {} surely cuts off at, or else the most it goes on giving into a short",
            ),
        }
    }

    /// What a device lets through where it is coldest: there it holds the most.
    fn device(&self, d: usize, volts: f64, ac: bool) -> Lets {
        let w = self.world.w;
        let name = w.join_name(d);
        let How::Opens { hold, trip, volts: breaks } = &w.joins[d].how else {
            let How::Ohms(r) = w.joins[d].how else { return Lets { amps: ALL, most: ALL, says: name, unsaid: None } };
            if volts == 0.0 {
                let unsaid = NotSaid { why: format!("the volts on {name}"), lack: lack(Whose::Design, "the volts on {}", &name) };
                return Lets { amps: 0.0, most: ALL, says: format!("{name} is {} ohm", n(r)), unsaid: Some(unsaid) };
            }
            let says = format!("{name}, {} ohm, lets no more than {} through at {} V", n(r), amperes(volts / r), n(volts));
            return Lets { amps: volts / r, most: volts / r, says, unsaid: None };
        };
        let heat = self.heat.get(&d);
        let cold = heat.map_or(0.0, |h| h.cold);
        let (holds, opens) = (hold.as_ref().map(|h| h.lets(cold)), trip.as_ref().map(|t| t.lets(cold)));
        let amp = |a: &Option<ByHeat>, is: Option<(f64, f64)>| {
            let at = a.as_ref().zip(heat).filter(|(a, _)| !a.by_rating(cold, true)).map_or(String::new(), |(a, h)| a.from(cold, h));
            match is {
                Some((least, most)) if least == most => format!("{}{at}", amperes(least)),
                Some((least, most)) if most.is_infinite() => format!("{} or more{at}", amperes(least)),
                Some((least, most)) => format!("{} to {}{at}", if least < 0.1 { amperes(least) } else { n(least) }, amperes(most)),
                None => format!("nobody says what{at}"),
            }
        };
        let said = format!("{name} holds {} and opens by {}", amp(hold, holds), amp(trip, opens));
        let kind = if ac { "AC" } else { "DC" };
        let kind_specific = breaks.ac.is_some() || breaks.dc.is_some();
        let breaks = breaks.for_supply(ac);
        if breaks.is_some_and(|b| !at_most(volts, b)) {
            return Lets { amps: ALL, most: ALL, says: format!("{name} can break {} V {kind}, not {} V {kind}", n(breaks.unwrap_or(0.0)), n(volts)), unsaid: None };
        }
        let unsaid = if breaks.is_none() && kind_specific {
            let why = format!("whether {name} can break it (the maker states no {kind} breaking voltage)");
            Some(NotSaid { why, lack: lack(Whose::Maker, &format!("the {kind} voltage {{}} can break"), &name) })
        } else if hold.is_none() || trip.is_none() || breaks.is_none() {
            let figures = "the current {} holds, the one it opens by, and the voltage it can break";
            Some(NotSaid { why: format!("what {name} holds, opens by and can break"), lack: lack(Whose::Maker, figures, &name) })
        } else {
            (volts <= 0.0).then(|| NotSaid { why: format!("the volts {name} has to break"), lack: lack(Whose::Design, "the volts {} has to break", &name) })
        };
        let of = |a: Option<(f64, f64)>, over: f64| a.map_or((0.0, 0.0), |a| (a.0 / over, a.1 / over));
        let (holds_on, opened) = (of(holds, 1.0), of(opens, OVER));
        let amps = holds_on.0.max(opened.0);
        // By how cold it is there.
        let cold_unsaid = |what: &str, amount: &Option<ByHeat>, beside: &str| {
            let (a, h) = amount.as_ref().zip(heat)?;
            let at = if beside.is_empty() { a.from(cold, h) } else { String::new() };
            Some(NotSaid { why: format!("{beside}what {name} {what}{at}: {}", a.settles(h)), lack: warmth(h, cold, &format!("what {{}} {what}"), &name) })
        };
        let (most, unsaid) = match unsaid {
            Some(why) => (ALL, Some(why)),
            None if holds_on.1.is_infinite() => (ALL, cold_unsaid("holds", hold, "")),
            None if opened.1.is_infinite() => (ALL, cold_unsaid("opens by", trip, "")),
            None => {
                let most = holds_on.1.max(opened.1);
                let (what, amount) = if holds_on.1 >= opened.1 { ("holds", hold) } else { ("opens by", trip) };
                let between = format!("which of {} to {} {name} lets through, by ", amperes(amps), amperes(most));
                (most, if at_most(most, amps) { None } else { cold_unsaid(what, amount, &between) })
            }
        };
        Lets { amps, most, says: said, unsaid }
    }

    fn through(&self, from: &[(usize, BTreeSet<usize>)], to: &BTreeSet<usize>, volts: f64, ac: bool) -> Comes {
        let gives: Vec<Gives> = from.iter().map(|(s, _)| self.source(*s)).collect();
        let of = |unsaid: bool| from.iter().zip(&gives).map(|((_, hot), g)| (if unsaid { g.most } else { g.amps }, hot.clone())).collect::<Vec<_>>();
        let (amps, mut by, mut unsaid, _) = self.flood(&of(false), to, volts, ac);
        let most = self.flood(&of(true), to, volts, ac).3;
        let (mut rests, mut rated) = (BTreeSet::new(), 0.0_f64);
        // The sources that reach it: where no device holds them back they are what there is.
        for ((s, hot), g) in from.iter().zip(gives) {
            if self.flood(&[(ALL, hot.clone())], to, volts, ac).0 > 0.0 {
                rated = rated.max(self.world.source(*s).rated().unwrap_or(0.0));
                if by.is_empty() || !at_most(g.amps, 0.0) && amps > 0.0 || g.amps == 0.0 && most.is_infinite() {
                    by.insert(g.by);
                }
                unsaid.extend(g.unsaid);
                rests.extend(g.rests);
            }
        }
        Comes { amps, most, by, unsaid, rests, rated, volts, ac, device_limit: None, back: false, part: Some(1.0), times: None }
    }

    /// The most that surely flows for ever from nets, each with what it gives, to nets, through the devices between them; the
    /// devices on the way, what is not said of them, and the most that may flow for that.
    fn flood(&self, from: &[(f64, BTreeSet<usize>)], to: &BTreeSet<usize>, volts: f64, ac: bool) -> (f64, BTreeSet<String>, BTreeSet<NotSaid>, f64) {
        let w = self.world.w;
        // A device may cut a path, but cannot make one. Disconnected nets share neither current nor a device on the way.
        if !from.iter().flat_map(|(_, nets)| nets).any(|&a| to.iter().any(|&b| self.connected.same(a, b))) {
            return (0.0, BTreeSet::new(), BTreeSet::new(), 0.0);
        }
        // Beside the nets, one node for each source and one they all come from.
        let first = w.pins.len();
        let devices: Vec<(usize, usize, usize)> = self.devices.iter().map(|&d| (self.net.net(w.joins[d].a), self.net.net(w.joins[d].b), d)).filter(|e| e.0 != e.1).collect();
        let limits: Vec<_> = devices.iter().map(|&(_, _, d)| self.device(d, volts, ac)).collect();
        let mut edges: Vec<_> = devices.iter().zip(&limits).map(|(&(a, b, _), limit)| (a, b, limit.amps)).collect();
        for (k, (gives, nets)) in from.iter().enumerate() {
            edges.push((first, first + 1 + k, *gives));
            edges.extend(nets.iter().map(|&net| (first + 1 + k, net, ALL)));
        }
        let amps = flood(&edges, first, to);
        for (e, limit) in edges.iter_mut().zip(&limits) {
            e.2 = limit.most;
        }
        let most = flood(&edges, first, to);
        // On the way is what both its ends lie between; what cannot break it is told of first.
        let reach = |from: Vec<usize>, not: usize| {
            let (mut seen, mut next) = (from.iter().copied().collect::<BTreeSet<_>>(), from);
            while let Some(p) = next.pop() {
                for (i, (a, b, _)) in devices.iter().enumerate() {
                    for (x, y) in [(a, b), (b, a)] {
                        if i != not && *x == p && seen.insert(*y) {
                            next.push(*y);
                        }
                    }
                }
            }
            seen
        };
        let starts: Vec<usize> = from.iter().flat_map(|f| f.1.iter().copied()).collect();
        let on = |i: usize| {
            let (a, b, _) = devices[i];
            let (near, far) = (reach(starts.clone(), i), reach(to.iter().copied().collect(), i));
            (near.contains(&a) && far.contains(&b)) || (near.contains(&b) && far.contains(&a))
        };
        let told: Vec<_> = if starts.iter().any(|s| to.contains(s)) { vec![] } else { limits.into_iter().enumerate().filter_map(|(i, d)| on(i).then_some(d)).collect() };
        (amps, told.iter().map(|t| t.says.clone()).collect(), told.into_iter().filter_map(|t| t.unsaid).collect(), most)
    }

    #[allow(clippy::too_many_arguments)]
    fn judge(&self, on: String, comes: &Comes, amps: f64, from: &str, edge: Option<Edge>, p: Pin, carries: f64, need: Option<crate::Figure>) -> Fact {
        // Use the phase current, but look for a fuse at the terminal itself.
        let output = matches!(edge, Some(Edge::Source(..)));
        let edge = edge.filter(|_| !output);
        let by = comes.by.iter().cloned().collect::<Vec<_>>().join("; ");
        let part = comes.part.unwrap_or(0.0);
        let most = if comes.most.is_infinite() { ALL } else { comes.most * comes.part.unwrap_or(1.0) };
        let here = if comes.part.is_none() {
            ", of which any share may go this way".into()
        } else if comes.part == Some(1.0) || comes.amps.is_infinite() || comes.amps == 0.0 {
            String::new()
        } else {
            format!(", of which {} go this way beside another", amperes(comes.amps * part))
        };
        let good = format!("{}: {from}", amperes(amps));
        let says = format!("{ONCE}: {by}{here}, and it is good for {good}");
        let figures = |space: &str, ac: &str, dc: &str, and: &str| {
            need.map(|f| [f.ac.map(|v| format!("{}{space}V {ac}", n(v))), f.dc.map(|v| format!("{}{space}V {dc}", n(v)))].into_iter().flatten().collect::<Vec<_>>().join(and))
        };
        let volts = figures(" ", "AC", "DC", " and ").unwrap_or_else(|| "the supply voltage, which nobody states".into());
        let least = |a: f64| if a < 0.1 { a } else { (a * 100.0 + 1e-6).floor() / 100.0 };
        // A suggested fuse ceiling must not round up, even below a hundredth of an amp.
        let ceiling = |a| {
            let (value, unit) = crate::amp_units(least(a));
            format!("{value} {unit}")
        };
        let at = if comes.back { "in the live side of what returns by it" } else { "at its start" };
        // (What goes through several times has to be so much less.)
        let each = amps / comes.times.unwrap_or(1.0);
        let fuse = format!("a fuse {at} that holds {} or less, opens by {} and can break {volts}", ceiling(each), ceiling(OVER * each));
        // Else what carries all that comes; or, of a board that holds an output back by itself, that it says so.
        // What it carries already is proven, whoever does not say what there is.
        let over = !at_most(carries, amps) && !at_most(most, amps);
        let much = (comes.amps * part * comes.times.unwrap_or(1.0)).max(if over { carries } else { 0.0 });
        // (Of ways side by side a thicker one takes more: no size is told there.)
        let thick = match edge.filter(|_| much.is_finite() && comes.part == Some(1.0)) {
            Some(Edge::Core(i)) => thick_enough(self.world, self.flows, i, much).map(|size| format!("a wire of {size}, which carries {} there", amperes(much))),
            None if edge.is_none() && much.is_finite() => Some(format!("a contact good for {}", amperes(much))),
            _ => None,
        };
        // (No supply that is made to give more is one that lets no more through.)
        let gives = at_most(comes.rated, each).then(|| format!("(most {}A) on what it gives", least(each)));
        let on_way = |h: Pin| self.world.copper.way(h, p).is_some_and(|way| way.iter().any(|e| matches!(e, Edge::Join(_))));
        let joins = comes.back || self.world.hot().any(|(_, h)| on_way(h));
        let joins = figures("", "ac", "dc", " ").filter(|_| joins).map(|v| format!("(opens (hold {}A) (trip {}A) {v}) on what it joins", least(each), least(OVER * each)));
        let limit = [gives, joins].into_iter().flatten().collect::<Vec<_>>().join(", ");
        let limit = (!limit.is_empty()).then(|| format!("or, if what feeds it lets no more through by itself, let that part say so: {limit}"));
        // What has to pass, and be held by a fuse that opens in time.
        let runs = edge.and_then(|e| on_edge(self.flows, e).known()).map_or(0.0, |(run, _)| run);
        let idle = edge.map_or(0.0, |e| crate::idle::on_edge(self.world, self.flows, e));
        let resets = if !at_most(idle, runs) {
            let warning = if RESETS * runs > OVER * amps { "no resettable fuse does both here at the running current, " } else { "" };
            Some(format!("({warning}{})", crate::idle::before_sizing(idle)))
        } else if RESETS * runs > OVER * amps {
            let blade = if BLADE * runs <= OVER * amps { format!(", so take one that melts: a blade fuse opens by {} times what it says", n(BLADE)) } else { String::new() };
            Some(format!(
                "(no resettable fuse does both here: one that holds the {} that run opens only at about {}{blade}, or a thicker wire)",
                amperes(runs),
                amperes(RESETS * runs)
            ))
        } else {
            None
        };
        let fuse = [Some(fuse), resets].into_iter().flatten().collect::<Vec<_>>().join(" ");
        let ways = [Some(fuse.clone()), thick.map(|t| format!("or {t}")), limit].into_iter().flatten().collect::<Vec<_>>().join("; ");
        let split = comes.part.is_none().then_some("how what comes divides between ways side by side");
        let open = comes.unsaid.iter().map(|o| &*o.why).chain(split).collect::<Vec<_>>().join("; ");
        // What it has in common with all that is behind the same limit.
        let mut limit = by.clone();
        let after = if comes.times.is_none() { self.after(edge, p, Some((amps, comes.volts, comes.ac))) } else { None };
        let enough = !over && (comes.part.is_none() || at_most(comes.amps * part, amps));
        // Several contacts may have independent supplies. There need not be a common place to install a fuse.
        let suggest = |f, edit| if comes.times.is_some() { f } else { change(f, edit) };
        let mut f = if enough && (at_most(most, amps) || open.is_empty()) {
            fact("protected", on, NO_FAULT, says)
        } else if let Some((d, far)) = after {
            let name = self.world.w.join_name(d);
            let lets = self.device(d, comes.volts, comes.ac);
            if let Some(why) = lets.unsaid.filter(|_| lets.most.is_infinite()) {
                lacking("protected", on, [why.lack], format!("{says}. Nobody says {}", why.why))
            } else if let Some(mm) = far {
                let mut f = fact("protected", on, NO_FAULT, format!("{says}. {name}, {} mm further on, stops an overload, but not a short before it", n(mm)));
                f.left_out.push(before_the_fuse(mm));
                f
            } else {
                let after = format!(". {name} further on stops an overload, and how far on it is is not known: a wire on the way says no length");
                limit += &after;
                lacking("protected", on, [lack(Whose::Design, WAY, &name)], says + &after)
            }
        } else if enough {
            // (A pack without a fuse gives far more into a short than it is made for.)
            let burns = match comes.device_limit {
                Some(limit) if !at_most(limit, each) => ". Even if it can break the voltage, the protection allows more than this carries",
                Some(_) => "",
                None if comes.amps == 0.0 && most.is_infinite() => ", and with no fuse on the way a short behind it may burn it",
                None => "",
            };
            let open = format!(". Nobody says {open}{burns}");
            limit += &open;
            let split = split.map(|_| lack(Whose::Design, "how what comes to {} divides between the ways side by side", &on));
            suggest(lacking("protected", on, comes.unsaid.iter().map(|o| o.lack.clone()).chain(split), says + &open), format!("say it, or put {fuse}"))
        } else if !at_most(carries, amps) {
            suggest(fact("protected", on, Verdict::No, format!("it carries more than it is good for as it runs, and {says}")), ways)
        } else if output {
            // The continuous output proves a lower bound, not a ceiling.
            return lacking(
                "protected",
                &*on,
                [lack(Whose::Maker, crate::current::CONTACT, &on)],
                format!("{ONCE}: {by}{here}. Nothing says whether this terminal bears more than {}", amperes(amps)),
            );
        } else {
            let bears = edge.and_then(|e| if let Edge::Core(i) = e { crate::copper::withstands(&self.world.w.cores[i]) } else { None });
            let bears = bears.map_or(String::new(), |a2s| format!(" (it bears {} A2s, IEC 60364-4-43, 434.5.2 with k 100)", n(a2s)));
            let asks =
                format!("say what cuts a dead short on it and in how long{bears}, and that nothing on it can draw over {} when it fails; or settle it by {ways}", amperes(amps));
            suggest(fact("protected", on, HANGS, format!("{UNLESS}: {says}")), asks)
        };
        if f.held == Some(NO_FAULT) {
            match comes.part {
                Some(1.0) => {}
                Some(_) => f.left_out.push("the same with the way beside it gone".into()),
                None => f.left_out.push("how what comes divides between ways side by side: nothing says".into()),
            }
            f.left_out.push("whether what opens breaks a dead short in time (IEC 60364-4-43, 434.5)".into());
        }
        (f.used, f.terms) = (vec![About { what: limit, on: good }], vec![("limit".into(), amps)]);
        // (Where nothing is sure to come, what may.)
        let value = if comes.amps == 0.0 { Some(most).filter(|m| m.is_finite()) } else { Some(comes.amps * comes.part.unwrap_or(1.0)) };
        (f.value, f.unit) = (value, "A".into());
        f.notes.extend((!comes.rests.is_empty()).then(|| format!("it rests on {}", comes.rests.iter().cloned().collect::<Vec<_>>().join(", "))));
        f
    }

    /// The fuse that all a wire or a contact carries goes through, whatever fails, near enough to stop an overload; and how far on it is. One
    /// side of it, with itself out, then goes nowhere but into that fuse: no load, no source, no other device, no pin left bare and no wire to nowhere or side by side with another.
    fn after(&self, edge: Option<Edge>, p: Pin, rating: Option<(f64, f64, bool)>) -> Option<(usize, Option<f64>)> {
        let w = self.world.w;
        let ends = |e: Edge| match e {
            Edge::Core(i) => w.cores[i].ends,
            Edge::Join(j) => [Some(w.joins[j].a), Some(w.joins[j].b)],
            Edge::Source(..) => [None, None],
        };
        // What goes on from a pin outside its own part.
        let outside = |e: Edge| !matches!(ends(e), [Some(a), Some(b)] if matches!(e, Edge::Join(_)) && w.pins[a].part == w.pins[b].part);
        let own = edge.map_or(Some(0.0), |e| if let Edge::Core(i) = e { w.cores[i].length_mm } else { Some(0.0) });
        let sides: Vec<(Pin, Copper)> = match edge {
            Some(e) => {
                let rest = self.net.without(&|x| x == e, &|_| false);
                let [Some(a), Some(b)] = ends(e) else { return None };
                if rest.same(a, b) {
                    return None;
                }
                vec![(a, rest.clone()), (b, rest)]
            }
            None => {
                // What meets at a contact: what is on it, and its own part; or a wire, and the contact it is pushed on to.
                let inside = self.net.edges(p).any(|x| !outside(x));
                let on_it = |x: Edge| if inside { outside(x) } else { matches!(x, Edge::Core(_)) };
                [true, false].map(|out| (p, self.net.without(&|x| ends(x).contains(&Some(p)) && on_it(x) == out, &|_| false))).into()
            }
        };
        sides.into_iter().find_map(|(from, rest)| {
            let on = |q: Pin| rest.same(from, q);
            let mut into = self.devices.iter().copied().filter(|&d| on(w.joins[d].a) || on(w.joins[d].b));
            let (d, None) = (into.next()?, into.next()) else { return None };
            let at = [w.joins[d].a, w.joins[d].b].into_iter().filter(|&q| on(q)).collect::<Vec<_>>();
            let How::Opens { hold, trip, volts: figure } = &w.joins[d].how else { return None };
            if at.len() != 1 {
                return None;
            }
            if rating.is_some_and(|(amps, volts, ac)| {
                let Lets { amps: surely, most, .. } = self.device(d, volts, ac);
                let lets = if most.is_finite() { most } else { surely };
                let unsaid = most.is_infinite() && (figure.for_supply(ac).is_some() || figure.for_supply(!ac).is_none());
                hold.is_none() || trip.is_none() || unsaid || !at_most(lets, amps)
            }) {
                return None;
            }
            let ends_there = w.sources.iter().chain(&w.chargers).flat_map(|s| &s.pins).chain(w.loads.iter().chain(&w.cells).flat_map(|l| &l.pins));
            let mut others = ends_there.chain(w.unknown_polarity.iter().flatten()).copied().chain(self.net.ohms.iter().flat_map(|o| [o.0, o.1]));
            // A pin with nothing on it, or a wire's end that goes on nowhere: what is there is not said.
            let bare = |q: Pin| q != at[0] && (!self.net.edges(q).any(outside) || self.net.edges(q).count() < 2);
            if others.any(on) || rest.with(from).any(bare) {
                return None;
            }
            // A wire that ends in the air leaves it too; and of two wires side by side nothing says which is the way.
            let stray = |(i, c): (usize, &Core)| match c.ends {
                [Some(a), Some(b)] => on(a) && rest.without(&|x| x == Edge::Core(i), &|_| false).same(a, b),
                [a, b] => a.or(b).is_some_and(on),
            };
            if w.cores.iter().enumerate().any(|c| Some(Edge::Core(c.0)) != edge && stray(c)) {
                return None;
            }
            let way = rest.way(from, at[0])?;
            let mm = way.iter().filter_map(|&e| if let Edge::Core(c) = e { Some(w.cores[c].length_mm) } else { None }).chain([own]).sum::<Option<f64>>();
            (rating.is_none() || mm.is_none_or(|mm| mm <= NEAR_MM)).then_some((d, mm))
        })
    }
}

fn before_the_fuse(mm: f64) -> String {
    format!("a short in the {} mm before the fuse: IEC 60204-1, 7.2.8 allows them where that is made unlikely", n(mm))
}

/// One finding of each limit: all that one fuse or one supply lets burn is one thing to mend, and is told once with what it is behind it.
pub fn by_limit(facts: Vec<Fact>) -> Vec<Fact> {
    // Alike are those with one verdict, for one reason, behind one limit.
    let alike = |f: &Fact| {
        if f.held == Some(NOT_SAID)
            && let Some(wire) = f.used.first().filter(|u| matches!(u.what.as_str(), "contact wire" | "supply range"))
        {
            return Some((wire.what.clone(), wire.on.clone()));
        }
        if let Some(heat) = f.used.first().filter(|u| u.what == "heating") {
            return Some((heat.what.clone(), heat.on.clone()));
        }
        let told = f.held == Some(Verdict::No) || f.held == Some(HANGS) || f.held == Some(NOT_SAID);
        let limit = f.used.first().filter(|_| told && f.about.what == "protected")?;
        Some((format!("{:?} {}", f.held, f.notes[0].split(ONCE).next().unwrap_or_default()), limit.what.clone()))
    };
    let mut groups: BTreeMap<(String, String), Vec<Fact>> = BTreeMap::new();
    for f in &facts {
        if let Some(key) = alike(f) {
            groups.entry(key).or_default().push(f.clone());
        }
    }
    let mut all = vec![];
    for mut f in facts {
        // (They are told where the first of them is.)
        match alike(&f).map(|key| groups.remove(&key)) {
            Some(Some(of)) if of.len() > 1 => {
                let safety_critical = of.iter().any(|f| f.safety_critical);
                all.push(Fact { safety_critical, ..one(of) });
            }
            None | Some(Some(_)) => {
                f.used.clear();
                all.push(f);
            }
            Some(None) => {}
        }
    }
    // The least margin first: what a thing is good for against what can come to it.
    let hangs = |f: &Fact| f.about.what == "protected" && f.held == Some(HANGS) && !f.terms.is_empty();
    let margin = |f: &Fact| f.terms[0].1 / f.value.unwrap_or(ALL);
    let (at, mut of): (Vec<usize>, Vec<Fact>) = all.iter().enumerate().filter(|(_, f)| hangs(f)).map(|(i, f)| (i, f.clone())).unzip();
    of.sort_by(|a, b| margin(a).total_cmp(&margin(b)));
    at.into_iter().zip(of).for_each(|(i, f)| all[i] = f);
    all
}

/// Those behind one limit, as one: the thinnest says what to change.
fn one(mut of: Vec<Fact>) -> Fact {
    if of[0].used[0].what == "contact wire" {
        let key = &of[0].used[0].on;
        let contacts = of.iter().map(|f| f.about.on.as_str()).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>();
        let most = of.iter().try_fold(0_f64, |a, f| Some(a.max(f.value?)));
        let draw = most.map_or_else(|| "the maximum draw is unknown".into(), |a| format!("at most {} on any one contact", amperes(a)));
        let mut answer = lacking("current", key, of[0].lacks.clone(), format!("{key}, {draw}. Check the current rating and overload protection for this wire size"));
        answer.notes.push(contacts.join(", "));
        return answer;
    }
    if of[0].used[0].what == "supply range" {
        let supply = &of[0].used[0].on;
        let mut ratings = BTreeMap::<_, BTreeSet<_>>::new();
        for f in &of {
            ratings.entry(&f.used[1].on).or_default().insert(f.about.on.as_str());
        }
        let mut f = lacking(
            "current",
            format!("contacts on {supply}"),
            [lack(Whose::Maker, "the contact ratings across the full range of {}", supply)],
            format!("Which contacts cover the full range of {supply}? Check their current and overload protection."),
        );
        for (rating, names) in ratings {
            f.notes.push(format!("Rated {rating}: {}", names.into_iter().collect::<Vec<_>>().join(", ")));
        }
        return f;
    }
    // The same missing fact about a jacket or hold affects both current and protection.
    if of[0].used[0].what == "heating" {
        of.sort_by(crate::worse);
        let mut first = of.remove(0);
        first.used.clear();
        for other in of {
            first.notes.push(format!("{}: {}", other.about, other.notes[0]));
            first.left_out.extend(other.left_out);
        }
        return first;
    }
    of.sort_by(|a, b| a.terms[0].1.total_cmp(&b.terms[0].1).then_with(|| a.about.on.cmp(&b.about.on)));
    let mut f = of[0].clone();
    let start = f.notes[0].split(ONCE).next().unwrap_or_default();
    let these = format!("{} wires and contacts, the least of them good for {}", of.len(), f.used[0].on);
    let says = if f.held == Some(NOT_SAID) { format!("Behind that are {these}") } else { format!("That does not protect {these}") };
    f.notes[0] = format!("{start}{ONCE}: {}. {says}", f.used[0].what);
    let mut by: Vec<(String, Vec<String>)> = vec![];
    for g in &of {
        match by.iter_mut().find(|b| b.0 == g.used[0].on) {
            Some((_, on)) => on.push(g.about.on.clone()),
            None => by.push((g.used[0].on.clone(), vec![g.about.on.clone()])),
        }
    }
    let lists: Vec<String> = by.into_iter().map(|(good, on)| format!("good for {good}: {}", on.join(", "))).collect();
    of.iter().skip(1).for_each(|g| also(&mut f.lacks, g.lacks.clone()));
    f.notes.splice(1..1, lists);
    f.about.on = format!("{} and {} more", f.about.on, of.len() - 1);
    f.used.clear();
    f
}

/// The most that flows from a node to nodes through edges that let so much through either way (Edmonds and Karp).
fn flood(edges: &[(usize, usize, f64)], from: usize, to: &BTreeSet<usize>) -> f64 {
    let mut flows = vec![0.0; edges.len()];
    let mut all = 0.0;
    loop {
        // Each node reached: the edge to it, whether it is walked forth, and what still fits through.
        let mut seen: BTreeMap<usize, (usize, bool, f64)> = BTreeMap::from([(from, (usize::MAX, true, ALL))]);
        let mut next = VecDeque::from([from]);
        let mut end = None;
        while let Some(p) = next.pop_front() {
            if to.contains(&p) {
                end = Some(p);
                break;
            }
            for (i, e) in edges.iter().enumerate() {
                for (a, b, forth) in [(e.0, e.1, true), (e.1, e.0, false)] {
                    let left = if forth { e.2 - flows[i] } else { e.2 + flows[i] };
                    if a == p && !seen.contains_key(&b) && left > 1e-9 {
                        seen.insert(b, (i, forth, seen[&p].2.min(left)));
                        next.push_back(b);
                    }
                }
            }
        }
        let Some(mut p) = end else { return all };
        let more = seen[&p].2;
        if more.is_infinite() {
            return ALL;
        }
        while seen[&p].0 != usize::MAX {
            let (i, forth, _) = seen[&p];
            flows[i] += if forth { more } else { -more };
            p = if forth { edges[i].0 } else { edges[i].1 };
        }
        all += more;
    }
}
