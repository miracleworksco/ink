use super::*;

pub(super) fn answer(view: Session, only: &[String]) -> Result<(Vec<Node>, Vec<(String, String)>), InkError> {
    let mut view = view;
    let (design, formulas) = ink_ratings::design(&mut view).map_err(InkError::msg)?;
    let within: Vec<(About, String)> =
        view.doc.requires.iter().filter(|r| ink::claims::picked(only, &r.name)).filter_map(|r| Some((about(&r.name, ""), r.within.clone()?))).collect();
    let excluding: Vec<Vec<String>> = view.doc.requires.iter().filter(|r| ink::claims::picked(only, &r.name) && r.within.is_some()).map(|r| r.excluding.clone()).collect();
    let mut placed: Vec<Vec<String>> = vec![];
    let mut no_rating: Vec<(String, String)> = vec![];
    for (_, path) in &within {
        let items = view.doc.items(path).map_err(InkError::msg)?;
        for item in &items {
            if let Some((_, Value::Str(why))) = item.attrs.iter().find(|(name, _)| name == "no-rating") {
                no_rating.push((item.label.clone(), why.clone()));
            }
        }
        placed.push(items.into_iter().map(|item| item.label).collect());
    }
    for (k, left) in excluding.iter().enumerate().flat_map(|(k, those)| those.iter().map(move |left| (k, left))) {
        if !placed[k].iter().any(|body| at_or_under(body, left)) {
            return Err(InkError::msg(format!("(excluding {left}) of '{}' names nothing placed: no part is at or under {left}, so it leaves nothing out", within[k].0.what)));
        }
    }
    let asked_over: Vec<String> = view.doc.requires.iter().filter_map(|r| r.within.clone()).collect();
    let left_out: Vec<String> = view.doc.requires.iter().filter(|r| r.within.is_some()).flat_map(|r| r.excluding.clone()).collect();
    let mut carrying: Vec<String> = vec![];
    {
        let mut tops: Vec<&str> = vec![];
        for path in &asked_over {
            let top = path.split('/').next().unwrap_or_default();
            if !tops.contains(&top) {
                tops.push(top);
                for item in view.doc.items(top).map_err(InkError::msg)? {
                    let rated = item.attrs.iter().any(|(name, value)| name == "ratings" && matches!(value, Value::Data(d) if d.value().as_object().is_some_and(|o| !o.is_empty())));
                    if rated && !carrying.contains(&item.label) {
                        carrying.push(item.label);
                    }
                }
            }
        }
    }
    let asked: Vec<(About, String)> = within.iter().map(|(a, path)| (a.clone(), path.split('/').next().unwrap_or_default().to_string())).collect();
    let mut unread: Vec<(String, String)> = vec![];
    let mut takes = vec![];
    {
        for (_, path) in &within {
            takes.extend(ink_ratings::takes(&mut view.doc, path).map_err(InkError::msg)?);
        }
        for (fact, names) in ink_ratings::unread(&design, &takes) {
            unread.push((fact.about.on.clone(), ink_ratings::unread_said(fact, &names)));
        }
    }
    let mut must: Vec<(About, String)> = vec![];
    for (_, path) in &within {
        must.extend(ink_ratings::design_states(&mut view.doc, path));
    }
    let view = RefCell::new(view);
    let derived = ink_ratings::Derived::new(&view).map_err(InkError::msg)?;
    let mut tops: Vec<&String> = vec![];
    asked.iter().for_each(|(_, top)| tops.extend((!tops.contains(&top)).then_some(top)));
    let solvers = match crate::solvers() {
        Some(plug) => tops.iter().map(|top| plug(&view, top)).collect::<Result<Vec<_>, _>>().map_err(InkError::msg)?,
        None => vec![],
    };
    let mut base: Vec<&dyn Tool> = vec![&formulas, &derived];
    let slot = base.len();
    solvers.iter().for_each(|s| base.extend(s.tools()));
    let duties: Vec<ink_ratings::duty::Duty> = match solvers.is_empty() {
        true => vec![ink_ratings::duty::Duty::new(&design, &base, slot, None, Box::new(|_| None), Box::new(Vec::new))],
        false => (tops.iter().zip(&solvers))
            .map(|(top, solver)| ink_ratings::duty::Duty::new(&design, &base, slot, Some(top.as_str()), Box::new(|moment| solver.at(moment)), Box::new(|| solver.steps())))
            .collect(),
    };
    let mut tools = base.clone();
    tools.extend(duties.iter().map(|d| d as &dyn Tool));
    let mut nodes = vec![];
    for (asked, top) in &asked {
        let motion = tops.iter().position(|t| *t == top).and_then(|i| solvers.get(i)).map(|s| &**s);
        let mut node = show(&Asking { design: &design, tools: &tools, slot, motion }, asked, 0);
        say_what_to_state(&mut node, &must);
        let k = within.iter().position(|(a, _)| a == asked).expect("a requirement asked");
        let path = within[k].1.as_str();
        let under = |on: &str| at_or_under(on, path);
        node.warnings = unread.iter().filter(|(on, _)| under(on)).map(|(_, said)| said.clone()).collect();
        let left = |part: &str| excluding[k].iter().any(|left| at_or_under(part, left));
        let rated = |part: &str| !left(part) && design.rules.iter().any(|r| matches!(r.says, Says::Ordered(_)) && at_or_under(&r.about.on, part) && !left(&r.about.on));
        let mut cov = motion.map(|m| m.coverage()).unwrap_or_default();
        let loaded = std::mem::take(&mut cov.loaded);
        let holds = std::mem::take(&mut cov.holds);
        let mut covered = Covered { cov, ..Covered::default() };
        covered.rated = placed[k].iter().filter(|body| rated(body)).cloned().collect();
        for (part, why) in loaded.into_iter().filter(|(part, _)| under(part) && !rated(part)) {
            let none: Vec<&(String, String)> = no_rating.iter().filter(|(body, _)| at_or_under(body, &part)).collect();
            match left(&part) {
                true => {}
                false if !none.is_empty() => {
                    let said: Vec<String> = none.iter().map(|(_, why)| why.clone()).collect();
                    covered.states_none.push((part, format!("{why}; {}", dedup(said).join("; "))));
                }
                false => covered.unrated.push((part, why)),
            }
        }
        let reads_load = |part: &str| takes.iter().any(|a: &About| at_or_under(&a.on, part) && (a.what.ends_with("-load") || a.what.starts_with("moment-") || a.what == "tension"));
        for (part, why) in holds.into_iter().filter(|(part, _)| under(part) && rated(part) && !reads_load(part)) {
            covered.pull_unread.push((part, why));
        }
        covered.excluded = excluding[k].clone();
        let named = |body: &String| covered.unrated.iter().chain(&covered.states_none).map(|(part, _)| part).chain(&covered.excluded).any(|part| at_or_under(body, part));
        covered.others = placed[k].iter().filter(|body| !rated(body) && !named(body)).count();
        if !covered.cov.unbalanced.is_empty() && node.fact.held == Some(Verdict::Yes) {
            (node.fact.held, node.fact.strength) = (Some(Verdict::NotSettled(ink_claims::Unsettled::Undecided)), None);
        }
        node.covered = Some(covered);
        nodes.push(node);
    }
    let accounted = |part: &str| asked_over.iter().chain(&left_out).any(|path| at_or_under(part, path));
    let mut unasked: Vec<(String, String)> = carrying.into_iter().filter(|part| !accounted(part)).map(|part| (part, "it carries ratings".to_string())).collect();
    for solver in &solvers {
        for (part, why) in solver.coverage().loaded {
            if !accounted(&part) && !unasked.iter().any(|(p, _)| at_or_under(p, &part) || at_or_under(&part, p)) {
                unasked.push((part, why));
            }
        }
    }
    Ok((nodes, unasked))
}

fn say_what_to_state(node: &mut Node, must: &[(About, String)]) {
    for under in &mut node.under {
        let Under::Fact(read) = under else { continue };
        say_what_to_state(read, must);
        if read.fact.held != Some(Verdict::NotAvailable(ink_claims::Unavailable::NoSource)) || !read.fact.notes.is_empty() {
            continue;
        }
        let Some((_, unit)) = must.iter().find(|(about, _)| *about == read.asked) else { continue };
        let (path, frame) = read.asked.on.split_once(' ').map_or((read.asked.on.as_str(), None), |(path, frame)| (path, Some(frame)));
        let name = path.rsplit('/').next().unwrap_or(path);
        let what = &read.asked.what;
        let fact = frame.map_or(format!("(fact {what} 10000{unit})"), |frame| format!("(fact {what} {frame} 10000{unit})"));
        read.fact.notes.push(format!(
            "only the design can say it: write it in the instance that places {path}, (instance {name} ... {fact}), with your own number in place of 10000 ({unit})"
        ));
    }
}

pub(super) fn proven(answer: &ink::claims::AssertResult, params: &[String]) -> Node {
    let fact = ink_ratings::fact(params, answer);
    Node {
        asked: fact.about.clone(),
        lead: "",
        terms: fact.terms.clone(),
        fact,
        kind: Kind::Used,
        under: vec![],
        proof: Some(assert_json(answer, params)),
        warnings: vec![],
        covered: None,
    }
}

pub(super) fn show(asking: &Asking, asked: &About, depth: usize) -> Node {
    let at = |moment: usize| asking.motion.and_then(|m| m.at(moment));
    let (fact, moment) = over(asking.design, asked, "t", asking.tools, asking.slot, &at);
    if let Some(Says::Within(_) | Says::WithinBut(..)) = asking.design.rules.iter().find(|r| r.about == *asked).map(|r| &r.says) {
        let under = fact.used.iter().map(|used| Under::Fact(show(asking, used, depth + 1))).collect();
        return Node { asked: asked.clone(), lead: "", fact, terms: vec![], kind: Kind::Ratings, under, proof: None, warnings: vec![], covered: None };
    }
    let tool = at(moment);
    let with: Vec<&dyn Tool> = asking.tools[..asking.slot].iter().copied().chain(tool.as_deref()).chain(asking.tools[asking.slot..].iter().copied()).collect();
    let mut claims = Claims::new(asking.design, &with);
    claims.answer(asked);
    let (kind, terms, under) = under(&mut claims, asking.design, asked, depth);
    Node { asked: asked.clone(), lead: "", fact, terms, kind, under, proof: None, warnings: vec![], covered: None }
}

fn under(claims: &mut Claims, design: &Design, asked: &About, depth: usize) -> (Kind, Vec<(String, f64)>, Vec<Under>) {
    if depth > 8 {
        return (Kind::Used, vec![], vec![]);
    }
    let fact = claims.answer(asked);
    let shown = |claims: &mut Claims, read: &About, lead: &'static str| {
        let fact = claims.answer(read);
        let (kind, terms, under) = under(claims, design, read, depth + 1);
        Under::Fact(Node { asked: read.clone(), lead, fact, terms, kind, under, proof: None, warnings: vec![], covered: None })
    };
    match design.rules.iter().find(|r| r.about == *asked).map(|r| &r.says) {
        Some(Says::Ordered(terms)) => {
            let each = terms.iter().map(|term| match term {
                Term::Number(n, unit) => Under::Number(*n, unit.clone()),
                Term::Read(read) => shown(claims, read, ""),
                Term::Size(read) => shown(claims, read, "the size of "),
            });
            (Kind::Ordered, vec![], each.collect())
        }
        Some(Says::Within(_) | Says::WithinBut(..)) => (Kind::Ratings, vec![], fact.used.iter().map(|used| shown(claims, used, "")).collect()),
        _ => (Kind::Used, fact.terms.clone(), fact.used.iter().map(|used| shown(claims, used, "")).collect()),
    }
}
