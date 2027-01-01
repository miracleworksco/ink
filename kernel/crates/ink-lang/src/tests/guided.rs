//! Wires through cable chains, and wires on what moves (build/wiring/guided.rs).
use super::*;

/// A chain of 20 mm links round 30 mm, its first end on the bed and its last on a carriage that goes 240 mm. The second
/// link has a divider and a shelf in it.
const PARTS: &str = r#"(import "std") (t-span 0 1s)
    (def side (vec 11 12))
    (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
      (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
    (body fitted (shape (min (shape-of link) (box-bounds 7 13 -2 -1 -6 6) (box-bounds 7 13 -11 -2 -0.5 0.5)))
      (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8 lanes (vec (vec -11 1 -6 6) (vec 2 11 -6 -0.5) (vec 2 11 0.5 6))))
      (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
    (body post (shape (box-bounds -8 0 -15 15 -12 12)) (frame chain (at (rot-x 90))) (port p (axes (origin -90 0 0) (x 0 1 0) (z 1 0 0)) (pins a b c) (pitch 6) (lead 3)))
    (def travel (- (* 240 (/ t 1s)) 120))"#;

/// A machine with this for its chain, between the bed and the carriage, and these clauses.
pub(super) fn in_chain(chain: &str, clauses: &str) -> String {
    format!("{PARTS} (assembly root (instance low post) (instance high post (at (rot-x 180) (move travel 0 60))) (drive chain {chain}) {clauses})")
}

fn load(member: &str, clauses: &str) -> R<Doc> {
    let src = format!(
        "{PARTS} (assembly root (instance low post) (instance high post (at (rot-x 180) (move travel 0 60)))
           (drive chain (cable-chain {member} 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180)))) {clauses})"
    );
    wiring::lies(&src)
}

fn wired(member: &str, clauses: &str) -> (Doc, Arc<crate::wiring::Wiring>) {
    let d = load(member, clauses).unwrap_or_else(|e| panic!("{clauses}: {} {:?}", e.message, e.hint));
    let w = d.assembly("root").unwrap().wirings[0].clone();
    (d, w)
}

fn no(clauses: &str) -> String {
    let e = load("link", clauses).err().unwrap_or_else(|| panic!("{clauses} loads"));
    format!("{} | {}", e.message, e.hint.unwrap_or_default())
}

fn at(d: &Doc, node: NodeId, p: [f64; 3], t: f64) -> f64 {
    eval_point(&Tape::new(&d.g, node), &Ctx { t, ..d.load_ctx() }, p)
}

#[test]
fn a_flat_cable_bend_stays_far_from_the_opposite_side_of_its_circle() {
    let src = r#"(import "std") (t-span 0 1s)
        (def angle (+ 1e-9 (* 1.5 pi (/ t 1s))))
        (def bend (cable-piece (path-arc (vec 0 0 0) (vec 0 0 1) 16 (vec 1 0 0) angle) 0.7))"#;
    let d = wiring::lies(src).unwrap();
    let Some(Value::Field(bend, _)) = d.def("bend") else { panic!() };
    assert!(at(&d, *bend, [-16., 0., 0.], 0.) > 1.);
    // Material inside the short bend, and past the mid-plane of a three-quarter turn.
    assert!(at(&d, *bend, [11., 11., 0.], 1. / 3.) < 0.);
    assert!(at(&d, *bend, [-8., -14., 0.], 1.) < 0.);
}

fn placed(d: &mut Doc, path: &str) -> NodeId {
    let item = d.items(path).unwrap()[0].clone();
    d.placed_field(&item)
}

fn holds(d: &mut Doc, name: &str) -> bool {
    let claim = d.asserts.iter().find(|a| a.name == name).unwrap_or_else(|| panic!("{name}: {:?}", d.asserts.iter().map(|a| &a.name).collect::<Vec<_>>())).claim.clone();
    match claim {
        Claim::Value(v, _, least) => d.load_value(v).unwrap() >= least,
        _ => panic!("{name}"),
    }
}

const TWO: &str = "(wiring loom (wire one low/p/a high/p/a (fep-wire 24) chain) (wire two high/p/b low/p/b (pvc-wire 20) chain (length 640)))";

/// From the bed into the chain, or from the carriage: the stretches meet at each clamp, straight on, at every moment, and
/// add up to the wire.
#[test]
fn a_wire_goes_through_a_chain_in_its_way_without_a_step() {
    let (mut d, w) = wired("link", TWO);
    for wire in &w.wires {
        let (name, r) = (&wire.name, wire.make.radius);
        let bodies: Vec<&str> = wire.stretches.iter().map(|s| s.body.as_str()).collect();
        assert_eq!(bodies, [format!("{name}-1"), format!("{name}-2"), format!("{name}-3")]);
        assert!((wire.stretches.iter().map(|s| s.length).sum::<f64>() - wire.length).abs() < 1e-9);
        let Some((chain, [x, h])) = &wire.stretches[1].chain else { panic!("its middle lies in the chain") };
        assert!(chain == "chain" && wire.holds.len() == 1);
        let made: Vec<NodeId> = bodies.iter().map(|b| placed(&mut d, &format!("root/loom/{b}"))).collect();
        let (bed, carriage) = if name == "one" { (made[0], made[2]) } else { (made[2], made[0]) };
        for t in [0.0, 0.3, 0.5, 0.77, 1.0] {
            // The hinges are at the origin and 60 over the carriage's, the bend's inside between them; its pins along y.
            for (free, end) in [(bed, [0.0, -x, *h]), (carriage, [240.0 * t - 120.0, -x, 60.0 - h])] {
                for along in [-6.0, 0.0] {
                    let p = [end[0] + along, end[1], end[2]];
                    assert!((at(&d, free, p, t) + r.min(-along)).abs() < 2e-3, "{name} outside the chain at {t}: {} at {p:?}", at(&d, free, p, t));
                }
                for along in [0.0, 6.0] {
                    let p = [end[0] + along, end[1], end[2]];
                    assert!((at(&d, made[1], p, t) + r).abs() < 2e-3, "{name} in the chain at {t}: {} at {p:?}", at(&d, made[1], p, t));
                }
            }
        }
    }
    assert!((w.wires[1].length - 640.0).abs() < 1e-6 && w.wires[1].name == "two" || (w.wires[0].length - 640.0).abs() < 1e-6, "{:?}", w.wires);
    for claim in ["fits", "fill"] {
        assert!(holds(&mut d, &format!("wiring:root/chain/{claim}")), "{claim}");
    }
    // Nobody says how tight these may bend while they move, and the claim says that.
    let bend = d.asserts.iter().find(|a| a.name == "wiring:root/chain/bend/one").unwrap().claim.clone();
    let Claim::Value(v, ..) = bend else { panic!("a number") };
    let why = d.solves_read(&[v]).into_iter().find_map(|i| d.show_guard(i, &d.load_ctx())?.err());
    assert!(why.is_some_and(|why| why.contains("says no bend for a wire that moves")));
}

/// An earth keeps its stripe along the chain's pins, straight or bent, wherever the chain stands.
#[test]
fn a_stripe_goes_round_with_the_chain() {
    let (mut d, w) = wired("link", "(wiring loom (wire one low/p/a high/p/a (fep-wire 24 \"green-yellow\") chain))");
    let (r, Some((_, [x, h]))) = (w.wires[0].make.radius, w.wires[0].stretches[1].chain.clone()) else { panic!("its middle lies in the chain") };
    let item = d.items("root/loom/one-2").unwrap()[0].clone();
    let Value::Vec(rgb) = item.attrs.iter().find(|(k, _)| k == "color").unwrap().1.clone() else { panic!("three numbers") };
    let Value::Field(red, _) = rgb[0] else { panic!("a number") };
    let red = d.place(red, &item);
    for t in [0.0, 0.5, 1.0] {
        // In the bed's run and in the carriage's, 6 mm in: beside it along the pins, and over it.
        for [along, up] in [[6.0, h], [240.0 * t - 114.0, 60.0 - h]] {
            let [beside, over] = [[0.95 * r, 0.0], [0.0, 0.95 * r]].map(|[y, z]| at(&d, red, [along, y - x, up + z], t));
            assert!(beside > over + 0.3, "{beside} {over} at {t}");
        }
    }
}

/// A run lifted over an edge first bends by the least its links let it: that round is the wire's too.
#[test]
fn a_wire_bends_where_its_chain_starts_to_climb() {
    let d = machine(
        "(def far (- (* 300 (/ t 1s)) 210)) (assembly root (instance low post) (instance high post (at (rot-x 180) (move far 0 64)))
           (drive chain (cable-chain link 24) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180))) (climb low (vec 160 0 -4) 60))
           (wiring loom (wire one low/p/b high/p/b (wire-make 1 8 10 100 200 \"demo\" (vec \"moving-bend\" 28.5)) chain) (within chain (seat one 0 0))))",
    )
    .unwrap_or_else(|e| panic!("{}", e.message));
    let Claim::Value(v, ..) = d.asserts.iter().find(|a| a.name == "wiring:root/chain/bend/one").unwrap().claim else { panic!("a number") };
    let spare = |t: f64| eval_point(&Tape::new(&d.g, v), &Ctx { t, ..d.load_ctx() }, [0.0; 3]);
    assert!((spare(0.9) + 0.5).abs() < 1e-9, "{}", spare(0.9));
}

/// A divider and a shelf are rooms of their own, and no wire is in them.
#[test]
fn wires_keep_out_of_a_chains_dividers() {
    let wires = ["a", "b", "c"].map(|p| format!("(wire {p} low/p/{p} high/p/{p} (wire-make 1.5 12 10 100 200 (vec \"moving-bend\" 20)) chain)")).join(" ");
    let (mut d, w) = wired("link fitted", &format!("(wiring loom {wires})"));
    let seats: Vec<[f64; 2]> = w.wires.iter().map(|w| w.stretches[1].chain.as_ref().unwrap().1).collect();
    assert_eq!(seats.len(), 3);
    assert!(holds(&mut d, "wiring:root/chain/fits") && holds(&mut d, "wiring:root/chain/bend/a"), "{seats:?}");
}

#[test]
fn seats_by_hand_are_kept_and_claimed_as_they_are() {
    let within = |said: &str| format!("{} (within chain {said}))", &TWO[..TWO.len() - 1]);
    let (mut d, w) = wired("link", &within("(rows (two one))"));
    let x = |w: &crate::wiring::Wiring, n: &str| w.wires.iter().find(|x| x.name == n).unwrap().stretches[1].chain.as_ref().unwrap().1;
    assert!(x(&w, "two")[0] < x(&w, "one")[0] && holds(&mut d, "wiring:root/chain/fits"));
    let (mut d, w) = wired("link", &within("(seat one 0 5.5)"));
    assert_eq!(x(&w, "one"), [0.0, 5.5]);
    assert!(!holds(&mut d, "wiring:root/chain/fits"), "it is in the wall");
    assert!(no(&within("(rows (one))")).contains("leave out wire 'two'"));
    assert!(no(&within("(rows (one two one))")).contains("two places in 'chain'"));
    // Said again in a clause of its own is as wrong.
    for said in ["(seat one 0 0) (seat two 6 0)) (within chain (seat one 3 0)", "(rows (one two))) (within chain (seat one 3 0)"] {
        assert!(no(&within(said)).contains("two places in 'chain'"), "{said}");
    }
}

/// An assembly of these parts, as it loads.
fn machine(assembly: &str) -> R<Doc> {
    wiring::lies(&format!("{PARTS} {assembly}"))
}

/// What moves together does so in its formulas, and not at the moments someone looks: a step aside between two of them parts
/// a wire, and clamps that go aside of each other let none through.
#[test]
fn a_wire_never_parts_between_two_moments() {
    let slide = |aside: &str, clamp: &str, more: &str| {
        format!(
            "(def aside {aside}) (assembly root (instance low post) (instance high post (at (rot-x 180) (move travel 0 60))) (instance tip post (at (rot-x 180) (move travel aside 60)))
               (drive chain (cable-chain link 18) {more} (clamp low chain) (clamp {clamp} (at (rot-x 90) (rot-x 180))))
               (wiring loom (wire one low/p/b tip/p/b (fep-wire 24) chain)))"
        )
    };
    machine(&slide("0", "high", "")).unwrap();
    let e = machine(&slide("(max 0 (- 20 (* 2000 (abs (- (/ t 1s) 0.515625)))))", "high", "")).err().expect("it steps aside");
    assert!(e.message.contains("move apart"), "{}", e.message);
    let e = machine(&slide("(* 4 (/ t 1s))", "tip", "(fit 5)")).err().expect("its clamps go aside");
    assert!(e.message.contains("4.000 mm aside"), "{}", e.message);
    // Both are carried along one path, each by a sum of its own.
    let carried = "(def carry (let ((u (/ t 1s))) (* 200 u u u (+ 10 (* u (- (* 6 u) 15))))))
        (assembly root (instance low post (at (move 0 5 0) (move 0 carry 0))) (instance high post (at (rot-x 180) (move travel 2.5 60) (move 0 (- carry 1.257) 0) (move 0 3.757 0)))
          (drive chain (cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180)))) (wiring loom (wire one low/p/b high/p/b (fep-wire 24) chain)))";
    machine(carried).unwrap_or_else(|e| panic!("{}", e.message));
}

/// A chain whose clamps both move goes no farther than either of them sees it: a wire past where it ever comes lies as if it
/// were not there, and one in its way is refused.
#[test]
fn a_chain_between_two_that_move_takes_only_its_own_room() {
    let beside = |x: f64, y: f64| {
        machine(&format!(
            "(def carry (* 100 (/ t 1s))) (body stub (shape (box-bounds -5 5 -8 0 -5 5)) (port p (axes (origin 0 0 0) (x 1 0 0) (z 0 1 0)) (pins a) (lead 3)))
             (assembly root (instance low post (at (move 0 carry 0))) (instance high post (at (rot-x 180) (move travel carry 60)))
               (drive chain (cable-chain link 18) (clamp high (at (rot-x 90) (rot-x 180))) (clamp low chain))
               (instance from stub (at (move {x} {y} 30))) (instance to stub (at (rot-z 180) (move {x} 140 30)))
               (wiring loom (wire one from/p/a to/p/a (fep-wire 24))))"
        ))
    };
    beside(300.0, -40.0).unwrap();
    // (Its end in the way, which is seen at once.)
    let e = beside(150.0, 50.0).err().expect("the chain comes by");
    assert!(e.message.contains("'one'"), "{}", e.message);
}

/// The end link at a clamp that stays is in the way of a wire on the frame, and not of one that comes out of it.
#[test]
fn an_end_link_is_in_the_way_of_all_but_the_wires_out_of_it() {
    let mut d = machine(
        "(body stub (shape (box-bounds -5 5 -8 0 -5 5)) (port p (axes (origin 0 0 0) (x 1 0 0) (z 0 1 0)) (pins a) (lead 3)))
         (assembly root (instance low post) (instance high post (at (rot-x 180) (move travel 0 60)))
           (drive chain (cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180))))
           (instance from stub (at (move 10 -40 7))) (instance to stub (at (rot-z 180) (move 10 40 7)))
           (wiring loom (wire by from/p/a to/p/a (fep-wire 24)) (wire out low/p/b high/p/b (fep-wire 24) chain)))",
    )
    .unwrap_or_else(|e| panic!("{}", e.message));
    let by = placed(&mut d, "root/loom/by");
    let steps = |from: f64, to: f64| (0..=40).map(move |k| from + (to - from) * k as f64 / 40.0);
    let deep = steps(0.0, 20.0).flat_map(|x| steps(-12.0, 12.0).flat_map(move |y| steps(-6.0, 6.0).map(move |z| [x, y, z])));
    let near = deep.map(|p| at(&d, by, p, 0.5)).fold(f64::INFINITY, f64::min);
    assert!(near > 0.0, "{near} mm from the link");
}

const PLUG: &str = "(body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))";

/// At mid-stroke the bed plug is closer to the carriage clamp and vice versa. Each lead stays on its own side.
#[test]
fn a_wire_enters_the_clamp_that_travels_with_it() {
    // First the carriage slides. Then it moves in time while a slider adjusts the mounting of both plugs.
    for motion in ["(param shift 0 (limits -120 120)) (def offset 0)", "(def shift (* 120 (/ t 1s))) (param offset 0 (limits -3 3))"] {
        let mut d = wiring::lies(&format!(
            "{PARTS} {PLUG} {motion}
             (assembly root (instance low post) (instance high post (at (rot-x 180) (move shift 0 60)))
               (instance bed plug (at (rot-y 90) (move -110 (+ -24 offset) 42)))
               (instance carriage plug (at (rot-y 90) (move (- shift 110) (+ 24 offset) 18)))
               (drive chain (cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180))))
               (wiring loom (wire run bed/p/pin carriage/p/pin (fep-wire 24) chain) (within chain (seat run 0 0))))"
        ))
        .unwrap();
        let bed = placed(&mut d, "root/loom/run-1");
        let carriage = placed(&mut d, "root/loom/run-3");
        assert!(at(&d, bed, [-6., 0., 0.], 0.) < 0.);
        assert!(at(&d, carriage, [-6., 0., 60.], 0.) < 0.);
    }
}

/// A chain is gone through from the clamp that leaves the whole way in one piece, whichever that is and however it was drawn.
#[test]
fn a_wire_goes_through_two_chains_either_way() {
    let long = |from: &str, to: &str, first: &str, last: &str, turned: bool| {
        let two = if turned { "(clamp high chain) (clamp mid2 chain)" } else { "(clamp mid2 chain) (clamp high chain)" };
        let d = machine(&format!(
            "(body marker (shape (box-bounds -3 3 18 21 0 5)) (frame chain (at (rot-x 90))))
             (assembly root (instance low post) (instance mid1 marker (at (move travel 0 60))) (instance mid2 marker (at (rot-z 180) (move (- travel 160) 0 60)))
               (instance high post (at (rot-z 180) (move (+ travel -160 (* 60 (cos (* pi (/ t 1s))))) 0 120)))
               (drive one (cable-chain link 18) (clamp low chain) (clamp mid1 chain)) (drive two (cable-chain link 18) {two})
               (wiring loom (wire run {from}/p/b {to}/p/b (fep-wire 24) {first} {last}) (within one (seat run 0 0)) (within two (seat run 0 0))))"
        ));
        let w = d.unwrap_or_else(|e| panic!("{from} {turned}: {}", e.message)).assembly("root").unwrap().wirings[0].clone();
        assert_eq!(w.wires[0].stretches.len(), 5);
        w.wires[0].length
    };
    let mm = long("low", "high", "one", "two", false);
    for turned in [false, true] {
        assert!((long("high", "low", "two", "one", turned) - mm).abs() < 1e-3, "{turned}");
    }
}

/// With both its ends on what moves, a wire lies still on that and goes along.
#[test]
fn a_wire_rides_the_part_it_is_on() {
    let (mut d, w) = wired("link", "(wiring loom (wire up high/p/a high/p/c (fep-wire 24)))");
    assert_eq!(w.wires[0].stretches.len(), 1);
    let up = placed(&mut d, "root/loom/up");
    // Out of its pin, all through the motion.
    for t in [0.0, 0.4, 1.0] {
        assert!(at(&d, up, [240.0 * t - 120.0 - 90.0 + 1.5, 6.0, 60.0], t) < 0.0, "at {t}");
    }
}

/// A cable stripped on the carriage: its cores ride along to their pins, beside its jacket and not in its way, and it is as
/// long as its stretches and a core.
#[test]
fn a_cable_through_a_chain_is_stripped_on_what_moves() {
    let cable = |far: &str| {
        let make = "(concat (vec 1.8 12 14 60 200 \"2 x 26\") (vec (vec \"cores\" \"r\" \"k\") (vec \"core\" (fep-wire 26))))";
        format!("(wiring loom (wire x {make} (cores (r low/p/a high/p/a) (k low/p/b {far}/p/b)) chain (strip to 34)))")
    };
    let (mut d, w) = wired("link", &cable("high"));
    let x = &w.wires[0];
    let jacket = x.stretches.iter().map(|s| s.length).sum::<f64>();
    assert_eq!(x.loose.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["x.r-to", "x.k-to"]);
    assert!((x.length - jacket - 34.0).abs() < 1e-6, "{} and {jacket}", x.length);
    let core = placed(&mut d, "root/loom/x.r-to");
    for t in [0.0, 0.4, 1.0] {
        // Its pin is 90 behind the carriage's hinge, 6 aside, and it comes to that straight.
        let p = [240.0 * t - 120.0 - 90.0 + 1.0, 6.0, 60.0];
        assert!((at(&d, core, p, t) + x.loose[0].make.radius).abs() < 2e-3, "at {t}: {}", at(&d, core, p, t));
    }
    let said = no(&cable("low").replace("low/p/b low/p/b", "low/p/b low/p/c"));
    assert!(said.contains("go to ports that move apart"), "{said}");
}

/// Of a wire that chains part, a stretch that finds no rest is refused by itself: the rest of the wire lies, and so do others.
#[test]
fn a_stretch_that_is_refused_takes_no_other_with_it() {
    let model = |long: &str, two: &str| {
        let wall = "(body wall (shape (box-bounds 4 6 -9 -3 -9 9)))";
        let d = Doc::load_str_in(
            &CORE,
            &format!(
                "{PARTS} {wall} (assembly root (instance low post) (instance high post (at (rot-x 180) (move travel 0 60))) (instance wall wall (at (move -90 0 0)))
                   (drive chain (cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180))))
                   (wiring loom (wire one low/p/a high/p/a (fep-wire 24) chain {long}) {two}))"
            ),
            "t",
            Path::new("."),
            &[],
        );
        d.unwrap_or_else(|e| panic!("{} {:?}", e.message, e.hint))
    };
    let mut d = model("", "(wire two high/p/b low/p/b (pvc-wire 20) chain)");
    let said: Vec<(String, String)> = d.asserts.iter().filter(|a| a.name.contains("/laid/")).map(|a| (a.name.clone(), a.text.clone())).collect();
    assert!(said.len() == 1 && said[0].0 == "wiring:root/loom/laid/one" && said[0].1.contains("the part 'root/wall' is in front of it"), "{said:?}");
    let has = |d: &mut Doc, body: &str| {
        let item = d.items(&format!("root/loom/{body}")).unwrap()[0].clone();
        ["cut-length-mm", "transmission"].map(|key| item.attrs.iter().any(|(k, _)| k == key))
    };
    // Only what was refused is drawn as a guess, and how long to cut the wire it is of is not known.
    let bodies = ["one-1", "one-2", "one-3", "two-1", "two-2", "two-3"].map(|b| has(&mut d, b));
    assert_eq!(bodies, [[false, true], [false, false], [false, false], [true, false], [true, false], [true, false]]);
    let mut items = d.items("root").unwrap();
    let said = d.show_guesses(&mut items);
    assert!(said.len() == 1 && said[0].body == "root/loom/one-1" && said[0].said.starts_with("wire root/loom/one-1 is not laid: "));
    assert!(said[0].why.contains("the part 'root/wall' is in front of it"), "{}", said[0].why);
    // What a length leaves for its last stretch waits on the others.
    let d = model("(length 640)", "");
    let said: Vec<&str> = d.asserts.iter().filter(|a| a.name.contains("/laid/")).map(|a| a.text.as_str()).collect();
    assert!(said.len() == 1 && said[0].contains("the part 'root/wall'") && said[0].contains("another stretch of it is not laid"), "{said:?}");
}

/// A length is of the whole wire: what it leaves lies in the free part that says no spare, and the other takes no more than
/// it needs, whichever side of the chain that is.
#[test]
fn a_wires_length_is_shared_by_its_free_parts() {
    let wire = |more: &str| format!("(wiring loom (wire one low/p/b high/p/b (wire-make 1 8 10 100 200) {more}) (within chain (seat one 0 0)))");
    let long = wired("link", &wire("chain")).1.wires[0].length;
    // Both of its free parts had some to spare.
    for more in ["chain", "(spare 0.1) chain", "chain (spare 0.1)"] {
        let w = &wired("link", &wire(&format!("{more} (length {})", long - 6.8))).1.wires[0];
        assert!((w.length - long + 6.8).abs() < 1e-6, "{more}: {} of {long}", w.length);
    }
    let said = no(&wire("chain (length 520)"));
    assert!(said.contains("wire 'one"), "{said}");
}

/// A wiring reaches the chains of an assembly under its own, wherever that stands, turns and goes: the wire lies in one as
/// it does wired from beside the chain, and its free ends ride the same parts.
#[test]
fn a_wire_goes_through_a_chain_of_an_assembly_placed_there() {
    let wired = |inside: &str, outside: &str| {
        let src = format!(
            "{PARTS} (assembly unit (instance low post) (instance high post (at (rot-x 180) (move travel 0 60)))
               (drive chain (cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180)))) {inside})
             (assembly root (instance axis unit (at (rot-z 30) (move 10 (* 50 (/ t 1s)) 5))) {outside})"
        );
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{outside}: {} {:?}", e.message, e.hint))
    };
    let mut there = wired("(wiring loom (wire one low/p/b high/p/b (fep-wire 24) chain) (within chain (seat one 3 1)))", "");
    let mut here = wired("", "(wiring loom (wire one axis/low/p/b axis/high/p/b (fep-wire 24) axis/chain) (within axis/chain (seat one 3 1)))");
    assert!(holds(&mut here, "wiring:root/axis/chain/fits"));
    let fields = [1, 2, 3].map(|k| (placed(&mut there, &format!("root/axis/loom/one-{k}")), placed(&mut here, &format!("root/loom/one-{k}"))));
    // A free one has slack, and more than one way to lie in: its ends are asked of, on the bed and on the carriage.
    let ends = [(0, [-88., 0., 0.]), (0, [-5., -3., 1.]), (2, [-125., -3., 59.]), (2, [-208., 0., 60.])];
    let chain = [[-60., 20., 10.], [40., 10., 60.], [90., 80., 30.]].map(|p| (1, p));
    for t in [0.0, 0.4, 1.0] {
        for (k, [x, y, z]) in ends.into_iter().chain(chain) {
            let x = if k == 2 { x + 240. * t } else { x };
            let (cos, sin) = (0.75f64.sqrt(), 0.5);
            let p = [10. + cos * x - sin * y, 50. * t + sin * x + cos * y, 5. + z];
            let (a, b) = (at(&there, fields[k].0, p, t), at(&here, fields[k].1, p, t));
            assert!((a - b).abs() < 1e-6 && (k == 1 || a < 0.), "one-{} at {t}, {p:?}: {a} {b}", k + 1);
        }
    }
}

/// A free part is laid again once the wire's others say how long it is to be: then it goes round what was laid meanwhile, on
/// another part, by another wiring.
#[test]
fn a_part_laid_again_goes_round_what_was_laid_meanwhile() {
    let run = |over: &str| {
        let src = format!(
            "{PARTS} (body pin (shape (box-bounds -3 3 -3 3 -4 0)) (port p (at) (pins 1) (lead 2)))
             (assembly root (instance low post) (instance high post (at (rot-x 180) (move travel 0 60)))
               (drive chain (cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180))))
               (instance pa pin (at (rot-x -90) (move (* 5mm/s t) -30 0) (move -48 0 -6))) (instance pb pin (at (rot-x 90) (move (* 5mm/s t) 30 0) (move -48 0 -6)))
               (wiring loom (wire one low/p/b high/p/b (wire-make 1 8 10 100 200) chain (spare 0.1) (length 551)) (within chain (seat one 0 0))) {over})"
        );
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{} {:?}", e.message, e.hint))
    };
    let (mut there, mut alone) = (run("(wiring over (wire far pa/p pb/p (wire-make 0.8 4 10 40 200)))"), run(""));
    let far = placed(&mut there, "root/over/far");
    let one = [&mut there, &mut alone].map(|d| placed(d, "root/loom/one-1"));
    // How deep it is in the other, and how deep it would be where it lies without that.
    let mut deep = [f64::INFINITY; 2];
    for k in 0..16 * 24 * 24 {
        let p = [-52. + 0.5 * (k % 16) as f64, -6. + 0.5 * (k / 16 % 24) as f64, -22. + 0.5 * (k / 384) as f64];
        let f = at(&there, far, p, 0.);
        deep = [deep[0].min(f.max(at(&there, one[0], p, 0.))), deep[1].min(f.max(at(&alone, one[1], p, 0.)))];
    }
    assert!(deep[0] > -0.02 && deep[1] < -0.3, "{deep:?}");
}

/// Past its chain a wire may bend again: over the carriage's clip to a head that rises on it, by the length said for that.
#[test]
fn a_wire_bends_past_its_chain_between_a_clip_and_what_moves_on() {
    let arch = |clip: &str, way: &str| {
        machine(&format!(
            "(body ring (shape (subtract (box-bounds -4 4 -4 4 -3 3) (extrude-z (circle-2d 1.2) -4 4))) (hold in (at) (grip 6)))
             (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
             (assembly root (instance low post) (instance high post (at (rot-x 180) (move travel 0 60)))
               (instance clip ring (at {clip} (move (- travel 40) 0 60))) (instance head plug (at (rot-y 90) (move (- travel 110) 0 (+ 35 (* 8 (/ t 1s))))))
               (drive chain (cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180))))
               (wiring loom (wire arch low/p/b head/p/pin (fep-wire 24) chain {way})))"
        ))
    };
    let d = arch("(rot-y 90)", "clip (stretch 90)").unwrap_or_else(|e| panic!("{} {:?}", e.message, e.hint));
    let w = d.assembly("root").unwrap().wirings[0].wires[0].clone();
    let bodies: Vec<&str> = w.stretches.iter().map(|s| s.body.as_str()).collect();
    assert_eq!(bodies, ["arch-1", "arch-2", "arch-3", "arch-4"]);
    assert!((w.stretches[3].length - 90.0).abs() < 1e-6, "{}", w.stretches[3].length);
    assert!(d.asserts.iter().any(|a| a.name == "wiring:root/loom/arch-4/motion/reach"));
    // It goes along with the clip at one end and with the head at the other.
    let mut d = d;
    let shape = placed(&mut d, "root/loom/arch-4");
    for t in [0.0, 0.4, 1.0] {
        let x = 240.0 * t - 120.0;
        for p in [[x - 43.5, 0.0, 60.0], [x - 109.5, 0.0, 35.0 + 8.0 * t]] {
            let p = std::array::from_fn(|i| [p[0], w.stretches[3].ends.unwrap()[0].0[0][1], p[2]][i]);
            assert!(at(&d, shape, p, t) < 0.0, "{} at {p:?}, {t}", at(&d, shape, p, t));
        }
    }
    // With no clip it bends from the chain's own end on.
    let d = arch("(rot-y 90)", "(stretch 140)").unwrap_or_else(|e| panic!("{} {:?}", e.message, e.hint));
    assert!((d.assembly("root").unwrap().wirings[0].wires[0].stretches.last().unwrap().length - 140.0).abs() < 1e-6);
    // Across the way the wire comes, nothing tells which side of the clip the loop is on; and with no length it is not laid.
    let refused = |clip: &str, way: &str| arch(clip, way).err().unwrap_or_else(|| panic!("{clip} {way} loads")).message;
    assert!(refused("(rot-x 0)", "clip (stretch 90)").contains("is not told"), "{}", refused("(rot-x 0)", "clip (stretch 90)"));
    assert!(refused("(rot-y 90)", "clip").contains("move apart beside its chain"), "{}", refused("(rot-y 90)", "clip"));
}

/// What rides along with a chain's clamp: parts each on a slide of its own that says no limits, or parts of one assembly that
/// a slider moves. The wire lies still past the chain, neither split at the hold there nor asked for more.
#[test]
fn a_wire_lies_still_past_its_chain_on_parts_that_ride_along_with_it() {
    const RIDERS: &str = "(body ring (shape (subtract (box-bounds -4 4 -4 4 -3 3) (extrude-z (circle-2d 1.2) -4 4))) (hold in (at) (grip 6)))
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4))) (def s (* 240 (/ t 1s)))";
    let parts = |on: &str| {
        format!(
            "(instance high post (at (rot-x 180) (move -120 0 60)) {}) (instance clip ring (at (rot-y 90) (move -160 0 60)) {on})
             (instance head plug (at (rot-y 90) (move -230 0 60)) {on})",
            on.replace(" z ", " x ")
        )
    };
    let chain = |on: &str| {
        format!(
            "(drive chain (cable-chain link 18) (clamp low chain) (clamp {on}high (at (rot-x 90) (rot-x 180))))
             (wiring loom (wire rides low/p/b {on}head/p/pin (concat (fep-wire 24) (vec (vec \"moving-bend\" 20))) chain {on}clip))"
        )
    };
    let each = format!("(assembly root (instance low post) {} {})", parts("(slide z s)"), chain(""));
    let one = format!("(param along 0 (limits 0 240)) (assembly bed {}) (assembly root (instance low post) (instance bed bed (at (move along 0 0))) {})", parts(""), chain("bed/"));
    for (src, slider) in [(each, None), (one, Some("along"))] {
        let mut d = machine(&format!("{RIDERS} {src}")).unwrap_or_else(|e| panic!("{} {:?}\n{src}", e.message, e.hint));
        let w = d.assembly("root").unwrap().wirings[0].wires[0].clone();
        let bodies: Vec<&str> = w.stretches.iter().map(|s| s.body.as_str()).collect();
        assert_eq!(bodies, ["rides-1", "rides-2", "rides-3"], "{src}");
        // It goes along where the slider takes them: what it meets there is what it comes out of here.
        if let Some(name) = slider {
            let mut meets = |along: f64| {
                let items = d.items("root").unwrap();
                wiring::clashes_at(d.clone(), items, &[(name.into(), Given::from(along))])
            };
            assert_eq!(meets(100.), meets(0.), "{src}");
        }
    }
}

/// The two halves of a wire that goes on as a loop, past a clip or out of its chain, may share their end there and no more: one
/// that lay all along the other would be a clash. (No wire is laid so: the other half is put on the first.)
#[test]
fn a_wire_that_lies_all_along_its_own_other_half_clashes_with_it() {
    let chain = |way: &str| {
        format!(
            "{PARTS} {PLUG} (assembly root (instance low post) (instance high post (at (rot-x 180) (move travel 0 60))) (instance head plug (at (rot-y 90) (move (- travel 110) 0 (+ 35 (* 8 (/ t 1s))))))
               (drive chain (cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180)))) (wiring loom (wire lead {way})))"
        )
    };
    let clip = |way: &str| {
        format!(
            "(import \"std\") (t-span 0 1s) {PLUG} (body post (shape (box-bounds -3 3 4 7 -10 10)) (hold clip (at) (grip 6)) (frame over (at (move 0 0 12))))
             (assembly arm (instance post post) (instance start plug (at (rot-x 180) (move 25 0 50))))
             (assembly root (instance arm arm (at (move (+ 20 (* 20 (/ t 1s))) 0 0))) (instance end plug (at (rot-y 90) (move -45 0 -30))) (wiring loom (wire lead {way})))"
        )
    };
    let cases = [
        (chain("low/p/b head/p/pin (fep-wire 24) chain (stretch 140)"), ["lead-2", "lead-3"]),
        (chain("head/p/pin low/p/b (fep-wire 24) (stretch 140) chain"), ["lead-2", "lead-1"]),
        (clip("arm/start/p end/p (fep-wire 24) (spare 5) arm/post/over arm/post/clip (stretch 130)"), ["lead-1", "lead-2"]),
        (clip("end/p arm/start/p (fep-wire 24) (stretch 130) arm/post/clip arm/post/over (spare 5)"), ["lead-2", "lead-1"]),
    ];
    for (src, names) in cases {
        let mut d = wiring::lies(&src).unwrap_or_else(|e| panic!("{} {:?}\n{src}", e.message, e.hint));
        let mut items = d.items("root").unwrap();
        let [held, on] = names.map(|n| items.iter().position(|i| i.label == format!("root/loom/{n}")).unwrap());
        let mut pair = |items: &[Item]| {
            let two = vec![items[held.min(on)].clone(), items[held.max(on)].clone()];
            let (target, ctx) = (d.target("root"), d.load_ctx());
            let mut v = view::ModelView::new(d.clone(), ctx);
            let plan = interfere::plan(&mut v, two, target.as_ref(), None, None).unwrap();
            plan.run(&mut v, None, &|_| None).unwrap().iter().map(|p| p.status()).collect::<Vec<_>>()
        };
        assert!(!pair(&items).contains(&claims::Status::Fails), "{names:?} as they lie\n{src}");
        items[on] = Item { label: items[on].label.clone(), ..items[held].clone() };
        assert_eq!(pair(&items), [claims::Status::Fails], "{names:?}, one on the other\n{src}");
    }
}
