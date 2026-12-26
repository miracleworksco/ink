use super::answer::show;
use super::*;
use ink_claims::{Rule, Unsettled};

struct Gives(&'static str, f64, Option<(f64, f64)>);

impl Tool for Gives {
    fn ask(&self, asked: &About, _: &mut Claims) -> Option<Fact> {
        (asked.what == "load").then(|| Fact { band: self.2, strength: Some(Strength::Estimated), ..Fact::stated(asked.clone(), self.1, "N", self.0) })
    }
}

#[test]
fn the_source_printed_is_the_one_that_decided() {
    let ok = about("ok", "");
    let rule = Rule { about: ok.clone(), says: Says::Ordered(vec![Term::Read(about("load", "")), Term::Number(5.0, "N".into())]), from: "a limit".into() };
    let design = Design { facts: vec![], rules: vec![rule] };
    let (coarse, fine) = (Gives("a coarse tool", 5.0, Some((4.0, 6.0))), Gives("a finer tool", 4.5, None));
    let said = |tools: &[&dyn Tool]| {
        let node = show(&Asking { design: &design, tools, slot: 0, motion: None }, &ok, 0);
        let mut text = String::new();
        words(&mut text, &node, 0, &mut Default::default(), "", false);
        (node.fact.held, text, row(&node, ""))
    };
    let (held, text, row) = said(&[&coarse, &fine]);
    assert_eq!((held, text.as_str()), (Some(Verdict::Yes), "ok: YES, estimated  (a limit)\n  load: 4.5 N, estimated  (a finer tool)\n  at most\n  5 N\n"));
    let rests = json!([{"name": "load", "value": 4.5, "unit": "N", "strength": "estimated", "from": "a finer tool"}, {"number": 5.0, "unit": "N"}]);
    assert_eq!(row, json!({"name": "ok", "verdict": "yes", "strength": "estimated", "from": "a limit", "at_most": true, "rests_on": rests}));
    let (held, text, row) = said(&[&coarse]);
    assert!(held == Some(Verdict::NotSettled(Unsettled::Straddles)) && text.contains("load: 5 N, between 4 and 6 N, estimated  (a coarse tool)"), "{text}");
    assert!(row["verdict"] == "not settled" && row["why"] == "the band reaches across the limit" && row["rests_on"][0]["band"] == json!([4.0, 6.0]), "{row}");
}

#[test]
fn row_keeps_books_balanced_before_loads_not_applied() {
    let node = Node {
        asked: about("ratings", ""),
        lead: "",
        fact: Fact { held: Some(Verdict::Yes), ..Fact::stated(about("ratings", ""), 0.0, "", "") },
        terms: vec![],
        kind: Kind::Ratings,
        under: vec![],
        warnings: vec![],
        proof: None,
        covered: Some(Covered { cov: Coverage { loads_left: vec!["a load not applied".into()], ..Default::default() }, ..Default::default() }),
        search: false,
    };
    let r = row(&node, "");
    let keys: Vec<&str> = r.as_object().unwrap().keys().map(String::as_str).collect();
    let balanced = keys.iter().position(|&k| k == "books_balanced").unwrap();
    let left = keys.iter().position(|&k| k == "loads_not_applied").unwrap();
    assert!(balanced < left, "keys: {keys:?}");
}

/// What is open is told by what it waits for, how much there is first: the same few figures of parts alike in one line, a figure many answers want in
/// one, and none told as done. What waits for no figure says why.
#[test]
fn open_answers_are_told_by_the_figure_they_wait_for() {
    use ink_claims::{Unavailable, Whose, lack};
    let one = |what: &str, on: &str, held, lacks: Vec<ink_claims::Lack>, under| {
        let fact = Fact { held: Some(held), lacks, about: about(what, on), ..Fact::default() };
        Node { asked: about(what, on), lead: "", fact, terms: vec![], kind: Kind::Used, under, warnings: vec![], proof: None, covered: None, search: false }
    };
    let none = Verdict::NotAvailable(Unavailable::NoSource);
    let rating =
        |what: &str, on: &str, reads: &str| Under::Fact(one(what, on, none, vec![], vec![Under::Fact(one(reads, on, none, vec![lack(Whose::Design, reads, on)], vec![]))]));
    let nuts = ["root/n1", "root/n2"].iter().flat_map(|on| [rating("slot", on, "width"), rating("screw", on, "depth")]).collect();
    let mut rated = one("strong", "", none, vec![], nuts);
    (rated.kind, rated.covered) = (Kind::Ratings, Some(Covered::default()));
    let draws = || vec![lack(Whose::Measured, "the current {} draws", "root/board/j1")];
    let nodes = vec![
        rated,
        one("wiring:a", "", none, draws(), vec![]),
        one("wiring:b", "", none, draws(), vec![]),
        one("wiring:c", "", Verdict::NotSettled(Unsettled::NoFault), vec![], vec![]),
        one("clear", "", Verdict::NotSettled(Unsettled::Undecided), vec![], vec![]),
        one("pinned", "", none, vec![], vec![Under::Fact(one("load", "root/s", none, vec![], vec![])), Under::Fact(one("preload", "root/s", none, vec![], vec![]))]),
        one("wiring:d", "", none, vec![lack(Whose::Maker, "the voltage {} gives", "root/x"), lack(Whose::Design, "how {} is set", "root/y")], vec![]),
        one("wiring:e", "", none, vec![lack(Whose::Maker, "the current {} takes", "root/z"), lack(Whose::Maker, "the current {} gives", "root/z")], vec![]),
        one("fits", "", Verdict::No, vec![], vec![]),
        one("ok", "", Verdict::Yes, vec![], vec![]),
    ];
    let parts =
        [("root/n1", "M5 nut"), ("root/n2", "M5 nut"), ("root/board", "Board X")].map(|(at, name)| (at.to_string(), open::Part { model: name.into(), name: Some(name.into()) }));
    let open = Open::of(&nodes, parts.into());
    let said = open.words();
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines[0], "FAULTS: 1 answer is no: fits");
    assert_eq!(lines[1], "OPEN: 10 of 13 answers are open. 9 of them wait for 7 questions to you or a part's maker. Another 1 found no fault, which is not a yes.");
    assert_eq!(lines[3], "  1. 2 figures of each M5 nut, 2 of them (root/n1 and root/n2): width, depth. You answer it: the design has to say it.");
    assert!(lines[4].starts_with("     4 answers wait for it: "), "{said}");
    assert_eq!(lines[5], "  2. What is the current the Board X's j1 draws (root/board)? The part's maker answers it in the papers, or you do by measuring it.");
    assert_eq!(lines[6], "     2 answers wait for it: wiring:a, wiring:b");
    // (A thing no record names keeps its path, and an answer that wants two figures says so under each.)
    let after = |question: &str| lines.iter().position(|l| l.contains(question)).map(|i| lines[i + 1]);
    assert_eq!(after(" 2 figures of root/s: load, preload. You answer it, by how the part is used here."), Some("     1 answer waits for it: pinned"), "{said}");
    let two = Some("     1 answer waits for it: wiring:d. It also needs another figure");
    assert_eq!(
        (
            after(" What is the voltage root/x gives? Its maker answers it, or you do where you made it: no maker's record stands behind it here."),
            after(" To say: how root/y is set. You answer it: the design has to say it.")
        ),
        (two, two),
        "{said}"
    );
    // (Also where both are of one thing.)
    assert_eq!(after(" What is the current root/z takes?"), Some("     1 answer waits for it: wiring:e. It also needs another figure"), "{said}");
    assert_eq!(lines[lines.len() - 2], "  - 1 is open for another reason, a source could not decide: clear");
    let all = open.json();
    assert_eq!((all["asked"].as_u64(), all["no_answer"].as_u64(), &all["waiting_for"][1]["waiting"]), (Some(13), Some(10), &json!(["wiring:a", "wiring:b"])));
}

/// One model is asked of once, wherever it stands, and its pins of one port together; what the design has to say is asked of each. What a contact
/// may carry is no question while a load on it is unknown: the load is, and the contact stays counted and named under it.
#[test]
fn a_cause_is_asked_for_once_and_a_contact_after_its_load() {
    use ink_claims::{Lack, Unavailable, Whose, lack};
    let one = |what: &str, lacks: Vec<Lack>, after: Vec<(Lack, Lack)>| {
        let fact = Fact { held: Some(Verdict::NotAvailable(Unavailable::NoSource)), lacks, after, about: about(what, ""), ..Fact::default() };
        Node { asked: about(what, ""), lead: "", fact, terms: vec![], kind: Kind::Used, under: vec![], warnings: vec![], proof: None, covered: None, search: false }
    };
    let carry = |on: &str| lack(Whose::Maker, "the most one contact of {} may carry", on);
    let (draws, level) = (lack(Whose::Measured, "the current {} draws", "root/esp/j1/(5V G)"), |on: &str| lack(Whose::Maker, "the voltage {} works at", on));
    let set = |on: &str| lack(Whose::Design, "the current {} is set to", on);
    let nodes = vec![
        one("wiring:current/root/a/wire", vec![carry("root/a/wire")], vec![]),
        one("wiring:current/root/b/wire", vec![carry("root/b/wire")], vec![]),
        one("wiring:current/root/c/wire", vec![carry("root/c/wire")], vec![(carry("root/c/wire"), draws.clone())]),
        one("wiring:current/root/esp/j1", vec![carry("root/esp/j1")], vec![(carry("root/esp/j1"), draws.clone())]),
        one("wiring:current/root/v5", vec![draws.clone()], vec![]),
        one("wiring:signal/root/esp/j1/7", vec![level("root/esp/j1/7")], vec![]),
        one("wiring:signal/root/esp/j1/8", vec![level("root/esp/j1/8")], vec![]),
        one("wiring:current/root/d1", vec![set("root/d1/out/a"), set("root/d1/out/b")], vec![]),
        one("wiring:current/root/d2", vec![set("root/d2/out")], vec![]),
    ];
    let solder = open::Part { model: "solder".into(), name: None };
    let part = |name: &str| open::Part { model: name.into(), name: Some(name.into()) };
    let parts =
        [("root/a", solder.clone()), ("root/b", solder.clone()), ("root/c", solder), ("root/esp", part("ESP board")), ("root/d1", part("driver")), ("root/d2", part("driver"))];
    let open = Open::of(&nodes, parts.map(|(at, p)| (at.to_string(), p)).into());
    let said = open.words();
    assert!(said.starts_with("OPEN: 9 of 9 answers are open. 9 of them wait for 5 questions to you or a part's maker.\n"), "{said}");
    for (question, waits) in [
        (
            "What is the current the ESP board's j1/(5V G) draws (root/esp)?",
            "3 answers wait for it: wiring:current/root/{c/wire, esp/j1, v5}. 2 are contacts: what each may carry is asked once every load through it is known",
        ),
        ("What is the most one contact of each solder's wire may carry, 2 of them (root/a and root/b)?", "2 answers wait for it: wiring:current/root/{a/wire, b/wire}"),
        ("What is the voltage each of the ESP board's j1/7 and j1/8 works at (root/esp)?", "2 answers wait for it: wiring:signal/root/{esp/j1/7, esp/j1/8}"),
        ("What is the current each of the driver's out/a and out/b is set to (root/d1)?", "1 answer waits for it: wiring:current/root/d1"),
        ("What is the current the driver's out is set to (root/d2)?", "1 answer waits for it: wiring:current/root/d2"),
    ] {
        let mut lines = said.lines().skip_while(|l| !l.contains(question));
        assert!(lines.next().is_some() && lines.next().is_some_and(|l| l.trim() == waits), "{question}: {said}");
    }
    // (Pins of two that are alike, each its own: no other pin is asked for. And what a file is called by is in no question.)
    let hole = |of: &str| Lack { figure: "hole".into(), of: of.into(), whose: None };
    let nodes2 = vec![one("a", vec![level("root/e1/j/A"), level("root/e2/j/B")], vec![]), one("b", vec![hole("root/sw mount-0"), hole("root/sw mount-1")], vec![])];
    let lug = open::Part { model: "v.g.m146.c.lug-2.5".into(), name: None };
    let said = Open::of(&nodes2, ["root/e1", "root/e2", "root/sw"].map(|at| (at.to_string(), lug.clone())).into()).words();
    for asks in ["What is the voltage each of these pins of 2 lug-2.5 works at (root/e1/j/A and root/e2/j/B)?", "2 figures of root/sw: hole at mount-0, hole at mount-1."] {
        assert!(said.contains(asks), "{asks}: {said}");
    }
    // (A contact two loads go through is asked about after both.)
    let fan = lack(Whose::Measured, "the current {} draws", "root/fan/p");
    let both = vec![one("bus", vec![carry("root/c/wire")], vec![(carry("root/c/wire"), draws.clone()), (carry("root/c/wire"), fan)])];
    let said = Open::of(&both, HashMap::new()).words();
    let after = "1 answer waits for it: bus. It also needs another figure. 1 is a contact: what it may carry is asked once every load through it is known";
    assert!(said.contains("for 2 questions") && said.matches(after).count() == 2 && !said.contains("the most one contact"), "{said}");
    let all = open.json();
    // (Whoever can answer is named, and every open answer stands under a question.)
    let asked = all["waiting_for"].as_array().unwrap();
    assert!(asked.iter().all(|q| q["who"].is_string()));
    assert!(nodes.iter().all(|n| asked.iter().any(|q| q["waiting"].as_array().unwrap().contains(&json!(n.asked.what)))));
    assert_eq!(all["waiting_for"][0]["asked_after"].as_array().map(Vec::len), Some(2));
    // (And every row still says what it lacks.)
    assert_eq!(row(&nodes[2], "")["lacks"], json!([{"figure": "the most one contact of {} may carry", "of": "root/c/wire"}]));
}

#[test]
fn a_fault_that_hangs_on_something_is_named_with_its_figures_before_the_questions() {
    let hangs = |what: &str, value, unit: &str, limit, note: &str| {
        let held = Some(Verdict::NotSettled(Unsettled::Hangs));
        let fact = Fact { held, value, unit: unit.into(), terms: vec![("limit".into(), limit)], notes: vec![note.into()], about: about(what, ""), ..Fact::default() };
        Node { asked: about(what, ""), lead: "", fact, terms: vec![], kind: Kind::Used, under: vec![], warnings: vec![], proof: None, covered: None, search: false }
    };
    let servo = hangs("wiring:protected/root/loom/g_srv", Some(5.0), "A", 3.0, "a fault, unless nothing behind it can draw more");
    let cell = hangs("wiring:protected/root/cell", Some(f64::INFINITY), "A", 3.0, "a fault, unless");
    let valve = hangs("wiring:power/root/valve", Some(12.0), "V", 0.0, "a fault, unless it is off: it still has power, 12 V. More of it");
    let one = Open::of(&[servo], HashMap::new());
    let first =
        "FAULTS: 1 answer is a fault unless something nobody said is otherwise\n  - wiring:protected/root/loom/g_srv: 5 A may go through it, and it is good for 3 A\nOPEN: ";
    assert!(one.words().starts_with(first), "{}", one.words());
    assert_eq!(one.json()["fault_unless"], json!([{"answer": "wiring:protected/root/loom/g_srv", "why": "5 A may go through it, and it is good for 3 A"}]));
    let small = hangs("small", Some(0.004), "A", 0.002, "a fault, unless");
    let near = hangs("near", Some(3.004), "A", 3.0, "a fault, unless");
    let close = hangs("close", Some(3.00004), "A", 3.0, "a fault, unless");
    let said = Open::of(&[small, near, close], HashMap::new()).words();
    assert!(said.contains("small: 0.004 A may go through it, and it is good for 0.002 A") && said.contains("near: 3.004 A may go through it, and it is good for 3 A"), "{said}");
    assert!(said.contains("close: 3.00004 A may go through it, and it is good for 3 A"), "{said}");
    let said = Open::of(&[cell, valve], HashMap::new()).words();
    for line in ["root/cell: all its source can give may go through it, and it is good for 3 A\n", "root/valve: a fault, unless it is off: it still has power, 12 V\n"] {
        assert!(said.contains(line), "{said}");
    }
}
