//! What goes by how warm it is there: what a fuse and a breaker hold and open by, what a breaker's pole carries, the share of its amps a supply gives.
use crate::build::*;
use ink_wiring::*;

/// The Littelfuse ATOF 30 A, by its table; what opens it, 1.35 of its rating, its sheet names no temperature for.
const ATO: [(f64, f64); 2] = [(20.0, 27.0), (65.0, 23.0)];
/// The derating curve of Mean Well's LRS-350, shares of its 14.6 A.
const LRS: [(f64, f64); 3] = [(-25.0, 1.0), (50.0, 1.0), (70.0, 0.6)];
/// The 16 A row of Eaton's FAZ-NA table.
const FAZ: [(f64, f64); 8] = [(15.0, 17.6), (20.0, 17.3), (25.0, 17.0), (30.0, 16.6), (40.0, 16.0), (50.0, 15.4), (55.0, 15.0), (60.0, 14.7)];

/// What is rated for so much, and has these points by degC, all so many times over.
fn by(rated: f64, points: &[(f64, f64)], times: f64) -> Option<ByHeat> {
    Some(ByHeat::Points { rated: times * rated, at: points.iter().map(|p| (p.0, times * p.1)).collect() })
}

/// A wire that carries `amps` wherever it is.
fn good_for(amps: f64) -> Core {
    Core { amps: Some((amps, 90.0)), ..awg(10, 300.0) }
}

/// Of 24 V that give all they can, a load of `amps` behind a fuse, on wires good for `wire`.
fn fused(hold: Option<ByHeat>, trip: Option<ByHeat>, amps: f64, wire: f64, ambient: Option<[f64; 2]>) -> Bench {
    let mut b = Bench::default();
    b.port("psu", "out", "+ -");
    b.gives("psu/out/+ -", 24.0, 100.0);
    b.port("f", "c", "1 2");
    b.join("f/c/1", "f/c/2", How::Opens { hold, trip, volts: Figure::one(32.0) }, vec![]);
    b.port("m", "in", "+ -");
    b.takes("m/in/+ -", Some(Volts::of(24.0)), Some(amps));
    b.wire("a", "psu/out/+", "f/c/1", &good_for(wire));
    b.wire("b", "f/c/2", "m/in/+", &good_for(wire));
    b.wire("c", "m/in/-", "psu/out/-", &good_for(wire));
    b.w.cores.iter_mut().for_each(|c| c.ambient_c = ambient);
    b
}

fn ato(amps: f64, wire: f64, ambient: Option<[f64; 2]>) -> Said {
    fused(by(30.0, &ATO, 1.0), Some(40.5.into()), amps, wire, ambient).check()
}

const FUSE: &str = "f/c/(1 2)";

#[test]
fn what_a_fuse_holds_at_the_warmest() {
    // At one of its maker's points, its own.
    ato(27.0, 100.0, Some([20.0; 2])).fine("current", FUSE);
    ato(27.5, 100.0, Some([20.0; 2])).no("current", FUSE, "good for 27 A: what it holds without opening at 20 degC");
    // Between two a yes takes the worse and a no the better.
    is(ato(23.0, 100.0, Some([40.0; 2])).fine("current", FUSE), NO_FAULT, "good for 23 A: what it holds without opening at 40 degC (between its maker's 20 and 65)");
    ato(27.5, 100.0, Some([40.0; 2])).no("current", FUSE, "good for 27 A");
    let said = ato(25.0, 100.0, Some([40.0; 2]));
    let f = said.open("current", FUSE, "what it holds without opening at 40 degC (between its maker's 20 and 65), is 23 A to 27 A");
    assert!(
        f.notes
            .iter()
            .any(|n| n.contains("gives it at 20, 65 degC alone: ask the maker") && n.contains("a fuse that holds 25 A or more there, if every wire it protects allows that")),
        "{}",
        show(f)
    );
    // Beyond them nobody says how little it carries. Over its rating it is too much at any temperature.
    ato(1.0, 100.0, Some([70.0; 2])).open("current", FUSE, "nothing says what it holds without opening at 70 degC (its maker gives it from 20 to 65 degC alone)");
    ato(31.0, 100.0, Some([70.0; 2])).no("current", FUSE, "good for 30 A: what it holds without opening");
    // It is asked at the warmest: how cold it gets is nothing to it.
    ato(23.0, 100.0, Some([-10.0, 65.0])).fine("current", FUSE);
    ato(23.5, 100.0, Some([-10.0, 65.0])).no("current", FUSE, "good for 23 A: what it holds without opening at 65 degC");
}

#[test]
fn how_warm_it_is_where_nobody_says() {
    // As the table that rates the wire on it: 30 degC of an AWG, 40 of mm2.
    let of = |a: &Core, b: &Core| {
        let mut m = fused(by(10.0, &[(30.0, 10.0), (40.0, 8.0)], 1.0), by(14.0, &[(30.0, 14.0), (40.0, 11.2)], 1.0), 9.0, 100.0, None);
        for (name, make) in [("a", a), ("b", b)] {
            let core = m.core(name);
            (core.size, core.amps, core.insulation_c) = (make.size, None, Some(90.0));
        }
        m.check()
    };
    of(&awg(10, 300.0), &awg(10, 300.0))
        .fine("current", FUSE)
        .notes
        .iter()
        .find(|n| n.contains("good for 10 A: what it holds without opening at an assumed 30 degC"))
        .expect("it says what it assumes");
    // By that it may be cleared, and never be proven a fault.
    let said = of(&mm2(4.0, 300.0), &mm2(4.0, 300.0));
    let f = said.open("current", FUSE, "what it holds without opening at an assumed 40 degC, is 8 A, and nobody says how warm it is there");
    assert!(f.notes.iter().any(|n| n.contains("say how warm it is there, (ambient 25degC)")), "{}", show(f));
    // Of two that differ the warmer for what it carries, the colder for what it lets through.
    let said = of(&mm2(4.0, 300.0), &awg(18, 300.0));
    said.open("current", FUSE, "at an assumed 40 degC, is 8 A");
    is(said.fine("protected", "b"), NO_FAULT, "holds 10 A at an assumed 30 degC");
}

#[test]
fn what_a_fuse_lets_through_at_the_coldest() {
    let faz = |wire: f64, ambient: [f64; 2]| fused(by(16.0, &FAZ, 1.13), by(16.0, &FAZ, 1.45), 5.0, wire, Some(ambient)).check();
    // A C16 in a room lets 19.5 A through, in a warm cabinet 18.8.
    faz(19.6, [20.0; 2]).fine("protected", "b");
    faz(18.8, [30.0; 2]).fine("protected", "b");
    faz(18.8, [20.0; 2]).unless("protected", "b", "holds 19.55 A at 20 degC and opens by 25.09 A at 20 degC");
    faz(18.8, [20.0, 30.0]).unless("protected", "b", "holds 19.55 A at 20 degC");
    // Between two of its points, by the colder a yes, by the warmer a fault, and else it is open.
    faz(18.8, [35.0; 2]).fine("protected", "b");
    faz(18.0, [35.0; 2]).unless("protected", "b", "holds 18.08 to 18.76 A at 35 degC (between its maker's 30 and 40)");
    faz(18.5, [35.0; 2]).open("protected", "b", "which of 18.08 A to 18.76 A f/c/(1 2) lets through");
    // Where it is warm it lets no less through than it is rated for.
    faz(17.0, [60.0; 2]).unless("protected", "b", "holds 18.08 A and opens by 23.2 A");
    faz(17.0, [5.0; 2]).unless("protected", "b", "holds 18.08 A or more at 5 degC");
    faz(50.0, [5.0; 2]).open("protected", "b", "Nobody says what f/c/(1 2) holds at 5 degC (its maker gives it from 15 to 60 degC alone)");
}

/// A point stands at its own temperature, and a number without one at any.
#[test]
fn a_trip_given_at_one_temperature() {
    let at = |trip: ByHeat, c: f64| fused(Some(4.0.into()), Some(trip), 3.0, 5.0, Some([c; 2])).check();
    let one = ByHeat::Points { rated: 6.0, at: vec![(25.0, 6.0)] };
    at(one.clone(), 25.0).fine("protected", "b");
    for c in [5.0, 40.0] {
        at(one.clone(), c).open("protected", "b", &format!("Nobody says what f/c/(1 2) opens by at {c} degC (its maker gives it at 25 degC alone)"));
        at(6.0.into(), c).fine("protected", "b");
    }
    // What it holds is not taken beyond its points for that.
    ato(5.0, 90.0, Some([0.0; 2])).open("protected", "b", "Nobody says what f/c/(1 2) holds at 0 degC");
}

/// Of two rooms each has its own: what one says is no fault in the other, and what stands between them is as cold as the one and as warm as the
/// other, which of them nobody says.
#[test]
fn each_wiring_has_its_own_warmth() {
    let mut b = fused(by(6.0, &[(10.0, 6.0), (60.0, 2.0)], 1.0), Some(9.0.into()), 3.0, 100.0, Some([10.0; 2]));
    b.w.ambient_c = Some([10.0, 60.0]);
    b.check().fine("current", FUSE);
    b.core("b").ambient_c = Some([60.0; 2]);
    b.check().open("current", FUSE, "is 2 A, and nobody says how warm it is there");
    b.core("a").ambient_c = Some([60.0; 2]);
    b.check().no("current", FUSE, "good for 2 A");
    // A wire that says none is as warm as anybody here says, and that proves nothing.
    b.w.cores.iter_mut().for_each(|c| c.ambient_c = None);
    b.check().open("current", FUSE, "at an assumed 60 degC");
}

/// A wire whose wiring says nothing stands at its table's ambient. How warm it is in another place is a question for it, and no fault.
#[test]
fn a_wire_is_not_as_warm_as_another_place() {
    let of = |own: Option<[f64; 2]>, elsewhere: Option<[f64; 2]>, amps: f64| {
        let mut b = fused(Some(4.0.into()), Some(5.0.into()), amps, 4.0, own);
        b.w.cores.iter_mut().for_each(|c| (c.amps, c.insulation_c) = (Some((4.0, 30.0)), Some(80.0)));
        b.w.ambient_c = elsewhere;
        b.check()
    };
    of(None, None, 3.0).fine("current", "b");
    let said = of(None, Some([60.0; 2]), 3.0);
    let f = said.open("current", "b", "nobody says how warm it is there. At 60 degC, as it is elsewhere in the design: as it runs, it carries 3 A, and is good for 2.53 A");
    assert!(f.lacks[0].figure == "how warm it is around {}", "{}", show(f));
    of(None, Some([60.0; 2]), 2.0).fine("current", "b");
    // Said of this very wiring it is one, and so is what is too much at every warmth.
    of(Some([60.0; 2]), Some([60.0; 2]), 3.0).no("current", "b", "is good for 2.53 A");
    of(None, Some([60.0; 2]), 4.5).no("current", "b", "is good for 4 A");
    of(None, Some([10.0; 2]), 4.5).no("current", "b", "is good for 4 A");
    // A warning that stands without the other place stands with it.
    let warned = |elsewhere| {
        let mut b = fused(Some(6.0.into()), Some(9.0.into()), 3.0, 4.0, None);
        b.w.cores.iter_mut().for_each(|c| (c.amps, c.insulation_c) = (Some((4.0, 30.0)), Some(80.0)));
        b.w.ambient_c = elsewhere;
        b.check().of("protected", "b").held
    };
    assert_eq!([warned(None), warned(Some([60.0; 2]))], [Some(HANGS); 2]);
}

/// The rating a maker gives a wire at what its insulation stands says nothing of the room.
#[test]
fn a_wire_rated_at_its_insulations_heat() {
    let mut b = fused(by(6.0, &[(10.0, 6.0), (30.0, 4.0), (75.0, 2.0)], 1.0), Some(9.0.into()), 3.0, 100.0, None);
    b.w.cores.iter_mut().for_each(|c| c.amps = Some((16.0, 75.0)));
    is(b.check().fine("current", FUSE), NO_FAULT, "good for 4 A: what it holds without opening at an assumed 30 degC");
}

/// Of a contact's limits only those of its own supply count, whatever another says of its warmth.
#[test]
fn a_table_for_another_supply() {
    let of = |limits: Vec<Contact>| {
        let mut b = fused(Some(4.0.into()), Some(5.0.into()), 3.0, 100.0, Some([60.0; 2]));
        b.w.pins.iter_mut().filter(|p| p.port == "m/in").for_each(|p| p.limits = limits.clone());
        b.check()
    };
    let dc = |amps: f64| Contact { duty: None, amps: Some(amps.into()), volts: Some(30.0), ac: Some(false) };
    let ac = Contact { duty: None, amps: by(12.0, &[(20.0, 12.0), (30.0, 10.0)], 1.0), volts: Some(250.0), ac: Some(true) };
    of(vec![dc(1.0)]).no("current", "m/in/+", "good for 1 A: its contact's limit");
    of(vec![dc(1.0), ac.clone()]).no("current", "m/in/+", "good for 1 A: its contact's limit");
    of(vec![dc(3.0), ac.clone()]).fine("current", "m/in/+");
    // One for its own supply, which nobody gives there, may be more than the plain one: no fault is proven.
    let warm = Contact { ac: Some(false), ..ac };
    of(vec![dc(1.0), warm.clone()]).open("current", "m/in/+", "nothing says its contact's limit at 60 degC");
    of(vec![dc(3.0), warm]).fine("current", "m/in/+");
}

/// Of two limits of as many amps the one for its own supply is asked for, whichever is written first.
#[test]
fn two_limits_of_as_many_amps() {
    let ac = Contact { duty: None, amps: Some(6.0.into()), volts: Some(250.0), ac: Some(true) };
    let dc = Contact { duty: None, amps: by(6.0, &[(20.0, 6.0), (30.0, 5.0)], 1.0), volts: Some(30.0), ac: Some(false) };
    for limits in [vec![ac.clone(), dc.clone()], vec![dc, ac]] {
        let mut b = fused(Some(4.0.into()), Some(5.0.into()), 3.0, 100.0, Some([60.0; 2]));
        b.w.pins.iter_mut().filter(|p| p.port == "m/in").for_each(|p| p.limits = limits.clone());
        let said = b.check();
        let f = said.open("current", "m/in/+", "nothing says its contact's limit at 60 degC (its maker gives it from 20 to 30 degC alone)");
        assert_eq!(f.lacks.len(), 1, "{}", show(f));
    }
}

/// A contact on the return of two supplies, dc and ac, has a limit for each. Where one of them is not known at that warmth, neither the other nor that
/// proves a fault.
#[test]
fn a_limit_for_each_of_two_supplies() {
    let of = |amps: f64, ambient: f64| {
        let mut b = Bench::default();
        b.port("j", "", "x");
        for (n, volts, amps) in [("1", 24.0, amps), ("2", 48.0, 1.0)] {
            let (psu, m) = (format!("psu{n}"), format!("m{n}"));
            b.port(&psu, "out", "+ -");
            b.gives(&format!("{psu}/out/+ -"), volts, 20.0).ac = n == "2";
            b.port(&m, "in", "+ -");
            b.takes(&format!("{m}/in/+ -"), Some(Volts::of(volts)), Some(amps)).ac = n == "2";
            b.wire(&format!("a{n}"), &format!("{psu}/out/+"), &format!("{m}/in/+"), &good_for(100.0));
            b.wire(&format!("b{n}"), &format!("{m}/in/-"), "j/x", &good_for(100.0));
            b.wire(&format!("c{n}"), "j/x", &format!("{psu}/out/-"), &good_for(100.0));
        }
        let points = by(6.0, &[(20.0, 6.0), (30.0, 5.5)], 1.0);
        let pin = b.pin("j/x");
        b.w.pins[pin].limits = [(Some(5.0.into()), false), (points, true)].map(|(amps, ac)| Contact { duty: None, amps, volts: Some(60.0), ac: Some(ac) }).into();
        b.w.cores.iter_mut().for_each(|c| c.ambient_c = Some([ambient; 2]));
        b.check()
    };
    of(3.0, 30.0).fine("current", "j/x");
    of(3.0, 60.0).open("current", "j/x", "nothing says its contact's limit at 60 degC");
    of(4.5, 60.0).no("current", "j/x", "good for 5 A");
}

/// What it switches a motor by goes by the warmth too, as its maker gives it.
#[test]
fn a_motor_rating_by_the_warmth() {
    let of = |ambient: Option<[f64; 2]>| {
        let mut b = fused(None, None, 3.0, 100.0, ambient);
        b.w.joins.clear();
        b.states("f", &["on", "off"]);
        b.join("f/c/1", "f/c/2", How::Copper, vec![Condition::State { part: "f".into(), state: "on".into() }]);
        b.w.loads[0].load = Some(LoadKind::Motor);
        let row = Contact { duty: Some((LoadKind::Motor, false)), amps: by(4.0, &[(20.0, 4.0), (60.0, 2.0)], 1.0), volts: Some(30.0), ac: Some(false) };
        b.w.pins.iter_mut().filter(|p| p.port == "f/c").for_each(|p| p.limits = vec![row.clone()]);
        b.check()
    };
    of(Some([20.0; 2])).fine("current", "f/c/1");
    of(Some([60.0; 2])).no("current", "f/c/1", "good for 2 A: its contact's limit at 60 degC");
    of(Some([40.0; 2])).open("current", "f/c/1", "its contact's limit at 40 degC (between its maker's 20 and 60), is 2 A to 4 A");
    of(None).open("current", "f/c/1", "nobody says how warm it is there");
}

/// Nothing is more than its maker's points prove, and no fault but one they prove: at each temperature, by the points themselves.
#[test]
fn by_the_points_themselves() {
    for tenth in 0..160 {
        let c = 0.5 * tenth as f64;
        let (before, after) = (FAZ.iter().rfind(|p| p.0 <= c), FAZ.iter().find(|p| p.0 >= c));
        for amps in [14.6, 14.8, 15.2, 15.9, 16.3, 16.8, 17.2, 17.5, 17.7] {
            // (Colder than at 40 degC it carries more, and is not loaded with it: its rating is 16 A.)
            let want = match (before, after) {
                _ if amps > 16.0 => HELD_NO,
                (Some(a), Some(b)) if amps <= a.1.min(b.1) => NO_FAULT,
                (Some(a), Some(b)) if amps > a.1.max(b.1) => HELD_NO,
                _ => NOT_SAID,
            };
            let mut b = fused(by(16.0, &FAZ, 1.0), by(16.0, &FAZ, 1.45), amps, 100.0, Some([c; 2]));
            assert_eq!(b.check().of("current", FUSE).held, Some(want), "{amps} A through a fuse at {c} degC");
            // A contact by the same points says the same.
            b.w.joins[0].how = How::Copper;
            b.w.pins.iter_mut().filter(|p| p.port == "f/c").for_each(|p| p.limits = vec![Contact { duty: None, amps: by(16.0, &FAZ, 1.0), volts: None, ac: None }]);
            assert_eq!(b.check().of("current", "f/c/1").held, Some(want), "{amps} A through a contact at {c} degC");
        }
    }
}

const HELD_NO: ink_claims::Verdict = ink_claims::Verdict::No;

/// A contact is asked by what comes through its own device too, whatever the two are rated at somewhere else.
#[test]
fn a_contact_of_the_device_itself() {
    let asked = |hold: ByHeat, trip: f64, limit: ByHeat, ambient: f64| {
        let mut b = fused(Some(hold), Some(trip.into()), 1.0, 100.0, Some([ambient; 2]));
        b.w.pins.iter_mut().filter(|p| p.port == "f/c").for_each(|p| p.limits = vec![Contact { duty: None, amps: Some(limit.clone()), volts: None, ac: None }]);
        b.check().0.iter().any(|f| f.about.what == "protected" && f.about.on.starts_with("f/c") && f.held == Some(HANGS))
    };
    assert!(asked(10.0.into(), 14.0, by(10.0, &[(30.0, 10.0), (60.0, 3.0)], 1.0).unwrap(), 60.0));
    assert!(asked(11.0.into(), 14.0, 10.0.into(), 30.0));
    assert!(asked(by(6.0, &[(30.0, 6.0), (60.0, 6.0)], 1.0).unwrap(), 8.0, by(6.0, &[(30.0, 6.0), (60.0, 2.0)], 1.0).unwrap(), 60.0));
    assert!(!asked(10.0.into(), 14.0, 10.0.into(), 30.0));
}

/// Mean Well's LRS-350-24: all of 14.6 A from -25 to 50 degC, 60 % at 70.
#[test]
fn a_supply_gives_a_share() {
    let of = |amps: f64, ambient: Option<[f64; 2]>| {
        let mut b = Bench::default();
        b.port("psu", "out", "+ -");
        let s = b.gives("psu/out/+ -", 24.0, 14.6);
        (s.trip, s.share) = (Some(20.0), by(1.0, &LRS, 1.0));
        b.port("m", "in", "+ -");
        b.takes("m/in/+ -", Some(Volts::of(24.0)), Some(amps));
        b.wire("a", "psu/out/+", "m/in/+", &good_for(100.0));
        b.wire("c", "m/in/-", "psu/out/-", &good_for(100.0));
        b.w.cores.iter_mut().for_each(|c| c.ambient_c = ambient);
        b.check()
    };
    const GIVES: &str = "psu/out/(+ -)";
    // Where the maker takes nothing off it gives all it says.
    for ambient in [Some([5.0, 40.0]), Some([50.0; 2])] {
        is(of(14.6, ambient).fine("current", GIVES), NO_FAULT, "good for 14.6 A: what it gives");
        of(14.7, ambient).no("current", GIVES, "good for 14.6 A");
    }
    of(8.7, Some([5.0, 70.0])).fine("current", GIVES);
    of(8.8, Some([5.0, 70.0])).no("current", GIVES, "good for 8.76 A: what it gives at 70 degC, of its 14.6 A");
    of(8.7, Some([65.0; 2])).fine("current", GIVES);
    of(12.0, Some([65.0; 2])).open("current", GIVES, "what it gives at 65 degC (between its maker's 50 and 70), of its 14.6 A, is 8.76 A to 14.6 A");
    of(14.7, Some([65.0; 2])).no("current", GIVES, "good for 14.6 A");
    of(1.0, Some([71.0; 2])).open("current", GIVES, "nothing says what it gives at 71 degC (its maker gives it from -25 to 70 degC alone)");
    // No share is over all of it, so a load over that is a fault at any warmth.
    of(14.7, Some([71.0; 2])).no("current", GIVES, "good for 14.6 A");
    of(1.0, Some([-30.0, 20.0])).open("current", GIVES, "nothing says what it gives at -30 degC");
    // What it may give into a fault is no less for that.
    assert_eq!(of(1.0, Some([70.0; 2])).of("protected", "a").value, of(1.0, Some([20.0; 2])).of("protected", "a").value);
}

/// It is told at the temperature where the supply gives the least, be that the coldest or one between.
#[test]
fn a_supply_that_gives_less_in_the_cold() {
    let of = |points: &[(f64, f64)], ambient: [f64; 2], amps: f64| {
        let mut b = Bench::default();
        b.port("psu", "out", "+ -");
        b.gives("psu/out/+ -", 24.0, 10.0).share = by(1.0, points, 1.0);
        b.port("m", "in", "+ -");
        b.takes("m/in/+ -", Some(Volts::of(24.0)), Some(amps));
        b.wire("a", "psu/out/+", "m/in/+", &good_for(100.0));
        b.wire("c", "m/in/-", "psu/out/-", &good_for(100.0));
        b.w.cores.iter_mut().for_each(|c| c.ambient_c = Some(ambient));
        b.check()
    };
    let cold = [(-20.0, 0.5), (20.0, 1.0), (40.0, 1.0), (60.0, 0.6)];
    of(&cold, [-20.0, 40.0], 8.0).no("current", "psu/out/(+ -)", "good for 5 A: what it gives at -20 degC, of its 10 A");
    of(&cold, [20.0, 40.0], 8.0).fine("current", "psu/out/(+ -)");
    of(&cold, [20.0, 60.0], 8.0).no("current", "psu/out/(+ -)", "good for 6 A: what it gives at 60 degC");
    of(&[(0.0, 1.0), (20.0, 0.4), (40.0, 1.0)], [0.0, 40.0], 8.0).no("current", "psu/out/(+ -)", "good for 4 A: what it gives at 20 degC");
}

/// Past the last point is past it, by however little.
#[test]
fn just_past_a_point() {
    let at = |c: f64| fused(by(10.0, &[(30.0, 10.0), (60.0, 1.0)], 1.0), Some(14.0.into()), 5.0, 100.0, Some([c; 2])).check();
    at(30.0).fine("current", FUSE);
    at(60.0).no("current", FUSE, "good for 1 A");
    for c in [30.0000005, 59.9999995, 60.0000005] {
        assert_eq!(at(c).of("current", FUSE).held, Some(NOT_SAID), "{c}");
    }
}

/// What its maker's points add to a plain rating is a fault or a question, at any warmth, said or not: they take none away.
#[test]
fn points_take_no_fault_away() {
    let worse = |held: Option<ink_claims::Verdict>| match held {
        Some(HELD_NO) => 3,
        h if h == Some(HANGS) => 2,
        h if h == Some(NO_FAULT) => 0,
        _ => 1,
    };
    let places = [-50.0, 0.0, 15.0, 22.0, 30.0, 45.0, 60.0, 80.0].map(|c| Some([c; 2])).into_iter().chain([None, Some([5.0, 45.0])]);
    for (ambient, amps, wire) in places.flat_map(|a| [14.0, 15.5, 16.5, 18.5, 25.0].map(|amps| (a, amps))).flat_map(|(a, amps)| [16.5, 18.5, 30.0].map(|wire| (a, amps, wire))) {
        let of = |hold: Option<ByHeat>, trip: Option<ByHeat>, limit: Option<ByHeat>| {
            let mut b = fused(hold, trip, amps, wire, ambient);
            b.w.pins.iter_mut().filter(|p| p.port == "f/c").for_each(|p| p.limits = vec![Contact { duty: None, amps: limit.clone(), volts: None, ac: None }]);
            b.check()
        };
        let plain = of(Some((1.13 * 16.0).into()), Some((1.45 * 16.0).into()), Some(16.0.into()));
        let table = of(by(16.0, &FAZ, 1.13), by(16.0, &FAZ, 1.45), by(16.0, &FAZ, 1.0));
        for f in &plain.0 {
            let after = table.0.iter().find(|a| a.about == f.about);
            assert!(worse(after.and_then(|a| a.held)) >= worse(f.held), "{ambient:?}, {amps} A, a wire for {wire} A: {} and then {}", show(f), after.map_or(String::new(), show));
        }
    }
}

/// A curve told for one way to mount a supply is none for another, nor for one that nobody says.
#[test]
fn a_share_told_for_one_way_to_mount_it() {
    let of = |stands: Option<&str>, amps: Option<f64>, c: f64| {
        let mut b = Bench::default();
        b.port("psu", "out", "+ -");
        let s = b.gives("psu/out/+ -", 24.0, 14.6);
        s.share = by(1.0, &LRS, 1.0);
        s.share_when = Some(Condition::State { part: "psu".into(), state: "horizontal".into() });
        b.port("m", "in", "+ -");
        b.takes("m/in/+ -", Some(Volts::of(24.0)), amps);
        b.wire("a", "psu/out/+", "m/in/+", &good_for(100.0));
        b.wire("c", "m/in/-", "psu/out/-", &good_for(100.0));
        b.w.cores.iter_mut().for_each(|core| core.ambient_c = Some([c; 2]));
        b.w.parts.push(Part { path: "psu".into(), states: vec!["horizontal".into(), "not-horizontal".into()] });
        b.w.states.extend(stands.map(|s| ("psu".to_string(), s.to_string())));
        b.check()
    };
    const GIVES: &str = "psu/out/(+ -)";
    is(of(Some("horizontal"), Some(12.0), 40.0).fine("current", GIVES), NO_FAULT, "good for 14.6 A");
    of(Some("horizontal"), Some(12.0), 70.0).no("current", GIVES, "good for 8.76 A: what it gives at 70 degC");
    let said = of(None, Some(12.0), 40.0);
    let f = said.open("current", GIVES, "of one that is horizontal, and nobody says how this one is mounted");
    assert!(f.notes.iter().any(|n| n.contains("(state psu horizontal) if it is")) && !f.notes.iter().any(|n| n.contains("looked at in 2 states")), "{}", show(f));
    of(None, Some(12.0), 70.0).open("current", GIVES, "nobody says how this one is mounted");
    of(Some("not-horizontal"), Some(12.0), 40.0).open("current", GIVES, "of one that is horizontal, and this one is not-horizontal");
    // Over all it is rated for is too much however it is mounted.
    for stands in [None, Some("horizontal"), Some("not-horizontal")] {
        of(stands, Some(14.7), 40.0).no("current", GIVES, "good for 14.6 A: what it gives");
    }
    // What the load draws is asked besides, where nobody says that either.
    let said = of(None, None, 40.0);
    let f = said.open("current", GIVES, "nothing says what m/in/(+ -) draws");
    let asked: Vec<&str> = f.lacks.iter().map(|l| l.figure.as_str()).collect();
    assert_eq!(asked, ["the current {} draws", "whether {} is mounted horizontal"], "{}", show(f));
}
