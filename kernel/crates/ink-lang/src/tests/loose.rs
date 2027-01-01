//! Loose wires as a model writes them (std.ink, `settle-wires`). What they rest on is held to physics in ink-route's loose.rs.
use super::*;

/// Two wires over a bench, a wall between their ends, each with these options, and these for all.
fn text(wire: &str, all: &str) -> String {
    format!(
        "(import \"std\")\n(t-span 0s 1s)\n(fn pin (x y exit) (cable-port (vec x y 12) (vec exit 0 0) 4 (vec 0 1 0)))\n\
         (def bench (box-bounds -10 90 -40 40 -4 0))\n(def wall (box-bounds 38 42 -12 12 -4 60))\n(def bare (box-bounds 200 201 0 1 0 1))\n\
         (def leads (settle-wires (vec (loose-wire (pin 0 0 1) (pin 80 0 -1) (fep-wire 24) (called \"one\") {wire})\n\
         (loose-wire (pin 0 20 1) (pin 80 20 -1) (silicone-wire 20) (length 100))) (min bench wall) {all}))\n\
         (def cuts (cut-lengths leads))\n(body wires (shape (cable-shape leads)))\n"
    )
}

fn load(src: &str) -> Result<Doc, InkError> {
    Doc::load_str_in(&CORE, src, "loose.ink", Path::new("."), &[])
}

/// A wire finds its own way round a wall, at its length exactly, or at a whole mm over the way it is laid.
#[test]
fn a_loose_wire_goes_round_a_wall_at_its_length() {
    // The shortest way is past the wall's end, by the wire's own radius: 2 hypot(40, 12.63).
    let round = 2. * 40f64.hypot(12.63);
    for (length, fits) in [("(length 130)", 130.0..=130.0), ("(vec (vec (spare 12)))", round + 12.0..=round + 25.0)] {
        let d = load(&text(length, "")).unwrap_or_else(|e| panic!("{length}: {e:?}"));
        let Some(Value::Vec(cuts)) = d.def("cuts") else { panic!("no cuts") };
        let cut = |i: usize| match &cuts[i] {
            Value::Field(n, _) => d.g.as_const(*n).unwrap(),
            _ => panic!("not a number"),
        };
        assert!(((fits.start() - 1e-6)..=(fits.end() + 1e-6)).contains(&cut(0)) && (cut(0) - cut(0).round()).abs() < 1e-6, "{length}: {}", cut(0));
        assert!((cut(1) - 100.).abs() < 1e-6);
        let tape = Tape::new(&d.g, d.body("wires").unwrap().shape);
        let within = |y: f64, z: f64| eval_point(&tape, &Ctx::new(0., vec![]), [40., y, z]) < 0.;
        assert!(!(-60..=60).any(|y| (0..=300).any(|z| within(0.2 * y as f64, 0.2 * z as f64))), "{length}: a wire is in the wall");
    }
}

/// What is not known, given twice, out of reach or moving is refused, by the wire's name.
#[test]
fn loose_wires_refuse_what_they_cannot_do() {
    let long = "(length 130)";
    for (wire, all, says) in [
        ("(length 130) (vec \"slack\" 3)", "", "'slack' is no option of a wire"),
        ("(length 130) (spare 3)", "", "wire 'one': its length is given twice"),
        ("", "", "wire 'one' needs a (length MM)"),
        ("(length 60)", "", "wire 'one' is too short"),
        ("(length 130) (stiffness 2)", "", "a stiffness share from 0"),
        ("(length 130) (into bare 5)", "", "wire 'one' goes into a shape that is none of the obstacles"),
        (long, "(vec \"glued\" 3)", "'glued' is no option of it"),
        (long, "(tied (vec \"one\" \"two\") 40)", "a tie names wire 'two', which is none of these"),
        (long, "(tied-at (vec \"one\") (at (move 40 0 200)))", "wire 'one'"),
        (long, "(clearance 1) (clearance 2)", "clearance is given twice"),
    ] {
        let Err(e) = load(&text(wire, all)) else { panic!("{wire} {all} is taken") };
        assert!(e.message.contains(says), "{wire} {all}: {}", e.message);
    }
    let Err(e) = load(&text(long, "").replace("(pin 80 0 -1)", "(pin (+ 80 (sin (* 1rad/s t))) 0 -1)")) else { panic!("a moving end is taken") };
    assert!(e.message.contains("wire 'one' has an end that moves with t"), "{}", e.message);
    let Err(e) = load(&text(long, "").replace("(fep-wire 24)", "(fep-wire 23)")) else { panic!("there is no AWG 23") };
    assert!(e.message.contains("no such AWG here"), "{}", e.message);
}

/// Three wires over a bench through two holds, the second met from behind, with these options for the first wire and the first hold.
fn held(wire: &str, hold: &str) -> String {
    format!(
        "(import \"std\")\n(fn pin (x y exit) (cable-port (vec x y 12) (vec exit 0 0) 4 (vec 0 1 0)))\n(def bench (box-bounds -10 170 -40 40 -4 0))\n\
         (def one (hold (axes (origin 50 0 0) (x 0 1 0) (z 1 0 0)) 9 (on-face 4.6) {hold}))\n\
         (def two (hold (axes (origin 110 10 0) (x 0 -1 0) (z -1 0 0)) 9 (on-face 4.6) (called \"two\")))\n\
         (def leads (settle-wires (vec (loose-wire (pin 0 0 1) (pin 160 0 -1) (fep-wire 24) (called \"a\") {wire})\n\
         (loose-wire (pin 0 4 1) (pin 160 4 -1) (fep-wire 24) (called \"b\") (spare 3) one two (spare 3))\n\
         (loose-wire (pin 0 8 1) (pin 160 8 -1) (fep-wire 20) (called \"c\") (spare 3) one two (spare 3))) bench))\n\
         (def cuts (cut-lengths leads))\n(def ends (map (lambda (p) (path-length (path (nth p 0) (vec 0.1 0.2 1)))) (cable-paths leads)))\n\
         (def places (reduce concat (map (lambda (h) (map (lambda (w) (slice w 0 3)) (nth h 1))) (cable-holds leads))))\n(body wires (shape (cable-shape leads)))\n"
    )
}

fn numbers(d: &Doc, v: &Value) -> Vec<f64> {
    match v {
        Value::Field(n, _) => vec![d.g.as_const(*n).unwrap()],
        Value::Vec(v) => v.iter().flat_map(|v| numbers(d, v)).collect(),
        _ => panic!("not numbers"),
    }
}

/// A wire through holds is one tangent path, in its own place in each, clear of the others, and its length is said for all of it.
#[test]
fn a_hold_parts_a_wire_and_gives_it_a_place() {
    for (wire, cut) in [("(spare 3) one two (spare 3)", None), ("(spare 3) one (length 190) two (spare 3)", Some(190.))] {
        let d = load(&held(wire, "")).unwrap_or_else(|e| panic!("{wire}: {e:?}"));
        let read = |name: &str| numbers(&d, d.def(name).unwrap());
        let (cuts, ends) = (read("cuts"), read("ends"));
        // `path` takes only pieces that meet end to end, tangent.
        assert!(cuts.iter().zip(&ends).all(|(a, b)| (a - b).abs() < 1e-6), "{cuts:?} {ends:?}");
        assert!(cut.is_none_or(|l| (cuts[0] - l).abs() < 1e-6), "{cuts:?}");
        // Between two holds a wire is drawn tight: it stands no more than a wire's width off the straight way.
        if cut.is_none() {
            let tape = Tape::new(&d.g, d.body("wires").unwrap().shape);
            let (a, b) = ([54.6, 5.3], [105.4, 5.3]);
            let low = (0..=40).map(|k| k as f64 / 40.).map(|u| [a[0] + u * (b[0] - a[0]), a[1] + u * (b[1] - a[1]) - 1.9]);
            let far = |y: f64, p: [f64; 2]| eval_point(&tape, &Ctx::new(0., vec![]), [p[0], y, p[1]]);
            assert!(low.into_iter().all(|p| (-10..=22).all(|y| far(0.5 * y as f64, p) > 0.)), "a wire hangs between the holds");
        }
        let places = read("places");
        let tape = Tape::new(&d.g, d.body("wires").unwrap().shape);
        let at = |p: [f64; 3]| eval_point(&tape, &Ctx::new(0., vec![]), p);
        for (h, places) in places.chunks(9).enumerate() {
            for (i, p) in places.chunks(3).enumerate() {
                let (x, y) = if h == 0 { (50., p[0]) } else { (110., 10. - p[0]) };
                assert!((at([x, y, p[1]]) + p[2]).abs() < 1e-3, "wire {i} is not in its place in hold {h}");
                assert!(p[1] >= 4.6 + p[2]);
                assert!(places.chunks(3).take(i).all(|q| (p[0] - q[0]).hypot(p[1] - q[1]) > p[2] + q[2]));
            }
        }
    }
}

/// What stands where it means nothing is refused, and a refusal names the stretch.
#[test]
fn holds_refuse_what_they_cannot_do() {
    let through = "(spare 3) one two (spare 3)";
    for (wire, hold, says) in [
        ("one two (spare 3)", "", "wire 'a' needs a (spare MM) from its start to the hold at (50.0, 0.0, 0.0)"),
        ("(spare 3) one two", "", "wire 'a' needs a (spare MM) from hold 'two' to its end"),
        ("(spare 3) one (spare 1) (spare 2) two (spare 3)", "", "its length is given twice, in one stretch"),
        ("(length 200) one (length 90) two (spare 3)", "", "its length is given twice. It is the whole wire's"),
        ("(length 100) one two (spare 3)", "", "is 100.0 mm long, and its other stretches take"),
        ("(spare 3) one two one (spare 3)", "", "goes through the hold at (50.0, 0.0, 0.0) twice"),
        ("(spare 3) one (via 50 40 30) (via 110 40 30) two (length 60)", "", "wire 'a'"),
        ("(via 50 -30 5) (spare 3) one (via 50 30 5) (spare 3) two (spare 3)", "", "leaves it square to it"),
        ("(spare 3) two one (spare 3)", "", "comes to hold 'two' from the side it goes on to"),
        ("(spare 3) (hold (axes (origin 50 0 0) (x 0 1 0) (z 1 0 0)) 24) two (spare 3)", "", "two different holds stand in one place"),
        ("(stretch-of \"w\" 3 2) (spare 3) one two (spare 3)", "", "K-th of the N stretches"),
        (through, "(wide 3) (rows (vec \"a\" \"b\" \"c\"))", "a row of 'a', 'b', 'c' is 4.18 mm wide and it has 3.00"),
        (through, "(rows (vec \"a\" \"b\"))", "its rows leave out wire 'c'"),
        (through, "(rows (vec \"a\" (vec \"b\" \"d\")) (vec \"c\"))", "its rows name 'd', which does not pass it"),
        (through, "(seat \"a\" 0 6) (seat \"b\" 1 6) (seat \"c\" 4 6)", "wires 'a' and 'b' are 1.00 mm apart in it"),
        (through, "(vec \"glued\" 3)", "'glued' is no option of it"),
    ] {
        let Err(e) = load(&held(wire, hold)) else { panic!("{wire} {hold} is taken") };
        assert!(e.message.contains(says), "{wire} {hold}: {}", e.message);
    }
}

/// An obstacle is one of its own however deep in unions it lies: what a wire comes out of is found there.
#[test]
fn a_loose_wire_comes_out_of_a_part_deep_in_a_union() {
    // A block round the first end, under 40 others: too short a list of parts would make them one.
    let block = "(def block (box-bounds -4 6 -4 4 6 18))";
    let deep = "(fold (lambda (u i) (min u (box-bounds (+ 200 (* 3 i)) (+ 202 (* 3 i)) 0 1 0 1))) (min block bench wall) (range 40))";
    let src = text("(length 130) (out-of block 12)", "").replace("(def leads", &format!("{block}\n(def leads")).replace("(min bench wall)", deep);
    load(&src).unwrap_or_else(|e| panic!("{e:?}"));
}

/// Unions that share their parts, each of the two before it, are walked once each and not once for every way to them.
#[test]
fn a_loose_wire_lies_among_unions_that_share_their_parts() {
    let shared = "(nth (fold (lambda (u i) (vec (nth u 1) (min (nth u 0) (nth u 1)))) (vec bench wall) (range 60)) 1)";
    load(&text("(length 130)", "").replace("(min bench wall)", shared)).unwrap_or_else(|e| panic!("{e:?}"));
}

/// A harness is a part for each wire, by its name and with what it is cut from, whichever word laid it, and one for each
/// mount and tie, which goes round the wires in it and through none.
#[test]
fn a_harness_makes_parts_of_cables() {
    let src = "(import \"std\")\n(fn pin (x y exit) (cable-port (vec x y 12) (vec exit 0 0) 4 (vec 0 1 0)))\n\
        (def bench (box-bounds -10 170 -40 40 -4 0))\n(def on (tie-mount (axes (origin 50 0 0) (x 0 1 0) (z 1 0 0))))\n\
        (def round (tie (axes (origin 110 0 14) (x 0 1 0) (z 1 0 0))))\n\
        (def loose (settle-wires (map (lambda (n y) (loose-wire (pin 0 y 1) (pin 160 y -1) (fep-wire 24) (called n) (coloured \"#C42A1E\") (spare 3) on round (spare 3))) (vec \"a\" \"b\" \"c\") (vec -4 0 4)) bench))\n\
        (def pair (wire-bundle (pin 0 20 1) (pin 80 20 -1) inf 2.5 .8 .35 8 (vec \"#C42A1E\" \"#1C1D20\")))\n(body bench (shape bench))\n\
        (assembly root (instance bench bench) (harness wiring loose (vec pair) (attr material \"copper\")))\n";
    let mut d = load(src).unwrap_or_else(|e| panic!("{e:?}"));
    let items = d.items("root").unwrap();
    let paths: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(
        paths,
        [
            "root/bench",
            "root/wiring/a",
            "root/wiring/b",
            "root/wiring/c",
            "root/wiring/mount-1",
            "root/wiring/tie-1",
            "root/wiring/tie-2",
            "root/wiring/wire-1",
            "root/wiring/wire-2"
        ]
    );
    let body = |path: &str| d.body(&items.iter().find(|i| i.label == path).unwrap().instance.as_ref().unwrap().0).unwrap();
    let says = |path: &str, key: &str| body(path).attrs.iter().find(|a| a.0 == key).map(|a| a.1.clone());
    assert!(matches!(says("root/wiring/a", "description"), Some(Value::Str(s)) if s == "24 AWG FEP"));
    assert!(matches!(says("root/wiring/wire-1", "cut-length-mm"), Some(Value::Field(f, _)) if d.g.as_const(f).unwrap() > 80.));
    assert!(says("root/wiring/a", "material").is_some() && says("root/wiring/tie-1", "material").is_none());
    let fields: Vec<_> = items.iter().map(|i| d.placed_field(i)).collect();
    let tapes: Vec<Tape> = fields.iter().map(|f| Tape::new(&d.g, *f)).collect();
    let ctx = Ctx::new(0., vec![]);
    // Along each wire where it is held, and round the ties there.
    for (tie, x, z) in [(5, 50., 6.), (6, 110., 14.)] {
        let grid = || (-80..=80).flat_map(|i| (-80..=80).map(move |k| [x, 0.1 * i as f64, z + 0.1 * k as f64]));
        let deep = |a: usize, b: usize| grid().map(|p| eval_point(&tapes[a], &ctx, p).max(eval_point(&tapes[b], &ctx, p))).fold(f64::INFINITY, f64::min);
        assert!(grid().any(|p| eval_point(&tapes[tie], &ctx, p) < 0.), "there is no tie at {x}");
        assert!((1..=3).all(|w| deep(tie, w) > 0.), "the tie at {x} cuts a wire");
    }
    for (clause, says) in [
        ("(harness wiring)", "has no wires"),
        ("(harness wiring loose loose)", "two parts called 'a'"),
        ("(harness wiring 3)", "takes cables"),
        ("(harness bench loose)", "duplicated"),
    ] {
        let Err(e) = load(&src.replace("(harness wiring loose (vec pair) (attr material \"copper\"))", clause)) else { panic!("{clause} is taken") };
        assert!(e.message.contains(says), "{clause}: {}", e.message);
    }
}

/// A wire that sags lightly onto what is under it comes to rest whatever its spare: the arcs it is drawn in are made
/// finer till they follow it.
#[test]
fn a_plain_wire_settles_at_any_spare() {
    for spare in [2, 4, 6, 10] {
        let src = format!(
            "(import \"std\")\n(def leads (settle-wires (vec (loose-wire (cable-port (vec -140 -80 12) (vec 0 1 0) 3 (vec 1 0 0)) (cable-port (vec -128 -20 5.804) (vec 0 -1 0) 4.6 (vec 1 0 0)) (pvc-wire 16) (spare {spare})))\n\
             (box-bounds -160 0 -105 0 -3 0)))\n(body wire (shape (cable-shape leads)))\n"
        );
        load(&src).unwrap_or_else(|e| panic!("spare {spare}: {}", e.message));
    }
}

/// A mount and its tie stand in the way of every other wire, laid before or after, and not of the wires they hold.
#[test]
fn other_wires_go_round_a_mount() {
    let src = "(import \"std\")\n(def bench (box-bounds -10 110 -60 60 -4 0))\n(def on (tie-mount (axes (origin 50 0 0) (x 0 1 0) (z 1 0 0))))\n\
        (fn over (y z exit) (cable-port (vec 50 y z) (vec 0 exit 0) 3 (vec 1 0 0)))\n(fn along (x exit) (cable-port (vec x 0 8) (vec exit 0 0) 3 (vec 0 1 0)))\n\
        (def leads (settle-wires (vec (loose-wire (over -40 3 1) (over 40 3 -1) (fep-wire 24) (called \"first\") (spare 9))\n\
        (loose-wire (along 0 1) (along 100 -1) (fep-wire 24) (called \"held\") (spare 3) on (spare 3))) bench))\n\
        (body bench (shape bench))\n(assembly root (instance bench bench) (harness wiring leads))\n";
    let mut d = load(src).unwrap_or_else(|e| panic!("{e:?}"));
    let items = d.items("root").unwrap();
    let field = |d: &mut Doc, path: &str| d.placed_field(items.iter().find(|i| i.label == path).unwrap());
    let tapes: Vec<Tape> =
        ["first", "held", "mount-1", "tie-1"].iter().map(|n| field(&mut d, &format!("root/wiring/{n}"))).collect::<Vec<_>>().into_iter().map(|f| Tape::new(&d.g, f)).collect();
    let ctx = Ctx::new(0., vec![]);
    for (a, b) in [(0, 2), (0, 3), (1, 2), (1, 3), (0, 1), (2, 3)] {
        let at = |i: i32, j: i32, k: i32| [50. + 0.25 * i as f64, 0.25 * j as f64, 0.25 * k as f64];
        let most =
            (-44..=44).flat_map(|i| (-44..=44).flat_map(move |j| (0..=60).map(move |k| at(i, j, k)))).map(|p| eval_point(&tapes[a], &ctx, p).max(eval_point(&tapes[b], &ctx, p)));
        assert!(most.fold(f64::INFINITY, f64::min) > -1e-6, "{a} is in {b}");
    }
}

/// Two wires at 10 mm through a hold, and a third if it is said, over these parts and with these ties.
fn stood(hold: &str, part: &str, ties: &str, third: &str) -> Result<Doc, InkError> {
    let wire = |name: &str, y: f64, z: f64, way: &str| {
        format!(
            "(loose-wire (terminal \"\" (axes (origin 0 {y} {z}) (x 0 1 0) (z 1 0 0)) 4) (terminal \"\" (axes (origin 120 {y} {z}) (x 0 1 0) (z -1 0 0)) 4) (fep-wire 24) (called \"{name}\") {way})"
        )
    };
    let (a, b) = (wire("a", -1., 10., "(spare 2) on (spare 2)"), wire("b", 1., 10., "(spare 2) on (spare 2)"));
    load(&format!(
        "(import \"std\")\n(def floor (box-bounds -10 130 -50 50 -23 -20))\n(def part {part})\n(def on {hold})\n\
         (def loom (settle-wires (vec {a} {b} {}) (min floor part) {ties}))\n(body floor (shape floor))\n(body part (shape part))\n\
         (assembly root (instance part part) (instance floor floor) (harness wiring loom))\n",
        if third.is_empty() {
            String::new()
        } else {
            wire("c", third.split(' ').next().unwrap().parse().unwrap(), third.split(' ').nth(1).unwrap().parse().unwrap(), "(length 120)")
        }
    ))
}

/// What a hold grips, its mount, its tie and a loose tie each have room where they stand, or are refused with what is in their way.
#[test]
fn a_hold_and_a_tie_have_room_where_they_stand() {
    let far = "(box-bounds 58 62 -5 5 -15 -12)";
    let frame = |z: f64| format!("(axes (origin 60 0 {z}) (x 0 1 0) (z 1 0 0))");
    let (plain, mount) = (format!("(hold {} 8)", frame(10.)), |z: f64, more: &str| format!("(tie-mount {} {more})", frame(z)));
    let tie = "(tied (vec \"a\" \"b\") 30)";
    for (hold, ties, third) in [(plain.as_str(), tie, "2.9 10"), (&plain, "(tied (vec \"a\" \"b\") 90)", ""), (&mount(4.7, ""), "", "")] {
        let d = stood(hold, far, ties, third).unwrap_or_else(|e| panic!("{hold} {ties}: {}", e.message));
        // A tie so far along a wire is so far along it, past the hold too.
        if let Some(mm) = ties.split(") ").nth(1).and_then(|t| t.trim_end_matches(')').parse::<f64>().ok()) {
            let Value::Vec(cable) = d.def("loom").unwrap() else { panic!() };
            let at = numbers(&d, &cable[4])[0];
            // It sags, so that it is a little less far across.
            assert!(at < mm && at > mm - 5., "{at} for {mm}");
        }
    }
    for (hold, part, ties, third, says) in [
        (plain.as_str(), "(box-bounds 58 62 -5 5 5 15)", "", "", "wire 'a' would be in a part, where the hold at (60.0, 0.0, 10.0) grips it"),
        // Only the outer wire's clearance reaches the part, beyond the hold's origin and both jackets.
        (&format!("(hold {} 8 (seat \"a\" -1 0) (seat \"b\" 1 0))", frame(10.)), "(box-bounds 58 62 1.8 2 9 11)", "(clearance 0.4)", "", "wire 'b' would be in a part, or nearer"),
        (&mount(6., "(seat \"a\" 0 3.8) (seat \"b\" 0 6)"), far, "", "", "wire 'a' would be in the mount of the hold"),
        (&mount(4.7, ""), "(box-bounds 52 54 3 5 4 7)", "", "", "the mount of the hold at (60.0, 0.0, 4.7) would stand in a part"),
        (&mount(4.7, ""), "(box-bounds 59 61 -1 1 10.9 12)", "", "", "the tie of the hold at (60.0, 0.0, 4.7) would stand in a part"),
        (&mount(4.7, "(rows (vec \"a\" \"b\") (vec 9) (vec 9))"), far, "", "0 29.5", "clear of the tie of the hold"),
        (&plain, "(min (box-bounds 28 29 -5 5 11.8 12.3) (box-bounds 28 29 -5 5 7 7.6))", tie, "", "the tie round wire 'a' and wire 'b' has no room"),
        (&plain, far, "(tied (vec \"a\" \"b\") 30) (tied (vec \"a\" \"b\") 31)", "", "it would be in the tie round wire 'a' and wire 'b'"),
    ] {
        let Err(e) = stood(hold, part, ties, third) else { panic!("{hold} {part} {ties} is taken") };
        assert!(e.message.contains(says), "{hold} {part} {ties}: {}", e.message);
    }
}

/// Two cables that each bring a mount to one place are told so; one with room in its rows, and a bare hold for the other, is right.
#[test]
fn a_mount_of_two_cables_has_one_owner() {
    let cable = |name: &str, y: f64, hold: &str| {
        format!(
            "(def {name} (settle-wires (vec (loose-wire (terminal \"\" (axes (origin 0 {y} 5.4) (x 0 1 0) (z 1 0 0)) 4) (terminal \"\" (axes (origin 120 {y} 5.4) (x 0 1 0) (z -1 0 0)) 4) \
             (fep-wire 24) (called \"{name}\") (spare 2) {hold} (spare 2))) inf))\n"
        )
    };
    let at = "(axes (origin 60 0 0) (x 0 1 0) (z 1 0 0))";
    let both = |a: &str, b: &str| {
        let mut d =
            load(&format!("(import \"std\")\n{}{}(assembly root (harness one a) (harness two b))\n", cable("a", -1., a), cable("b", 1., b))).unwrap_or_else(|e| panic!("{e:?}"));
        d.items("root").map(|i| i.len())
    };
    let own = |rows: &str| format!("(tie-mount {at} (rows {rows}))");
    let Err(no) = both(&own("(vec \"a\" 1.4)"), &own("(vec 1.4 \"b\")")) else { panic!("two mounts stand in one place") };
    assert!(no.contains("root/one/mount-1 and root/two/mount-1") && no.contains("Settle their wires together"), "{no}");
    // It is the same one turned half round.
    let turned = "(tie-mount (axes (origin 60 0 0) (x 0 -1 0) (z -1 0 0)) (rows (vec \"b\" 1.4)))";
    assert!(both(&own("(vec \"a\" 1.4)"), turned).is_err_and(|no| no.contains("two mounts stand in one place")));
    assert_eq!(both(&own("(vec \"a\" 1.4)"), &format!("(hold {at} 9.2 (seat \"b\" 0.66 5.3))")), Ok(4));
}

/// A wire may be in the part its end is on, or that `out-of` names, and in no other however near: neither more clearance
/// nor the scale of a part's field lets it through a wall.
#[test]
fn a_wire_comes_out_of_its_own_terminal_only() {
    let laid = |parts: &str, clearance: f64, more: &str| {
        load(&format!(
            "(import \"std\")\n(def socket (box-bounds -2 0 -2 2 8 12))\n(def loom (settle-wires (vec (loose-wire (terminal \"\" (axes (origin 0 0 10) (x 0 1 0) (z 1 0 0)) 4) \
             (terminal \"\" (axes (origin 120 0 10) (x 0 1 0) (z -1 0 0)) 4) (fep-wire 24) (called \"a\") (spare 2) (hold (axes (origin 60 0 10) (x 0 1 0) (z 1 0 0)) 8) (spare 2) {more})) {parts} (clearance {clearance})))"
        ))
        .map(|_| ())
        .map_err(|e| e.message)
    };
    for clearance in [0., 1.] {
        assert_eq!(laid("socket", clearance, ""), Ok(()), "on its socket, {clearance} mm clear of the rest");
        for (wall, more) in [("(box-bounds 1 2.5 -2 2 8 12)", "(out-of socket 2)"), ("(box-bounds 1 2.5 -2 2 8 12)", ""), ("(* 0.1 (box-bounds 2 2.5 -2 2 8 12))", "")] {
            let no = laid(&format!("(min socket {wall})"), clearance, more);
            assert!(no.as_ref().is_err_and(|no| no.contains("a part")), "{wall} {more} at {clearance}: {no:?}");
        }
    }
}

/// What a harness's wires were laid as, their bill's own facts, no attribute says otherwise; how they look it may.
#[test]
fn an_attribute_does_not_stand_for_what_was_laid() {
    let made = |option: &str, attr: &str| {
        load(&format!(
            "(import \"std\")\n(def loom (settle-wires (vec (loose-wire (terminal \"plug\" (axes (origin 0 0 10) (x 0 1 0) (z 1 0 0)) 4) (terminal \"\" (axes (origin 120 0 10) (x 0 1 0) (z -1 0 0)) 4) \
             (fep-wire 24) (called \"a\") (length 130) {option})) inf))\n(assembly root (harness wiring loom {attr}))"
        ))
        .map(|_| ())
        .map_err(|e| e.message)
    };
    for attr in
        ["(attr cut-length-mm 7)", "(attr section-mm 2)", "(attr gauge \"18 AWG\")", "(attr description \"wire\")", "(attr from \"lug\")", "(attr stretch-of (vec \"w\" 1 2))"]
    {
        let key = attr[6..].split(' ').next().unwrap();
        assert!(made("", attr).is_err_and(|no| no.contains(&format!("(attr {key} ...)")) && no.contains("wire 'a'")), "{attr}");
    }
    assert_eq!(made("", "(attr color \"#C42A1E\") (attr note \"by hand\")"), Ok(()));
    assert!(made("(stretch-of \" \" 1 2)", "").is_err_and(|no| no.contains("(stretch-of NAME K N)")));
}

/// The wires' own numbers, to the last bit.
fn lies(d: &Doc) -> Vec<u64> {
    fn walk(d: &Doc, v: &Value, out: &mut Vec<u64>) {
        match v {
            Value::Vec(v) => v.iter().for_each(|v| walk(d, v, out)),
            Value::Field(n, _) => out.extend(d.g.as_const(*n).map(f64::to_bits)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(d, d.def("leads").expect("leads"), &mut out);
    out
}

/// A part is there once however many files import it, each its own copy reading its own params: wires on it rest as
/// on the one, to the last bit.
#[test]
fn loose_wires_rest_on_a_part_once_however_often_it_is_imported() {
    let src = text("(length 130)", "").replace(
        "(def bench (box-bounds -10 90 -40 40 -4 0))",
        "(param top 0) (def bench (box-bounds -10 90 -40 40 -4 top))\n(param again 0) (def twin (box-bounds -10 90 -40 40 -4 again))",
    );
    let rest = |obstacles: &str| lies(&load(&src.replace("(min bench wall)", obstacles)).unwrap_or_else(|e| panic!("{obstacles}: {e:?}")));
    let once = rest("(min (min bench wall) bench)");
    assert!(once.len() > 100);
    assert_eq!(rest("(min (min bench wall) twin)"), once);
}

/// What is kept of wires is theirs alone: a value their obstacles read, however far off it is given, lays them anew,
/// and one they do not read lays them as they were.
#[test]
fn loose_wires_are_settled_again_for_what_their_obstacles_read() {
    let dir = Scratch::new("loose-kept");
    let wires = text("(length 130)", "").replace("(def wall (box-bounds 38 42 -12 12 -4 60))", "(import \"b.ink\" as b)\n(def wall b.wall)");
    let lay = |main: &str, given: &str, first: &str| {
        std::fs::write(dir.join("c.ink"), "(import \"std\")\n(param half 12)\n(param idle 1)\n(def wall (box-bounds 38 42 (neg half) half -4 60))\n").unwrap();
        std::fs::write(dir.join("b.ink"), format!("(import \"std\")\n(import \"c.ink\" as c {given})\n(def wall c.wall)\n")).unwrap();
        std::fs::write(dir.join("main.ink"), main.replace("(import \"std\")\n", &format!("(import \"std\")\n{first}"))).unwrap();
        lies(&Doc::load_file_in(&CORE, &dir.join("main.ink"), &[]).unwrap_or_else(|e| panic!("{given} {first}: {e:?}")))
    };
    let first = lay(&wires, "", "");
    for (given, before) in [("(idle 2)", ""), ("", "(param slider 5)\n"), ("", "(param slider 5 (tol -1 1))\n")] {
        assert_eq!(lay(&wires, given, before), first, "{given} {before}");
    }
    let wider = lay(&wires, "(half 14)", "");
    assert_ne!(wider, first);
    // A toleranced wall is cleared over all it may be, whatever was kept at its value.
    let loose = lay(&wires, "(half 12 (tol 0 2))", "");
    assert!(loose != first && loose != wider);
    assert_eq!(lay(&wires, "", ""), first);
    // One that swings through where they were laid is asked again, and refused.
    let moving = wires.replace("(import \"b.ink\" as b)\n(def wall b.wall)", "(def wall (move (box-bounds 38 42 -12 12 -4 60) 0 (* 40 (sin (* 4rad/s t))) 0))");
    let Err(e) = load(&moving) else { panic!("a wire is swept through") };
    assert!(e.message.contains("clear of"), "{}", e.message);
}

/// Under 0.1 mm, and no run's before: a wire that much longer has been settled by nobody.
pub(crate) fn new_mm() -> f64 {
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
    (now % 100_000_000_000_000) as f64 * 1e-15
}

/// Till wires are settled a picture may guess them. No model is made of a guess, nor of a file read by one, and what is
/// settled is guessed no more.
#[test]
fn guessed_wires_are_in_a_picture_and_in_no_model() {
    let dir = Scratch::new("loose-guessed");
    let spare = 3.0 + new_mm();
    let wires = "(import \"std\")\n(fn pin (x y exit) (cable-port (vec x y 12) (vec exit 0 0) 4 (vec 0 1 0)))\n(def bench (box-bounds -10 170 -40 40 -4 0))\n\
        (def on (tie-mount (axes (origin 50 0 0) (x 0 1 0) (z 1 0 0))))\n(def round (tie (axes (origin 110 0 14) (x 0 1 0) (z 1 0 0))))\n\
        (def leads (settle-wires (map (lambda (n y) (loose-wire (pin 0 y 1) (pin 160 y -1) (fep-wire 24) (called n) (spare SPARE) on round (spare 3))) (vec \"a\" \"b\" \"c\") (vec -4 0 4)) bench))\n\
        (body wires (shape (cable-shape leads)))\n";
    std::fs::write(dir.join("wires.ink"), wires.replace("SPARE", &spare.to_string())).unwrap();
    let file = dir.join("main.ink");
    std::fs::write(&file, "(import \"std\")\n(import \"wires.ink\" as w)\n(def leads w.leads)\n(assembly root (instance w w.wires))\n").unwrap();
    let guess = || Doc::load_guess(&CORE, &file, &[], &[], None, None, None, false).unwrap();
    let first = guess();
    assert_eq!(first.guessed(), 9);
    let drawn = Doc::load_drawing(&CORE, &file, &[]).unwrap();
    assert!(drawn.guessed() == 0 && lies(&drawn) != lies(&first));
    assert_eq!(lies(&Doc::load_file_in(&CORE, &file, &[]).unwrap()), lies(&drawn));
    let last = guess();
    assert!(last.guessed() == 0 && lies(&last) == lies(&drawn));
    // Where they are held is given: a guess has them there too.
    let held = |d: &mut Doc, x: f64, z: f64| {
        let shape = d.items("root").map(|i| d.placed_field(&i[0])).unwrap();
        eval_point(&Tape::new(&d.g, shape), &Ctx::new(0., vec![]), [x, 0., z])
    };
    let (mut first, mut last) = (first, last);
    assert!(held(&mut first, 110., 14.) < 2. && held(&mut last, 110., 14.) < 2.);
}

/// Wires that lie well under a tie with no room are refused in a model, and in a picture still where they lie.
#[test]
fn a_guess_does_not_fail_with_the_model() {
    let dir = Scratch::new("loose-guess-tie");
    let wire = |y: i32, n: &str| {
        format!(
            "(loose-wire (terminal \"\" (axes (origin 0 {y} 10) (x 0 1 0) (z 1 0 0)) 4) (terminal \"\" (axes (origin 120 {y} 10) (x 0 1 0) (z -1 0 0)) 4) (fep-wire 24) (called \"{n}\") (spare 2) on (spare 2))"
        )
    };
    let text = format!(
        "(import \"std\")\n(def floor (box-bounds -10 130 -50 50 -23 -20))\n(def part (min (box-bounds 28 29 -5 5 11.8 12.3) (box-bounds 28 29 -5 5 7 7.6)))\n\
         (def on (hold (axes (origin 60 0 10) (x 0 1 0) (z 1 0 0)) 8))\n(def loom (settle-wires (vec {} {}) (min floor part) (tied (vec \"a\" \"b\") 30)))\n\
         (body wires (shape (cable-shape loom)))\n",
        wire(-1, "a"),
        wire(1, "b")
    );
    let file = dir.join("wires.ink");
    std::fs::write(&file, text).unwrap();
    let Err(e) = Doc::load_file_in(&CORE, &file, &[]) else { panic!("the tie has room") };
    assert!(e.message.contains("has no room"), "{}", e.message);
    assert!(Doc::load_guess(&CORE, &file, &[], &[], None, None, None, false).is_some_and(|d| d.guessed() > 0));
}

/// An edit to a part settles the wires near it, and no others; nor does the order the parts come in, which an edit moves too.
#[test]
fn a_part_far_from_a_wire_is_not_what_it_is_kept_by() {
    let new = new_mm();
    let settled = |near: f64, far: f64, all: &str| {
        let parts = format!("(def wall (box-bounds 38 42 -12 {} -4 60))\n(def far (box-bounds {} 400 -12 12 -4 60))", 12.0 + near, 300.0 + far);
        let src = text(&format!("(length {})", 130.0 + new), "").replace("(def wall (box-bounds 38 42 -12 12 -4 60))", &parts).replace("(min bench wall)", all);
        let before = crate::services::route::FOUND.get();
        let d = load(&src).unwrap_or_else(|e| panic!("{near} {far}: {e:?}"));
        (crate::services::route::FOUND.get() - before, lies(&d))
    };
    let (first, rest) = settled(0.0, 0.0, "(min far bench wall)");
    assert!(first > 0);
    assert_eq!(settled(0.0, 1.0, "(min far bench wall)"), (0, rest.clone()));
    assert_eq!(settled(0.0, 0.0, "(min (min wall bench) far)"), (0, rest));
    assert!(settled(0.5 + new, 0.0, "(min far bench wall)").0 > 0);
}

/// A refusal says what about a wire's ends leaves it no room, and how much would do.
#[test]
fn a_cramped_wire_is_told_what_it_needs() {
    let wire = |from: &str, to: &str, options: &str| {
        format!(
            "(import \"std\")\n(fn at-x (px py) (tie-mount (axes (origin px py 0) (x 0 1 0) (z 1 0 0))))\n(fn end (x y e) (cable-port (vec x y 12) (vec e 0 0) 3 (vec 0 1 0)))\n\
             (def leads (settle-wires (vec (loose-wire {from} {to} (pvc-wire 16) (called \"a\") {options})) (box-bounds -200 200 -60 60 -4 0)))\n(body wire (shape (cable-shape leads)))\n"
        )
    };
    for (from, to, options, says, does) in [
        (
            "(end -40 0 1)",
            "(end 90 12 -1)",
            "(spare 5) (at-x 0 0) (at-x 20 10) (spare 4)",
            "are 10.8 mm apart and 10.0 mm aside of each other, and a wire that bends to 7.1 mm needs 13.5 mm",
            "move them",
        ),
        ("(end 0 0 -1)", "(end 60 0 -1)", "(length 68)", "its first end faces (-1.00, 0.00, 0.00), away from its other end", "turn that end"),
        (
            "(end 0 0 1)",
            "(end 60 0 -1)",
            "(length 58)",
            "it has 58.0 mm and is pulled straight. One length found to fit, by estimate, is 60.0 mm, 2.0 mm more than it has. It goes from (0.0, 0.0, 12.0) to (60.0, 0.0, 12.0), which takes 60.0 mm at the least with its straight leads, ",
            "more (spare MM)",
        ),
    ] {
        let Err(e) = load(&wire(from, to, options)) else { panic!("{options} is taken") };
        assert!(e.message.contains(says) && e.hint.as_deref().is_some_and(|h| h.contains(does)), "{}\n{:?}", e.message, e.hint);
    }
}

/// Where two wires cross on their way out of a hold, a refusal names the one in the way and says they stand the wrong way round.
#[test]
fn wires_that_cross_out_of_a_hold_are_told_so() {
    let src = |rows: &str, cut: &str, lid: &str| {
        format!(
            "(import \"std\")\n(fn end (x y e) (cable-port (vec x y 6) (vec e 0 0) 3 (vec 0 1 0)))\n\
             (def on (tie-mount (axes (origin 0 0 0) (x 0 1 0) (z 1 0 0)) (rows {rows}) (called \"on\")))\n\
             (def leads (settle-wires (vec (loose-wire (end -60 -3 1) (end 56 -5 -1) (pvc-wire 16) (called \"a\") (spare 2) on ({cut}))\n\
             (loose-wire (end -60 3 1) (end 56 5 -1) (pvc-wire 16) (called \"b\") (spare 2) on (spare 2))) (min (box-bounds -200 200 -60 60 -4 0){lid})))\n(body wire (shape (cable-shape leads)))\n"
        )
    };
    let low = " (box-bounds 11 200 -60 60 -4 4.55) (box-bounds 11 200 -60 60 7.2 20)";
    load(&src("(vec \"a\" \"b\")", "spare 2", low)).unwrap();
    let Err(e) = load(&src("(vec \"b\" \"a\")", "spare 2", low)) else { panic!("they cross in a slot no higher than one") };
    assert!(
        e.message.contains("wire 'a'") && e.message.contains("wire 'b'") && e.message.contains("In hold 'on'") && e.hint.as_deref().is_some_and(|h| h.contains("change places")),
        "{} {:?}",
        e.message,
        e.hint
    );
    // Cut too short where there is room to cross, it lies once it is longer: that was tried, and is all that is said.
    let Err(e) = load(&src("(vec \"b\" \"a\")", "length 113", "")) else { panic!("it is shorter than its way") };
    let hint = e.hint.unwrap_or_default();
    assert!(
        e.message.contains("more than it has") && !e.message.contains("across") && hint.contains("longer (length MM)") && !hint.contains("change places"),
        "{} {hint}",
        e.message
    );
}

/// Four wires come down out of a slot behind one another and turn along the deck under it. Laid row by row from the deck
/// down, a row finds its place taken by one that hangs into it: all at once they find room.
#[test]
fn a_loom_is_laid_in_one_pull() {
    load(
        "(import \"std\")\n(def deck (subtract (box-bounds -20 60 -60 20 0 4) (box-bounds -2 2.5 -8 2 -1 5)))\n\
         (def on (hold (axes (origin 0 -60 0) (x -1 0 0) (z 0 -1 0)) 9 (on-face 4.6) (rows (vec \"d\") (vec \"c\") (vec \"b\") (vec \"a\"))))\n\
         (def loom (settle-wires (map (lambda (n k) (loose-wire (cable-port (vec 0 (* -1.36 k) 0) (vec 0 0 -1) 1.5 (vec 1 0 0)) (cable-port (vec 0 -90 (- (* 1.31 k) 9.23)) (vec 0 1 0) 2 (vec 1 0 0))\n\
         (fep-wire 24) (called n) (spare 3) on (spare 1))) (vec \"d\" \"c\" \"b\" \"a\") (vec 3 2 1 0)) deck))\n(body wires (shape (cable-shape loom)))\n",
    )
    .unwrap();
}

/// Two stiff wires between two holds, pulled tight, and over them four thin ones of which one changes places: all at once
/// they find no rest that tight. The stiff ones are laid first, and the thin ones, a little longer, on them.
#[test]
fn a_loom_with_no_rest_all_at_once_is_laid_row_by_row() {
    let src = "(import \"std\")\n(def deck (box-bounds -40 40 -80 80 0 4))\n(def thin (fep-wire 24))\n(def stiff (fep-wire 14))\n\
        (fn at (y over) (hold (axes (origin 0 y 0) (x -1 0 0) (z 0 -1 0)) 9 (on-face 4.6) (rows (vec \"a\" \"b\") over)))\n\
        (fn end (k y way) (cable-port (vec (- 6 (* 3 k)) y -6) (vec 0 way 0) 2 (vec 1 0 0)))\n\
        (def A (at 0 (vec \"c\" \"d\" \"e\" \"f\")))\n(def B (at -36 (vec \"f\" \"c\" \"d\" \"e\")))\n\
        (def loom (settle-wires (map (lambda (n k kind) (loose-wire (end k 40 -1) (end k -76 1) kind (called n) (spare 3) A B (spare 3)))\n\
        (vec \"a\" \"b\" \"c\" \"d\" \"e\" \"f\") (range 6) (vec stiff stiff thin thin thin thin)) deck))\n(body wires (shape (cable-shape loom)))\n";
    load(src).unwrap();
    // That they find none is kept as well.
    let before = crate::services::route::FOUND.get();
    load(src).unwrap();
    assert_eq!(crate::services::route::FOUND.get(), before);
}
