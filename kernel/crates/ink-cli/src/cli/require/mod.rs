use crate::*;
use ink_claims::{About, Claims, Covers, Design, Fact, Says, Strength, Term, Tool, Unsettled, Verdict, about, over};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

mod answer;
mod cases;
pub(crate) use cases::{Electrical, broken_at_load};
mod fold;
mod insert;
mod open;
mod partial;
mod placement;
pub(crate) use partial::Pending;
pub use partial::interrupted_requirements;
mod say;
#[cfg(test)]
mod tests;

use answer::{answer, proven};
use open::Open;
use placement::{Placed, placement};
use say::{row, verdict, words};

pub trait Solvers {
    fn tools(&self) -> Vec<&dyn Tool>;
    fn at(&self, moment: usize) -> Option<Box<dyn Tool + '_>>;
    fn steps(&self) -> Vec<f64> {
        vec![]
    }
    fn coverage(&self) -> Coverage {
        Coverage::default()
    }
    /// Whether the file gives it a gravity to work loads out by.
    fn weighs(&self) -> bool {
        false
    }
}

/// A solver's tool, noting that a number of it was read, not only weighed beside a stated one.
struct Heard<'a, T>(T, &'a Cell<bool>);

impl<'t, T: std::ops::Deref<Target = dyn Tool + 't>> Tool for Heard<'_, T> {
    fn ask(&self, about: &About, claims: &mut Claims) -> Option<Fact> {
        let fact = self.0.ask(about, claims)?;
        if !claims.weighing() && !fact.open() {
            self.1.set(true);
        }
        Some(fact)
    }
    fn measures(&self) -> Option<ink_claims::Worse> {
        self.0.measures()
    }
}

/// A duty reads the solver once and keeps each fact: `Heard` goes with the fact, for each that reads it after.
struct Kept<'a>(ink_ratings::duty::Duty<'a>, &'a Cell<bool>, RefCell<std::collections::HashSet<About>>);

impl<'a> Kept<'a> {
    fn new(duty: ink_ratings::duty::Duty<'a>, heard: &'a Cell<bool>) -> Kept<'a> {
        Kept(duty, heard, RefCell::default())
    }
}

impl Tool for Kept<'_> {
    fn ask(&self, about: &About, claims: &mut Claims) -> Option<Fact> {
        let before = self.1.replace(false);
        let fact = self.0.ask(about, claims);
        if self.1.replace(before) {
            self.2.borrow_mut().insert(about.clone());
        }
        if !claims.weighing() && self.2.borrow().contains(about) {
            self.1.set(true);
        }
        fact
    }
    fn measures(&self) -> Option<ink_claims::Worse> {
        self.0.measures()
    }
}

#[derive(Clone, Default)]
pub struct Coverage {
    pub span: Option<(f64, f64)>,
    pub goes_on: Option<String>,
    pub loaded: Vec<(String, String)>,
    pub holds: Vec<(String, String)>,
    pub loads_left: Vec<String>,
    pub unheld: Vec<String>,
    pub assumed: Vec<String>,
    pub unbalanced: Vec<String>,
    pub balanced: usize,
    pub balanced_moments: usize,
}

#[derive(Clone, Default)]
struct Covered {
    cov: Coverage,
    rated: Vec<String>,
    unrated: Vec<(String, String)>,
    excluded: Vec<String>,
    states_none: Vec<(String, String)>,
    pull_unread: Vec<(String, String)>,
    others: usize,
}

impl Covered {
    fn whole(&self) -> bool {
        self.unrated.is_empty()
            && self.states_none.is_empty()
            && self.pull_unread.is_empty()
            && self.cov.goes_on.is_none()
            && self.cov.loads_left.is_empty()
            && self.cov.unheld.is_empty()
            && self.cov.unbalanced.is_empty()
    }
}

fn at_or_under(on: &str, part: &str) -> bool {
    on == part || on.strip_prefix(part).is_some_and(|rest| rest.starts_with(['/', ' ']))
}

fn part_why_json(items: &[(String, String)]) -> Vec<J> {
    items.iter().map(|(part, why)| json!({"part": part, "why": why})).collect()
}

fn part_why_words(items: &[(String, String)]) -> String {
    items.iter().map(|(part, why)| format!("{part} ({why})")).collect::<Vec<_>>().join("; ")
}

fn dedup(mut lines: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    lines.retain(|l| seen.insert(l.clone()));
    lines
}

pub type Plug = for<'a> fn(&'a RefCell<ModelView>, &str) -> Result<Box<dyn Solvers + 'a>, String>;

#[derive(Clone)]
struct Node {
    asked: About,
    lead: &'static str,
    fact: Fact,
    terms: Vec<(String, f64)>,
    kind: Kind,
    under: Vec<Under>,
    warnings: Vec<String>,
    proof: Option<J>,
    covered: Option<Covered>,
    /// Of a search for faults, which never says yes: what it leaves open holds no proof up, and is no part of one.
    search: bool,
}

impl Node {
    fn report_row(&self, placement: &str) -> J {
        let mut result = row(self, placement);
        result["proven"] = json!(self.proven());
        if self.search {
            result["searched_for_faults"] = json!(true);
        }
        result
    }

    fn one_value(&self) -> bool {
        self.fact.held == Some(Verdict::Yes) && self.fact.covers.iter().any(|(_, c)| *c == Covers::One)
    }

    fn yes(&self) -> bool {
        self.fact.held == Some(Verdict::Yes) && !self.one_value() && self.covered.as_ref().is_none_or(Covered::whole)
    }

    fn proven(&self) -> bool {
        self.yes() && matches!(self.fact.strength, Some(Strength::Proven | Strength::ToAccuracy))
    }
}

#[derive(Clone)]
enum Kind {
    Ordered,
    Factored,
    Ratings,
    Used,
}

#[derive(Clone)]
enum Under {
    Number(f64, String),
    Fact(Node),
}

struct Asking<'a> {
    design: &'a Design,
    tools: &'a [&'a dyn Tool],
    slot: usize,
    motion: Option<(&'a dyn Solvers, &'a Cell<bool>)>,
}

const PLACED_CLEAR: &str = "None is proven more than 1 mm from all the rest. Not checked here: the rest of the motion (`ink interfere FILE` proves it), and what holds \
    each part where it touches (`ink render FILE --out look.png` shows it)";
const PLACED_AFTER: &str = "Not checked here: the rest of the motion (`ink interfere FILE`), and what holds each part where it touches (`ink render FILE --out look.png`)";
const CLASHES_UNCHECKED: &str = "CLASHES NOT CHECKED: parts may pass through each other or miss the face they mount on (gear teeth at their phase too) and every number \
    below stand. `ink interfere FILE` proves the parts clear of each other over the motion";
const UNCHECKED_AFTER: &str = "Not checked here: what holds each part where it touches (`ink render FILE --out look.png`)";
const PLACED_UNDECIDED: &str = "Some parts or pairs are undecided at the start of the motion.";
/// What is said wherever a proof is, of a wiring that was searched for faults. None where none was.
fn searched(nodes: &[Node]) -> Option<String> {
    let found: Vec<_> = nodes.iter().filter(|n| n.search).filter_map(|n| n.fact.held).collect();
    let count = |of: fn(&Verdict) -> bool| found.iter().filter(|v| of(v)).count();
    if found.is_empty() {
        return None;
    }
    let faults = count(|v| *v == Verdict::No);
    let possible = count(|v| *v == Verdict::NotSettled(Unsettled::Hangs));
    let missing = count(|v| matches!(v, Verdict::NotAvailable(_)));
    let plural = |n| if n == 1 { "" } else { "s" };
    let mut summary = format!("THE WIRING WAS SEARCHED FOR FAULTS AND IS NOT PROVEN SAFE. {faults} confirmed fault{}", plural(faults));
    if possible != 0 {
        summary += &format!(", {possible} possible fault{}", plural(possible));
    }
    let n = found.len();
    summary += &format!(" in {n} question{} about power, signals, current and fuses.", plural(n));
    if missing != 0 {
        summary += &format!(" Missing information left {missing} question{} open.", plural(missing));
    }
    if found.contains(&Verdict::NotSettled(Unsettled::Undecided)) {
        summary += " Some machine states were not checked.";
    }
    summary += " Have a qualified person check the wiring before applying power.";
    Some(summary)
}

/// Count the requested moving stretches, keeping any unresolved paths visible.
fn moving_bends(nodes: &[Node]) -> Option<String> {
    let (mut yes, mut no, mut open) = (0, Vec::new(), Vec::new());
    let mut estimated = false;
    for n in nodes {
        let Some(path) = n.asked.what.strip_prefix("wiring:").and_then(|s| s.strip_suffix("/motion/bend")) else { continue };
        if n.yes() {
            yes += 1;
            estimated |= !n.proven();
        } else if n.fact.held == Some(Verdict::No) {
            no.push(path);
        } else {
            open.push(path);
        }
    }
    if yes + no.len() + open.len() < 2 {
        return None;
    }
    let mut line = format!("Moving wire bends — {yes} yes");
    for (answer, names) in [("no", no), ("open", open)] {
        if !names.is_empty() {
            line += &format!(", {} {answer} ({})", names.len(), names.join(", "));
        }
    }
    if estimated {
        line.push_str(" (includes estimates)");
    }
    Some(line)
}

/// The wires that run far with nothing holding them, as data and in words: a question that no one asked.
fn unheld(doc: &ink::lang::Doc) -> Option<(J, String)> {
    let far = doc.wires_unheld();
    let all = far.iter().map(|(wire, u)| json!({"wire": wire, "mm": u.mm.round(), "from": u.between[0], "to": u.between[1]})).collect();
    let said: Vec<String> = far.iter().take(5).map(|(wire, u)| format!("{wire}, {:.0} mm from {} to {}", u.mm, u.between[0], u.between[1])).collect();
    let more = if far.len() > said.len() { format!("; and {} more", far.len() - said.len()) } else { String::new() };
    let (n, s, them) = if far.len() == 1 { ("One wire runs".into(), "", "it") } else { (format!("{} wires run", far.len()), "s", "them") };
    (!far.is_empty()).then(|| {
        let every = ink::lang::wiring::HELD_EVERY;
        let said = format!(
            "WIRES NOT ASKED TO BE HELD: {n} over {every} mm with nothing holding {them}: {}{more}. NFPA 79 (13.1.5.2) supports a cable every {every} mm on a level run. \
             Hold the wire{s} on the way, or say how far one may run in the wiring, (held every {every}mm), and it is asked",
            said.join("; ")
        );
        (all, said)
    })
}

/// The wires with next to no slack where parts move apart, as data and in words: a question that no one asked.
fn taut(doc: &ink::lang::Doc) -> Option<(J, String)> {
    let far = doc.wires_taut();
    let mm = |x: f64| (x * 10.0).round() / 10.0;
    let all = far.iter().map(|w| json!({"wire": w.wire, "apart_mm": mm(w.apart), "free_mm": mm(w.free), "length_mm": mm(w.length), "needs_mm": w.needs})).collect();
    let each = |w: &ink::lang::wiring::Taut| {
        format!(
            "{}, whose ends come {} mm apart with {} mm of it free between them: make that stretch {} mm long, {} mm more than it is",
            w.wire,
            mm(w.apart),
            mm(w.free),
            w.needs,
            mm(w.needs - w.length)
        )
    };
    let said: Vec<String> = far.iter().take(5).map(each).collect();
    let more = if far.len() > said.len() { format!("; and {} more", far.len() - said.len()) } else { String::new() };
    let (n, it) = if far.len() == 1 { ("One wire runs".into(), "it") } else { (format!("{} wires run", far.len()), "one") };
    (!far.is_empty()).then(|| {
        let said = format!(
            "WIRES WITH NEXT TO NO SLACK: {n} nearly straight between parts that move apart. Cut a little short, {it} is pulled tight, drags on both parts and can come out of \
             its ends: {}{more}. Where there is no room for that, bring its two clamps nearer each other",
            said.join("; ")
        );
        (all, said)
    })
}

const OTHER_PLACEMENTS: &str = "The placement check covers only the given inputs.";

const PLACEMENT: &str = "PLACEMENT NOT CHECKED: a requirement answers for the parts as they are joined in the file, not for where they sit. Parts may pass through \
    each other, hang in mid-air or miss the face they mount on (gear teeth at their phase too) and every number below stand. `ink interfere FILE` proves the parts clear of \
    each other over the motion; `ink render FILE --out look.png` shows them";

/// The assembly whose wiring is searched: the one a staged check is asked of, else what the file is taken to be of.
fn machine(v: &Session, a: &Args) -> Option<String> {
    a.get("target").filter(|t| v.doc.assembly(t).is_some()).or_else(|| v.doc.default_target_name()).map(str::to_owned)
}

fn placement_summary(placed: &Option<Result<Placed, String>>) -> (usize, String) {
    let clashes = placed.as_ref().and_then(|p| p.as_ref().ok()).and_then(|p| p.clashes.as_ref().ok()).map_or(0, Vec::len);
    let placement_said = match placed {
        Some(Ok(Placed { clashes: Err(_), .. })) => format!("clashes not checked (over {})", placement::PLACEMENT_PARTS),
        Some(Ok(p)) if clashes == 0 && p.incomplete => "placement undecided at the start pose".to_string(),
        Some(Ok(p)) if clashes == 0 && p.contacts.is_empty() => "no clash at the start pose".to_string(),
        Some(Ok(p)) if clashes == 0 => format!("{} at the start pose", p.clear()),
        Some(Ok(_)) => format!("{clashes} clash{} in how the parts are placed", if clashes == 1 { "" } else { "es" }),
        _ => "placement not checked".to_string(),
    };
    (clashes, placement_said)
}

pub(crate) fn cmd_require(view: Session, a: &Args, inputs: &mut J) -> Result<J, InkError> {
    require_with_budget(view, a, inputs, None)
}

pub(crate) fn require_with_budget(view: Session, a: &Args, inputs: &mut J, budget: Option<f64>) -> Result<J, InkError> {
    let pending = (budget.is_some() || ink::stop::remaining().is_some() || ink::progress::reporting()).then(Pending::for_session);
    let result = run(view, a, inputs, budget, pending.as_ref(), None);
    if result.as_ref().is_err_and(|e| e.open == Some(ink::lang::Open::Stopped))
        && let Some(partial) = pending.and_then(|p| p.report())
    {
        extend(inputs, partial);
    }
    result
}

pub(crate) fn run(view: Session, a: &Args, inputs: &mut J, budget: Option<f64>, pending: Option<&Pending>, wiring: Option<Electrical>) -> Result<J, InkError> {
    let flag = |k: &str| match a.get(k) {
        None => Ok(false),
        Some("true") => Ok(true),
        Some(v) => Err(InkError::msg(format!("--{k} takes no value, got '{v}' (write the file first: ink require FILE --{k})"))),
    };
    let (imports, plain) = (flag("imports")?, flag("plain")?);
    inputs["sources"] = json!(format!("{:032x}", view.doc.sources()));
    let mut view = view;
    let wires = view.doc.wires_unasked(false);
    let whole = a.get("name").is_none();
    let unheld_wires = whole.then(|| unheld(&view.doc)).flatten();
    let mut warnings = view.doc.mass_warnings();
    if let Some(springs) = view.doc.spring_motion() {
        warnings.push(springs.warning());
    }
    let taut_wires = whole.then(|| taut(&view.doc)).flatten();
    let root = machine(&view, a);
    let expand = flag("all")?;
    let mut makes = fold::Makes::default();
    if plain
        && whole
        && let Some(root) = &root
    {
        makes.read(&view.doc, root, root);
    }
    let unsaid = root.as_ref().map_or(vec![], |root| super::wired::unsaid(&view, root));
    let stops = root.filter(|_| whole).map_or(vec![], |root| super::wired::unasked(&view, &root));
    let cases::Report { mut nodes, said, placed, unasked, parts, motors, placed_at } = cases::ask(view, a, imports, inputs, budget, pending, wiring)?;
    let open = Open::of(&nodes, parts);
    // (Of some answers only, what those wait for.)
    let waited = |ask: &ink_wiring::Ask| nodes.iter().any(|n| n.fact.notes.iter().any(|note| ask.holds_up(note)));
    let not_said: Vec<String> = unsaid.iter().filter(|ask| whole || waited(ask)).map(|ask| ask.says.clone()).chain(stops).collect();
    // What the search found stands first: its faults, then what is one unless something not said is otherwise, then what lacks a fact.
    nodes.sort_by_key(|n| match n.fact.held {
        Some(Verdict::No) if n.search => 0,
        Some(Verdict::NotSettled(Unsettled::Hangs)) => 1,
        Some(Verdict::NotAvailable(_)) if n.search => 2,
        _ => 3,
    });
    // (Of the whole search, before the rows the automatic pass was not asked for by name and found no fault in are left out.)
    let wiring = searched(&nodes);
    if budget.is_some() {
        nodes.retain(|n| !n.search || n.fact.held == Some(Verdict::No) || ink::claims::picked(a.opts.get("name").map_or(&[], Vec::as_slice), &n.asked.what));
    }
    let mut counts = serde_json::Map::new();
    for node in &nodes {
        let said = node.fact.held.map_or("no answer", verdict);
        counts.insert(said.into(), json!(counts.get(said).and_then(J::as_u64).unwrap_or(0) + 1));
    }
    let one: Vec<&str> = nodes.iter().filter(|n| n.one_value()).map(|n| n.asked.what.as_str()).collect();
    let complete = said.get("cases_not_loaded").is_none();
    let covs = || nodes.iter().filter_map(|n| n.covered.as_ref());
    let part: Vec<String> = covs().flat_map(|c| c.unrated.iter().map(|(part, _)| part.clone())).collect();
    let on: Vec<&str> = nodes.iter().filter(|n| n.covered.as_ref().is_some_and(|c| c.cov.goes_on.is_some())).map(|n| n.asked.what.as_str()).collect();
    let loads: Vec<String> = covs().flat_map(|c| c.cov.loads_left.iter().cloned()).collect();
    let unheld: Vec<String> = covs().flat_map(|c| c.cov.unheld.iter().cloned()).collect();
    let (clashes, placement_said) = placement_summary(&placed);
    let placement_complete = placed.as_ref().is_none_or(|p| match p {
        Ok(p) => !p.incomplete,
        Err(_) => !ink::stop::reached(),
    });
    let covered = complete && placement_complete && clashes == 0 && unasked.is_empty();
    let all_yes = covered && nodes.iter().all(Node::yes);
    let proven = covered && nodes.iter().all(Node::proven);
    let proofs: Vec<_> = nodes.iter().filter(|n| !n.search).collect();
    let mut out = if nodes.is_empty() && complete {
        json!({"all_yes": null, "all_proven": null, "counts": counts, "nothing_required": "nothing was asked: the file states no requirement (require forms, limit clauses, relations), or none was asked for"})
    } else {
        json!({"all_yes": all_yes, "all_proven": proven, "counts": counts})
    };
    if !nodes.is_empty() {
        out["verification_scope"] = json!("Verdicts cover only the requested requirements. For assembly collisions, check interference separately over the intended motion.");
    }
    if open.any() {
        out["open"] = open.json();
    }
    if !one.is_empty() {
        out["yes_at_one_value"] = json!(one);
    }
    let none: Vec<String> = covs().flat_map(|c| c.states_none.iter().map(|(part, _)| part.clone())).collect();
    let pulls: Vec<String> = covs().flat_map(|c| c.pull_unread.iter().map(|(part, _)| part.clone())).collect();
    let other_placements = matches!(&placed, Some(Ok(_))) && said.get("cases").is_some();
    match &placed {
        Some(Ok(p)) => {
            let at = "at the start of the motion";
            let (mut placement, mut skipped) = match &p.clashes {
                Ok(clashes) => (json!({"checked": at, "clashes": clashes, "loose": p.loose.loose}), vec![json!(PLACED_AFTER)]),
                Err(why) => (
                    json!({"checked": at, "loose": p.loose.loose, "clashes_not_checked": why}),
                    vec![json!(format!("{CLASHES_UNCHECKED} (not checked here: {why})")), json!(UNCHECKED_AFTER)],
                ),
            };
            if other_placements {
                skipped.push(json!(OTHER_PLACEMENTS));
            }
            if !p.loose.open.is_empty() {
                placement["loose_open"] = json!(p.loose.open);
            }
            out["placement"] = placement;
            out["not_checked_here"] = J::Array(skipped);
            if p.incomplete {
                out["placement"]["incomplete"] = json!(true);
            }
            if !p.contacts.is_empty() {
                out["placement"]["auto_fastener_contact_pairs"] = json!(p.contacts.len());
                out["placement"]["auto_fastener_contact"] = json!(p.contacts);
                out["placement"]["auto_fastener_contact_note"] = json!(super::fastener::NOTE);
            }
        }
        Some(Err(why)) => out["not_checked_here"] = json!([format!("{PLACEMENT} (not checked here: {why})")]),
        None if nodes.iter().any(|n| n.asked.what.starts_with("relate:")) => out["not_checked_here"] = json!([PLACEMENT]),
        None => {}
    }
    if let Some((all, why)) = &unheld_wires {
        (out["wires_unheld"], out["wires_unheld_note"]) = (all.clone(), json!(why));
        match out["not_checked_here"].as_array_mut() {
            Some(said) => said.insert(0, json!(why)),
            None => out["not_checked_here"] = json!([why]),
        }
    }
    if let Some((all, why)) = &taut_wires {
        (out["wires_taut"], out["wires_taut_note"]) = (all.clone(), json!(why));
        match out["not_checked_here"].as_array_mut() {
            Some(said) => said.insert(0, json!(why)),
            None => out["not_checked_here"] = json!([why]),
        }
    }
    // (They stand first of all: what is missed there may hurt somebody.)
    if !not_said.is_empty() {
        out["wiring_unasked"] = json!(not_said);
        let rest = out["not_checked_here"].as_array().into_iter().flatten().cloned();
        out["not_checked_here"] = not_said.iter().map(|why| json!(why)).chain(rest).collect();
    }
    if let Some(why) = &wiring {
        // (`all_yes` and `all_proven` stay false: no reader of them may take the wiring for safe.)
        let all = |met: fn(&Node) -> bool| json!(covered && !proofs.is_empty() && proofs.iter().all(|n| met(n)));
        out["all_but_wiring_yes"] = all(Node::yes);
        out["all_but_wiring_proven"] = all(Node::proven);
        out["wiring_not_proven_safe"] = json!(why);
    }
    let left: Vec<J> = wires.iter().chain(&wiring).map(|why| json!(why)).collect();
    if !left.is_empty() {
        match out["not_checked_here"].as_array_mut() {
            Some(said) => said.extend(left),
            None => out["not_checked_here"] = json!(left),
        }
    }
    for (key, those) in [
        ("parts_under_no_requirement", json!(part_why_json(&unasked))),
        ("parts_not_rated", json!(dedup(part))),
        ("parts_with_no_limit_stated", json!(dedup(none))),
        ("loads_no_rating_reads", json!(dedup(pulls))),
        ("books_do_not_balance", json!(dedup(covs().flat_map(|c| c.cov.unbalanced.iter().cloned()).collect()))),
        ("not_driven_or_held", json!(dedup(unheld))),
        ("assuming", json!(dedup(covs().flat_map(|c| c.cov.assumed.iter().cloned()).collect()))),
        ("motion_goes_on", json!(on)),
        ("loads_not_applied", json!(dedup(loads))),
    ] {
        if those.as_array().is_some_and(|a| !a.is_empty()) {
            out[key] = those;
        }
    }
    unchecked_fields(&mut out, nodes.iter().filter_map(|n| Some((n.asked.what.as_str(), n.proof.as_ref()?["not_checked"].as_str()?))));
    if !warnings.is_empty() {
        out["warnings"] = json!(warnings);
    }
    extend(&mut out, said);
    extend(&mut out, inputs.take());
    if plain {
        // (What may hurt somebody first, and then how much is open: none of what follows may read as done.)
        let line = |why: &String| format!("{why}\n");
        let mut text: String = not_said.iter().chain(&warnings).chain(&wiring).map(line).collect();
        // (A few tell themselves below as well. And each of them does where it is asked for by name.)
        let fold = whole && nodes.iter().any(fold::folded);
        let all = expand || fold || !whole || !open.many();
        let mut said = std::collections::HashSet::new();
        let first = |n: &Node| fold && (n.fact.held == Some(Verdict::NotSettled(Unsettled::Hangs)) || n.search && n.fact.held == Some(Verdict::No));
        for n in nodes.iter().filter(|n| first(n)) {
            words(&mut text, n, 0, &mut said, &placement_said, all);
        }
        if open.several() {
            text += &if fold || expand { open.summary() } else { open.words() };
        }
        if whole && !expand {
            fold::omissions(&mut text, &nodes);
        }
        if fold {
            fold::words(&mut text, &makes, &nodes, expand);
        }
        text.extend(moving_bends(&nodes).iter().chain(wires.iter()).chain(taut_wires.as_ref().map(|w| &w.1)).chain(unheld_wires.as_ref().map(|w| &w.1)).map(line));
        match &placed {
            Some(Ok(p @ Placed { clashes: Err(why), .. })) => {
                text += &format!("{CLASHES_UNCHECKED} (not checked here: {why}). ");
                let loose = p.loose();
                text += if loose.is_empty() { "PLACEMENT: none is proven more than 1 mm from all the rest at the start of the motion." } else { &loose };
                text += " ";
                text += UNCHECKED_AFTER;
            }
            Some(Ok(p @ Placed { clashes: Ok(c), incomplete: false, .. })) if c.is_empty() && p.loose().is_empty() => {
                text += &format!("PLACEMENT: {} at the start of the motion. {PLACED_CLEAR}", p.clear());
            }
            Some(Ok(p)) => {
                let clashes = p.clashes.as_deref().unwrap_or_default();
                if clashes.is_empty() {
                    text += "PLACEMENT: ";
                    if !p.incomplete {
                        text += &format!("{} at the start of the motion. ", p.clear());
                    }
                } else {
                    text += &format!("NOT COVERED: the parts are not placed as built: {}. ", clashes.join("; "));
                }
                if p.incomplete {
                    text += PLACED_UNDECIDED;
                    text += " ";
                }
                let loose = p.loose();
                if !loose.is_empty() {
                    text += &loose;
                    text += " ";
                }
                text += PLACED_AFTER;
            }
            Some(Err(why)) => text += &format!("{PLACEMENT} (not checked here: {why})"),
            None if nodes.iter().any(|n| n.asked.what.starts_with("relate:")) => text += PLACEMENT,
            None => {}
        }
        if other_placements {
            text += " ";
            text += OTHER_PLACEMENTS;
        }
        if placed.is_some() || nodes.iter().any(|n| n.asked.what.starts_with("relate:")) {
            text += "\n";
        }
        if !unasked.is_empty() {
            text += &format!(
                "NOT COVERED by any requirement: {} part{} of the design, so a yes to each requirement is no yes about the design: {}. Ask over the whole of it, \
                 (require NAME (within-ratings ROOT)), or leave a part out on purpose, (excluding PART ...)\n",
                unasked.len(),
                if unasked.len() == 1 { "" } else { "s" },
                part_why_words(&unasked)
            );
        }
        // A wiring asks a question of every wire and pin: those that found nothing are told in one line, unless they were asked for by name.
        let none = [(Unsettled::NoFault, "no fault found"), (Unsettled::Undecided, "no fault found in the states that were looked at, and there are more")];
        let quiet = |n: &Node, how: &Unsettled| n.search && n.asked.what.starts_with("wiring:") && n.fact.held == Some(Verdict::NotSettled(*how)) && whole && !expand;
        let told = |n: &Node| first(n) || fold && !expand && fold::folded(n) || n.covered.is_none() && matches!(n.fact.held, Some(Verdict::NotAvailable(_))) && n.search && !all;
        nodes.iter().filter(|n| !told(n) && !none.iter().any(|(how, _)| quiet(n, how))).for_each(|n| words(&mut text, n, 0, &mut said, &placement_said, all));
        for (how, says) in none {
            let mut of: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
            nodes.iter().filter(|n| quiet(n, &how)).for_each(|n| *of.entry(n.asked.what.split('/').next().unwrap_or_default()).or_default() += 1);
            if !of.is_empty() {
                let of = of.iter().map(|(what, count)| format!("{what} ({count})")).collect::<Vec<_>>().join(", ");
                text += &format!("not settled, {says}: {of}. Without --plain each is listed, and `--name wiring:current/...` tells one: what was looked at, and what was not\n");
            }
        }
        if let Some(reason) = out["reason"].as_str() {
            text += &format!("{reason}\n");
        }
        out["plain"] = json!(text);
    }
    let rows = nodes.iter().map(|n| n.report_row(&placement_said));
    out["requirements"] = J::Array(Records::new(a).picked(rows.collect(), &["name"], &[])?);
    if a.opts.contains_key("motors") {
        out["motors"] = motors.iter().map(|n| row(n, "")).collect();
        out["motors_at"] = J::Array(placed_at);
    }
    Ok(out)
}
