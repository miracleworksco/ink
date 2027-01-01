//! Where the claims core meets `.ink`: a design's `require`s, `fact`s and its parts' ratings.
//!
//! A part carries ratings in its body's `ratings` attribute, an object by name:
//!
//! ```json
//! { "side-load": { "ordered": [{ "read": "radial-load", "on": "shaft" }, { "number": 100, "unit": "N" }],
//!                  "from": "gearbox table" } }
//! ```
//!
//! `reject-above` replaces `ordered` for a reference figure that can reject an overload but cannot
//! justify working at or below it. Older readers require `ordered` and therefore stop on this form.
//! A named `working-limit` on the same demand can settle that question. Both forms take a read
//! and an upper limit, optionally preceded by a numeric lower limit. A working limit must be a
//! number (literal or record). A reference can also be a limit the part derives under a guard.
//! A `factored` order is demand <= demand times min-safety-factor <= capacity. The part
//! derives the middle term for older readers. We compute the product from the inputs ourselves.
//! Each `ordered` term is at most the next. A term is a number with its unit (or `{"record": [KEY, ...]}`
//! into the body's `spec`), a fact to read (`on` a frame), or a table read at a fact:
//! `{ "table": { "x": "rpm", "y": "N*m", "points": [[x, y], ...] }, "at": { "read": "speed", "on": "shaft" } }`
//! with `"line": true` (the maker's lines between points), `"drawn": E` (points read off a drawn curve to
//! within E of y; with neither, adjacent measurements bound the value between them), or `"below": "first"` / `"below": "none: WHY"` (before the first point).
//! `"sizes": true` reads every fact unsigned. Numbers are handed on in ink's unit of their quantity.

mod asserts;
mod derived;
mod gear;
mod motor;
pub use motor::Limits;
pub mod duty;
mod unasked;
pub use asserts::fact;
pub use derived::Derived;
pub use unasked::unasked;

use ink_claims::{About, Design, Fact, Rule, Says, Term, Unavailable, Verdict, about};
use ink_formula::{Formula, Table};
use ink_lang::view::ModelView;
use ink_lang::{Doc, InkError, Value, command, units};
use serde_json::Value as Json;

pub fn load(registry: &'static ink_lang::Registry, args: &command::Args) -> Result<ModelView, InkError> {
    let file = args.file.as_ref().ok_or_else(|| InkError::msg("no file"))?;
    let given = command::param_args(args)?.values;
    let mut view = ModelView::load_for_claims(registry, std::path::Path::new(file), &given, 0.0)?;
    let scope = command::claim_scope(&view, args)?;
    view.set_claim_scope(&scope)?;
    Ok(view)
}

pub fn design(view: &mut ModelView) -> Result<(Design, Limits), String> {
    let mut unreadable = vec![];
    let checked = for_proof(view, &mut unreadable)?;
    match unreadable.into_iter().next() {
        Some((_, why)) => Err(why),
        None => Ok(checked),
    }
}

/// Keep bad entries separate. They cannot supply or shadow facts read by a valid rule.
pub fn for_proof(view: &mut ModelView, unreadable: &mut Vec<(About, String)>) -> Result<(Design, Limits), String> {
    let (mut facts, mut rules, mut formulas, mut worked, mut least) = (vec![], vec![], vec![], vec![], vec![]);
    let mut motors = vec![];
    let mut engagement = std::collections::HashMap::new();
    let mut four_way = std::collections::HashSet::new();
    let mut tops: Vec<String> = vec![];
    for require in view.doc.requires.clone() {
        let Some(within) = &require.within else { continue };
        let says = if require.excluding.is_empty() { Says::Within(within.clone()) } else { Says::WithinBut(within.clone(), require.excluding.clone()) };
        rules.push(Rule { about: about(&require.name, ""), says, from: format!("{}:{}", require.file, require.line) });
        let items = view.doc.items(within)?;
        let first = rules.len();
        ratings(&items, &mut rules, &mut formulas, &mut worked, &mut least, &mut motors, unreadable)?;
        gear::guard(view, &items, &mut rules[first..], &mut engagement);
        for item in &items {
            let Some((_, Value::Vec(derives))) = item.attrs.iter().find(|(name, _)| name == "derives") else { continue };
            if derives.iter().filter_map(Doc::derived_reads).any(|(_, inputs)| inputs.iter().any(|input| input == "four-way-load")) {
                four_way.insert(item.label.clone());
            }
        }
        let top = within.split('/').next().unwrap().to_string();
        if !tops.contains(&top) {
            stated(view, &top, &top, &mut facts);
            tops.push(top);
        }
    }
    // A four-way guide takes a signed radial component by hand. Put it beside
    // the sum of transverse components, never the smaller reaction magnitude.
    // Keep its band and source so Claims weighs it like any other stated load.
    for i in 0..facts.len() {
        let said = &facts[i];
        if !four_way.contains(&said.about.on) {
            continue;
        }
        if said.about.what == "four-way-load" {
            return Err(format!("{} ({}): the model measures this in the guide's load frame. State radial-load and lateral-load instead", said.about, said.from));
        }
        if said.about.what == "radial-load" {
            let mut load = said.clone();
            load.about.what = "four-way-load".into();
            load.notes.push("the radial-load stated for this four-way guide, before adding lateral-load".into());
            facts.push(load);
        }
    }
    if let Some(fact) = facts.iter().find(|f| worked.contains(&f.about)) {
        return Err(format!("{} ({}): the part works this out from other facts (its derives); a design does not state it", fact.about, fact.from));
    }
    if let Some((fact, of)) = facts.iter().find_map(|f| Some((f, duty::READS.iter().find(|(what, _)| *what == f.about.what)?.1))) {
        return Err(format!(
            "{} ({}): '{}' is worked out over the motion from '{of}' at each moment; a design does not state it. State what it is the duty of, (fact {of} ...), which is held beside the model's",
            fact.about, fact.from, fact.about.what
        ));
    }
    for fact in facts.iter_mut() {
        let Some((_, low, unit)) = least.iter().find(|(about, ..)| *about == fact.about) else { continue };
        let said = fact.band.map_or(fact.value, |(low, _)| Some(low));
        if fact.unit == *unit && said.is_some_and(|x| x < *low) {
            fact.notes.push(format!(
                "it is stated as {} {unit}, and what reads it takes it to be at least {low} {unit}: a requirement of this kind is a size (a slip of sign?)",
                said.unwrap_or_default()
            ));
            (fact.held, fact.value, fact.band) = (Some(Verdict::NotAvailable(Unavailable::Outside)), None, None);
        }
    }
    if let Some(rule) = rules.iter().find(|r| facts.iter().any(|f| f.about == r.about)) {
        return Err(format!("{}: a rating and a fact stated there have this one name; the rating would not be checked. Rename one", rule.about));
    }
    for rule in &rules {
        let (Says::Ordered(terms) | Says::Factored(terms) | Says::WorkingLimit(terms) | Says::RejectAbove(terms)) = &rule.says else { continue };
        let read: Vec<&About> = terms.iter().filter_map(|t| if let Term::Read(a) | Term::Size(a) = t { Some(a) } else { None }).collect();
        let numbers = terms.iter().filter_map(|t| if let Term::Number(_, unit) = t { Some(unit.clone()) } else { None });
        let units: Vec<String> = numbers.chain(facts.iter().filter(|f| read.contains(&&f.about)).map(|f| f.unit.clone())).collect();
        if ["Hz", "deg/s"].iter().all(|u| units.iter().any(|unit| unit == u)) {
            for fact in facts.iter_mut().filter(|f| read.contains(&&f.about) && ["Hz", "deg/s"].contains(&f.unit.as_str())) {
                fact.notes.push(if fact.unit == "Hz" { units::FREQUENCY_AS_RATE } else { units::RATE_AS_FREQUENCY }.to_string());
            }
        }
    }
    for formula in &formulas {
        for fact in facts.iter_mut().filter(|f| f.about == formula.at) {
            let hint = match [fact.unit.as_str(), formula.table.x.as_str()] {
                ["Hz", "deg/s"] => units::FREQUENCY_AS_RATE,
                ["deg/s", "Hz"] => units::RATE_AS_FREQUENCY,
                _ => continue,
            };
            if !fact.notes.iter().any(|n| n == hint) {
                fact.notes.push(hint.to_string());
            }
        }
    }
    Ok((Design { facts, rules }, Limits::new(formulas, motors, engagement)))
}

pub fn design_states(doc: &mut Doc, target: &str) -> Vec<(About, String)> {
    let mut out = vec![];
    for item in doc.items(target).unwrap_or_default() {
        let Some((_, Value::Data(data))) = item.attrs.iter().find(|(name, _)| name == "ratings") else { continue };
        for rating in data.value().as_object().into_iter().flat_map(|by_name| by_name.values()) {
            for term in FORMS.iter().find_map(|key| rating[*key].as_array()).into_iter().flatten() {
                if let (Some(what), Some(_), Some(unit)) = (term["read"].as_str(), term.get("least"), term["unit"].as_str()) {
                    let on = term["on"].as_str().map_or(item.label.clone(), |frame| format!("{} {frame}", item.label));
                    out.push((about(what, &on), unit.to_string()));
                }
            }
        }
    }
    out
}

pub fn takes(doc: &mut Doc, target: &str) -> Result<Vec<About>, String> {
    reads(doc, target, &mut vec![])
}

fn reads(doc: &mut Doc, target: &str, unreadable: &mut Vec<(About, String)>) -> Result<Vec<About>, String> {
    let (mut rules, mut formulas, mut worked) = (vec![], vec![], vec![]);
    let items = doc.items(target)?;
    ratings(&items, &mut rules, &mut formulas, &mut worked, &mut vec![], &mut vec![], unreadable)?;
    let mut read = vec![];
    for rule in rules {
        let (Says::Ordered(terms) | Says::Factored(terms) | Says::WorkingLimit(terms) | Says::RejectAbove(terms)) = rule.says else { continue };
        read.extend(terms.into_iter().filter_map(|t| if let Term::Read(a) | Term::Size(a) = t { Some(a) } else { None }));
    }
    let mut known: std::collections::HashSet<_> = worked.into_iter().collect();
    for formula in formulas {
        known.insert(formula.about);
        read.push(formula.at);
    }
    for item in items {
        let Some((_, Value::Vec(derives))) = item.attrs.iter().find(|(name, _)| name == "derives") else { continue };
        for (_, reads) in derives.iter().filter_map(Doc::derived_reads) {
            read.extend(reads.iter().filter_map(|name| duty::READS.iter().find(|(what, _)| what == name)).map(|(_, of)| about(of, &item.label)));
            read.extend(reads.iter().map(|name| about(if name == "four-way-load" { "radial-load" } else { name }, &item.label)));
        }
    }
    read.retain(|a| known.insert(a.clone()));
    Ok(read)
}

pub fn stated_and_taken(view: &mut ModelView) -> Result<(Design, Vec<About>), String> {
    let doc = &view.doc;
    let own: Vec<&ink_lang::Assembly> = doc.assemblies.iter().filter(|a| doc.is_own_file(&a.file) && !a.instances.is_empty()).collect();
    let placed = |name: &str| own.iter().any(|a| a.instances.iter().any(|i| i.child == name || doc.assembly(&i.child).and_then(|c| c.of.as_deref()) == Some(name)));
    let tops: Vec<String> = match own.iter().find(|a| a.name == "root") {
        Some(root) => vec![root.name.clone()],
        None => own.iter().filter(|a| !placed(&a.name)).map(|a| a.name.clone()).collect(),
    };
    let (mut facts, mut taken) = (vec![], vec![]);
    let mut unreadable = vec![];
    for top in &tops {
        stated(view, top, top, &mut facts);
        taken.extend(reads(&mut view.doc, top, &mut unreadable)?);
    }
    if let Some((_, why)) = unreadable.into_iter().next() {
        return Err(why);
    }
    Ok((Design { facts, rules: vec![] }, taken))
}

pub struct Unheard {
    pub unread: Vec<(String, String)>,
    pub left_out: Vec<(String, String)>,
    pub unreadable: Vec<String>,
}

/// Written facts no requested rating reads, deliberate exclusions, and ratings we could not read.
pub fn unheard(view: &mut ModelView, targets: &[String]) -> Result<Unheard, String> {
    let (mut facts, mut asked, mut could) = (vec![], vec![], vec![]);
    let mut unreadable = vec![];
    for within in view.doc.requires.iter().filter_map(|r| r.within.clone()).collect::<Vec<_>>() {
        asked.extend(takes(&mut view.doc, &within)?);
    }
    for target in targets {
        stated(view, target, target, &mut facts);
        could.extend(reads(&mut view.doc, target, &mut unreadable)?);
    }
    // Left out only where no requirement asks it: one may leave a part out and another ask it.
    let under = |on: &str, part: &str| on == part || on.strip_prefix(part).is_some_and(|rest| rest.starts_with(['/', ' ']));
    let over = |f: &Fact| {
        view.doc
            .requires
            .iter()
            .filter(|r| r.within.as_ref().is_some_and(|w| under(&f.about.on, w)))
            .map(|r| r.excluding.iter().any(|part| under(&f.about.on, part)))
            .collect::<Vec<_>>()
    };
    let on_left = |f: &Fact| {
        let out = over(f);
        !out.is_empty() && !out.contains(&false)
    };
    let (chosen, facts): (Vec<Fact>, Vec<Fact>) = facts.into_iter().partition(on_left);
    let design = Design { facts, rules: vec![] };
    let mut out: Vec<(String, String)> =
        unread(&design, &could).into_iter().filter(|(f, _)| !asked.contains(&f.about)).map(|(f, takes)| (f.about.on.clone(), unread_said(f, &takes))).collect();
    // Those a rating there would read: one sentence a place.
    for (on, facts) in by_place(design.facts.iter().filter(|f| could.contains(&f.about) && !asked.contains(&f.about))) {
        let top = on.split(['/', ' ']).next().unwrap_or_default();
        out.push((
            on.to_string(),
            format!("{} stated on {on} ({}): its ratings read them and no requirement asks: (require ratings (within-ratings {top}))", names(&facts), facts[0].from),
        ));
    }
    let left_out = by_place(chosen.iter()).into_iter().map(|(on, facts)| (on.to_string(), names(&facts))).collect();
    Ok(Unheard { unread: out, left_out, unreadable: unreadable.into_iter().map(|(_, why)| why).collect() })
}

fn by_place<'a>(facts: impl Iterator<Item = &'a Fact>) -> Vec<(&'a str, Vec<&'a Fact>)> {
    let mut out: Vec<(&str, Vec<&Fact>)> = vec![];
    for fact in facts {
        match out.iter_mut().find(|(on, _)| *on == fact.about.on) {
            Some((_, facts)) => facts.push(fact),
            None => out.push((&fact.about.on, vec![fact])),
        }
    }
    out
}

fn names(facts: &[&Fact]) -> String {
    facts.iter().map(|f| format!("'{}'", f.about.what)).collect::<Vec<_>>().join(", ")
}

pub fn unread_said(fact: &Fact, names: &[String]) -> String {
    let taken = if names.is_empty() { "that place takes no fact".to_string() } else { format!("that place takes: {}", names.join(", ")) };
    format!("the fact '{}' stated on {} ({}) is read by nothing: no rating or formula there takes that name; {taken}", fact.about.what, fact.about.on, fact.from)
}

pub fn unread<'d>(design: &'d Design, takes: &[About]) -> Vec<(&'d Fact, Vec<String>)> {
    let part = |on: &str| on.split(' ').next().unwrap_or_default().to_string();
    let mut out = vec![];
    for fact in design.facts.iter().filter(|f| !takes.contains(&f.about)) {
        let mut names: Vec<String> = takes.iter().filter(|t| t.on == fact.about.on).map(|t| t.what.clone()).collect();
        if names.is_empty() {
            let here = part(&fact.about.on);
            names = takes.iter().filter(|t| part(&t.on) == here).map(|t| t.on.split_once(' ').map_or(t.what.clone(), |(_, frame)| format!("{} on {frame}", t.what))).collect();
        }
        out.push((fact, names));
    }
    out
}

fn stated(view: &ModelView, assembly: &str, path: &str, facts: &mut Vec<Fact>) {
    let doc = &view.doc;
    let Some(placed) = doc.assembly(assembly) else { return };
    for instance in &placed.instances {
        let path = format!("{path}/{}", instance.name);
        for fact in &instance.facts {
            let (mut part, mut path) = (&instance.child, path.clone());
            for under in &fact.under {
                part = &doc.assembly(part).and_then(|a| a.instances.iter().find(|i| i.name == *under)).expect("checked at load").child;
                path = format!("{path}/{under}");
            }
            let place = match &fact.frame {
                Some(frame) => frame_place(doc, part, &path, frame),
                None => path,
            };
            let about = about(&fact.what, &place);
            let no_unit = fact.unit.is_none().then(|| {
                "ink has no unit for this value: it is a bare number, or no quantity ink names (also with its angles taken in radians), or a root or function dropped its unit"
                    .to_string()
            });
            let from = format!("{}:{}", fact.file, fact.line);
            let guess = estimated(&view.inexact(&[fact.value], &view.certified()));
            let strength = guess.is_some().then_some(ink_claims::Strength::Estimated);
            facts.push(match view.stated(fact) {
                Ok((value, band)) => Fact { band, strength, notes: no_unit.into_iter().chain(guess).collect(), ..Fact::stated(about, value, fact.unit.unwrap_or(""), &from) },
                Err(why) => Fact { about, from, held: Some(Verdict::NotAvailable(Unavailable::Outside)), notes: vec![format!("its value is no number: {why}")], ..Fact::default() },
            });
        }
        stated(view, &instance.child, &path, facts);
    }
}

/// What an answer that reads an estimate says of it.
pub fn estimated(read: &ink_lang::Inexact) -> Option<String> {
    (!read.estimated.is_empty()).then(|| format!("it is an estimate: {}", read.estimated.join("; ")))
}

fn frame_place(doc: &Doc, child: &str, path: &str, frame: &str) -> String {
    let (mut child, mut path, mut frame) = (child, path.to_string(), frame);
    while let Some((_, of, Some(its), _)) = doc.assembly(child).and_then(|a| a.frame_on.iter().find(|(name, ..)| name == frame)) {
        for instance in of[0].split('/') {
            let Some(next) = doc.assembly(child).and_then(|a| a.instances.iter().find(|i| i.name == instance)) else { return format!("{path} {frame}") };
            (child, path) = (&next.child, format!("{path}/{instance}"));
        }
        let frames = doc.body(child).map(|b| &b.frames).or(doc.assembly(child).map(|a| &a.frames)).expect("an instance's child");
        frame = &frames[*its as usize].0;
    }
    format!("{path} {frame}")
}

fn base(x: f64, unit: &str) -> Result<(f64, &'static str), String> {
    let known = units::unit(unit).ok_or_else(|| format!("'{unit}' is no unit of ink's"))?;
    let value = units::from(x, known);
    if !value.is_finite() {
        return Err(format!("{x} {unit} is no number in ink's unit ({})", known.quantity.unit()));
    }
    Ok((value, known.quantity.unit()))
}

const FORMS: [&str; 3] = ["ordered", "reject-above", "working-limit"];

fn ratings(
    items: &[ink_lang::Item],
    rules: &mut Vec<Rule>,
    formulas: &mut Vec<Formula>,
    works: &mut Vec<About>,
    least: &mut Vec<(About, f64, String)>,
    motors: &mut Vec<motor::Limit>,
    unreadable: &mut Vec<(About, String)>,
) -> Result<(), String> {
    for item in items {
        let worked = item.attrs.iter().find(|(name, _)| name == "derives").map(|(_, derives)| Value::strings_first(derives)).unwrap_or_default();
        works.extend(worked.iter().map(|name| about(name, &item.label)));
        let Some((_, carried)) = item.attrs.iter().find(|(name, _)| name == "ratings") else { continue };
        let Value::Data(data) = carried else {
            unreadable.push((about("ratings", &item.label), format!("{}: its ratings are not data", item.label)));
            continue;
        };
        let Some(by_name) = data.value().as_object() else {
            unreadable.push((about("ratings", &item.label), format!("{}: its ratings are not an object by name", item.label)));
            continue;
        };
        let record = item.attrs.iter().find(|(name, _)| name == "spec").and_then(|(_, spec)| if let Value::Data(spec) = spec { Some(spec.value()) } else { None });
        let read = |name: &str, rating: &Json, formulas: &mut Vec<Formula>, least: &mut Vec<(About, f64, String)>| {
            if worked.iter().any(|w| w == name) {
                return Err(format!("{}: '{name}' is a rating and a fact the part works out (its derives). Rename one", item.label));
            }
            let bad = |what: &str| format!("{}: rating '{name}': {what}", item.label);
            let from = rating["from"].as_str().ok_or_else(|| bad("no `from`"))?;
            let size = rating["sizes"] == true;
            let place = |term: &Json| -> Result<About, String> {
                let what = term["read"].as_str().ok_or_else(|| bad("a term is a number with its unit, a read, or a table at a read"))?;
                Ok(about(what, &term["on"].as_str().map_or(item.label.clone(), |frame| format!("{} {frame}", item.label))))
            };
            let held = |named| -> Result<&Json, String> {
                let Some(path) = Json::get(named, "record").and_then(Json::as_array) else { return Ok(named) };
                let record = record.ok_or_else(|| bad("it reads its record, and its body carries none: (attr spec RECORD)"))?;
                let found = path.iter().try_fold(record, |at, key| match key {
                    Json::String(k) => at.get(k),
                    _ => at.get(key.as_u64()? as usize),
                });
                let said = || path.iter().map(|k| k.as_str().map_or_else(|| k.to_string(), String::from)).collect::<Vec<_>>().join(" ");
                found.ok_or_else(|| bad(&format!("its record has no {}", said())))
            };
            let (mut terms, mut tables) = (vec![], 0);
            let mut forms = FORMS.into_iter().filter_map(|k| rating.get(k).map(|v| (k, v)));
            let Some((kind, form)) = forms.next() else { return Err(bad("no `ordered`, `reject-above` or `working-limit`")) };
            if forms.next().is_some() {
                return Err(bad("give only one of `ordered`, `reject-above` and `working-limit`"));
            }
            for term in form.as_array().ok_or_else(|| bad("expected a list of terms"))? {
                if let (Some(_), Some(low)) = (term.get("read"), term.get("least")) {
                    let (Some(low), Some(unit)) = (low.as_f64(), term["unit"].as_str()) else { return Err(bad("`least` is a number, with its `unit`")) };
                    let (low, unit) = base(low, unit).map_err(|why| bad(&why))?;
                    least.push((place(term)?, low, unit.into()));
                }
                terms.push(if let (Some(n), Some(unit)) = (held(&term["number"])?.as_f64(), term["unit"].as_str()) {
                    let (n, unit) = base(n, unit).map_err(|why| bad(&why))?;
                    Term::Number(n, unit.into())
                } else if let Some(table) = term.get("table") {
                    let points = held(&table["points"])?.as_array().ok_or_else(|| bad("a table has points"))?;
                    let mut read = Vec::with_capacity(points.len());
                    for p in points {
                        let (Some(x), Some(y)) = (held(&p[0])?.as_f64(), held(&p[1])?.as_f64()) else { return Err(bad("a point is [x, y]")) };
                        read.push((x, y));
                    }
                    let (Some(x), Some(y)) = (table["x"].as_str(), table["y"].as_str()) else { return Err(bad("a table names its x and y units")) };
                    let (xu, yu) = (base(0.0, x).map_err(|why| bad(&why))?.1, base(0.0, y).map_err(|why| bad(&why))?.1);
                    let points = read.iter().map(|p| Ok((base(p.0, x)?.0, base(p.1, y)?.0))).collect::<Result<_, String>>().map_err(|why| bad(&why))?;
                    tables += 1;
                    let limit = about(&format!("{name}'s limit"), &format!("{} /{tables}", item.label));
                    let below = match table["below"].as_str() {
                        Some("first") => Ok(()),
                        Some(why) => Err(why.strip_prefix("none: ").unwrap_or(why).to_string()),
                        None => Err(String::new()),
                    };
                    let drawn = match held(&table["drawn"])?.as_f64() {
                        Some(e) if e >= 0.0 => Some(base(e, y).map_err(|why| bad(&why))?.0),
                        Some(_) => return Err(bad("a drawn curve's reading error is not negative")),
                        None if table.get("drawn").is_some() => return Err(bad("`drawn` is the reading error of a drawn curve's points, a number in the table's y unit")),
                        None => None,
                    };
                    let table = Table { x: xu.into(), y: yu.into(), points, line: table["line"] == true, drawn, below };
                    formulas.push(Formula { about: limit.clone(), table, at: place(&term["at"])?, size, from: from.into() });
                    Term::Read(limit)
                } else if size {
                    Term::Size(place(term)?)
                } else {
                    Term::Read(place(term)?)
                });
            }
            let says = if rating["factored"] == true {
                if kind != "ordered" || !matches!(&terms[..], [Term::Read(_), Term::Read(a), Term::Read(_)] if a.on == item.label && worked.contains(&a.what)) {
                    return Err(bad("a factored order needs a load, its derived factored load and a capacity"));
                }
                terms.remove(1);
                terms.push(Term::Read(about("min-safety-factor", &item.label)));
                Says::Factored(terms)
            } else if kind == "ordered" {
                Says::Ordered(terms)
            } else {
                let limit = match terms.as_slice() {
                    [Term::Read(_) | Term::Size(_), limit] | [Term::Number(..), Term::Read(_) | Term::Size(_), limit] if tables == 0 => limit,
                    _ => return Err(bad(&format!("`{kind}` needs a demand and a limit, optionally preceded by a lower bound"))),
                };
                let derived = matches!(limit, Term::Read(a) | Term::Size(a) if a.on == item.label && worked.contains(&a.what));
                if !(matches!(limit, Term::Number(..)) || kind == "reject-above" && derived) {
                    return Err(bad(&format!("`{kind}` needs a limit from the part, not a design input")));
                }
                if from.trim().is_empty() {
                    return Err(bad("name the source of the limit in `from`"));
                }
                if kind == "working-limit" { Says::WorkingLimit(terms) } else { Says::RejectAbove(terms) }
            };
            let mut rule = Rule { about: about(name, &item.label), says, from: from.into() };
            let limit = record.and_then(|spec| motor::limit(&mut rule, spec, form));
            Ok((rule, limit))
        };
        let (mut stalls, mut sustained) = (vec![], vec![]);
        for (name, rating) in by_name {
            let about = about(name, &item.label);
            if rules.iter().any(|r| r.about == about) || unreadable.iter().any(|(a, _)| *a == about) {
                continue;
            }
            let (tables, bounds) = (formulas.len(), least.len());
            match read(name, rating, formulas, least) {
                Ok((rule, limit)) => {
                    if let Some(limit) = limit {
                        works.push(limit.about.clone());
                        motors.push(limit);
                    }
                    match FORMS.iter().find_map(|k| rating.get(*k)).and_then(|form| motor::torque(form, &item.label)) {
                        Some(motor::Torque::Stall(asked)) => stalls.push((rules.len(), asked)),
                        Some(motor::Torque::Sustained(kept_up)) => sustained.push(kept_up),
                        None => {}
                    }
                    rules.push(rule);
                }
                Err(why) => {
                    // A bad term can follow a table or a lower bound. Neither may affect another rating.
                    formulas.truncate(tables);
                    least.truncate(bounds);
                    unreadable.push((about, why));
                }
            }
        }
        // Under its stall torque a motor may still overheat. That is a yes only beside a check, of the same shaft, against a
        // torque its maker says it can keep up. What its record holds and nothing here checks does not count.
        for (at, asked) in stalls {
            if !sustained.iter().any(|kept_up| motor::covers(kept_up, &asked))
                && let Says::Ordered(terms) | Says::WorkingLimit(terms) = &mut rules[at].says
            {
                rules[at].says = Says::RejectAbove(std::mem::take(terms));
            }
        }
    }
    Ok(())
}
