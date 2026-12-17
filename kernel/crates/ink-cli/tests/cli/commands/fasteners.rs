//! `ink interfere` gives a catalog screw, nut or washer the bounded contact zone `ink verify check` does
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

/// A model of `rest` with the test screw (as `m4`) and nut (as `nut`) importable, in a scratch folder of its own.
fn model(s: &Scratch, rest: &str) -> String {
    s.model("parts/fastener/T4762-M4x12.ink", SCREW);
    s.model("parts/fastener/T4762-M4x12.json", SCREW_RECORD);
    s.model("parts/fastener/T4032-M4.ink", NUT);
    s.model("parts/fastener/T4032-M4.json", NUT_RECORD);
    s.model("joint.ink", &format!("(import \"std\")\n(import \"parts/fastener/T4762-M4x12.ink\" as m4)\n(import \"parts/fastener/T4032-M4.ink\" as nut)\n{rest}"))
}

fn pair<'a>(d: &'a Value, a: &str, b: &str) -> &'a Value {
    d["pairs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["pair"] == serde_json::json!([a, b]) || p["pair"] == serde_json::json!([b, a]))
        .unwrap_or_else(|| panic!("{a} ~ {b}: {}", pretty(d)))
}

const TAPPED: &str = "(body plate (shape (subtract (move (box 20 20 10) 0 0 -5) (extrude-z (circle-2d 1.65) -11 1))))\n";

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

#[test]
fn a_catalog_screw_overlapping_outside_its_zone_still_fails() {
    let s = Scratch::new("fastener-fails");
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
