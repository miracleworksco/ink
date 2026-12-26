//! `ink interfere` gives a catalog screw, nut or washer a bounded contact zone
//! (src/cli/fastener.rs): a screw threaded into a tapped hole holds with no `(contact ...)`, and every way of
//! overlapping outside that zone still fails.

use super::*;

const SCREW: &str = "(import \"std\")\n(def record (read-json \"T4762-M4x12.json\"))\n\
(body part (shape (min (extrude-z (circle-2d 3.5) 0 4) (extrude-z (circle-2d 2) -12 0.5)))\n  (frame seat (at (rot-x 180))))\n";
const SCREW_RECORD: &str = r#"{"name": "test M4x12 socket head cap screw", "family": "ISO4762", "kind": "screw",
 "frame-of-reference": "underhead bearing z=0, head +z, tip -z; axis +z",
 "geometry": {"size": "M4", "length": 12}, "dimensions": {"d": 4, "p": 0.7, "dk": 7, "b": 12, "r": 0.2}}"#;
const NUT: &str =
    "(import \"std\")\n(def record (read-json \"T4032-M4.json\"))\n(body part (shape (subtract (extrude-z (circle-2d 3.5) 0 3.2) (extrude-z (circle-2d 1.65) -1 4.2))))\n";
const NUT_RECORD: &str = r#"{"name": "test M4 hex nut", "family": "ISO4032", "kind": "nut",
 "frame-of-reference": "bottom bearing face z=0, body +z", "dimensions": {"d": 4, "p": 0.7, "m": 3.2}}"#;

/// The test screw and nut written into `s`, and the lines that import them (as `m4` and `nut`).
pub fn parts(s: &Scratch) -> &'static str {
    s.model("parts/fastener/T4762-M4x12.ink", SCREW);
    s.model("parts/fastener/T4762-M4x12.json", SCREW_RECORD);
    s.model("parts/fastener/T4032-M4.ink", NUT);
    s.model("parts/fastener/T4032-M4.json", NUT_RECORD);
    "(import \"std\")\n(import \"parts/fastener/T4762-M4x12.ink\" as m4)\n(import \"parts/fastener/T4032-M4.ink\" as nut)\n"
}

/// A model of `rest` with the test screw and nut importable, in a scratch folder of its own.
fn model(s: &Scratch, rest: &str) -> String {
    let head = parts(s);
    s.model("joint.ink", &format!("{head}{rest}"))
}

fn pair<'a>(d: &'a Value, a: &str, b: &str) -> &'a Value {
    d["pairs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["pair"] == serde_json::json!([a, b]) || p["pair"] == serde_json::json!([b, a]))
        .unwrap_or_else(|| panic!("{a} ~ {b}: {}", pretty(d)))
}

pub const TAPPED: &str = "(body plate (shape (subtract (move (box 20 20 10) 0 0 -5) (extrude-z (circle-2d 1.65) -11 1))))\n";

#[test]
fn a_catalog_screw_in_a_tapped_hole_holds_without_a_contact() {
    let s = Scratch::new("fastener-tapped");
    let m = model(
        &s,
        &format!(
            "{TAPPED}(assembly root (instance plate plate) (instance screw m4.part))\n\
             (require fit (disjoint (shape-of root/plate) (shape-of root/screw)))\n"
        ),
    );
    let d = ink(["interfere", &m]);
    let p = pair(&d, "root/plate", "root/screw");
    assert!(d["overlapping_pairs"] == 0 && p["status"] == "holds" && p["auto_fastener_contact"] == true, "{}", pretty(&d));
    assert_eq!(d["auto_fastener_contact_pairs"], 1);
    assert_eq!(d["all_pairs_proven_clear"], true);
    let note = d["auto_fastener_contact_note"].as_str().unwrap();
    assert!(note.contains("overlap") && note.contains("disjoint") && note.contains("ink require"), "{note}");
    // The allowance keeps what it allows: a point inside both bare solids, as the raw claim finds one.
    assert!(p["allowed_overlap"]["witness"].as_array().is_some_and(|w| w.len() == 3) && p["allowed_overlap"]["depth"].as_f64().is_some_and(|d| d > 0.0), "{}", pretty(p));
    let direct = Ink::new(["require", &m, "--name", "fit"]).any();
    assert_eq!(direct["requirements"][0]["status"], "fails", "{}", pretty(&direct));
    assert!(direct["requirements"][0]["witness"].as_array().is_some_and(|w| w.len() == 3), "{}", pretty(&direct));
    // Turned over and moved, its zone goes with it.
    let m = model(&s, &format!("{TAPPED}(assembly part (instance plate plate) (instance screw m4.part))\n(assembly root (instance a part (at (rot-x 90) (move 30 -4 7))))\n"));
    let d = ink(["interfere", &m]);
    assert!(d["overlapping_pairs"] == 0 && pair(&d, "root/a/plate", "root/a/screw")["auto_fastener_contact"] == true, "{}", pretty(&d));
}

#[test]
fn a_catalog_screw_and_its_nut_hold_on_the_thread() {
    let s = Scratch::new("fastener-nut");
    let m = model(&s, &format!("{TAPPED}(assembly root (instance plate plate) (instance screw m4.part) (instance nut nut.part (at (rot-x 180) (move 0 0 -10))))\n"));
    let d = ink(["interfere", &m]);
    let p = pair(&d, "root/screw", "root/nut");
    assert!(d["overlapping_pairs"] == 0 && p["status"] == "holds" && p["auto_fastener_contact"] == true, "{}", pretty(&d));
    assert_eq!(pair(&d, "root/screw", "root/plate")["auto_fastener_contact"], true);
    assert_eq!(d["auto_fastener_contact_pairs"], 2);
}

#[test]
fn a_declared_thread_contact_does_not_count_as_automatic() {
    let s = Scratch::new("fastener-declared");
    let m = model(&s, &format!("{TAPPED}(assembly root (instance plate plate) (instance screw m4.part) (contact screw plate (extrude-z (circle-2d 2.1) -12 0.1)))\n"));
    let d = ink(["interfere", &m]);
    let p = pair(&d, "root/screw", "root/plate");
    assert!(p["status"] == "holds" && p["contact_zones"].is_array() && p.get("auto_fastener_contact").is_none(), "{}", pretty(&d));
    assert_eq!(d["auto_fastener_contact_pairs"], 0);
    assert!(d.get("auto_fastener_contact_note").is_none());
}

/// A declared contact says two parts meet there by design. It cannot make a screw turn into another screw's thread.
#[test]
fn a_declared_contact_does_not_excuse_a_thread_of_another_pitch_or_hand() {
    let s = Scratch::new("fastener-other-thread");
    let zone = "(contact screw plate (extrude-z (circle-2d 2.1) -12 0.1))";
    // The screw's own thread, plain or modelled, is excused as before; a finer one or a left-hand one is not.
    for (tap, takes) in [("(extrude-z (circle-2d 1.65) -11 1)", true), ("(thread-iso 4 0.7)", true), ("(thread-iso 4 0.5)", false), ("(mirror-x (thread-iso 4 0.7))", false)] {
        for moving in ["", "(at (move (* 5 (/ t 1s)) 0 0))"] {
            let m = model(
                &s,
                &format!(
                    "(t-span 0 1s)\n(body plate (shape (subtract (move (box 20 20 10) 0 0 -5) {tap})))\n\
                     (assembly joint (instance plate plate) (instance screw m4.part) {zone})\n(assembly root (instance j joint {moving}))\n"
                ),
            );
            for over in [&["--t", "0"][..], &["--t-span", "0:1"]] {
                let d = Ink::new([&["interfere", &m, "--accuracy", "0.05"], over].concat()).any();
                let p = pair(&d, "root/j/screw", "root/j/plate");
                assert_eq!((p["status"] == "holds", p["contact_zones"].is_array()), (takes, takes), "{tap} {moving} {over:?}: {}", pretty(p));
                assert_eq!(p["contact_set_aside"].is_string(), !takes, "{}", pretty(p));
                assert!(takes || p["status"] == "fails", "{tap} {moving} {over:?}: {}", pretty(p));
            }
        }
    }
}

/// Wherever a motion or a ranged value may put the screw, and however the thread is written, a contact excuses the screw's own
/// thread and no other: what is not read is not known.
#[test]
fn a_contact_excuses_no_thread_the_screw_can_reach_but_its_own() {
    let s = Scratch::new("fastener-reach");
    let ranged = "(def zpos (ranged 0 14 14))\n";
    let (down, over) = ("(at (move 0 0 (* 14 (- 1 (/ t 1s)))))", "(at (move (- 12 (* 12 (/ t 1s))) 0 (* 14 (- 1 (/ t 1s)))))");
    // Down in the hole for a moment too short for any look at the motion from time to time.
    let brief = "(at (move 0 0 (- 14 (* 14 (exp (neg (square (/ (- (/ t 1s) 0.3713) 0.0004))))))))";
    let chain = |p: f64| format!("(union (extrude-z (circle-2d 1.65) -11 1) (tube (move-points (helix-points 1.75 {p} {} 400) 0 0 -11) 0.2))", 12.0 / p);
    let helper = "(fn move-points (q x y z) (map (lambda (p) (vec (+ x (nth p 0)) (+ y (nth p 1)) (+ z (nth p 2)))) q))\n(fn union (a b) (min a b))\n";
    let slab = |cut: &str| format!("(subtract (move (box 40 20 10) 0 0 -5) {cut})");
    let thin = |cut: &str| format!("(subtract (move (box 20 20 0.6) 0 0 -5) {cut})");
    let cases = [
        // How the screw gets there.
        ("ranged, own", slab("(thread-iso 4 0.7)"), "(at (move 0 0 zpos))", "holds"),
        ("ranged, finer", slab("(thread-iso 4 0.5)"), "(at (move 0 0 zpos))", "fails"),
        ("ranged, left", slab("(mirror-x (thread-iso 4 0.7))"), "(at (move 0 0 zpos))", "fails"),
        ("brief, own", slab("(thread-iso 4 0.7)"), brief, "holds"),
        ("brief, finer", slab("(thread-iso 4 0.5)"), brief, "fails"),
        // A row and a ring of holes, one formula for them all.
        ("row, own", slab("(repeat-x (thread-iso 4 0.7) 12)"), over, "holds"),
        ("row in a thin plate, own", "(subtract (move (box 40 20 2) 0 0 -1) (repeat-x (thread-iso 4 0.7) 12))".to_string(), over, "holds"),
        ("row, finer", slab("(repeat-x (thread-iso 4 0.5) 12)"), over, "fails"),
        ("ring, own", slab("(move (repeat-polar (move (thread-iso 4 0.7) 6 0 0) 4) -6 0 0)"), over, "holds"),
        ("ring, finer", slab("(move (repeat-polar (move (thread-iso 4 0.5) 6 0 0) 4) -6 0 0)"), over, "fails"),
        // Under a turn of it.
        ("thin, own", thin("(thread-iso 4 0.7)"), down, "holds"),
        ("thin, coarser", thin("(thread-iso 4 1)"), down, "fails"),
        ("thin, coarser, still", thin("(thread-iso 4 1)"), "", "fails"),
        ("own, then a turn of a left-hand one", slab("(min (max (thread-iso 4 0.7) (- -8 z)) (max (mirror-x (thread-iso 4 0.7)) (+ z 8) (- -8.8 z)))"), down, "fails"),
        // No thread: a pilot, and one a groove runs round.
        ("pilot", slab("(extrude-z (circle-2d 1.65) -11 1)"), over, "holds"),
        ("ringed", slab("(union (extrude-z (circle-2d 1.65) -11 1) (repeat-z (torus-z 1.8 0.3) 1))"), down, "holds"),
        // Threads no angle is written for.
        ("chain, own", slab(&chain(0.7)), down, "holds"),
        ("chain, finer", slab(&chain(0.5)), down, "not"),
        // A thread whose own pitch is ranged is every one of them.
        ("ranged pitch", slab("(thread-iso 4 (- 0.714 (* 0.001 zpos)))"), "", "unknown"),
    ];
    for (what, plate, at, said) in cases {
        let ranged = if at.contains("zpos") || plate.contains("zpos") { ranged } else { "" };
        let m = model(
            &s,
            &format!(
                "{helper}{ranged}(t-span 0 1s)\n(body plate (shape {plate}))\n\
                 (assembly root (instance plate plate) (instance screw m4.part {at}) (contact screw plate (extrude-z (circle-2d 2.1) -12 0.1)))\n"
            ),
        );
        let d = Ink::new(["interfere", &m, "--accuracy", "0.05"]).any();
        let p = pair(&d, "root/screw", "root/plate");
        let status = p["status"].as_str().unwrap();
        assert!(if said == "not" { status != "holds" } else { status == said }, "{what}: wanted {said}: {}", pretty(p));
        assert!(said != "unknown" || p["unavailable"].as_str().is_some_and(|w| w.contains("could not be read")), "{what}: {}", pretty(p));
    }
}

/// A catalog heat-set insert melts its knurl into the plastic, so that bite is no clash. Beyond the knurl, off its axis, in
/// a hole too small for it or in metal, it is.
#[test]
fn a_catalog_heat_set_insert_holds_in_the_hole_its_maker_asks_for() {
    let s = Scratch::new("fastener-insert");
    s.model("parts/insert/TX-M3.ink", "(import \"std\")\n(def spec (read-json \"TX-M3.json\"))\n(body part (shape (extrude-z (ring-2d 1.5 2.3) 0 5.7)) (attr spec spec))\n");
    s.model("parts/insert/TX-M3.json", r#"{"family": "heat-set", "geometry": {"outer-d": 4.6, "length": 5.7}, "installation": {"hole-diameter": 4}}"#);
    let answer = |hole: f64, x: f64, material: &str| {
        let m = s.model(
            "boss.ink",
            &format!(
                "(import \"std\")\n(import \"parts/insert/TX-M3.ink\" as ins)\n\
                 (body boss (shape (subtract (box-bounds -8 8 -8 8 -9 5.7) (extrude-z (circle-2d {}) -7 6))) (attr material \"{material}\"))\n\
                 (assembly root (instance boss boss) (instance ins ins.part (at (move {x} 0 0))))\n",
                hole / 2.0
            ),
        );
        Ink::new(["interfere", &m]).any()
    };
    for hole in [4.0, 3.92] {
        let d = answer(hole, 0.0, "petg");
        let p = pair(&d, "root/boss", "root/ins");
        assert!(d["all_pairs_proven_clear"] == true && p["auto_fastener_contact"] == true, "{hole}: {}", pretty(&d));
    }
    for (hole, x, material) in [(3.6, 0.0, "petg"), (4.0, 0.3, "petg"), (4.0, 0.0, "aluminum-6061")] {
        let d = answer(hole, x, material);
        assert_eq!(d["overlapping_pairs"], 1, "{hole} {x} {material}: {}", pretty(&d));
        // In plastic it says which hole to drill. In metal no hole takes it.
        let says = d["blockers"][0]["detail"].as_str().unwrap();
        assert_eq!(says.contains("the hole its maker asks for") && says.contains("(heat-set RECORD HOLE-D)"), material == "petg", "{says}");
    }
}

#[test]
fn a_catalog_screw_overlapping_outside_its_zone_still_fails() {
    let s = Scratch::new("fastener-fails");
    let tapped = |tap: &str| format!("(body plate (shape (subtract (move (box 20 20 15) 0 0 -7.5) {tap})))\n(assembly root (instance plate plate) (instance screw m4.part))\n");
    let cases = [
        ("undrilled", "(body plate (shape (move (box 20 20 10) 0 0 -5)))\n(assembly root (instance plate plate) (instance screw m4.part))\n", "root/plate", "root/screw"),
        (
            "bottoming",
            "(body plate (shape (subtract (move (box 20 20 15) 0 0 -7.5) (extrude-z (circle-2d 1.65) -8 1))))\n(assembly root (instance plate plate) (instance screw m4.part))\n",
            "root/plate",
            "root/screw",
        ),
        (
            "undersized",
            "(body plate (shape (subtract (move (box 20 20 10) 0 0 -5) (extrude-z (circle-2d 1.2) -11 1))))\n(assembly root (instance plate plate) (instance screw m4.part))\n",
            "root/plate",
            "root/screw",
        ),
        ("sunk head", &format!("{TAPPED}(assembly root (instance plate plate) (instance screw m4.part (at (move 0 0 -0.5))))\n"), "root/plate", "root/screw"),
        ("a tap of another pitch", &tapped("(thread-iso 4 0.5)"), "root/plate", "root/screw"),
        ("a left-hand tap", &tapped("(mirror-x (thread-iso 4 0.7))"), "root/plate", "root/screw"),
        ("two screws", "(assembly root (instance a m4.part) (instance b m4.part (at (move 1 0 0))))\n", "root/a", "root/b"),
        ("two nuts", "(assembly root (instance a nut.part) (instance b nut.part (at (move 1 0 0))))\n", "root/a", "root/b"),
    ];
    for (what, rest, a, b) in cases {
        let m = model(&s, rest);
        let d = ink(["interfere", &m]);
        let p = pair(&d, a, b);
        assert!(d["overlapping_pairs"] == 1 && p["status"] == "fails" && p.get("auto_fastener_contact").is_none(), "{what}: {}", pretty(&d));
        assert_eq!(d["auto_fastener_contact_pairs"], 0);
        assert!(d.get("auto_fastener_contact_note").is_none());
    }
}

/// `ink require` places the parts as `ink interfere` does: the tapped joint that holds there is no clash here, the
/// answer says a contact was accepted rather than that nothing overlaps, and every overlap `ink interfere` fails
/// is still a clash. The raw claim on the two solids still fails beside it.
#[test]
fn require_places_a_fastened_joint_as_interfere_does() {
    let s = Scratch::new("fastener-placement");
    let asks = "(t-span 0 1s)\n(require rated (within-ratings root))\n(require fit (disjoint (shape-of root/plate) (shape-of root/screw)))\n";
    let placed = |m: &str| {
        let d = Ink::new(["require", m, "--name", "rated"]).any();
        let said = Ink::new(["require", m, "--name", "rated", "--plain"]).run().stdout;
        (d, said)
    };
    let m = model(&s, &format!("{TAPPED}(assembly root (instance plate plate) (instance screw m4.part))\n{asks}"));
    let (d, said) = placed(&m);
    let p = &d["placement"];
    assert!(p["clashes"] == serde_json::json!([]) && p["auto_fastener_contact_pairs"] == 1 && p.get("incomplete").is_none(), "{}", pretty(&d));
    let contact = &p["auto_fastener_contact"][0];
    assert!(contact["pair"] == serde_json::json!(["root/plate", "root/screw"]) || contact["pair"] == serde_json::json!(["root/screw", "root/plate"]), "{}", pretty(&d));
    assert!(contact["allowed_overlap"]["witness"].as_array().is_some_and(|w| w.len() == 3), "{}", pretty(&d));
    assert!(p["auto_fastener_contact_note"].as_str().unwrap().contains("disjoint"), "{}", pretty(&d));
    assert!(said.starts_with("PLACEMENT: no unallowed clashes (1 fastener contact accepted) at the start of the motion. ") && !said.contains("no two parts overlap"), "{said}");
    assert!(said.contains("no unallowed clashes (1 fastener contact accepted) at the start pose") && !said.contains("clash in how the parts are placed"), "{said}");
    // The same joint in the other commands: one automatic contact, no overlap; the bare solids overlap, with a witness.
    let i = ink(["interfere", &m]);
    assert!(i["overlapping_pairs"] == 0 && i["auto_fastener_contact_pairs"] == 1 && i["all_pairs_proven_clear"] == true, "{}", pretty(&i));
    let raw = Ink::new(["require", &m, "--name", "fit"]).any();
    assert!(raw["requirements"][0]["status"] == "fails" && raw["requirements"][0]["witness"].is_array(), "{}", pretty(&raw));
    // A second screw in a second tapped hole: both contacts are counted.
    let two = "(body plate (shape (subtract (move (box 40 20 10) 0 0 -5) (extrude-z (circle-2d 1.65) -11 1) (move (extrude-z (circle-2d 1.65) -11 1) 12 0 0))))\n";
    let m = model(&s, &format!("{two}(assembly root (instance plate plate) (instance screw m4.part) (instance other m4.part (at (move 12 0 0))))\n{asks}"));
    let (d, said) = placed(&m);
    assert!(d["placement"]["clashes"] == serde_json::json!([]) && d["placement"]["auto_fastener_contact_pairs"] == 2, "{}", pretty(&d));
    assert!(said.starts_with("PLACEMENT: no unallowed clashes (2 fastener contacts accepted) at the start of the motion. "), "{said}");

    // One screw seated and one sunk: the clash is named, the contact still counted, and nothing is called clear.
    let m = model(&s, &format!("{two}(assembly root (instance plate plate) (instance screw m4.part) (instance other m4.part (at (move 12 0 -0.5))))\n{asks}"));
    let (d, said) = placed(&m);
    let p = &d["placement"];
    assert!(p["clashes"].as_array().is_some_and(|c| c.len() == 1) && p["auto_fastener_contact_pairs"] == 1 && d["all_yes"] == false, "{}", pretty(&d));
    assert!(
        p["clashes"][0].as_str().unwrap().contains("root/other") && p["auto_fastener_contact"][0]["pair"].as_array().unwrap().contains(&serde_json::json!("root/screw")),
        "{}",
        pretty(&d)
    );
    assert!(said.starts_with("NOT COVERED: the parts are not placed as built: ") && !said.contains("unallowed") && !said.contains("no two parts overlap"), "{said}");
    assert!(said.contains("1 clash in how the parts are placed"), "{said}");

    // What `ink interfere` fails is a clash here too, and no contact is claimed for it.
    let bare = "(body bolt (shape (min (extrude-z (circle-2d 3.5) 0 4) (extrude-z (circle-2d 2) -12 0.5))))\n";
    let cases = [
        ("shoulder", format!("{TAPPED}(assembly root (instance plate plate) (instance screw m4.part (at (move 0 0 -0.5))))\n")),
        ("cross-axis", format!("{TAPPED}(assembly root (instance plate plate) (instance screw m4.part (at (rot-x 90))))\n")),
        ("undrilled", "(body plate (shape (move (box 20 20 10) 0 0 -5)))\n(assembly root (instance plate plate) (instance screw m4.part))\n".to_string()),
        ("no catalog fastener", format!("{TAPPED}{bare}(assembly root (instance plate plate) (instance screw bolt))\n")),
    ];
    for (what, rest) in cases {
        let m = model(&s, &format!("{rest}{asks}"));
        let (d, said) = placed(&m);
        let p = &d["placement"];
        assert!(p["clashes"].as_array().is_some_and(|c| c.len() == 1) && p.get("auto_fastener_contact").is_none() && d["all_yes"] == false, "{what}: {}", pretty(&d));
        assert!(said.starts_with("NOT COVERED: the parts are not placed as built: ") && !said.contains("unallowed"), "{what}: {said}");
        let i = ink(["interfere", &m]);
        assert!(i["overlapping_pairs"] == 1 && i["auto_fastener_contact_pairs"] == 0, "{what}: {}", pretty(&i));
    }
    // A declared contact that leaves the thread's overlap outside its zone is no automatic contact: the pair has
    // a zone of its own, and still clashes.
    let m = model(&s, &format!("{TAPPED}(assembly root (instance plate plate) (instance screw m4.part) (contact screw plate (move (box 1 1 1) 0 0 20)))\n{asks}"));
    let (d, _) = placed(&m);
    assert!(d["placement"]["clashes"].as_array().is_some_and(|c| c.len() == 1) && d["placement"].get("auto_fastener_contact").is_none(), "{}", pretty(&d));

    // A screw that drives on through the plate is seated at the start: placement answers for the start alone and
    // says so, and the motion's own check still fails the pair.
    let m = model(&s, &format!("{TAPPED}(assembly root (instance plate plate) (instance screw m4.part (at (move 0 0 (* -2 (/ t 1s))))))\n{asks}"));
    let (d, said) = placed(&m);
    assert!(d["placement"]["checked"] == "at the start of the motion" && d["placement"]["auto_fastener_contact_pairs"] == 1, "{}", pretty(&d));
    assert!(said.lines().next().unwrap().contains("Not checked here: the rest of the motion (`ink interfere FILE` proves it)"), "{said}");
    let i = ink(["interfere", &m]);
    assert!(i["overlapping_pairs"] == 1 && i["auto_fastener_contact_pairs"] == 0 && i["all_pairs_proven_clear"] == false, "{}", pretty(&i));

    // Out of time before the joint is looked at, nothing is accepted and nothing is called clear. (A proof cut
    // short later holds no pair either: only a finished proof upgrades one, and the stop is read again after it.)
    let m = model(&s, &format!("{TAPPED}(assembly root (instance plate plate) (instance screw m4.part))\n{asks}"));
    let stopped = Ink::new(["require", &m, "--name", "rated", "--timeout", "0.000001"]).any();
    assert!(stopped["stopped"] == true && stopped.get("placement").is_none() && stopped["all_yes"] == false, "{}", pretty(&stopped));
    let said = Ink::new(["require", &m, "--name", "rated", "--timeout", "0.000001", "--plain"]).run().stdout;
    assert!(said.starts_with("PLACEMENT NOT CHECKED") && !said.contains("unallowed") && !said.contains("no two parts overlap"), "{said}");
}

/// A block with a blind M4 hole under its top face: a 3.3 mm pilot 13 deep, and `thread` cut into it.
fn blind(thread: &str) -> String {
    format!("(body plate (shape (subtract (move (box 20 20 16) 0 0 -8) (min (drill-hole 3.3 13 118) {thread}))))\n")
}

/// A thread modelled to a depth says where it ends: a screw driven on into the plain pilot under it clashes
/// there, as a bare `disjoint` sees it. A plain tap-drill bore still stands for a
/// thread all the way down, and a thread that runs out through the far face is thread to that face.
#[test]
fn a_screw_past_the_end_of_a_modelled_blind_thread_clashes() {
    let s = Scratch::new("fastener-blind");
    let cut = |depth: f64| format!("(max (thread-iso 4 0.7) (slab-z {} 0.2))", -depth);
    let ask = |plate: &str, lift: f64| {
        let m = model(&s, &format!("{plate}(assembly root (instance plate plate) (instance screw m4.part (at (move 0 0 {lift}))))\n"));
        ink(["interfere", &m])
    };
    let holds = |what: &str, d: &Value| {
        let p = pair(d, "root/plate", "root/screw");
        assert!(d["overlapping_pairs"] == 0 && p["status"] == "holds" && p["auto_fastener_contact"] == true && d["all_pairs_proven_clear"] == true, "{what}: {}", pretty(d));
    };
    // Threaded past the screw's tip (12 below the face), and not modelled at all.
    holds("deep thread", &ask(&blind(&cut(12.5)), 0.0));
    holds("plain pilot", &ask(&blind("(drill-hole 3.3 13 118)"), 0.0));
    holds("with clearance", &ask(&blind(&format!("(- {} 0.05)", cut(12.5))), 0.0));
    // Tapped through a 5 mm plate, the screw out the far side.
    holds("through", &ask("(body plate (shape (subtract (move (box 20 20 5) 0 0 -2.5) (thread-iso 4 0.7))))\n", 0.0));
    // The thread ends 6 down and the screw goes on 6 more through the pilot.
    let d = ask(&blind(&cut(6.0)), 0.0);
    let p = pair(&d, "root/plate", "root/screw");
    assert!(d["overlapping_pairs"] == 1 && p["status"] == "fails" && p.get("auto_fastener_contact").is_none() && d["auto_fastener_contact_pairs"] == 0, "{}", pretty(&d));
    let w = p["witness"].as_array().unwrap_or_else(|| panic!("{}", pretty(p)));
    let (r, z) = (w[0].as_f64().unwrap().hypot(w[1].as_f64().unwrap()), w[2].as_f64().unwrap());
    assert!((1.6..2.05).contains(&r) && (-12.05..-6.3).contains(&z), "the clash is the screw's thread in the pilot wall under the thread: {}", pretty(p));
    // Lifted until its tip is 0.2 past the thread's end, inside the half pitch a thread runs out over; then 1 past.
    holds("at the runout", &ask(&blind(&cut(6.0)), 5.8));
    let d = ask(&blind(&cut(6.0)), 5.0);
    assert!(d["overlapping_pairs"] == 1 && pair(&d, "root/plate", "root/screw")["status"] == "fails", "{}", pretty(&d));
}

/// A thread turned in its insert until the two all but touch: clear by its own proof, too close for a short search and then
/// asked of its zone before any long one, or found to overlap. The answer says which, and `require` places each alike.
#[test]
fn a_screw_turned_in_its_insert_says_which_way_it_holds() {
    let s = Scratch::new("fastener-turned");
    for (turn, by_zone, overlap) in [(0, false, None), (12, true, Some("unknown")), (90, true, Some("found"))] {
        let m = s.model(
            "turned.ink",
            &format!(
                "(import \"std\")\n(t-span 0 1s)\n\
                 (body screw (shape (min (extrude-z (circle-2d 2.7) 0 3) (max (thread-iso 3 0.5) (slab-z -8 0.5))))\n\
                 (attr spec (data family \"ISO4762\" dimensions (data d 3 p 0.5 dk 5.4 b 18))))\n\
                 (body insert (shape (subtract (extrude-z (circle-2d 2.3) -6 -1) (thread-iso 3.05 0.5))))\n\
                 (assembly root (instance insert insert) (instance screw screw (at (rot-z {turn}))))\n(require rated (within-ratings root))\n"
            ),
        );
        let found = |p: &Value| p.get("allowed_overlap").map(|o| if o["witness"].is_array() { "found" } else { o["status"].as_str().unwrap() }.to_string());
        let d = ink(["interfere", &m]);
        let p = pair(&d, "root/insert", "root/screw");
        assert!(d["pairs"].as_array().unwrap().len() == 1 && p["status"] == "holds" && d["all_pairs_proven_clear"] == true, "{turn}: {}", pretty(&d));
        assert_eq!((p["auto_fastener_contact"] == true, found(p).as_deref()), (by_zone, overlap), "{turn}: {}", pretty(&d));
        let placed = &Ink::new(["require", &m, "--name", "rated"]).any()["placement"];
        assert!(placed["clashes"] == serde_json::json!([]) && placed.get("incomplete").is_none(), "{turn}: {}", pretty(placed));
        let held: Vec<_> = placed["auto_fastener_contact"].as_array().into_iter().flatten().map(found).collect();
        assert_eq!(held, by_zone.then(|| overlap.map(String::from)).into_iter().collect::<Vec<_>>(), "{turn}: {}", pretty(placed));
    }
}

/// A screw in a nut holds by the nut's zone however deep the two threads sit in each other: deep enough to
/// call an overlap, too shallow to matter, or so near the accuracy asked that the bare solids are too close
/// to call. That last pair is the same joint, and holds by the same allowance, with no overlap found to report.
#[test]
fn a_nut_too_close_to_call_holds_as_one_that_overlaps() {
    let s = Scratch::new("fastener-undecided");
    let head = parts(&s);
    // The screw's stem is 2 in radius: a bore of 1.875 overlaps it 0.0625 deep, exactly the accuracy asked.
    for (bore, allowed, overlap) in [(1.65, true, true), (1.8, true, true), (1.875, true, false), (1.88, true, false), (1.95, false, false)] {
        s.model(
            "parts/fastener/T4032-M4.ink",
            &format!("(import \"std\")\n(def record (read-json \"T4032-M4.json\"))\n(body part (shape (subtract (extrude-z (circle-2d 3.5) 0 3.2) (extrude-z (circle-2d {bore}) -1 4.2))))\n"),
        );
        let m = s.model("joint.ink", &format!("{head}(assembly root (instance screw m4.part) (instance nut nut.part (at (rot-x 180) (move 0 0 -8))))\n"));
        let run = s.ink(["interfere", &m, "--accuracy", "0.0625", "--require-proven"]).run();
        let d = run.json();
        let p = pair(&d, "root/screw", "root/nut");
        assert!(run.code == Some(0) && d["verdict"] == "passed" && d["all_pairs_proven_clear"] == true && p["status"] == "holds", "bore {bore}: {}", pretty(&d));
        assert!(p.get("undecided_cell").is_none() && d["undecided_pairs"] == 0, "bore {bore}: {}", pretty(&d));
        assert_eq!(p["auto_fastener_contact"] == true, allowed, "bore {bore}: {}", pretty(&d));
        assert_eq!(p["allowed_overlap"]["witness"].is_array(), overlap, "bore {bore}: {}", pretty(&d));
        assert_eq!(p.get("allowed_overlap").is_some(), overlap, "bore {bore}: {}", pretty(&d));
    }
}
