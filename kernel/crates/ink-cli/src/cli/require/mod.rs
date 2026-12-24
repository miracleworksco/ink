use crate::*;
use ink_claims::{About, Claims, Covers, Design, Fact, Says, Strength, Term, Tool, Verdict, about, over};
use std::cell::RefCell;

mod answer;
mod cases;
mod placement;
mod say;
#[cfg(test)]
mod tests;

use answer::{answer, proven};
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
}

#[derive(Default)]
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

#[derive(Default)]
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
}

impl Node {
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

enum Kind {
    Ordered,
    Ratings,
    Used,
}

enum Under {
    Number(f64, String),
    Fact(Node),
}

struct Asking<'a> {
    design: &'a Design,
    tools: &'a [&'a dyn Tool],
    slot: usize,
    motion: Option<&'a dyn Solvers>,
}

const PLACED_CLEAR: &str = "None is proven more than 1 mm from all the rest. Not checked here: the rest of the motion (`ink interfere FILE` proves it), and what holds \
    each part where it touches (`ink render FILE --out look.png` shows it)";
const PLACED_AFTER: &str = "Not checked here: the rest of the motion (`ink interfere FILE`), and what holds each part where it touches (`ink render FILE --out look.png`)";
const CLASHES_UNCHECKED: &str = "CLASHES NOT CHECKED: parts may pass through each other or miss the face they mount on (gear teeth at their phase too) and every number \
    below stand. `ink interfere FILE` proves the parts clear of each other over the motion";
const UNCHECKED_AFTER: &str = "Not checked here: what holds each part where it touches (`ink render FILE --out look.png`)";
const PLACED_UNDECIDED: &str = "Some parts or pairs are undecided at the start of the motion.";
const OTHER_PLACEMENTS: &str = "The placement check covers only the given inputs.";

const PLACEMENT: &str = "PLACEMENT NOT CHECKED: a requirement answers for the parts as they are joined in the file, not for where they sit. Parts may pass through \
    each other, hang in mid-air or miss the face they mount on (gear teeth at their phase too) and every number below stand. `ink interfere FILE` proves the parts clear of \
    each other over the motion; `ink render FILE --out look.png` shows them";

pub(crate) fn cmd_require(view: Session, a: &Args, inputs: &mut J) -> Result<J, InkError> {
    let flag = |k: &str| match a.get(k) {
        None => Ok(false),
        Some("true") => Ok(true),
        Some(v) => Err(InkError::msg(format!("--{k} takes no value, got '{v}' (write the file first: ink require FILE --{k})"))),
    };
    let (imports, plain) = (flag("imports")?, flag("plain")?);
    inputs["sources"] = json!(format!("{:032x}", view.doc.sources()));
    let cases::Report { nodes, said, placed, unasked } = cases::ask(view, a, imports, inputs)?;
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
    let clashes = placed.as_ref().and_then(|p| p.as_ref().ok()).and_then(|p| p.clashes.as_ref().ok()).map_or(0, Vec::len);
    let placement_said = match &placed {
        Some(Ok(Placed { clashes: Err(_), .. })) => format!("clashes not checked (over {})", placement::PLACEMENT_PARTS),
        Some(Ok(p)) if clashes == 0 && p.incomplete => "placement undecided at the start pose".to_string(),
        Some(Ok(p)) if clashes == 0 && p.contacts.is_empty() => "no clash at the start pose".to_string(),
        Some(Ok(p)) if clashes == 0 => format!("{} at the start pose", p.clear()),
        Some(Ok(_)) => format!("{clashes} clash{} in how the parts are placed", if clashes == 1 { "" } else { "es" }),
        _ => "placement not checked".to_string(),
    };
    let placement_complete = placed.as_ref().is_none_or(|p| match p {
        Ok(p) => !p.incomplete,
        Err(_) => !ink::stop::reached(),
    });
    let covered = complete && placement_complete && clashes == 0 && unasked.is_empty();
    let all_yes = covered && nodes.iter().all(Node::yes);
    let proven = covered && nodes.iter().all(Node::proven);
    let mut out = if nodes.is_empty() && complete {
        json!({"all_yes": null, "all_proven": null, "counts": counts, "nothing_required": "nothing was asked: the file states no requirement (require forms, limit clauses, relations), or none was asked for"})
    } else {
        json!({"all_yes": all_yes, "all_proven": proven, "counts": counts})
    };
    if !nodes.is_empty() {
        out["verification_scope"] = json!("Verdicts cover only the requested requirements. For assembly collisions, check interference separately over the intended motion.");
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
            let (placement, mut skipped) = match &p.clashes {
                Ok(clashes) => (json!({"checked": at, "clashes": clashes, "loose": p.loose}), vec![json!(PLACED_AFTER)]),
                Err(why) => (
                    json!({"checked": at, "loose": p.loose, "clashes_not_checked": why}),
                    vec![json!(format!("{CLASHES_UNCHECKED} (not checked here: {why})")), json!(UNCHECKED_AFTER)],
                ),
            };
            if other_placements {
                skipped.push(json!(OTHER_PLACEMENTS));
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
    extend(&mut out, said);
    extend(&mut out, inputs.take());
    if plain {
        let mut text = String::new();
        match &placed {
            Some(Ok(p @ Placed { clashes: Err(why), .. })) => {
                text += &format!("{CLASHES_UNCHECKED} (not checked here: {why}). ");
                text += &if p.loose.is_empty() { "PLACEMENT: none is proven more than 1 mm from all the rest at the start of the motion.".into() } else { p.loose() };
                text += " ";
                text += UNCHECKED_AFTER;
            }
            Some(Ok(p @ Placed { clashes: Ok(c), loose, incomplete: false, .. })) if c.is_empty() && loose.is_empty() => {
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
                if !p.loose.is_empty() {
                    text += &p.loose();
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
        let mut said = std::collections::HashSet::new();
        nodes.iter().for_each(|n| words(&mut text, n, 0, &mut said, &placement_said));
        out["plain"] = json!(text);
    }
    let rows = nodes.iter().map(|n| {
        let mut result = row(n, &placement_said);
        result["proven"] = json!(n.proven());
        result
    });
    out["requirements"] = J::Array(Records::new(a).picked(rows.collect(), &["name"], &[])?);
    Ok(out)
}
