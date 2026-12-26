//! A wiring question belongs to the fact it needs. Paths are retained for measurements and
//! settings. Only a maker's fact can be shared between instances of a definition.
use super::*;
use ink_claims::{Lack, Whose};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Makes {
    parts: HashMap<String, String>,
    wires: HashMap<String, [String; 2]>,
}

impl Makes {
    pub(super) fn read(&mut self, doc: &ink::lang::Doc, def: &str, path: &str) {
        self.parts.insert(path.into(), def.into());
        let Some(a) = doc.assembly(def) else { return };
        for w in &a.wirings {
            for wire in &w.wires {
                if let Some(part) = &wire.make.part {
                    self.wires.insert(format!("{path}/{}/{}", w.name, wire.name), part.clone());
                }
            }
        }
        for i in &a.instances {
            self.read(doc, &i.child, &format!("{path}/{}", i.name));
        }
    }

    fn key<'a>(&'a self, l: &'a Lack) -> Key<'a> {
        if l.whose == Some(Whose::Maker) {
            for p in std::iter::successors(Some(l.of.as_str()), |p| p.rsplit_once('/').map(|x| x.0)) {
                // Keep the port, pins or core within the definition. A cable can contain unlike cores.
                let within = &l.of[p.len()..];
                if let Some(part) = self.wires.get(p) {
                    return Key::Wire(part, within, &l.figure);
                }
                if let Some(def) = self.parts.get(p) {
                    return Key::Part(def, within, &l.figure);
                }
            }
        }
        Key::Here(l)
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key<'a> {
    Here(&'a Lack),
    Part(&'a str, &'a str, &'a str),
    Wire(&'a [String; 2], &'a str, &'a str),
}

struct Question<'a> {
    fact: &'a Lack,
    paths: BTreeSet<&'a str>,
    checks: Vec<&'a str>,
    evidence: BTreeMap<&'a str, BTreeSet<&'a str>>,
    alone: usize,
    safety_critical: bool,
}

pub(super) fn folded(n: &Node) -> bool {
    n.search && matches!(n.fact.held, Some(Verdict::NotAvailable(_))) && !n.fact.lacks.is_empty()
}

fn questions<'a>(makes: &'a Makes, nodes: &'a [Node]) -> Vec<Question<'a>> {
    let mut by = BTreeMap::new();
    for n in nodes.iter().filter(|n| folded(n)) {
        let keys: BTreeSet<_> = n.fact.lacks.iter().map(|l| makes.key(l)).collect();
        for l in &n.fact.lacks {
            let q =
                by.entry(makes.key(l)).or_insert_with(|| Question { fact: l, paths: BTreeSet::new(), checks: vec![], evidence: BTreeMap::new(), alone: 0, safety_critical: false });
            q.safety_critical |= n.fact.safety_critical;
            q.paths.insert(&l.of);
            // A shared rating can see different currents at each terminal. Keep the evidence
            // with its own terminal, even when several checks need the same maker's answer.
            if l.whose == Some(Whose::Maker) && n.asked.what.strip_prefix("wiring:current/") == Some(&l.of) {
                if n.fact.safety_critical
                    && let Some(proof) = &n.proof
                {
                    // A note for the default voltage need not apply to the other cases.
                    for case in proof.get("at_values_result").into_iter().chain(proof["cases"].as_array().into_iter().flatten()) {
                        if case["lacks"].as_array().is_some_and(|ls| ls.iter().any(|x| x["figure"] == l.figure && x["of"] == l.of))
                            && let Some(note) = case["notes"][0].as_str()
                        {
                            q.evidence.entry(note).or_default().insert(&l.of);
                        }
                    }
                } else if let Some(note) = n.fact.notes.first() {
                    q.evidence.entry(note).or_default().insert(&l.of);
                }
            }
        }
        let alone = keys.len() == 1;
        for key in keys {
            let q = by.get_mut(&key).unwrap();
            q.checks.push(&n.asked.what);
            q.alone += usize::from(alone);
        }
    }
    let mut groups: Vec<_> = by.into_values().collect();
    groups.sort_by_key(|q| std::cmp::Reverse((q.alone, q.checks.len())));
    groups
}

fn impact(q: &Question<'_>) -> String {
    let n = q.alone;
    let other = q.checks.len() - n;
    if n == 0 {
        return format!("needed by {other} check{}, with other facts", if other == 1 { "" } else { "s" });
    }
    let more = match other {
        0 => String::new(),
        1 => ", 1 more needs other facts too".into(),
        _ => format!(", {other} more need other facts too"),
    };
    format!("settles {n} check{}{more}", if n == 1 { "" } else { "s" })
}

fn say(text: &mut String, q: Question<'_>) {
    let count = impact(&q);
    let several = q.evidence.len() > 1 || q.evidence.values().any(|paths| paths.len() != q.paths.len());
    let figure = if q.paths.len() == 1 { q.fact.to_string() } else { format!("{} ({})", q.fact.figure.replace("{}", "each"), q.paths.into_iter().collect::<Vec<_>>().join(", ")) };
    let who = match q.fact.whose {
        Some(Whose::Maker) => "Maker's sheet",
        Some(Whose::Measured) => "Check the sheet or measure",
        Some(Whose::Design) => "State in the design",
        None => "Missing",
    };
    *text += &format!("  - {who}: {figure} ({count})\n");
    for (note, paths) in q.evidence {
        let at = if several { format!("{}: ", paths.into_iter().collect::<Vec<_>>().join(", ")) } else { String::new() };
        *text += &format!("    {at}{note}\n");
    }
}

/// Only routine contact/current and signal data may wait for the expanded list.
/// In particular, a missing insulation, protection or charge limit is itself worth naming.
fn show_on_first_page(q: &Question<'_>) -> bool {
    q.safety_critical || q.checks.iter().any(|name| !name.starts_with("wiring:current/") && !name.starts_with("wiring:signal/"))
}

fn safety(text: &mut String, groups: &[Question<'_>]) {
    // Share a heading, never an answer. Each part keeps its own count and all its instances.
    let mut by = BTreeMap::new();
    for q in groups.iter().filter(|q| show_on_first_page(q)) {
        let paths = q.paths.iter().copied().collect::<Vec<_>>().join(", ");
        by.entry(&q.fact.figure).or_insert_with(Vec::new).push((paths, impact(q)));
    }
    for (figure, parts) in by {
        let line = if let [(path, count)] = &parts[..] {
            format!("{} ({count})", figure.replace("{}", path))
        } else {
            let paths = parts.iter().map(|(p, count)| format!("{p} ({count})")).collect::<Vec<_>>().join(", ");
            format!("{}: {paths}", figure.replace("{}", "each"))
        };
        *text += &format!("  - Verify with the maker before power: {line}\n");
    }
}

/// A low-voltage exception is still an omission. Say each reason once and leave all its paths in --all.
pub(super) fn omissions(text: &mut String, nodes: &[Node]) {
    let mut by = BTreeMap::new();
    for n in nodes.iter().filter(|n| n.search && n.asked.what.starts_with("wiring:insulated/")) {
        let more = match n.fact.held {
            Some(Verdict::NotSettled(Unsettled::NoFault)) => "",
            Some(Verdict::NotSettled(Unsettled::Undecided)) => " (more states remain unchecked)",
            _ => continue,
        };
        for reason in n.fact.left_out.iter().collect::<BTreeSet<_>>() {
            *by.entry((reason, more)).or_insert(0usize) += 1;
        }
    }
    for ((reason, more), count) in by {
        *text += &format!("  Left out of {count} insulation check{}{more}: {reason}. See --plain --all for the paths.\n", if count == 1 { "" } else { "s" });
    }
}

pub(super) fn words(text: &mut String, makes: &Makes, nodes: &[Node], expand: bool) {
    let danger: BTreeSet<_> = nodes
        .iter()
        .filter(|n| matches!(n.fact.held, Some(Verdict::No | Verdict::NotSettled(Unsettled::Hangs))) || !n.warnings.is_empty())
        .flat_map(|n| n.fact.lacks.iter().map(|l| makes.key(l)))
        .collect();
    let (maker, here): (Vec<_>, Vec<_>) = questions(makes, nodes).into_iter().partition(|q| q.fact.whose == Some(Whose::Maker) && !danger.contains(&makes.key(q.fact)));
    *text += "WIRING: Keep power off until the open checks are resolved. Use --plain --all for every check and path.\n";
    if !expand {
        safety(text, &maker);
    }
    for q in here {
        say(text, q);
    }
    // A limitation belongs to the check itself, even when it needs several shared facts.
    if !expand {
        for n in nodes.iter().filter(|n| folded(n)) {
            for why in &n.fact.left_out {
                *text += &format!("  Left out of {}: {why}\n", n.asked.what);
            }
            for warning in &n.warnings {
                *text += &format!("  Warning on {}: {warning}\n", n.asked.what);
            }
        }
    }
    if maker.is_empty() {
        return;
    }
    let hidden = maker.iter().filter(|q| !show_on_first_page(q)).count();
    if !expand && hidden > 0 {
        *text += &format!("{hidden} more only the maker can answer. Ask the maker or choose a part that states it. See --plain --all for the list by part.\n");
    }
    if expand {
        let mut parts: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for q in maker {
            let part = match makes.key(q.fact) {
                Key::Part(def, ..) => def.to_owned(),
                Key::Wire([make, number], ..) => format!("{make} {number}"),
                Key::Here(l) => l.of.clone(),
            };
            parts.entry(part).or_default().push(q);
        }
        for (part, questions) in parts {
            *text += &format!("  {part}\n");
            for q in questions {
                say(text, q);
            }
        }
    }
}

#[test]
fn a_rating_is_shared_but_settings_and_different_pins_are_not() {
    use ink_claims::{Unavailable, lack};
    let mut makes = Makes::default();
    for p in ["left", "right"] {
        makes.parts.insert(p.into(), "driver".into());
    }
    let one = |name: &str, lacks| {
        let held = Some(Verdict::NotAvailable(Unavailable::NoSource));
        let fact = Fact { held, lacks, ..Fact::default() };
        Node { asked: about(name, ""), lead: "", fact, terms: vec![], kind: Kind::Used, under: vec![], warnings: vec![], proof: None, covered: None, search: true }
    };
    let rating = |p| lack(Whose::Maker, "the rating of {}", p);
    let set = |p| lack(Whose::Design, "how {} is set", p);
    let mut nodes = [
        one("wiring:a", vec![rating("left/a")]),
        one("wiring:b", vec![rating("right/a"), rating("left/a")]),
        one("wiring:current/right/b", vec![rating("right/b")]),
        one("wiring:d", vec![set("left"), rating("left/a")]),
        one("wiring:e", vec![set("right")]),
    ];
    let qs = questions(&makes, &nodes);
    assert_eq!(qs.len(), 4);
    assert_eq!(qs[0].alone, 2);
    assert_eq!(qs[0].paths, BTreeSet::from(["left/a", "right/a"]));
    assert_eq!(qs[0].checks, ["wiring:a", "wiring:b", "wiring:d"]);
    let expanded: BTreeSet<_> = qs.iter().flat_map(|q| q.checks.iter().copied()).collect();
    assert_eq!(expanded, nodes.iter().map(|n| n.asked.what.as_str()).collect());

    nodes[0].asked.what = "wiring:current/left/a".into();
    nodes[0].fact.notes.push("up to 1.7 A".into());
    nodes[1].asked.what = "wiring:current/right/a".into();
    nodes[1].fact.notes.push("up to 3 A".into());
    nodes[3].asked.what = "wiring:current/d".into();
    nodes[3].fact.left_out.push("unverified".into());
    let mut text = String::new();
    words(&mut text, &makes, &nodes, false);
    assert!(text.contains("needed by 1 check, with other facts"), "{text}");
    assert_eq!(text.matches("Left out of wiring:current/d: unverified").count(), 1);
    assert!(text.contains("2 more only the maker can answer") && !text.contains("the rating of"), "{text}");
    let mut text = String::new();
    words(&mut text, &makes, &nodes, true);
    assert_eq!(text.matches("  driver\n").count(), 1);
    assert!(text.contains("left/a: up to 1.7 A") && text.contains("right/a: up to 3 A"), "{text}");

    nodes[2].asked.what = "wiring:charge/right/b".into();
    let mut text = String::new();
    words(&mut text, &makes, &nodes, false);
    assert!(text.contains("the rating of right/b") && text.contains("1 more only the maker"), "{text}");
    for n in &mut nodes[2..] {
        n.asked.what = format!("wiring:insulated/{}", n.asked.what);
        n.fact.held = Some(Verdict::NotSettled(Unsettled::NoFault));
        n.fact.left_out = vec!["missing insulation rating".into()];
    }
    let mut omitted = String::new();
    omissions(&mut omitted, &nodes);
    assert_eq!(omitted.matches("missing insulation rating").count(), 1);
    assert!(omitted.contains("3 insulation checks"));
    nodes[2].fact.held = Some(Verdict::NotSettled(Unsettled::Undecided));
    let mut mixed = String::new();
    omissions(&mut mixed, &nodes);
    assert!(mixed.contains("2 insulation checks:") && mixed.contains("1 insulation check (more states remain unchecked)"), "{mixed}");
    nodes[2] = one("wiring:current/right/b", vec![rating("right/b")]);
    nodes[1].fact.held = Some(Verdict::NotSettled(Unsettled::Hangs));
    let mut text = String::new();
    words(&mut text, &makes, &nodes, false);
    assert!(text.contains("the rating of left/a") && !text.contains("the rating of right/b"), "{text}");
}
