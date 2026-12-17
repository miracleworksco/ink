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
        words(&mut text, &node, 0, &mut Default::default(), "");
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
    };
    let r = row(&node, "");
    let keys: Vec<&str> = r.as_object().unwrap().keys().map(String::as_str).collect();
    let balanced = keys.iter().position(|&k| k == "books_balanced").unwrap();
    let left = keys.iter().position(|&k| k == "loads_not_applied").unwrap();
    assert!(balanced < left, "keys: {keys:?}");
}
