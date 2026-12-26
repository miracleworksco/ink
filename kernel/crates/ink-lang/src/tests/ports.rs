//! `(port ...)`: where each pin is, what the pins do, and what is refused.
use super::*;
use crate::ports::{Port, Ports, Says, When};

fn load(src: &str) -> R<Doc> {
    Doc::load_str_in(&CORE, &format!("(import \"std\") {src}"), "t", Path::new("."), &[])
}

fn part(clauses: &str) -> Doc {
    load(&format!("(body b (shape (box 9 9 9)) {clauses})")).unwrap_or_else(|e| panic!("{clauses}: {e:?}"))
}

fn at(d: &mut Doc, src: &str) -> [f64; 3] {
    let e = parse(src).unwrap().remove(0);
    let f = d.frame_value(&e, &mut Vec::new(), "F").unwrap();
    f.t.map(|n| d.g.as_const(n).unwrap())
}

fn facts(d: &Doc, ports: &Ports) -> Vec<String> {
    ports.facts.iter().map(|f| ports.text(f, &|n| d.g.as_const(n).unwrap())).collect()
}

#[test]
fn pins_stand_on_their_grid_and_are_frames() {
    let mut d = part(
        "(port row (at (rot-x -90) (move 1 2 3)) (pins (for i (range 1 4) i)) (pitch 2mm))
         (port two (at) (pins a b \"3V3\" d e f (pin off (at (move 0 0 9)))) (pitch 2mm) (rows 2 5mm row-major) (lead 4))
         (port col (at) (pins a b c d e f) (pitch 2mm) (rows 2 5mm column-major))
         (port tab (at (move 7 0 0)))",
    );
    // The row lies along the frame's x, wherever its z points.
    for (pin, want) in [
        ("row", [1.0, 2.0, 3.0]),
        ("row/1", [-1.0, 2.0, 3.0]),
        ("row/3", [3.0, 2.0, 3.0]),
        ("col/a", [-2.0, -2.5, 0.0]),
        ("col/b", [-2.0, 2.5, 0.0]),
        ("col/c", [0.0, -2.5, 0.0]),
        ("two/3V3", [2.0, -2.5, 0.0]),
        ("two/d", [-2.0, 2.5, 0.0]),
        ("two/off", [0.0, 0.0, 9.0]),
        ("tab/tab", [7.0, 0.0, 0.0]),
    ] {
        assert_eq!(at(&mut d, &format!("(frame-of b {pin})")), want, "{pin}");
    }
}

#[test]
fn an_assembly_passes_on_a_port_and_a_part_mates_a_pin() {
    let mut d = load(
        "(body case (shape (box 9 9 9)) (frame screw (at (move 0 9 0))) (port out (at (move 0 0 5)) (pins + -) (pitch 4mm) (seats 2) (gives (+ -) 24V)))
         (body lug (shape (box 1 1 1)) (frame face (at)))
         (assembly psu (instance c case (at (move 100 0 0))) (port dc (frame-of c out)) (port pe (frame-of c screw)) (earth pe))
         (assembly root (instance p psu (at (move 0 0 10))) (port plus (frame-of p dc/+)) (instance l lug (frame-of p dc/-) face))",
    )
    .unwrap();
    assert_eq!(at(&mut d, "(frame-of root/p dc/-)"), [102.0, 0.0, 15.0]);
    let (psu, root) = (d.assembly("psu").unwrap().clone(), d.assembly("root").unwrap().clone());
    let of = |p: &Port| p.pins.iter().map(|p| (p.name.clone(), p.of.clone().unwrap())).collect::<Vec<_>>();
    let there = |pin: &str, part: &str, of: &str| (pin.to_string(), (part.to_string(), of.to_string()));
    assert_eq!(of(&psu.ports.ports[0]), [there("+", "c", "out/+"), there("-", "c", "out/-")]);
    assert_eq!(psu.ports.ports[0].seats, 2, "what the part says of it still holds");
    assert_eq!(of(&psu.ports.ports[1]), [there("pe", "c", "screw")]);
    assert_eq!(of(&root.ports.ports[0]), [there("plus", "p", "dc/+")]);
    assert_eq!(facts(&d, &psu.ports), ["(earth pe)"]);
    let lug = root.instances[1].clone();
    assert_eq!(lug.at.t.map(|n| d.g.as_const(n).unwrap()), [102.0, 0.0, 15.0]);
    assert_eq!(lug.on.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(), ["p/c"], "it rides what the pin is on");
}

#[test]
fn supply_range_and_current_curve_are_distinct() {
    let d = part("(port p (at) (pins + -) (pitch 5)) (gives p (range 9V 12V) 3A)");
    assert_eq!(facts(&d, &d.body("b").unwrap().ports), ["(gives (p/+ p/-) (range 9V 12V) 3A)"]);
}

#[test]
fn what_the_pins_do_is_kept_as_said() {
    let amps = "(def rated 3A) ";
    let relay = "(body b (shape (box 9 9 9)) (states released pressed) (states \"24V\" \"12V\") (states hi lo)
        (port coil (at) (pins a1 a2) (pitch 5mm) (limit rated 250V) (takes (a1 a2) (range 20V 28V) 50mA (peak 0.1A) (load coil)) (flyback a2 a1) (flyback a1 a2 either-way) (flyback a2 a1 clamp))
        (port poles (at) (pins 1 2 3 4) (pitch 5mm) (joins 1 2 (when (powered coil/a1 coil/a2))) (joins 1 3 (when (unpowered coil/a1 coil/a2))) (joins 3 4 (opens (hold 5A) (trip 10A) 32V)) (limit (1 3) 6A))
        (port io (at) (pins en tx \"3V3\" gnd) (pitch 5mm) (signal en in 24V (no-pull) (undriven low) (stands 30V)) (signal tx out 3.3V uart-tx (sinks) (stands 3.6V)))
        (port again (at) (pins gnd \"3V3\" tx en) (pitch 5mm))
        (port pe (at))
        (gives (io/3V3 io/gnd) 3.3V 0.2A (trip 0.5A) (shared) (when (high io/en)))
        (gives (again/3V3 again/gnd) 3.3V 1A (most 1.6A))
        (port plug (at) (pins 1 2) (pitch 5mm) (takes ? 220V 5A ac alone) (limit 7A 250V ac (duty AC15 exact)) (limit (1 2) 2A 30V dc (duty DC1)))
        (takes (io/tx io/gnd) 24V 1A alone either-way (when hi)) (takes (io/tx io/gnd) 12V 2A alone either-way (when lo))
        (joins io again) (joins poles/1 poles/4 (ohms 1100) (when \"12V\" (powered coil/a1 coil/a2))) (earth pe origin) (unused poles/2 again))";
    let d = load(&format!("{amps}{relay}")).unwrap_or_else(|e| panic!("{e:?}"));
    let said = facts(&d, &d.body("b").unwrap().ports);
    let want = [
        "(port coil (limit 3A 250V))",
        "(takes (coil/a1 coil/a2) (range 20V 28V) 0.05A (peak 0.1A) (load coil))",
        "(flyback coil/a2 coil/a1)",
        "(flyback coil/a1 coil/a2 either-way)",
        "(flyback coil/a2 coil/a1 clamp)",
        "(joins poles/1 poles/2 (when (powered coil/a1 coil/a2)))",
        "(joins poles/1 poles/3 (when (unpowered coil/a1 coil/a2)))",
        "(joins poles/3 poles/4 (opens (hold 5A) (trip 10A) 32V))",
        "(limit (poles/1 poles/3) 6A)",
        "(signal io/en in 24V (no-pull) (undriven low) (stands 30V))",
        "(signal io/tx out 3.3V uart-tx (sinks) (stands 3.6V))",
        "(gives (io/3V3 io/gnd) 3.3V 0.2A (trip 0.5A) (shared) (when (high io/en)))",
        "(gives (again/3V3 again/gnd) 3.3V 1A (most 1.6A))",
        "(port plug (takes ? 220V 5A ac alone))",
        "(port plug (limit 7A 250V ac (duty AC15 exact)))",
        "(limit (plug/1 plug/2) 2A 30V dc (duty DC1))",
        "(takes (io/tx io/gnd) 24V 1A either-way alone (when hi))",
        "(takes (io/tx io/gnd) 12V 2A either-way alone (when lo))",
        "(joins io/en again/en)",
        "(joins io/tx again/tx)",
        "(joins io/3V3 again/3V3)",
        "(joins io/gnd again/gnd)",
        "(joins poles/1 poles/4 (ohms 1100) (when 12V (powered coil/a1 coil/a2)))",
        "(earth pe origin)",
        "(unused poles/2 again/gnd again/3V3 again/tx again/en)",
    ];
    assert_eq!(said, want);
}

#[test]
fn breaking_volts_keep_their_kind() {
    for volts in ["250V ac 150V dc", "32V dc", "250V ac"] {
        let d = load(&format!("(body b (shape (box 9 9 9)) (port p (at) (pins a b) (pitch 2) (joins a b (opens (hold 4A) {volts}))))")).unwrap();
        assert_eq!(facts(&d, &d.body("b").unwrap().ports), [format!("(joins p/a p/b (opens (hold 4A) {volts}))")]);
    }
}

#[test]
fn a_starting_pulse_and_a_fuse_keep_their_times() {
    let d = part("(port p (at) (pins a b c) (pitch 2) (takes (a b) 12V 1A (peak 10A 10ms)) (joins a c (opens (hold 5A) (at 10A 150ms 5s) 32V dc)))");
    assert_eq!(facts(&d, &d.body("b").unwrap().ports), ["(takes (p/a p/b) 12V 1A (peak 10A 0.01s))", "(joins p/a p/c (opens (hold 5A) (at 10A 0.15s 5s) 32V dc))"]);
}

#[test]
fn printed_high_limits() {
    for way in ["in", "both"] {
        let d = part(&format!("(port p (at) (pins s) (signal s {way} (range 2V 5V) pwm (stands 5V)))"));
        assert_eq!(facts(&d, &d.body("b").unwrap().ports), [format!("(signal p {way} (range 2V 5V) pwm (stands 5V))")]);
    }
}

#[test]
fn what_a_logic_input_draws() {
    let d = part("(port p (at) (pins s) (signal s in 5V (pulled-down 10kohm) (leakage 1mA)))");
    assert_eq!(facts(&d, &d.body("b").unwrap().ports), ["(signal p in 5V (pulled-down 10000ohm) (leakage 0.001A))"]);
}

#[test]
fn a_port_that_cannot_be_is_refused() {
    let two = "(port p (at) (pins a b) (pitch 2))";
    for (clauses, says) in [
        (format!("{two} (joins p/a p/b (opens (hold 5A) (at 10A 5s 150ms)))"), "opening times in order"),
        (format!("{two} (joins p/a p/b (opens (hold 5A) (at 5A 150ms 5s)))"), "must exceed"),
        (format!("{two} (takes p 12V 1A (peak 10A 0ms))"), "duration of the peak"),
        (format!("{two} (joins p/a p/b (opens 32V dc 64V dc))"), "give one breaking voltage"),
        (format!("{two} (joins p/a p/b (opens 250V 32V dc))"), "give one breaking voltage"),
        ("(port p (at) (pins a a) (pitch 2))".to_string(), "port 'p' has two pins 'a'"),
        (format!("{two} (port p (at))"), "duplicate frame 'p'"),
        ("(port p (at) (pins a b))".into(), "has 2 pins in a row: say how far apart"),
        ("(port p (at) (pins a b c) (pitch 2) (rows 2 2 row-major))".into(), "the 3 pins of port 'p' do not fill 2 rows"),
        ("(port p (at) (pins 5V gnd) (pitch 2))".into(), "goes in quotes: \"5V\""),
        ("(port p (at) (pins a b) (pitch 2) (seat 2))".into(), "bad (seat ...) in port 'p'"),
        ("(port p (at) (takes-wire (contact (awg 24 20)) (over 1mm)))".into(), "beside (contact ...)"),
        ("(port p (at) (takes-wire (contact (awg 24 20)) (awg 28 26)))".into(), "a size is of one contact"),
        ("(port p (at) (takes-wire (contact (awg 24 20) (strip 3mm))))".into(), "are the port's, beside it"),
        ("(port p (at) (takes-wire (contact (ferrules no))))".into(), "are the port's, beside it"),
        ("(port p (at) (mates nothing))".into(), "no body or assembly named 'nothing'"),
        ("(port p (at) (crimp nut) (takes-wire (awg 24 20)) (limit as-wire))".into(), "say it on that contact"),
        ("(port p (at) (mates nut (crimp nut)) (takes-wire (awg 24 20)) (limit as-wire))".into(), "say it on that contact"),
        ("(port p (at) (leads) (crimp nut))".into(), "fixed leads do not take a mate or a crimp"),
        ("(port p (at) (leads (vec 1) 80mm) (crimp nut))".into(), "fixed leads do not take a mate or a crimp"),
        (format!("{two} (takes (a b) 5V)"), "on the part a pin is PORT/PIN: p/a"),
        (format!("{two} (takes (p/a p/c) 5V)"), "port 'p' has no pin 'c'"),
        (format!("{two} (takes p/a 5V)"), "name the return as well"),
        (format!("{two} (frame p/a (at))"), "'p/a' is a frame, and a pin of port 'p'"),
        (format!("{two} (takes p 5V) (joins p/a p/b (when (powered p/a p/a)))"), "'p/a' is named twice"),
        ("(port p (at) (pins (for i (range 0) i)) (limit 3A))".into(), "port 'p' has a (pins ...) that names none"),
        (format!("{two} (limit () 3A)"), "() names no pins"),
        (format!("{two} (takes p (range high 20V) 1A)"), "the range 28V to 20V runs from its most to its least"),
        (format!("{two} (limit p 1A 24V dc (duty AC15))"), "give amps, volts and matching ac or dc"),
        (format!("{two} (takes p (load drive))"), "say (load coil), (load motor) or (load resistive)"),
        (format!("{two} (takes p high (peak -1A))"), "peak is not under 0, and is not -1A"),
        (format!("{two} (gives p 5V 1A (trip 2A) (most 2A))"), "a source stays off, (trip 10A), or goes on feeding"),
        (format!("{two} (gives p -5V)"), "volts is over 0, not -5V"),
        ("(port p (at) (pins a b) (pitch 0))".into(), "a pitch is over 0, not 0mm"),
        ("(port p (at) (leads (vec 1) -10mm))".into(), "the leads' length is over 0, not -10mm"),
        (format!("{two} (signal p/a out (range 2V 5V))"), "not said of an out"),
        (format!("{two} (signal p/a in (range 5V 2V))"), "most to its least"),
        (format!("{two} (signal p/a in (range 2V 5V) 3V)"), "said twice"),
        (format!("{two} (signal p/a out ?)"), "? is no pin's name"),
        (format!("{two} (states 24V 12V)"), "goes in quotes: \"24V\""),
        ("(hold h (at) (face 2))".into(), "hold 'h' does not say how much of a wire it holds straight"),
        ("(hold h (at) (grip 2kg))".into(), "a grip"),
        ("(hold h (at) (grip 2) (tie 1))".into(), "goes round what is under its face: say the (face MM) and how (wide MM) it is"),
        (format!("{two} (hold p (at) (grip 2))"), "duplicate frame 'p'"),
        (format!("{two} (takes p 5V alone)"), "say alone on each (takes ...)"),
        (format!("{two} (takes p 5V alone) (takes p 9V alone)"), "no other way into the part is"),
        (
            format!("{two} (port q (at) (pins a b) (pitch 2)) (takes p 5V alone) (takes q 5V alone) (takes q 9V)"),
            "and not on line 1, at another of its ratings: say alone on both, or on neither",
        ),
        (format!("{two} (gives ?)"), "inside a two-pin port"),
        ("(port p (at) (pins a b c) (pitch 2) (gives ?))".into(), "inside a two-pin port"),
        ("(port p (at) (pins a b) (pitch 2) (gives ? 5V))".into(), "inside a two-pin port"),
        (format!("{two} (takes ? 5V)"), "? stands for the pins of a port, inside it"),
        (format!("{two} (takes p 5)"), "takes volts and amps, each with its unit, and 5 is neither"),
        (format!("{two} (takes p 5V 2A (peak 1A))"), "its amps, 2A, is over its peak, 1A"),
        (format!("{two} (gives p (range 6V 5V))"), "runs from its most to its least"),
        (format!("{two} (takes p (range 9V 6A 24V 3A) 2A)"), "said twice"),
        (format!("{two} (takes p (range 9V 6A 24V))"), "is neither (range 9V 36V) nor"),
        (format!("{two} (takes p (range 24V 3A 9V 6A))"), "its volts rise from point to point"),
        (format!("{two} (gives p 24V (range 85V 3A 115V 4A))"), "are those on its input: say which"),
        (format!("{two} (takes p 5V (when shut))"), "the part has no state 'shut'"),
        (format!("{two} (states on off) (takes p 5V) (takes p 9V (when on (powered p/a p/b)))"), "goes by how one switch is set, a state of (states ...)"),
        (format!("{two} (states on off) (takes p 1A (when on)) (takes p 9V (when off))"), "a switch sets which volts a part takes"),
        (format!("{two} (states on off) (takes p 5V (when on)) (takes p 9V (when off on))"), "goes by how one switch is set"),
        (format!("{two} (states on off) (takes p 5V (when on)) (takes p 9V)"), "say for each (takes ...) on those pins at which of on, off"),
        (format!("{two} (states on off) (takes p 5V (when on))"), "nothing says what is taken at 'off'"),
        (format!("{two} (states on off) (takes p 5V (when on)) (takes p 9V (when off)) (joins p/a p/b (when on))"), "opens, closes or feeds nothing else"),
        (
            format!("{two} (port q (at) (pins a b) (pitch 2)) (states on off) (takes p 5V (when on)) (takes p 9V (when off)) (gives q 24V (when off))"),
            "opens, closes or feeds nothing else",
        ),
        (format!("{two} (limit p (range 9V 6A 24V 3A))"), "of what gives or takes"),
        (format!("{two} (signal p/a out 5V (stands 6V))"), "only an out that sinks"),
        (format!("{two} (signal p/a in 5V (pulled-up 0ohm))"), "positive pull resistance"),
        (format!("{two} (signal p/a out 5V (leakage 5uA))"), "is not said of an out"),
        (format!("{two} (signal p/a out 5V (pulled-up))"), "(pulled-up) is not said of an out"),
        (format!("{two} (signal p/a in 5V (no-pull) (pulled-up))"), "(pulled-up) says again"),
        (format!("{two} (joins p/a p/b (when shut))"), "the part has no state 'shut'"),
        (format!("{two} (joins p/a p/b (when (powered p/a p/b)))"), "no (takes ...) says what load is on those pins"),
        (format!("{two} (joins p/a p/b (when (unpowered p/a p/b)))"), "no (takes ...) says what load is on those pins"),
        (format!("{two} (port q (at) (pins a c) (pitch 2)) (joins p q)"), "'p' has the pins a b, and 'q' a c"),
    ] {
        let e = load(&format!("(param high 28V) (body nut (shape (box 1 1 1))) (body b (shape (box 9 9 9)) {clauses})")).err().unwrap_or_else(|| panic!("{clauses} loads"));
        let said = format!("{} | {}", e.message, e.hint.unwrap_or_default());
        assert!(said.contains(says), "{clauses}: {said}");
    }
    let e = load("(body b (shape (box 9 9 9)) (port p (at))) (assembly root (instance p b) (port p (at)))").err().unwrap();
    assert!(e.message.contains("both named 'p'"), "{e:?}");
    let e = load("(body b (shape (box 9 9 9)) (port p (at))) (assembly root (instance i b) (port q (frame-of i p) (pins x)))").err().unwrap();
    assert!(e.message.contains("'p' is a port of 'i'"), "{e:?}");
    // A part's name where its instance's was meant would make a plain frame of it.
    for (root, says) in [
        ("(instance i b) (port q (frame-of b p))", "passed on from where it is placed, (port q (frame-of i p))"),
        ("(instance i b) (port q (frame-of b p/2))", "(port q (frame-of i p/2))"),
        ("(port q (frame-of b p))", "(instance NAME b), and then (port q (frame-of NAME p))"),
    ] {
        let e = load(&format!("(body b (shape (box 9 9 9)) (port p (at) (pins 1 2) (pitch 2))) (assembly root {root})")).err().unwrap_or_else(|| panic!("{root} loads"));
        assert!(e.message.contains(says), "{e:?}");
    }
}

/// A port with no frame is told so; one whose frame is a function of the model's own, named as a clause is, has one.
#[test]
fn a_port_says_where_it_is() {
    let port = "(body b (shape (box 9 9 9)) (port p (lead 7) (pins a b) (pitch 2)))";
    let e = load(port).err().unwrap();
    assert!(e.message.contains("'p' has no FRAME before (lead 7)"), "{e:?}");
    let mut d = load(&format!("(fn lead (x) (at (move x 0 0))) {port}")).unwrap();
    assert_eq!(at(&mut d, "(frame-of b p)"), [7.0, 0.0, 0.0]);
}

/// A body drawn over a bought part has its ports, and all that is said of them; not what is said of others.
#[test]
fn a_body_takes_the_ports_of_what_it_is_drawn_over() {
    let d = load(
        "(body bought (shape (box 9 9 9)) (states on off) (port in (at (move 0 0 5)) (pins + -) (pitch 4mm) (seats 2) (takes (+ -) 24V 1A)) (port out (at) (pins a b) (pitch 2mm))
           (joins in/+ out/a (when on)) (signal out/b out 5V))
         (assembly sold (instance it bought) (port feed (frame-of it in)))
         (body trimmed (shape (max (shape-of bought) z)) (port power (frame-of bought in)) (port out (frame-of bought out)))
         (body half (shape (box 9 9 2)) (port feed (frame-of sold feed)))",
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    let trimmed = &d.body("trimmed").unwrap().ports;
    assert_eq!((trimmed.ports[0].pins.len(), trimmed.ports[0].seats), (2, 2));
    assert_eq!(facts(&d, trimmed), ["(takes (power/+ power/-) 24V 1A)", "(joins power/+ out/a (when on))", "(signal out/b out 5V)"]);
    assert_eq!(trimmed.states, [["on", "off"]]);
    assert_eq!(facts(&d, &d.body("half").unwrap().ports), ["(takes (feed/+ feed/-) 24V 1A)"]);
}

/// A supply drawn with its cord alone gives what it gives, while an input that is not there has power. A contact closed by what is not there is none.
#[test]
fn a_supply_without_its_input_still_waits_for_it() {
    let d = load(
        "(body brick (shape (box 9 9 9)) (port in (at (move 0 0 5)) (pins l n) (pitch 4) (takes (l n) 230V 1A ac)) (port out (at) (pins + -) (pitch 2) (gives (+ -) 12V 5A (when (powered in/l in/n))))
           (port aux (at (move 0 3 0)) (pins 1 2) (pitch 2)) (joins aux/1 aux/2 (when (powered in/l in/n))))
         (body cord (shape (box 9 9 2)) (port out (frame-of brick out)) (port aux (frame-of brick aux)))",
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    let cord = &d.body("cord").unwrap().ports;
    assert_eq!(facts(&d, cord), ["(gives (out/+ out/-) 12V 5A (when (powered in/l in/n)))"]);
    assert!(matches!(&cord.facts[0].says, Says::Gives { when, .. } if matches!(&when[..], [When::Elsewhere(_)])), "{:?}", cord.facts[0].says);
}

/// Of an assembly of two alike, each load and each contact stays its own part's: nothing is joined across them, and what the
/// assembly says itself is said too.
#[test]
fn a_body_over_two_alike_keeps_them_apart() {
    let over = |ports: &str, says: &str| {
        let d = load(&format!(
            "(body unit (shape (box 9 9 9)) (states shut open) (port feed (at (move 0 0 5)) (pins + -) (pitch 4) (takes (+ -) 24V 1A) (limit 3A)) (port linked (at (move 0 3 5)) (pins a b) (pitch 4))
               (joins feed/+ linked/a (when shut)))
             (assembly pair (instance left unit (at (move -10 0 0))) (instance right unit (at (move 10 0 0)))
               (port p (frame-of left feed)) (port q (frame-of right feed)) (port r (frame-of right linked)) (limit (p/+ q/+) 5A))
             (assembly cased (instance inner pair) (port p (frame-of inner p)) (port q (frame-of inner q)) (port r (frame-of inner r)))
             (body over (shape (box 30 9 9)) {ports} {says}) (body cover (shape (box 30 9 9)) {})",
            ports.replace("pair", "cased")
        ))
        .unwrap_or_else(|e| panic!("{e:?}"));
        let said = |body: &str| {
            let ports = &d.body(body).unwrap().ports;
            let mut said = facts(&d, ports);
            said.sort();
            (said, ports.states.len())
        };
        if says.is_empty() {
            assert_eq!(said("over").0.iter().map(|s| s.replace("pair/", "cased/inner/")).collect::<Vec<_>>(), said("cover").0, "however deep it is");
        }
        said("over")
    };
    let [p, q, r] = ["p", "q", "r"].map(|n| format!("(port {n} (frame-of pair {n}))"));
    let all =
        ["(joins q/+ r/a (when pair/right/shut))", "(limit (p/+ q/+) 5A)", "(port p (limit 3A))", "(port q (limit 3A))", "(takes (p/+ p/-) 24V 1A)", "(takes (q/+ q/-) 24V 1A)"];
    assert_eq!(over(&format!("{p} {q} {r}"), ""), (all.map(String::from).to_vec(), 2));
    assert_eq!(over(&format!("{r} {q} {p}"), "").0, all);
    assert_eq!(over(&format!("{p} {r}"), "").0, ["(port p (limit 3A))", "(takes (p/+ p/-) 24V 1A)"], "none of them is joined to the other");
    assert_eq!(over(&p, "(takes (p/+ p/-) 24V 1A)").0, ["(port p (limit 3A))", "(takes (p/+ p/-) 24V 1A)"], "what is said again is said once");
}

/// Of a part of another file too, by the name it is imported under.
#[test]
fn a_body_takes_the_ports_of_an_imported_part() {
    let dir = Scratch::new("ports-over-an-import");
    let path = dir.join("model.ink");
    std::fs::write(dir.join("bought.ink"), "(import \"std\") (body part (shape (box 9 9 9)) (port in (at (move 0 0 5)) (pins + -) (pitch 4) (takes (+ -) 24V 1A)))").unwrap();
    std::fs::write(&path, "(import \"std\") (import \"bought.ink\" as b) (body trimmed (shape (max (shape-of b.part) z)) (port in (frame-of b.part in)))").unwrap();
    let d = Doc::load_file_in(&CORE, &path, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(facts(&d, &d.body("trimmed").unwrap().ports), ["(takes (in/+ in/-) 24V 1A)"]);
}

#[test]
fn amps_that_go_by_the_volts() {
    let d = part(
        "(port in (at) (pins l n) (pitch 5) (takes (l n) (range 85V 1.9A 115V 1.6A 230V 0.8A) ac))
         (port out (at (move 0 9 0)) (pins + -) (pitch 5)
           (gives (+ -) 24V (range 85V 3.6A 115V 4.5A 264V 4.5A) (when (powered in/l in/n))))",
    );
    let body = d.body("b").unwrap();
    assert_eq!(
        facts(&d, &body.ports),
        ["(takes (in/l in/n) (range 85V 1.9A 115V 1.6A 230V 0.8A) ac)", "(gives (out/+ out/-) 24V (range 85V 3.6A 115V 4.5A 264V 4.5A) (when (powered in/l in/n)))",]
    );
}

/// Amps that go by how warm it is there, as points or as a list of them that a record gives.
#[test]
fn amps_by_the_warmth_around() {
    let part = |facts: &str| load(&format!("(def table (vec (vec 20degC 27A) (vec 65degC 23A))) (body b (shape (box 9 9 9)) (port p (at) (pins a b) (pitch 2) {facts}))"));
    for (said, want) in [
        (
            "(joins a b (opens (hold 30A (range table)) (trip 40A (range 25degC 40.5A)) 32V))",
            "(joins p/a p/b (opens (hold 30A (range 20degC 27A 65degC 23A)) (trip 40A (range 25degC 40.5A)) 32V))",
        ),
        ("(limit (range -5degC 17A 60degC 14.7A) 16A 277V ac)", "(port p (limit 16A (range -5degC 17A 60degC 14.7A) 277V ac))"),
        ("(gives (a b) 24V 14.6A (ambient -25degC 1 50degC 1 70degC 0.6) (trip 20A))", "(gives (p/a p/b) 24V 14.6A (ambient -25degC 1 50degC 1 70degC 0.6) (trip 20A))"),
        ("(states flat upright) (gives (a b) 24V 14.6A (ambient 50degC 1 (when flat)))", "(gives (p/a p/b) 24V 14.6A (ambient 50degC 1 (when flat)))"),
    ] {
        let d = part(said).unwrap_or_else(|e| panic!("{said}: {e:?}"));
        assert_eq!(facts(&d, &d.body("b").unwrap().ports), [want]);
    }
    for (facts, says) in [
        ("(joins a b (opens (hold 30A (range 20degC 23A 65degC 27A))))", "its hold rises as it gets warmer"),
        ("(joins a b (opens (hold 30A (range 65degC 23A 20degC 27A))))", "it gets warmer from point to point"),
        ("(joins a b (opens (hold 30A (range 20degC 27A 65degC))))", "each with its degC"),
        ("(joins a b (opens (hold 30A (range 20V 27A))))", "hold"),
        ("(joins a b (opens (hold 20A (range table)) (trip 20A)))", "its hold, 20A, is not under its trip, 20A"),
        ("(joins a b (opens (hold 6A (range 20degC 6A 60degC 5A)) (trip 8A (range 20degC 8A 60degC 3A))))", "is not under its trip, 3A at 60 degC"),
        ("(joins a b (opens (hold 5A) (trip 8A (range 20degC 8A 60degC 3A))))", "is not under its trip, 3A at 60 degC"),
        ("(joins a b (opens (hold 5A) (hold 6A)))", "more than one (hold ...)"),
        ("(joins a b (opens (hold 12A (range 10degC 6A 60degC 2A)) (trip 9A (range 10degC 9A 60degC 3A))))", "its hold, 12A, is not under its trip, 9A"),
        ("(joins a b (opens (hold 9A) (trip 9A)))", "its hold, 9A, is not under its trip, 9A"),
        ("(joins a b (opens (hold (range table))))", "say its hold at any temperature first"),
        ("(limit (range table))", "say its limit at any temperature first"),
        ("(limit 5A 6A (range table))", "said twice"),
        ("(gives (a b) 24V 14.6A (ambient 50degC 1 (when flat)))", "no state 'flat'"),
        ("(gives (a b) 24V 14.6A (ambient 50degC 1 (when (powered a b))))", "how it is mounted"),
        ("(gives (a b) 24V 14.6A (ambient 50degC 1.2))", "a number from 0 to 1"),
        ("(gives (a b) 24V 14.6A (ambient 50degC 5A))", "a number from 0 to 1"),
    ] {
        let e = part(facts).err().unwrap_or_else(|| panic!("{facts} loads"));
        assert!(e.message.contains(says), "{facts}: {}", e.message);
    }
    // Of a wiring: one, or its coldest and its warmest.
    let around = |said: &str| load(&format!("(assembly root (wiring w {said}))")).map(|d| d.assembly("root").unwrap().wirings[0].ambient_c);
    assert_eq!(around("(ambient 40degC)").unwrap(), Some([40.0, 40.0]));
    assert_eq!(around("(ambient -5degC 40degC)").unwrap(), Some([-5.0, 40.0]));
    assert!(around("(ambient 40degC 5degC)").unwrap_err().message.contains("(ambient 5degC 40degC)"));
}

#[test]
fn typical_current_and_peak_round_trip_separately() {
    for draw in [r#"2A (typical "Maker" 230V)"#, "2A (peak 3A typical)", "2A typical (peak 3A)"] {
        let d = part(&format!("(port p (at) (pins a b) (pitch 5) (takes (a b) 230V {draw}))"));
        assert_eq!(facts(&d, &d.body("b").unwrap().ports), [format!("(takes (p/a p/b) 230V {draw})")]);
    }
}
