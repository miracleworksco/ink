use super::*;

/// The nodes and the parts nobody asked about, and the session back.
pub(super) fn answer(view: Session, only: &[String]) -> Result<(Vec<Node>, Vec<(String, String)>, Session), InkError> {
    let view = RefCell::new(view);
    let (nodes, unasked) = answers(&view, only)?;
    Ok((nodes, unasked, view.into_inner()))
}

fn answers(view: &RefCell<Session>, only: &[String]) -> Result<(Vec<Node>, Vec<(String, String)>), InkError> {
    let mut held = view.borrow_mut();
    let mut unreadable = vec![];
    let (mut design, mut formulas) = ink_ratings::for_proof(&mut held, &mut unreadable).map_err(InkError::msg)?;
    for root in formulas.motor_roots() {
        let (w, wired) = crate::cli::wired::wiring(&held, &root);
        // A part's permitted voltage range can bound an unknown supply,
        // but does not establish the voltage of a connected source.
        for load in &w.loads {
            if let Some(ink_wiring::Volts(a, b)) = load.volts
                && a < b
            {
                let part = w.pins[load.pins[0]].part.clone();
                formulas
                    .operating_ranges
                    .entry(part)
                    .and_modify(|(lo, hi)| {
                        *lo = lo.min(a);
                        *hi = hi.max(b);
                    })
                    .or_insert((a, b));
            }
        }
        if wired {
            formulas.supplies.extend(ink_wiring::supplies(&w));
        }
    }
    let within: Vec<(About, String)> =
        held.doc.requires.iter().filter(|r| ink::claims::picked(only, &r.name)).filter_map(|r| Some((about(&r.name, ""), r.within.clone()?))).collect();
    let excluding: Vec<Vec<String>> = held.doc.requires.iter().filter(|r| ink::claims::picked(only, &r.name) && r.within.is_some()).map(|r| r.excluding.clone()).collect();
    let mut placed: Vec<Vec<String>> = vec![];
    let mut no_rating: Vec<(String, String)> = vec![];
    for (_, path) in &within {
        let items = held.doc.items(path).map_err(InkError::msg)?;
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
    let mut screw_takes: Vec<About> = vec![];
    add_screw_pull_limits(&mut held, &mut design, &within, &excluding, &mut screw_takes).map_err(InkError::msg)?;
    let asked_over: Vec<String> = held.doc.requires.iter().filter_map(|r| r.within.clone()).collect();
    let left_out: Vec<String> = held.doc.requires.iter().filter(|r| r.within.is_some()).flat_map(|r| r.excluding.clone()).collect();
    let mut carrying: Vec<String> = vec![];
    {
        let mut tops: Vec<&str> = vec![];
        for path in &asked_over {
            let top = path.split('/').next().unwrap_or_default();
            if !tops.contains(&top) {
                tops.push(top);
                for item in held.doc.items(top).map_err(InkError::msg)? {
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
            takes.extend(ink_ratings::takes(&mut held.doc, path).map_err(InkError::msg)?);
        }
        for a in screw_takes {
            if !takes.contains(&a) {
                takes.push(a);
            }
        }
        for (fact, names) in ink_ratings::unread(&design, &takes) {
            unread.push((fact.about.on.clone(), ink_ratings::unread_said(fact, &names)));
        }
    }
    insert::read_mounts(&mut held, &mut design);
    let mut must: Vec<(About, String)> = vec![];
    for (_, path) in &within {
        must.extend(ink_ratings::design_states(&mut held.doc, path));
    }
    drop(held);
    let derived = ink_ratings::Derived::new(view).map_err(InkError::msg)?;
    let mut tops: Vec<&String> = vec![];
    asked.iter().for_each(|(_, top)| tops.extend((!tops.contains(&top)).then_some(top)));
    let solvers = match crate::solvers() {
        Some(plug) => tops.iter().map(|top| plug(view, top)).collect::<Result<Vec<_>, _>>().map_err(InkError::msg)?,
        None => vec![],
    };
    let heard: Vec<Cell<bool>> = solvers.iter().map(|_| Cell::new(false)).collect();
    let solving: Vec<Heard<&dyn Tool>> = solvers.iter().zip(&heard).flat_map(|(s, heard)| s.tools().into_iter().map(move |t| Heard(t, heard))).collect();
    let mut base: Vec<&dyn Tool> = vec![&formulas, &derived];
    let slot = base.len();
    base.extend(solving.iter().map(|t| t as &dyn Tool));
    let unheard = Cell::new(false);
    let duties: Vec<Kept> = match solvers.is_empty() {
        true => vec![Kept::new(ink_ratings::duty::Duty::new(&design, &base, slot, None, Box::new(|_| None), Box::new(Vec::new)), &unheard)],
        false => (tops.iter().zip(&solvers).zip(&heard))
            .map(|((top, solver), heard)| {
                let at = move |moment| solver.at(moment).map(|t| Box::new(Heard(t, heard)) as Box<dyn Tool>);
                Kept::new(ink_ratings::duty::Duty::new(&design, &base, slot, Some(top.as_str()), Box::new(at), Box::new(|| solver.steps())), heard)
            })
            .collect(),
    };
    let mut tools = base.clone();
    tools.extend(duties.iter().map(|d| d as &dyn Tool));
    let mut nodes = vec![];
    let mut unfounded: Vec<(&str, Option<String>)> = vec![];
    for (asked, top) in &asked {
        let motion = tops.iter().position(|t| *t == top).and_then(|i| Some((&**solvers.get(i)?, &heard[i])));
        if let Some((solver, heard)) = motion {
            heard.set(solver.weighs());
        }
        let mut node = show(&Asking { design: &design, tools: &tools, slot, motion }, asked, 0);
        for row in &mut node.under {
            if let Under::Fact(n) = row
                && n.fact.held == Some(Verdict::NotSettled(Unsettled::NoWorkingLimit))
                && let Some(why) = formulas.engagement.get(&n.asked)
            {
                n.warnings.push(why.clone());
            }
        }
        node.fact.notes.extend(formulas.motor_notes(node.under.iter().filter_map(|u| match u {
            Under::Fact(n) => Some(&n.fact),
            _ => None,
        })));
        insert::questions(&mut node);
        say_what_to_state(&mut node, &must);
        let k = within.iter().position(|(a, _)| a == asked).expect("a requirement asked");
        let path = within[k].1.as_str();
        let under = |on: &str| at_or_under(on, path);
        node.warnings = unread.iter().filter(|(on, _)| under(on)).map(|(_, said)| said.clone()).collect();
        let left = |part: &str| excluding[k].iter().any(|left| at_or_under(part, left));
        for (asked, why) in unreadable.iter().filter(|(a, _)| under(&a.on) && !left(&a.on)) {
            let held = Some(Verdict::NotSettled(Unsettled::UnreadableRating));
            let fact = Fact { about: asked.clone(), held, notes: vec![why.clone()], ..Fact::default() };
            let missing =
                Node { asked: asked.clone(), lead: "", fact, terms: vec![], kind: Kind::Used, under: vec![], proof: None, warnings: vec![], covered: None, search: false };
            node.under.push(Under::Fact(missing));
            if matches!(node.fact.held, Some(Verdict::Yes | Verdict::NotAvailable(ink_claims::Unavailable::Empty))) {
                (node.fact.held, node.fact.strength) = (held, None);
            }
        }
        let rated = |part: &str| {
            !left(part)
                && design.rules.iter().any(|r| {
                    matches!(r.says, Says::Ordered(_) | Says::Factored(_) | Says::WorkingLimit(_) | Says::RejectAbove(_)) && at_or_under(&r.about.on, part) && !left(&r.about.on)
                })
        };
        let mut cov = motion.map(|(m, _)| m.coverage()).unwrap_or_default();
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
        // What a solver works out rests on all of the design; what is stated of a part rests on that part alone.
        let of = if motion.is_some_and(|(_, heard)| heard.get()) { top } else { path };
        let why = match unfounded.iter().find(|(path, _)| *path == of) {
            Some((_, why)) => why.clone(),
            None => {
                let why = view.borrow_mut().unfounded_in(of);
                unfounded.push((of, why.clone()));
                why
            }
        };
        if let Some(why) = why {
            (node.fact.held, node.fact.strength) = (Some(Verdict::NotAvailable(ink_claims::Unavailable::Outside)), None);
            node.fact.notes.push(why);
        }
        // A design built by a number measured on an estimate is one, whatever its ratings read.
        if matches!(node.fact.held, Some(Verdict::Yes | Verdict::No))
            && let Some(why) = ink_ratings::estimated(&view.borrow().inexact(&[], &[]))
        {
            node.fact.strength = Some(ink_claims::Strength::Estimated);
            node.fact.notes.push(why);
        }
        // A solver cut off by the call's limit has not looked: its answer is not one that could not be settled. (One found before is.)
        if node.fact.held == Some(Verdict::NotSettled(ink_claims::Unsettled::Undecided)) && ink::stop::reached() {
            node.fact.held = Some(Verdict::Stopped);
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
        // (No number: one that is copied as it stands would be taken for the design's.)
        let hold = match unit.as_str() {
            "N" | "kN" => "FORCE",
            "N*m" | "N*mm" => "TORQUE",
            "mm" | "m" => "LENGTH",
            "mm2" => "AREA",
            "degC" => "TEMPERATURE",
            "rpm" | "deg/s" => "SPEED",
            "Hz" => "FREQUENCY",
            "W" | "kW" => "POWER",
            "h" | "s" => "TIME",
            "Pa" | "kPa" | "MPa" | "bar" => "PRESSURE",
            _ => "NUMBER",
        };
        let fact = frame.map_or(format!("(fact {what} {hold})"), |frame| format!("(fact {what} {frame} {hold})"));
        read.fact.notes.push(format!("only the design can say it: write it in the instance that places {path}, (instance {name} ... {fact}), {hold} your own number of {unit}"));
        read.fact.lacks.push(ink_claims::lack(ink_claims::Whose::Design, what, &read.asked.on));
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
        search: false,
    }
}

pub(super) fn show(asking: &Asking, asked: &About, depth: usize) -> Node {
    let at = |moment: usize| asking.motion.and_then(|(m, heard)| Some(Box::new(Heard(m.at(moment)?, heard)) as Box<dyn Tool>));
    let (fact, moment) = over(asking.design, asked, "t", asking.tools, asking.slot, &at);
    if let Some(Says::Within(_) | Says::WithinBut(..)) = asking.design.rules.iter().find(|r| r.about == *asked).map(|r| &r.says) {
        let under = fact.used.iter().map(|used| Under::Fact(show(asking, used, depth + 1))).collect();
        return Node { asked: asked.clone(), lead: "", fact, terms: vec![], kind: Kind::Ratings, under, proof: None, warnings: vec![], covered: None, search: false };
    }
    let tool = at(moment);
    let with: Vec<&dyn Tool> = asking.tools[..asking.slot].iter().copied().chain(tool.as_deref()).chain(asking.tools[asking.slot..].iter().copied()).collect();
    let mut claims = Claims::new(asking.design, &with);
    claims.answer(asked);
    let (kind, terms, under) = under(&mut claims, asking.design, asked, depth);
    Node { asked: asked.clone(), lead: "", fact, terms, kind, under, proof: None, warnings: vec![], covered: None, search: false }
}

fn under(claims: &mut Claims, design: &Design, asked: &About, depth: usize) -> (Kind, Vec<(String, f64)>, Vec<Under>) {
    if depth > 8 {
        return (Kind::Used, vec![], vec![]);
    }
    let fact = claims.answer(asked);
    let shown = |claims: &mut Claims, read: &About, lead: &'static str| {
        let fact = claims.answer(read);
        let (kind, terms, under) = under(claims, design, read, depth + 1);
        Under::Fact(Node { asked: read.clone(), lead, fact, terms, kind, under, proof: None, warnings: vec![], covered: None, search: false })
    };
    match design.rules.iter().find(|r| r.about == *asked).map(|r| &r.says) {
        Some(order @ (Says::Ordered(terms) | Says::Factored(terms) | Says::WorkingLimit(terms) | Says::RejectAbove(terms))) => {
            let each = terms.iter().map(|term| match term {
                Term::Number(n, unit) => Under::Number(*n, unit.clone()),
                Term::Read(read) => shown(claims, read, ""),
                Term::Size(read) => shown(claims, read, "the size of "),
            });
            (if matches!(order, Says::Factored(_)) { Kind::Factored } else { Kind::Ordered }, vec![], each.collect())
        }
        Some(Says::Within(_) | Says::WithinBut(..)) => (Kind::Ratings, vec![], fact.used.iter().map(|used| shown(claims, used, "")).collect()),
        _ => (Kind::Used, fact.terms.clone(), fact.used.iter().map(|used| shown(claims, used, "")).collect()),
    }
}

fn add_screw_pull_limits(view: &mut Session, design: &mut Design, within: &[(About, String)], excluding: &[Vec<String>], takes: &mut Vec<About>) -> Result<(), String> {
    let mut by_top: Vec<(String, Vec<String>)> = vec![];
    for fact in &design.facts {
        if fact.about.what != "axial" || fact.about.on.contains(' ') || (fact.value == Some(0.0) && fact.band.is_none()) {
            continue;
        }
        let asked = within.iter().zip(excluding).any(|((_, path), ex)| at_or_under(&fact.about.on, path) && !ex.iter().any(|left| at_or_under(&fact.about.on, left)));
        if !asked {
            continue;
        }
        let top = fact.about.on.split('/').next().unwrap_or_default().to_string();
        match by_top.iter_mut().find(|(t, _)| *t == top) {
            Some((_, screws)) if !screws.contains(&fact.about.on) => screws.push(fact.about.on.clone()),
            Some(_) => {}
            None => by_top.push((top, vec![fact.about.on.clone()])),
        }
    }
    for (top, screws) in &by_top {
        let refs: Vec<&str> = screws.iter().map(String::as_str).collect();
        let limits = crate::cli::stage::readiness::screw_pull_limits(&mut view.doc, &view.ctx, top, &refs)?;
        for lim in limits {
            let axial = about("axial", &lim.screw);
            if !takes.contains(&axial) {
                takes.push(axial.clone());
            }
            let has_own_axial = design.rules.iter().any(|r| {
                r.about.on == lim.screw
                    && matches!(&r.says, Says::Ordered(ts) | Says::WorkingLimit(ts) | Says::RejectAbove(ts)
                        if ts.iter().any(|t| matches!(t, Term::Read(a) | Term::Size(a) if *a == axial)))
            });
            let limit_about = about(lim.limit_name, &lim.screw);
            takes.push(limit_about.clone());
            design.rules.push(ink_claims::Rule {
                about: about(lim.rule, &lim.screw),
                says: Says::Ordered(vec![Term::Read(axial.clone()), Term::Read(limit_about.clone())]),
                from: lim.from.clone(),
            });
            let fact = match lim.limit_n {
                Some((val, band, estimated)) => Fact {
                    about: limit_about,
                    value: Some(val),
                    band,
                    unit: "N".into(),
                    strength: estimated.then_some(Strength::Estimated),
                    from: lim.from,
                    notes: lim.notes,
                    ..Fact::default()
                },
                None => {
                    let held = match lim.open.unwrap_or(crate::ScrewPullOpen::Undecided) {
                        crate::ScrewPullOpen::Lacks => Verdict::NotSettled(ink_claims::Unsettled::Lacks),
                        crate::ScrewPullOpen::Outside => Verdict::NotAvailable(ink_claims::Unavailable::Outside),
                        crate::ScrewPullOpen::Undecided => Verdict::NotSettled(ink_claims::Unsettled::Undecided),
                    };
                    Fact { about: limit_about, held: Some(held), from: lim.from, notes: lim.notes, ..Fact::default() }
                }
            };
            design.facts.push(fact);
            if !has_own_axial && !design.rules.iter().any(|r| r.about == about("screw-proof", &lim.screw)) {
                let own_limit = about("screw-axial-limit", &lim.screw);
                takes.push(own_limit.clone());
                design.rules.push(ink_claims::Rule {
                    about: about("screw-proof", &lim.screw),
                    says: Says::Ordered(vec![Term::Read(axial), Term::Read(own_limit.clone())]),
                    from: format!("{} carries no axial load rating in Ink", lim.screw),
                });
                design.facts.push(Fact {
                    about: own_limit,
                    held: Some(Verdict::NotAvailable(ink_claims::Unavailable::NoSource)),
                    notes: vec!["this screw carries no axial proof load rating in Ink, so its own strength is not checked".into()],
                    ..Fact::default()
                });
            }
        }
    }
    Ok(())
}
