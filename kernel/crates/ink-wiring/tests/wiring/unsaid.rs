//! What nobody said, against every way of saying it: random machines whose contacts turn on inputs of no known level and on relays. What is
//! a fault with the levels left out is one with each set of them said.
use crate::build::*;
use crate::machines::Dice;
use ink_claims::Verdict;
use ink_wiring::*;
use std::collections::BTreeSet;

const INPUTS: usize = 5;

/// `turns`: with a selector too, that contacts turn on.
fn machine(dice: &mut Dice, turns: bool) -> Bench {
    let mut b = Bench::default();
    let nodes: Vec<String> = (0..4 + dice.roll(3)).map(|k| k.to_string()).collect();
    b.port("t", "", &nodes.join(" "));
    let mut wires: Vec<(String, String)> = vec![];
    // The first terminal is mostly where everything returns.
    let node = |dice: &mut Dice, back: bool| if back && dice.roll(8) > 0 { "t/0".to_string() } else { format!("t/{}", dice.roll(nodes.len())) };
    for k in 0..1 + dice.roll(3) {
        let name = format!("s{k}");
        b.port(&name, "out", "+ -");
        b.gives(&format!("{name}/out/+ -"), dice.one(&[24.0, 24.0, 5.0]), dice.one(&[2.0, 10.0]));
        wires.extend([(format!("{name}/out/+"), node(dice, false)), (format!("{name}/out/-"), node(dice, true))]);
    }
    let relays = dice.roll(3);
    for k in 0..2 + dice.roll(3) + relays {
        let name = if k < relays { format!("k{k}") } else { format!("m{k}") };
        b.port(&name, "in", "+ -");
        let volts = if k < relays { 24.0 } else { dice.one(&[24.0, 24.0, 5.0]) };
        b.takes(&format!("{name}/in/+ -"), Some(Volts::of(volts)), Some(dice.one(&[0.1, 1.0, 3.0]))).either_way = dice.roll(2) == 0;
        wires.extend([(format!("{name}/in/+"), node(dice, false)), (format!("{name}/in/-"), node(dice, true))]);
    }
    for k in 0..INPUTS {
        b.port("logic", &format!("in{k}"), "");
        b.signal(&format!("logic/in{k}"), Way::In);
    }
    if turns {
        b.states("sel", &["one", "two", "three"]);
    }
    let condition = |b: &Bench, dice: &mut Dice| match dice.roll(if relays > 0 { 6 } else { 4 }) {
        _ if turns && dice.roll(2) == 0 => Condition::State { part: "sel".into(), state: ["one", "two", "three"][dice.roll(3)].into() },
        k @ 0..4 => {
            let p = b.pin(&format!("logic/in{}", dice.roll(INPUTS)));
            if k % 2 == 0 { Condition::High(p) } else { Condition::Low(p) }
        }
        k => {
            let coil = b.pins(&format!("k{}/in/+ -", dice.roll(relays)));
            if k == 4 { Condition::Powered(coil) } else { Condition::Unpowered(coil) }
        }
    };
    for k in 0..3 + dice.roll(4) {
        let name = format!("c{k}");
        b.port(&name, "", "1 2");
        let when = (0..1 + dice.roll(2)).map(|_| condition(&b, dice)).collect();
        let how = if dice.roll(8) == 0 { How::Ohms(1000.0) } else { How::Copper };
        b.join(&format!("{name}/1"), &format!("{name}/2"), how, when);
        wires.extend([(format!("{name}/1"), node(dice, false)), (format!("{name}/2"), node(dice, false))]);
    }
    for (i, (from, to)) in wires.iter().enumerate() {
        b.wire(&format!("w{i}"), from, to, &awg(dice.one(&[14, 20, 28]), 200.0));
    }
    b
}

#[test]
fn a_fault_with_less_said_is_one_whatever_is_said() {
    let env = |name: &str, or: u64| std::env::var(name).map_or(or, |s| s.parse().unwrap());
    let mut dice = Dice(env("SEED", 31));
    let (mut sure, mut hang, mut could) = (0, 0, 0);
    for round in 0..env("MACHINES", 40) {
        let b = machine(&mut dice, false);
        let said = b.check();
        let nos: BTreeSet<String> = said.nos().into_iter().collect();
        let each: Vec<BTreeSet<String>> = (0..1 << INPUTS)
            .map(|k: usize| {
                let mut b = Bench { w: b.w.clone() };
                b.w.signals.iter_mut().enumerate().for_each(|(i, s)| s.undriven = Some(if k >> i & 1 == 1 { Level::High } else { Level::Low }));
                b.check().nos().into_iter().collect()
            })
            .collect();
        for (k, there) in each.iter().enumerate() {
            let not: Vec<&String> = nos.difference(there).collect();
            let wires = || b.w.cores.iter().map(|c| format!("{} {}", c.wire, c.ends.map(|e| &*b.w.pins[e.unwrap()].name).join(" - "))).collect::<Vec<_>>().join("\n");
            let joins = || b.w.joins.iter().map(|j| format!("{} {:?} {:?}", b.w.pins[j.a].name, j.how, j.when)).collect::<Vec<_>>().join("\n");
            let show_it = || said.0.iter().filter(|f| f.about.to_string() == **not[0]).map(show).collect::<String>();
            assert!(not.is_empty(), "machine {round}, inputs {k:05b}: {not:?} is none there\n{}\n{}\n{}", show_it(), wires(), joins());
        }
        let hangs: BTreeSet<String> = said.0.iter().filter(|f| f.held == Some(HANGS)).map(|f| f.about.to_string()).collect();
        let always: BTreeSet<String> = each.iter().skip(1).fold(each[0].clone(), |all, one| all.intersection(one).cloned().collect());
        (sure, hang, could) = (sure + nos.len(), hang + hangs.len(), could + always.len());
    }
    println!("faults told as sure {sure}, of {could} that are there in every setting; told as hanging on what is not said {hang}");
    assert!(sure > 0 && hang > 0);
}

/// A relay `k` that an input lets in while it is low, by a start button or by nothing but its own contact, and that then holds itself; and a
/// lamp for `volts` that lights with the button, and with the relay's contact `of`.
fn relay(level: Option<Level>, button: bool, volts: f64, of: fn(&[usize]) -> Condition) -> Bench {
    let mut b = Bench::default();
    b.port("psu", "out", "+ -");
    b.gives("psu/out/+ -", 24.0, 3.0);
    for (load, volts, amps) in [("k", 24.0, 0.05), ("lamp", volts, 0.1)] {
        b.port(load, "in", "+ -");
        b.takes(&format!("{load}/in/+ -"), Some(Volts::of(volts)), Some(amps));
        b.wire(&format!("{load}-"), &format!("{load}/in/-"), "psu/out/-", &awg(18, 100.0));
    }
    b.port("gate", "in", "");
    b.signal("gate/in", Way::In).undriven = level;
    b.states("start", &["free", "pressed"]);
    let (low, coil) = (Condition::Low(b.pin("gate/in")), b.pins("k/in/+ -"));
    let pressed = || Condition::State { part: "start".into(), state: "pressed".into() };
    let contacts = [
        ("gate", low, "k/in/+", !button),
        ("start", pressed(), "k/in/+", button),
        ("hold", powered(&coil), "k/in/+", true),
        ("both", pressed(), "lamp/in/+", button),
        ("main", of(&coil), "lamp/in/+", true),
    ];
    for (name, when, to, _) in contacts.into_iter().filter(|c| c.0 == "gate" || c.3) {
        b.port(name, "c", "a b");
        b.join(&format!("{name}/c/a"), &format!("{name}/c/b"), How::Copper, vec![when]);
        // The gate stands before the button, or before the relay's own contact.
        let from = if name == "start" || name == "hold" && !button { "gate/c/b" } else { "psu/out/+" };
        b.wire(&format!("{name} a"), from, &format!("{name}/c/a"), &awg(18, 100.0));
        if name != "gate" {
            b.wire(&format!("{name} b"), &format!("{name}/c/b"), to, &awg(18, 100.0));
        }
    }
    b
}

/// What let a relay in counts after it is gone: the machine is run from its start with each level, and not from where it came to rest.
#[test]
fn a_relay_holds_what_an_input_let_in() {
    let low_high_unsaid = [Some(Level::Low), Some(Level::High), None];
    for (level, held) in low_high_unsaid.into_iter().zip([Verdict::No, NO_FAULT, HANGS]) {
        let lit = relay(level, true, 24.0, powered);
        lit.check().clean();
        is(&unpowered(&lit.w, "lamp", &state("start", "free")), held, "");
    }
    // By its own contact alone it never comes in, whatever the input does, and the lamp is always on 24 V.
    for level in low_high_unsaid {
        relay(level, false, 5.0, |coil| Condition::Unpowered(coil.to_vec())).check().no("power", "lamp/in/(+ -)", "24 V");
    }
}

/// 24 V or 5 V on a lamp for 5 V, by which way an input of no known level goes: told whichever of the two the machine starts with.
#[test]
fn a_fault_of_the_other_way_is_told_too() {
    for (high, many) in [(true, 1), (false, 1), (true, 30), (false, 30)] {
        let mut b = Bench::default();
        b.port("mux", "c", "a b out");
        for k in 0..many {
            b.port("mux", &format!("in{k}"), "");
            b.signal(&format!("mux/in{k}"), Way::In);
            b.port("mux", &format!("spare{k}"), "a b");
            let other = Condition::High(b.pin(&format!("mux/in{k}")));
            b.join(&format!("mux/spare{k}/a"), &format!("mux/spare{k}/b"), How::Copper, vec![other]);
        }
        let (en, sides) = (b.pin("mux/in0"), if high { [("small", 5.0), ("big", 24.0)] } else { [("big", 24.0), ("small", 5.0)] });
        for ((name, volts), (tap, when)) in sides.into_iter().zip([("a", Condition::Low(en)), ("b", Condition::High(en))]) {
            b.port(name, "out", "+ -");
            b.gives(&format!("{name}/out/+ -"), volts, 2.0);
            b.join(&format!("mux/c/{tap}"), "mux/c/out", How::Copper, vec![when]);
            b.wire(name, &format!("{name}/out/+"), &format!("mux/c/{tap}"), &awg(18, 100.0));
        }
        b.port("lamp", "in", "+ -");
        b.takes("lamp/in/+ -", Some(Volts::of(5.0)), Some(0.1));
        b.wire("hot", "mux/c/out", "lamp/in/+", &awg(18, 100.0));
        b.wire("home", "lamp/in/-", "big/out/-", &awg(18, 100.0));
        b.wire("bond", "small/out/-", "big/out/-", &awg(18, 100.0));
        let said = b.check();
        is(said.of("power", "lamp/in/(+ -)"), HANGS, "24 V");
        assert!(said.nos().is_empty(), "{:?}", said.nos());
    }
}

/// A coil that a selector feeds, in one place straight and in the other through a resistor, by a supply that nobody says the volts of; and a way
/// across another supply that is open wherever the coil does as the selector says. Whoever takes the coil to be always in or always out finds a
/// short; it may follow, and then there is none. Where the way is closed whatever the coil does there is one.
#[test]
fn what_is_not_said_may_differ_from_state_to_state() {
    for (volts, always, held) in [(Some(24.0), false, NO_FAULT), (None, false, HANGS), (Some(24.0), true, Verdict::No), (None, true, Verdict::No)] {
        let mut b = Bench::default();
        for psu in ["ctl", "test"] {
            b.port(psu, "out", "+ -");
            b.gives(&format!("{psu}/out/+ -"), 24.0, 4.0).trip = Some(5.0);
        }
        b.w.sources[0].volts = volts.map(Volts::of);
        b.states("s", &["run", "park"]);
        b.port("s", "c", "com out x y z");
        b.port("k", "in", "+ -");
        b.takes("k/in/+ -", Some(Volts::of(24.0)), Some(0.1));
        let coil = b.pins("k/in/+ -");
        let at = |state: &str| Condition::State { part: "s".into(), state: state.into() };
        b.join("s/c/com", "s/c/out", How::Copper, vec![at("run")]);
        b.join("s/c/com", "s/c/out", How::Ohms(10000.0), vec![]);
        b.join("s/c/x", "s/c/y", How::Copper, vec![at("run"), Condition::Unpowered(coil.clone())]);
        b.join("s/c/x", "s/c/y", How::Copper, vec![at("park"), powered(&coil)]);
        if always {
            b.join("s/c/x", "s/c/y", How::Copper, vec![at("park"), Condition::Unpowered(coil)]);
        }
        for (name, from, to) in
            [("hot", "ctl/out/+", "s/c/com"), ("drive", "s/c/out", "k/in/+"), ("n", "k/in/-", "ctl/out/-"), ("p", "test/out/+", "s/c/x"), ("back", "s/c/y", "test/out/-")]
        {
            b.wire(name, from, to, &awg(16, 200.0));
        }
        is(b.check().of("power", "test/out/(+ -)"), held, if held == NO_FAULT { "" } else { "a short" });
    }
}

/// Random machines of relays that inputs, each other and a selector feed, all of it said; and then without the volts of a supply, those of a
/// relay, or the level of an input: nothing is a fault that was none.
#[test]
fn a_relay_of_which_less_is_said() {
    let env = |name: &str, or: u64| std::env::var(name).map_or(or, |s| s.parse().unwrap());
    let mut dice = Dice(env("SEED", 41));
    let (mut had, mut kept, mut more) = (0, 0, vec![]);
    for round in 0..env("MACHINES", 40) {
        let mut b = machine(&mut dice, true);
        for s in &mut b.w.signals {
            s.undriven = Some(if dice.roll(2) == 0 { Level::High } else { Level::Low });
        }
        let nos = |w: &Wiring| check(w).into_iter().filter(|f| f.held == Some(Verdict::No)).map(|f| f.about.to_string()).collect::<BTreeSet<_>>();
        let was = nos(&b.w);
        let mut less: Vec<(String, Wiring)> = vec![];
        for i in 0..b.w.sources.len() {
            let mut w = b.w.clone();
            w.sources[i].volts = None;
            less.push((format!("volts of supply {i}"), w));
        }
        for i in (0..b.w.loads.len()).filter(|&i| b.w.pins[b.w.loads[i].pins[0]].part.starts_with('k')) {
            let mut w = b.w.clone();
            w.loads[i].volts = None;
            less.push((format!("volts of relay {i}"), w));
        }
        for i in 0..b.w.signals.len() {
            let mut w = b.w.clone();
            w.signals[i].undriven = None;
            less.push((format!("level of input {i}"), w));
        }
        for (what, w) in less {
            let is = nos(&w);
            (had, kept) = (had + was.len(), kept + is.len());
            more.extend(is.difference(&was).map(|on| format!("machine {round} without the {what}: {on}")));
        }
    }
    println!("of {had} faults {kept} are left with less said");
    assert!(more.is_empty(), "{} more, such as {}", more.len(), more[..more.len().min(12)].join("; "));
}
