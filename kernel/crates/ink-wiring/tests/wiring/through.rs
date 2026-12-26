//! What comes to a load by way of others, in a state where no source feeds it.
use crate::build::*;
use ink_wiring::*;

fn supply(b: &mut Bench, name: &str, volts: f64) {
    b.port(name, "out", "+ -");
    b.gives(&format!("{name}/out/+ -"), volts, 5.0).trip = Some(6.0);
}

fn lamp(b: &mut Bench, name: &str, volts: f64, amps: f64) {
    b.port(name, "in", "+ -");
    b.takes(&format!("{name}/in/+ -"), Some(Volts::of(volts)), Some(amps));
    b.limit(&format!("{name}/in"), 20.0);
}

fn plug(b: &mut Bench, name: &str) {
    b.port(name, "k", "a b");
    b.limit(&format!("{name}/k"), 20.0);
    b.states(name, &["in", "out"]);
    b.join(&format!("{name}/k/a"), &format!("{name}/k/b"), How::Copper, vec![Condition::State { part: name.into(), state: "in".into() }]);
}

fn wires(b: &mut Bench, all: &[(&str, &str)]) {
    all.iter().enumerate().for_each(|(i, (from, to))| b.wire(&format!("w{i}"), from, to, &awg(12, 200.0)));
}

/// +12 V and -12 V, a lamp on each, their middle by a plug: with that out the small lamp has nearly all of the 24 V.
fn middle(big: f64, small: f64) -> Said {
    let mut b = Bench::default();
    supply(&mut b, "up", 12.0);
    supply(&mut b, "down", 12.0);
    lamp(&mut b, "big", 12.0, big);
    lamp(&mut b, "small", 12.0, small);
    plug(&mut b, "plug");
    let all = [("up/out/+", "big/in/+"), ("big/in/-", "plug/k/a"), ("small/in/+", "plug/k/a"), ("small/in/-", "down/out/-"), ("plug/k/b", "up/out/-"), ("up/out/-", "down/out/+")];
    wires(&mut b, &all);
    b.check()
}

#[test]
fn a_middle_that_is_pulled() {
    let said = middle(1.0, 0.1);
    said.unless("power", "small/in/(+ -)", "gets about 21.8 V, up to 24 V if it draws less than stated. It takes 12 V");
    said.unless("power", "small/in/(+ -)", "small/in/+ reaches up/out/+ only through big; small/in/- is on down/out/-");
    said.open("power", "big/in/(+ -)", "up to 24 V may reach it");
    middle(1.0, 1.0).open("power", "small/in/(+ -)", "up to 24 V may reach it");
}

/// The neutral of the mains: two halves of it, a small load on one and a big one on the other. With the neutral out both sit in line across the two
/// lives, whose waves nobody says how they stand: the small one may get up to 240 V, and in step they would come to nothing.
#[test]
fn a_neutral_that_is_pulled() {
    let of = |halves: [&str; 2]| {
        let mut b = Bench::default();
        for name in ["one", "two"] {
            b.port(name, "out", "l n");
            let half = b.gives(&format!("{name}/out/l n"), 120.0, 15.0);
            (half.ac, half.trip) = (true, Some(20.0));
        }
        plug(&mut b, "plug");
        for (name, amps, half) in [("tv", 0.5, halves[0]), ("oven", 10.0, halves[1])] {
            b.port(name, "in", "l n");
            let takes = b.takes(&format!("{name}/in/l n"), Some(Volts::of(120.0)), Some(amps));
            (takes.ac, takes.either_way) = (true, true);
            b.limit(&format!("{name}/in"), 20.0);
            b.wire(&format!("{name}-l"), &format!("{half}/out/l"), &format!("{name}/in/l"), &awg(12, 200.0));
            b.wire(&format!("{name}-n"), &format!("{name}/in/n"), "plug/k/a", &awg(12, 200.0));
        }
        wires(&mut b, &[("plug/k/b", "one/out/n"), ("one/out/n", "two/out/n")]);
        b.check()
    };
    for load in ["tv/in/(l n)", "oven/in/(l n)"] {
        of(["one", "two"]).open("power", load, "sits in line with");
        // Both on one of the halves are dark with it out.
        of(["one", "one"]).fine("power", load);
    }
}

/// 24 V for a lamp and 5 V for logic with one minus, by a plug: out, the lamp pushes the logic's minus up.
#[test]
fn a_shared_return_that_is_pulled() {
    let mut b = Bench::default();
    supply(&mut b, "a", 24.0);
    supply(&mut b, "c", 5.0);
    lamp(&mut b, "lamp", 24.0, 1.0);
    lamp(&mut b, "logic", 5.0, 0.2);
    plug(&mut b, "plug");
    let all = [("a/out/+", "lamp/in/+"), ("lamp/in/-", "plug/k/a"), ("c/out/+", "logic/in/+"), ("logic/in/-", "plug/k/a"), ("plug/k/b", "a/out/-"), ("a/out/-", "c/out/-")];
    wires(&mut b, &all);
    b.check().unless("power", "logic/in/(+ -)", "gets about 9.7 V the wrong way round, up to 19 V");
}

/// Two boards on two supplies and a signal between them, their ground by a plug; or one board whose - alone is on it.
#[test]
fn a_signal_whose_ground_is_pulled() {
    let of = |all: &[(&str, &str)]| {
        let mut b = Bench::default();
        supply(&mut b, "a", 5.0);
        supply(&mut b, "c", 24.0);
        lamp(&mut b, "mcu", 5.0, 0.1);
        lamp(&mut b, "drv", 24.0, 0.1);
        b.port("mcu", "step", "");
        b.port("drv", "step", "");
        b.signal("mcu/step", Way::Out).volts = Some(Volts::of(5.0));
        b.signal("drv/step", Way::In).volts = Some(Volts::of(5.0));
        plug(&mut b, "plug");
        wires(&mut b, &[&[("a/out/+", "mcu/in/+"), ("a/out/-", "mcu/in/-"), ("mcu/step", "drv/step")], all].concat());
        b.check()
    };
    let ground = of(&[("c/out/+", "drv/in/+"), ("c/out/-", "drv/in/-"), ("a/out/-", "plug/k/a"), ("plug/k/b", "c/out/-")]);
    ground.no("signal", "drv/step", "With plug out, mcu/step has no way back");
    let minus = of(&[("c/out/+", "drv/in/+"), ("c/out/-", "plug/k/a"), ("plug/k/b", "drv/in/-"), ("a/out/-", "c/out/-")]);
    minus.no("signal", "drv/step", "With plug out, mcu/step has no way back");
    // All of its power on the plug, and a ground beside it: nothing is left that sends or hears.
    let plus = of(&[("c/out/+", "plug/k/a"), ("plug/k/b", "drv/in/+"), ("c/out/-", "drv/in/-"), ("a/out/-", "c/out/-")]);
    assert_eq!(plus.of("signal", "drv/step").held, Some(NO_FAULT));
}

/// Two lamps on a rail that is off, and another supply that shares its minus: no way leads through them to its plus, and nothing comes to them.
#[test]
fn a_rail_that_is_off() {
    let mut b = Bench::default();
    supply(&mut b, "a", 24.0);
    supply(&mut b, "c", 5.0);
    lamp(&mut b, "l", 24.0, 1.0);
    lamp(&mut b, "m", 24.0, 0.1);
    lamp(&mut b, "logic", 5.0, 0.1);
    plug(&mut b, "plug");
    let all = [("a/out/+", "plug/k/a"), ("plug/k/b", "l/in/+"), ("plug/k/b", "m/in/+"), ("l/in/-", "a/out/-"), ("m/in/-", "a/out/-")];
    wires(&mut b, &[&all[..], &[("c/out/+", "logic/in/+"), ("logic/in/-", "c/out/-"), ("a/out/-", "c/out/-")]].concat());
    b.check().clean();
}

#[test]
fn a_signal_returns_through_a_shunt() {
    let mut b = Bench::default();
    supply(&mut b, "mcu", 5.);
    lamp(&mut b, "drv", 5., 0.01);
    b.port("mcu", "step", "");
    b.port("drv", "step", "");
    b.signal("mcu/step", Way::Out).volts = Some(Volts::of(5.));
    b.signal("drv/step", Way::In).volts = Some(Volts::of(5.));
    b.port("shunt", "p", "a b");
    b.join("shunt/p/a", "shunt/p/b", How::Ohms(0.01), vec![]);
    wires(&mut b, &[("mcu/out/+", "drv/in/+"), ("mcu/out/-", "shunt/p/a"), ("shunt/p/b", "drv/in/-"), ("mcu/step", "drv/step")]);
    is(b.check().of("signal", "drv/step"), NOT_SAID, "estimated 0.1 mV");
    same_in_any_order(&b.w, &[]);
    b.w.loads[0].amps = None;
    is(b.check().of("signal", "drv/step"), NOT_SAID, "unknown voltage");
    b.w.joins.clear();
    b.check().no("signal", "drv/step", "share no return");
}

#[test]
fn a_printed_high_has_no_nominal_allowance() {
    let mut b = Bench::default();
    supply(&mut b, "mcu", 5.);
    lamp(&mut b, "drv", 5., 0.01);
    b.port("mcu", "step", "");
    b.port("drv", "step", "");
    b.signal("mcu/step", Way::Out);
    b.signal("drv/step", Way::In).high = Some(Volts(2., 5.));
    wires(&mut b, &[("mcu/out/+", "drv/in/+"), ("mcu/out/-", "drv/in/-"), ("mcu/step", "drv/step")]);
    b.check().open("signal", "drv/step", "nothing says what volts mcu/step");
    for v in [2., 3.3, 5.] {
        b.w.signals[0].volts = Some(Volts::of(v));
        b.check().fine("signal", "drv/step");
    }
    b.w.signals[0].volts = Some(Volts::of(5.1));
    b.check().no("signal", "drv/step", "outside the 2 to 5 V");
    b.w.signals[1].stands = Some(5.);
    b.check().no("signal", "drv/step", "stands 5 V");
    b.w.signals[1].stands = None;
    b.w.signals[0].volts = Some(Volts(1.8, 2.1));
    b.check().open("signal", "drv/step", "may fall outside");
    b.w.signals[0].volts = Some(Volts::of(1.8));
    b.check().no("signal", "drv/step", "outside the 2 to 5 V");
    // A bidirectional listener gives no guarantee about the high it drives.
    b.w.signals[0].way = Way::Both;
    b.w.signals[0].volts = None;
    b.w.signals[0].high = Some(Volts(2., 5.));
    b.check().open("signal", "drv/step", "nothing says what volts mcu/step");
    b.w.signals[0].way = Way::Out;
    b.w.signals[0].high = None;
    b.w.signals[0].volts = Some(Volts::of(1.8));
    b.w.signals[1].high = None;
    b.w.signals[1].volts = Some(Volts::of(2.));
    b.check().fine("signal", "drv/step");

    // The isolated pull-up cannot establish a voltage against the receiver's return.
    b.w.signals[0].drive = Drive::Sinks;
    b.w.signals[1].volts = None;
    b.w.signals[1].high = Some(Volts(2., 5.));
    supply(&mut b, "isolated", 12.);
    b.port("pull", "p", "a b");
    b.join("pull/p/a", "pull/p/b", How::Ohms(1000.), vec![]);
    b.wire("up", "isolated/out/+", "pull/p/a", &awg(12, 200.));
    b.wire("down", "pull/p/b", "drv/step", &awg(12, 200.));
    b.check().open("signal", "drv/step", "against drv/step's return");
    b.wire("return", "isolated/out/-", "drv/in/-", &awg(12, 200.));
    b.check().no("signal", "drv/step", "outside the 2 to 5 V");
}

/// Two CMOS inputs behind one series resistor. Leakage is a bound of
/// either sign, not a demand that must flow. The pull-down really does.
#[test]
fn a_driver_behind_a_series_resistor() {
    let mut b = Bench::default();
    supply(&mut b, "mcu", 5.);
    lamp(&mut b, "drv", 5., 0.01);
    b.port("mcu", "step", "");
    b.port("drv", "io", "a b");
    b.signal("mcu/step", Way::Out).volts = Some(Volts::of(5.));
    for pin in ["drv/io/a", "drv/io/b"] {
        b.signal(pin, Way::In).volts = Some(Volts::of(5.));
    }
    b.port("series", "p", "a b");
    b.join("series/p/a", "series/p/b", How::Ohms(33.), vec![]);
    wires(&mut b, &[("mcu/out/+", "drv/in/+"), ("mcu/out/-", "drv/in/-"), ("mcu/step", "series/p/a"), ("series/p/b", "drv/io/a"), ("drv/io/a", "drv/io/b")]);
    b.check().open("signal", "drv/io/a", "pull resistance or leakage");
    for s in &mut b.w.signals[1..] {
        s.leakage = Some(5e-6);
    }
    for pin in ["drv/io/a", "drv/io/b"] {
        is(b.check().of("signal", pin), NO_FAULT, "mcu/step drives it through resistance");
    }
    b.w.joins[0].how = How::Ohms(33000.);
    // At most 10 uA total, a shift of 0.33 V whichever way.
    is(b.check().of("signal", "drv/io/a"), NO_FAULT, "4.67 to 5.33 V");
    b.w.signals[1].pull = Some(Level::Low);
    b.check().open("signal", "drv/io/b", "pull resistance");
    b.w.signals[1].pull_ohms = Some(10000.);
    for pin in ["drv/io/a", "drv/io/b"] {
        b.check().no("signal", pin, "too little to be a high");
    }
    same_in_any_order(&b.w, &[]);
    b.w.joins[0].how = How::Ohms(33.);
    b.check().fine("signal", "drv/io/a");
    // The same pull as a discrete part.
    b.w.signals[1].pull = None;
    b.w.signals[1].pull_ohms = None;
    b.join("drv/io/a", "drv/in/-", How::Ohms(10000.), vec![]);
    b.check().fine("signal", "drv/io/a");
    b.w.joins[0].how = How::Ohms(33000.);
    b.check().no("signal", "drv/io/a", "too little to be a high");
    // The series driver must not hide an AC supply on the same input.
    b.w.joins.pop();
    b.port("wall", "out", "l n");
    b.gives("wall/out/l n", 230., 16.).ac = true;
    b.port("fault", "p", "a b");
    b.join("fault/p/a", "fault/p/b", How::Ohms(100.), vec![]);
    b.wire("live", "wall/out/l", "fault/p/a", &awg(12, 100.));
    b.wire("fault", "fault/p/b", "drv/io/a", &awg(12, 100.));
    b.check().no("signal", "drv/io/a", "mains of");
    b.w.joins.clear();
    b.check().no("signal", "drv/io/a", "only ins");
}

/// A sink lets go of the line. Then only the pull-up and leakage set the high.
#[test]
fn a_series_resistor_does_not_hold_down_a_released_line() {
    let mut b = Bench::default();
    supply(&mut b, "mcu", 5.);
    supply(&mut b, "bias", 24.);
    lamp(&mut b, "drv", 5., 0.01);
    b.port("mcu", "step", "");
    b.port("drv", "io", "");
    b.signal("mcu/step", Way::Out).volts = Some(Volts::of(5.));
    let input = b.signal("drv/io", Way::In);
    input.volts = Some(Volts::of(5.));
    input.stands = Some(5.5);
    input.leakage = Some(1e-6);
    for (part, r) in [("series", 100.), ("pull", 10000.)] {
        b.port(part, "p", "a b");
        b.join(&format!("{part}/p/a"), &format!("{part}/p/b"), How::Ohms(r), vec![]);
    }
    wires(
        &mut b,
        &[
            ("mcu/out/+", "drv/in/+"),
            ("mcu/out/-", "drv/in/-"),
            ("mcu/out/-", "bias/out/-"),
            ("mcu/step", "series/p/a"),
            ("series/p/b", "drv/io"),
            ("bias/out/+", "pull/p/a"),
            ("pull/p/b", "drv/io"),
        ],
    );
    for (way, drive) in [(Way::Out, Drive::Sinks), (Way::Out, Drive::Sources), (Way::Both, Drive::PushPull), (Way::Both, Drive::Sinks)] {
        b.w.signals[0].way = way;
        b.w.signals[0].drive = drive;
        b.check().no("signal", "drv/io", "stands 5.5 V");
    }
    b.w.signals[0].way = Way::Out;
    b.cut("w2");
    for drive in [Drive::PushPull, Drive::Sinks] {
        b.w.signals[0].drive = drive;
        b.check().no("signal", "drv/io", "share no return");
    }
    b.wire("w2", "mcu/out/-", "bias/out/-", &awg(12, 200.));
    b.w.signals[1].leakage = None;
    b.check().unless("signal", "drv/io", "1.85 mA");
    b.w.signals[0].drive = Drive::PushPull;
    b.w.joins[0].how = How::Ohms(10000.);
    b.check().unless("signal", "drv/io", "14.5 V");
    b.w.joins[0].how = How::Ohms(100.);
    b.w.signals[0].drive = Drive::Sinks;
    b.w.signals[1].leakage = Some(1e-6);
    // A 2.5 kΩ pull-down beyond the 100 Ω resistor gives about 4.95 V, not 24 V.
    b.join("mcu/step", "mcu/out/-", How::Ohms(2500.), vec![]);
    b.check().open("signal", "drv/io", "resistances between");
    b.w.joins.pop();
    b.w.signals[1].stands = None;
    b.check().open("signal", "drv/io", "stands more");
    b.w.signals[1].stands = Some(30.);
    b.check().fine("signal", "drv/io");
    b.w.signals[1].stands = Some(5.5);
    b.w.joins[1].how = How::Ohms(1000.);
    b.check().no("signal", "drv/io", "stands 5.5 V");
    b.w.signals[0].drive = Drive::PushPull;
    b.check().no("signal", "drv/io", "6.73 V");
    b.w.joins[1].how = How::Ohms(10000.);
    b.check().fine("signal", "drv/io");
    // If the chip loses power, it may stop holding the input below 5.5 V.
    lamp(&mut b, "mcu", 5., 0.01);
    b.wire("ground", "mcu/in/-", "mcu/out/-", &awg(22, 50.));
    b.check().open("signal", "drv/io", "without power");
    b.w.signals[0].drive = Drive::Sinks;
    b.check().no("signal", "drv/io", "stands 5.5 V");
    b.wire("feed", "mcu/in/+", "mcu/out/+", &awg(22, 50.));
    // A second pull to ground still conducts when the sink lets go.
    b.w.signals[1].pull = Some(Level::Low);
    b.w.signals[1].pull_ohms = Some(2500.);
    is(b.check().of("signal", "drv/io"), NO_FAULT, "4.798 to 4.802 V");
    b.w.signals[1].pull = None;
    b.w.signals[1].pull_ohms = None;
    b.w.sources[1].volts = Some(Volts::of(5.));
    is(b.check().of("signal", "drv/io"), NO_FAULT, "4.99 to 5.01 V");
    b.w.joins[0].how = How::Ohms(10000.);
    b.check().open("signal", "drv/io", "low up to 2.505 V");
    b.w.joins[0].how = How::Ohms(6000.);
    b.check().open("signal", "drv/io", "low up to 1.87875 V");
    b.w.joins[0].how = How::Ohms(100.);
    b.w.signals[1].leakage = None;
    b.check().open("signal", "drv/io", "pull resistance or leakage");
    let pull = b.w.joins.pop().unwrap();
    b.check().open("signal", "drv/io", "pulls it up");
    b.w.joins.push(pull);
    b.w.signals[1].leakage = Some(1e-6);
    // A second bias on the output side also conducts when the sink releases.
    b.join("mcu/step", "mcu/out/-", How::Ohms(100.), vec![]);
    b.check().open("signal", "drv/io", "resistances between");
    b.w.joins.pop();
    // Multiple sinks, through a common resistor or one each, need a separate check.
    b.port("mcu", "other", "");
    b.signal("mcu/other", Way::Out).drive = Drive::Sinks;
    b.wire("other", "mcu/other", "series/p/a", &awg(22, 50.));
    b.check().open("signal", "drv/io", "more than one output");
    b.cut("other");
    b.port("second", "p", "a b");
    b.join("second/p/a", "second/p/b", How::Ohms(100.), vec![]);
    b.wire("other", "mcu/other", "second/p/a", &awg(22, 50.));
    b.wire("second", "second/p/b", "drv/io", &awg(22, 50.));
    b.check().open("signal", "drv/io", "more than one output");
}
