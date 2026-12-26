//! What has no answer, told by its causes: a figure that nobody states is asked for once, of the kind of part it is missing from, with what waits for it.
//! Each answer stays in its own row.
use super::*;
use ink_claims::{Lack, Unavailable, Whose};
use std::collections::BTreeMap;

/// So few open answers are each told whole.
const FEW: usize = 10;
/// So many questions are told in words, and so many of the answers that wait for one.
const QUESTIONS: usize = 20;
const NAMES: usize = 8;
/// So many faults that hang on something not said are told before the questions.
const HANGS: usize = 5;

/// What stands at a path: what is alike of all that are made the same, and its record's name.
#[derive(Clone)]
pub(super) struct Part {
    pub model: String,
    pub name: Option<String>,
}

/// What stands at each path. (One that stands in a part with a record of its own is said by that.)
pub(super) fn parts(doc: &ink::lang::Doc, def: &str, path: &str, out: &mut HashMap<String, Part>) {
    let (body, whole) = (doc.body(def), doc.assembly(def));
    let own = body.and_then(|b| b.attrs.iter().find_map(|(k, v)| if let Value::Data(d) = v { (k == "spec").then(|| d.value()) } else { None }));
    let record = own.or_else(|| doc.record_of(body.map(|b| b.scope()).or_else(|| whole.map(|a| a.scope()))?));
    let name = record.and_then(|r| r["name"].as_str().map(str::to_string));
    let short = name.as_ref().map(|name| name.split(", ").next().unwrap_or(name).to_string());
    out.insert(path.to_string(), Part { model: name.unwrap_or_else(|| def.to_string()), name: short });
    for i in whole.into_iter().flat_map(|a| &a.instances) {
        parts(doc, &i.child, &format!("{path}/{}", i.name), out);
    }
}

/// An answer that is open: its name, and what it lacks, or else why it is open.
struct Waits {
    name: String,
    lacks: Vec<Lack>,
    /// What is to be asked for it now, and of what it lacks, what is only asked once that is known.
    asks: Vec<Lack>,
    later: Vec<Lack>,
    why: String,
}

/// What a figure is grouped by: the part, where it is of a frame of one, and the very pins of a wiring's.
fn stands_at(l: &Lack) -> &str {
    if l.figure.contains("{}") { &l.of } else { l.of.split(' ').next().unwrap_or(&l.of) }
}

/// A figure, and which of those by its name it is, where one thing has several: a switch's two mounting holes.
fn called(l: &Lack) -> String {
    match l.of.split_once(' ') {
        Some((_, which)) if !l.figure.contains("{}") => format!("{} at {which}", l.figure),
        _ => l.figure.clone(),
    }
}

/// One question: a figure that is missing of a thing, or of all of its kind, or the figures that are wanted of one and only have a name.
struct Group {
    figures: Vec<Lack>,
    of: Vec<String>,
    /// What each of them is, where that is a part of one kind.
    part: Option<String>,
    answers: Vec<usize>,
    /// How many answers the first of them has waiting.
    each: usize,
}

/// Who can answer a question.
#[derive(Clone, Copy, PartialEq)]
enum Who {
    Maker,
    Measured,
    /// Of something with no record: it may be a maker's, or the builder's own.
    Made,
    Builder,
    /// A figure that only has a name: a load, a temperature, a wire put in.
    Use,
}

/// What is asked together: a figure, the model of what it is of, and where on that.
type Asked<'a> = (&'a str, &'a str, &'a str);

#[derive(Default)]
pub(super) struct Open {
    /// Every answer asked for, a requirement of ratings by each of them.
    asked: usize,
    open: Vec<Waits>,
    /// Those with a no, those that are a fault unless something not said is otherwise, each with why, and those of a search that found none.
    no: Vec<String>,
    hang: Vec<(String, String)>,
    no_fault: usize,
    parts: HashMap<String, Part>,
    groups: Vec<Group>,
}

/// What an answer rests on that nobody states, at the ends of what it reads.
fn unstated(node: &Node, lacks: &mut Vec<Lack>, after: &mut Vec<(Lack, Lack)>, why: &mut String) {
    let open = |n: &&Node| n.fact.held.is_some_and(Verdict::open);
    let under: Vec<&Node> = node.under.iter().filter_map(|u| if let Under::Fact(n) = u { Some(n) } else { None }).filter(open).collect();
    if !under.is_empty() {
        return under.into_iter().for_each(|n| unstated(n, lacks, after, why));
    }
    let fact = &node.fact;
    after.extend(fact.after.iter().cloned());
    let mut more = fact.lacks.clone();
    if more.is_empty() && matches!(fact.held, Some(Verdict::NotAvailable(Unavailable::NoSource))) && !node.asked.on.is_empty() {
        more.push(Lack { figure: node.asked.what.clone(), of: node.asked.on.clone(), whose: None });
    }
    if more.is_empty() && why.is_empty() {
        let held = fact.held.map(|v| v.to_string()).unwrap_or_default();
        let held = held.split_once(": ").map_or(held.clone(), |(_, why)| why.to_string());
        *why = fact.notes.last().or(fact.left_out.first()).map_or(held.clone(), |note| format!("{held}: {note}"));
    }
    more.into_iter().for_each(|l| {
        if !lacks.contains(&l) {
            lacks.push(l)
        }
    });
}

/// Of a fault unless something is otherwise, its two figures, or else how it begins.
fn hangs(fact: &Fact) -> String {
    let limit = fact.terms.iter().find(|t| t.0 == "limit").map(|t| t.1);
    match (limit, fact.value) {
        (Some(limit), Some(most)) if fact.unit == "A" && most > limit => {
            // (To four digits, and all of them where the two would read the same.)
            let near = ink::claims::sig(most) == ink::claims::sig(limit);
            let amps = |a: f64| if near { a.to_string() } else { ink::claims::sig(a) };
            let most = if most.is_finite() { format!("{} A", amps(most)) } else { "all its source can give".into() };
            format!("{most} may go through it, and it is good for {} A", amps(limit))
        }
        _ => fact.notes.first().map_or(String::new(), |note| note.split(". ").next().unwrap_or(note).to_string()),
    }
}

/// What a design calls a thing in its own file, without the files it came by: `v.g.m124.faston-48` is a `faston-48`.
fn own_name(def: &str) -> &str {
    let starts = |at: &usize| def[at + 1..].starts_with(char::is_alphabetic);
    def.rfind('/').max(def.rmatch_indices('.').map(|m| m.0).find(starts)).map_or(def, |at| &def[at + 1..])
}

/// The first of many, and how many more.
fn listed(of: &[String]) -> String {
    match of {
        [a, b] => format!("{a} and {b}"),
        [a, b, c] => format!("{a}, {b} and {c}"),
        [a, b, c, more @ ..] => format!("{a}, {b}, {c}, … and {} more", more.len()),
        _ => of.concat(),
    }
}

impl Open {
    /// `parts`: what is placed at each path.
    pub(super) fn of(nodes: &[Node], parts: HashMap<String, Part>) -> Open {
        let mut all = Open { parts, ..Open::default() };
        let mut ask = |name: String, node: &Node| {
            all.asked += 1;
            match node.fact.held {
                Some(Verdict::No) => all.no.push(name),
                Some(Verdict::NotSettled(Unsettled::Hangs)) => all.hang.push((name, hangs(&node.fact))),
                Some(Verdict::NotSettled(Unsettled::NoFault)) => all.no_fault += 1,
                Some(v) if v.open() => {
                    let (mut lacks, mut after, mut why) = (vec![], vec![], String::new());
                    unstated(node, &mut lacks, &mut after, &mut why);
                    let (later, mut asks): (Vec<Lack>, Vec<Lack>) = lacks.iter().cloned().partition(|l| after.iter().any(|(it, _)| it == l));
                    for (_, first) in after {
                        if !asks.contains(&first) {
                            asks.push(first)
                        }
                    }
                    all.open.push(Waits { name, lacks, asks, later, why });
                }
                _ => {}
            }
        };
        for node in nodes {
            match node.covered {
                Some(_) if !node.under.is_empty() => node.under.iter().for_each(|u| {
                    if let Under::Fact(n) = u {
                        ask(format!("{}: {}", node.asked.what, n.asked), n)
                    }
                }),
                _ => ask(node.asked.what.clone(), node),
            }
        }
        all.group();
        all
    }

    /// The nearest thing placed at a path or above it that `is`, below the top.
    fn placed(&self, path: &str, is: impl Fn(&Part) -> bool) -> Option<(usize, &Part)> {
        std::iter::successors(Some(path), |p| p.rsplit_once('/').map(|x| x.0)).filter(|p| p.contains('/')).find_map(|p| Some((p.len(), self.parts.get(p).filter(|x| is(x))?)))
    }

    /// What a figure is asked with. The design's own is another in each place. The pins of one port are asked of together; what stands between
    /// several is of those.
    fn asked<'a>(&'a self, l: &'a Lack) -> Asked<'a> {
        let path = l.of.split(' ').next().unwrap_or(&l.of);
        let (len, part) = self.placed(path, |_| true).map_or((0, ""), |(len, part)| (len, &*part.model));
        let model = if l.whose == Some(Whose::Design) { &l.of[..len] } else { part };
        let on = l.of[len..].trim_start_matches('/');
        let port = if on.contains([' ', '(']) || len == 0 { on } else { on.rsplit_once('/').map_or(on, |x| x.0) };
        (&l.figure, model, port)
    }

    fn group(&mut self) {
        let mut one: BTreeMap<Asked, Group> = BTreeMap::new();
        // (Figures with only a name, by what they are of: all that is wanted of one thing stands together.)
        let mut of: BTreeMap<&str, (Vec<&Lack>, Vec<usize>)> = BTreeMap::new();
        for (i, l) in self.open.iter().enumerate().flat_map(|(i, w)| w.asks.iter().map(move |l| (i, l))) {
            if l.figure.contains("{}") {
                let g = one.entry(self.asked(l)).or_insert_with(|| Group { figures: vec![l.clone()], of: vec![], part: None, answers: vec![], each: 0 });
                if !g.of.contains(&l.of) {
                    g.of.push(l.of.clone());
                }
                g.answers.push(i);
                continue;
            }
            let (figures, answers) = of.entry(stands_at(l)).or_default();
            if !figures.contains(&l) {
                figures.push(l);
            }
            answers.push(i);
        }
        let mut groups: Vec<Group> = one.into_values().collect();
        for (path, (figures, mut answers)) in of {
            answers.dedup();
            let part = self.parts.get(path).and_then(|p| p.name.clone());
            // Things alike: of one kind of part, or of the same few answers each.
            let alike = |g: &&mut Group| {
                let same = g.figures.len() == figures.len() && g.figures.iter().zip(&figures).all(|(a, b)| called(a) == called(b));
                same && if part.is_some() { g.part == part } else { g.part.is_none() && answers.len() == g.each && answers.len() < 3 }
            };
            match groups.iter_mut().find(alike) {
                Some(g) => {
                    g.of.push(path.to_string());
                    g.answers.extend(answers);
                }
                None => groups.push(Group { figures: figures.into_iter().cloned().collect(), of: vec![path.to_string()], part, each: answers.len(), answers }),
            }
        }
        groups.iter_mut().for_each(|g| {
            g.answers.sort_unstable();
            g.answers.dedup();
        });
        // (One that needs many figures for its answers is the dearer of two.)
        groups.sort_by_key(|g| (std::cmp::Reverse(g.answers.len()), g.figures.len() * g.of.len()));
        self.groups = groups;
    }

    /// Those that wait for no figure anybody could state, by why.
    fn others(&self) -> Vec<(&str, Vec<&Waits>)> {
        let mut by: Vec<(&str, Vec<&Waits>)> = vec![];
        for w in self.open.iter().filter(|w| w.lacks.is_empty()) {
            match by.iter_mut().find(|b| b.0 == w.why) {
                Some((_, of)) => of.push(w),
                None => by.push((&w.why, vec![w])),
            }
        }
        by.sort_by_key(|b| std::cmp::Reverse(b.1.len()));
        by
    }

    pub(super) fn any(&self) -> bool {
        !self.open.is_empty()
    }

    pub(super) fn several(&self) -> bool {
        self.open.len() > 1
    }

    /// Too many to tell each of them whole below.
    pub(super) fn many(&self) -> bool {
        self.open.len() > FEW
    }

    /// What is wrong, before what is open.
    fn faults(&self) -> Option<String> {
        let n = self.no.len();
        let hang = match self.hang.len() {
            0 => None,
            1 => Some("1 answer is a fault unless something nobody said is otherwise".to_string()),
            n => Some(format!("{n} answers are a fault unless something nobody said is otherwise")),
        };
        let mut told: Vec<String> = self.hang.iter().take(HANGS).map(|(name, why)| format!("\n  - {name}: {why}")).collect();
        told.extend((self.hang.len() > HANGS).then(|| format!("\n  - … and {} more: without --plain, `open` lists them", self.hang.len() - HANGS)));
        let no = (n > 0).then(|| format!("{n} {} no: {}", if n == 1 { "answer is" } else { "answers are" }, listed(&self.no)));
        (n + self.hang.len() > 0).then(|| format!("FAULTS: {}{}", no.into_iter().chain(hang).collect::<Vec<_>>().join(". "), told.concat()))
    }

    /// How many are open, before what would close them.
    fn count(&self) -> String {
        let (n, waits) = (self.open.len(), self.open.iter().filter(|w| !w.lacks.is_empty()).count());
        let mut said = format!("OPEN: {n} of {} answers {} open.", self.asked, if n == 1 { "is" } else { "are" });
        if waits > 0 {
            let (one, asks) = (waits == 1, self.groups.len());
            said += &format!(" {waits} of them wait{} for {asks} question{} to you or a part's maker.", if one { "s" } else { "" }, if asks == 1 { "" } else { "s" });
        }
        match self.no_fault {
            0 => said,
            1 => said + " Another 1 found no fault, which is not a yes.",
            n => said + &format!(" Another {n} found no fault, which is not a yes."),
        }
    }

    /// Something by its part's name, and where that stands.
    fn named(&self, path: &str) -> (String, String) {
        match self.placed(path, |p| p.name.is_some()) {
            Some((len, part)) => {
                let (name, on) = (part.name.as_deref().unwrap_or_default(), path[len..].trim_start_matches('/'));
                (if on.is_empty() { format!("the {name}") } else { format!("the {name}'s {on}") }, format!(" ({})", &path[..len]))
            }
            None => (path.to_string(), String::new()),
        }
    }

    /// What a question is about, and where that is.
    fn about(&self, g: &Group) -> (String, String) {
        if let [one] = &g.of[..] {
            return self.named(one);
        }
        let split = |of: &str| self.placed(of, |_| true).map_or((String::new(), of.to_string()), |(len, _)| (of[..len].to_string(), of[len..].trim_start_matches('/').to_string()));
        let (at, on): (std::collections::BTreeSet<_>, std::collections::BTreeSet<_>) = g.of.iter().map(|of| split(of)).unzip();
        // (Where each of them lacks it at pins of its own, each pin is told with what it is on.)
        let each = at.len() * on.len() == g.of.len();
        let (at, on): (Vec<String>, Vec<String>) = (at.into_iter().collect(), on.into_iter().collect());
        if let [at] = &at[..] {
            let (name, at) = self.named(at);
            return (format!("each of {name}'s {}", listed(&on)), at);
        }
        let name = self.parts.get(&at[0]).map_or("part", |p| p.name.as_deref().unwrap_or_else(|| own_name(&p.model)));
        if !each {
            return (format!("each of these pins of {} {name}", at.len()), format!(" ({})", listed(&g.of)));
        }
        let on = if on.iter().all(String::is_empty) { String::new() } else { format!("'s {}", listed(&on)) };
        (format!("each {name}{on}"), format!(", {} of them ({})", at.len(), listed(&at)))
    }

    /// Who can answer it.
    fn who(&self, g: &Group) -> Who {
        match g.figures.iter().map(|l| l.whose).reduce(|a, b| if a == b { a } else { None }).flatten() {
            Some(Whose::Design) => Who::Builder,
            Some(_) if g.of.iter().any(|of| self.placed(of.split(' ').next().unwrap_or(of), |p| p.name.is_some()).is_none()) => Who::Made,
            Some(Whose::Maker) => Who::Maker,
            Some(Whose::Measured) => Who::Measured,
            None => Who::Use,
        }
    }

    /// What is asked, and who can say it.
    fn question(&self, g: &Group) -> String {
        let figures: Vec<String> = g.figures.iter().map(called).collect();
        let mut said = if let [figure] = &figures[..]
            && figure.contains("{}")
        {
            let (what, at) = self.about(g);
            let asks = if figure.starts_with("the ") { "What is " } else { "To say: " };
            format!("{asks}{}{at}{}", figure.replace("{}", &what), if asks == "To say: " { "." } else { "?" })
        } else {
            let of = match (&g.part, &g.of[..]) {
                (_, [one]) if one.is_empty() => String::new(),
                (Some(part), [one]) => format!(" of the {part} ({one})"),
                (Some(part), of) => format!(" of each {part}, {} of them ({})", of.len(), listed(of)),
                (None, [one]) => format!(" of {one}"),
                (None, of) => format!(" of each of {} ({})", of.len(), listed(of)),
            };
            let what = if let [_] = figures[..] { "One figure".into() } else { format!("{} figures", figures.len()) };
            format!("{what}{of}: {}.", figures.join(", "))
        };
        // (No line to paste: what is to be written where, the wiring at hand decides, and one that is wrong there can hide a fault.)
        said += match self.who(g) {
            Who::Maker => " The part's maker answers it: look it up in the papers.",
            Who::Measured => " The part's maker answers it in the papers, or you do by measuring it.",
            Who::Made => " Its maker answers it, or you do where you made it: no maker's record stands behind it here.",
            Who::Builder => " You answer it: the design has to say it.",
            Who::Use => " You answer it, by how the part is used here. What is a property of the part, its maker answers.",
        };
        said
    }

    /// What waits for it, and what else that needs.
    fn waiting(&self, g: &Group) -> String {
        let n = g.answers.len();
        let mut line = format!("{n} answer{} wait{} for it: {}", if n == 1 { "" } else { "s" }, if n == 1 { "s" } else { "" }, self.names(&g.answers));
        let within = |l: &Lack| g.figures.iter().any(|f| f.figure == l.figure) && g.of.iter().any(|of| of == stands_at(l));
        line += &match g.answers.iter().filter(|&&i| !self.open[i].asks.iter().all(within)).count() {
            0 => String::new(),
            1 if n == 1 => ". It also needs another figure".into(),
            1 => ". 1 of these also needs another figure".into(),
            more if more == n => ". All of these also need another figure".into(),
            more => format!(". {more} of these also need another figure"),
        };
        line += &match g.answers.iter().filter(|&&i| !self.open[i].later.is_empty()).count() {
            0 => String::new(),
            1 => ". 1 is a contact: what it may carry is asked once every load through it is known".into(),
            more => format!(". {more} are contacts: what each may carry is asked once every load through it is known"),
        };
        line
    }

    /// The first names, what they begin with said once.
    fn names(&self, of: &[usize]) -> String {
        let mut by: Vec<(&str, Vec<&str>)> = vec![];
        for name in of.iter().take(NAMES).map(|&i| &*self.open[i].name) {
            let (kind, on) = name.find("/root/").or_else(|| name.find(" root/")).map_or(("", name), |at| name.split_at(at + "/root/".len()));
            match by.iter_mut().find(|b| b.0 == kind) {
                Some((_, names)) => names.push(on),
                None => by.push((kind, vec![on])),
            }
        }
        let said = by.into_iter().map(|(kind, on)| {
            if on.len() > 1 && !kind.is_empty() { format!("{kind}{{{}}}", on.join(", ")) } else { on.iter().map(|on| format!("{kind}{on}")).collect::<Vec<_>>().join(", ") }
        });
        said.collect::<Vec<_>>().join(", ") + &if of.len() > NAMES { format!(" and {} more", of.len() - NAMES) } else { String::new() }
    }

    pub(super) fn summary(&self) -> String {
        self.faults().into_iter().chain([self.count()]).map(|l| l + "\n").collect()
    }

    pub(super) fn words(&self) -> String {
        let mut text = self.summary();
        if self.groups.len() > 1 {
            text += "  The question most answers wait for stands first.\n";
        }
        for (i, g) in self.groups.iter().take(QUESTIONS).enumerate() {
            text += &format!("  {}. {}\n     {}\n", i + 1, self.question(g), self.waiting(g));
        }
        if let Some(rest) = self.groups.get(QUESTIONS..).filter(|r| !r.is_empty()) {
            let answers: std::collections::BTreeSet<usize> = rest.iter().flat_map(|g| g.answers.iter().copied()).collect();
            text += &format!("  … and {} more questions, for {} answers: without --plain, `open` lists them\n", rest.len(), answers.len());
        }
        for (why, of) in self.others() {
            text += &format!(
                "  - {} {} open for another reason, {why}: {}{}\n",
                of.len(),
                if of.len() == 1 { "is" } else { "are" },
                of[0].name,
                if of.len() > 1 { format!(" and {} more", of.len() - 1) } else { String::new() }
            );
        }
        if !self.many() {
            return text + "  Each is told whole below.\n";
        }
        // (A rating's own name is what stands before its colon.)
        let name = &self.open[0].name;
        text + &format!(
            "  Without --plain, `open` has every name. `--name '{}'` tells that one whole, and so for each: a rating goes by what stands before `: `.\n",
            name.split(": ").next().unwrap_or(name)
        )
    }

    pub(super) fn json(&self) -> J {
        let group = |g: &Group| {
            let mut one = json!({"answers": g.answers.len(), "says": self.question(g), "who": match self.who(g) { Who::Maker => "maker", Who::Measured | Who::Made => "maker or builder", Who::Builder => "builder", Who::Use => "builder, or maker for a property of the part" }, "figures": g.figures.iter().map(called).collect::<Vec<_>>(), "of": g.of, "waiting": g.answers.iter().map(|&i| &self.open[i].name).collect::<Vec<_>>()});
            if let Some(part) = &g.part {
                one["part"] = json!(part);
            }
            let later: std::collections::BTreeSet<&Lack> = g.answers.iter().flat_map(|&i| &self.open[i].later).collect();
            if !later.is_empty() {
                one["asked_after"] = later.iter().map(|l| json!({"figure": l.figure, "of": l.of})).collect();
            }
            one
        };
        let other = |(why, of): (&str, Vec<&Waits>)| json!({"why": why, "answers": of.len(), "open": of.iter().map(|w| &w.name).collect::<Vec<_>>()});
        json!({"says": self.count(), "faults": self.no, "asked": self.asked, "no_answer": self.open.len(), "fault_unless": self.hang.iter().map(|(name, why)| json!({"answer": name, "why": why})).collect::<Vec<_>>(), "no_fault_found": self.no_fault,
            "waiting_for": self.groups.iter().map(group).collect::<Vec<_>>(), "other_reasons": self.others().into_iter().map(other).collect::<Vec<_>>()})
    }
}
