use super::*;

fn headline(node: &Node, placement_said: &str) -> String {
    let base = rating_summary(node, placement_said);
    let detail = |n: &Node| matches!(n.kind, Kind::Factored).then(|| n.fact.notes.first()).flatten().cloned();
    let notes = detail(node).into_iter().chain(node.under.iter().filter_map(|u| match u {
        Under::Fact(n) if n.fact.held == node.fact.held => detail(n),
        _ => None,
    }));
    notes.fold(base, |s, note| format!("{s}. {note}"))
}

fn rating_summary(node: &Node, placement_said: &str) -> String {
    let Some(covered) = &node.covered else { return String::new() };
    let fact = &node.fact;
    if fact.held.is_some_and(|v| v.open()) {
        fn first_open(node: &Node) -> Option<&Node> {
            let open = node.under.iter().filter_map(|u| if let Under::Fact(n) = u { Some(n) } else { None }).find(|n| n.fact.held.is_some_and(|v| v.open()));
            match open {
                Some(n) => first_open(n).or(Some(n)),
                None => None,
            }
        }
        let open = node.under.iter().filter(|u| matches!(u, Under::Fact(n) if n.fact.held.is_some_and(|v| v.open()))).count();
        let base = match first_open(node) {
            Some(leaf) => {
                let why = leaf.fact.held.map(|v| v.to_string()).unwrap_or_default();
                let why = why.split_once(": ").map_or(why.as_str(), |(_, why)| why);
                let why = leaf.warnings.first().map_or(why, String::as_str);
                // Only what the design can state has a line to write: a part's record that stops short has none.
                let writable = matches!(leaf.fact.held, Some(Verdict::NotAvailable(ink_claims::Unavailable::NoSource) | Verdict::NotSettled(ink_claims::Unsettled::Lacks)));
                format!(
                    ": {open} of its {} ratings {} no answer, first for want of `{}` ({why}){}",
                    node.under.len(),
                    if open == 1 { "has" } else { "have" },
                    leaf.asked,
                    if writable { "; the line to write is under it" } else { "" }
                )
            }
            None if !covered.cov.unbalanced.is_empty() => ": its ratings answered, and the solver's books do not balance (below)".into(),
            None => String::new(),
        };
        return if placement_said.is_empty() { base } else { format!("{base}; {placement_said}") };
    }
    let not_covered = covered.unrated.len()
        + covered.states_none.len()
        + covered.pull_unread.len()
        + covered.cov.unheld.len()
        + covered.cov.loads_left.len()
        + usize::from(covered.cov.goes_on.is_some());
    let gaps = match not_covered {
        0 => None,
        1 => Some("1 thing is not covered (below)".to_string()),
        n => Some(format!("{n} things are not covered (below)")),
    };
    let (n, one) = (node.under.len(), node.under.len() == 1);
    let rated = format!("{n} rating{} checked", if one { "" } else { "s" });
    let fails = node.under.iter().filter(|u| matches!(u, Under::Fact(n) if n.fact.held == Some(Verdict::No))).count();
    let hold = if one { format!("the {rated} holds") } else { format!("all {rated} hold") };
    let mut parts = match (fact.held, gaps) {
        (Some(Verdict::No), gaps) if fails > 0 => {
            let fail = if one { format!("the {rated} fails") } else { format!("{fails} of the {rated} {}", if fails == 1 { "fails" } else { "fail" }) };
            [Some(fail), gaps].into_iter().flatten().collect()
        }
        (Some(Verdict::Yes), Some(gaps)) => vec![format!("{hold}, but {gaps}")],
        (Some(Verdict::Yes), None) if !covered.whole() => vec![format!("{hold}, but the solver's books do not balance (below)")],
        (_, gaps) => [Some(format!("for the {rated}")), gaps].into_iter().flatten().collect(),
    };
    if !covered.cov.assumed.is_empty() {
        parts.push(format!("{} assumed", covered.cov.assumed.len()));
    }
    parts.push(placement_said.to_string());
    format!(": {}", parts.join("; "))
}

/// A requirement's first word: a yes over ratings whose coverage has gaps is INCOMPLETE, never a bare YES
/// that its own line takes back (each rating checked holds; what is not covered is said under it).
fn said_first(node: &Node) -> Option<String> {
    Some(match node.fact.held? {
        Verdict::Yes if node.covered.as_ref().is_some_and(|c| !c.whole()) => "INCOMPLETE".into(),
        Verdict::Yes => "YES".into(),
        Verdict::No => "NO".into(),
        open => open.to_string(),
    })
}

fn number(x: f64, unit: &str) -> String {
    format!("{} {unit}", (x * 1000.0).round() / 1000.0).trim_end().to_string()
}

pub(super) fn verdict(v: Verdict) -> &'static str {
    match v {
        Verdict::Yes => "yes",
        Verdict::No => "no",
        Verdict::NotSettled(_) => "not settled",
        Verdict::NotAvailable(_) => "not available",
        Verdict::Stopped => "stopped",
    }
}

fn strength(fact: &Fact) -> Option<&'static str> {
    match (fact.strength, fact.held) {
        (Some(Strength::Proven), _) => Some("proven"),
        (Some(Strength::ToAccuracy), _) => Some("proven to its accuracy"),
        (Some(Strength::Estimated), _) => Some("estimated"),
        (None, Some(Verdict::Yes | Verdict::No)) => Some("as stated"),
        (None, _) => None,
    }
}

fn covers(fact: &Fact) -> impl Iterator<Item = &(String, Covers)> {
    fact.covers.iter().filter(|_| fact.held.is_some_and(|v| !v.open()))
}

/// One counterexample, from the same case throughout. The top-level status
/// and accuracy summarize all cases. Read a failing alternative from its own row.
fn counterexample(row: &J) -> Option<(String, bool, Option<&str>)> {
    if row["status"] != "fails" {
        return None;
    }
    let default = &row["at_values_result"];
    let other_case = row["at_values"] == false || (default.is_object() && default["status"] != "fails");
    let p = if other_case { row["cases"].as_array()?.iter().find(|c| c["status"] == "fails")? } else { row };
    let mut parts = Vec::new();
    if other_case {
        parts.push(format!("case {}", p["case"]));
    }
    if let Some(t) = p["t"].as_f64() {
        parts.push(format!("t = {t}"));
    }
    for (key, v) in p["params"].as_object().into_iter().flatten() {
        if (key != "t" || p["t"].is_null())
            && let Some(x) = v.as_f64()
        {
            parts.push(format!("{key} = {x}"));
        }
    }
    if let Some(sides) = p["at_witness"].as_array() {
        let paths: Vec<_> = sides.iter().filter_map(J::as_array).flatten().filter_map(J::as_str).collect();
        if !paths.is_empty() {
            parts.push(paths.join(" and "));
        }
    }
    // A bare measurement, such as a grid estimate, belongs beside its
    // uncertainty in the normal readout. It doesn't locate a counterexample.
    let terms = &p["terms"];
    let travel = if let Some(room) = terms["on-thread"].as_f64().filter(|v| *v < 0.) {
        Some(format!("nut extends {} mm past the thread", -room))
    } else if let Some(room) = terms["on-rail"].as_f64().filter(|v| *v < 0.) {
        Some(format!("carriage extends {} mm past the rail", -room))
    } else {
        terms["nut-skew"].as_f64().map(|mm| format!("nut is tilted across the screw by {mm} mm from end to end"))
    };
    if parts.is_empty() && travel.is_none() {
        return None;
    }
    // A bound that varies with the inputs changes the quantity being
    // measured. Keep its explanation with the number in every client.
    let mut note = None;
    if let Some(x) = p["value"].as_f64() {
        if let Some(detail) = travel {
            parts.push(detail);
        } else if p["gap"].is_number() {
            parts.push(format!("minimum separation ≤ {x} mm"));
        } else {
            note = p["note"].as_str();
            parts.push(match note {
                Some(why) => format!("value {x} ({why})"),
                None => format!("value {x}"),
            });
        }
    }
    let accuracy = if !other_case && default.is_object() { default } else { p };
    if let Some(x) = accuracy["accuracy"].as_f64().filter(|x| *x > 0.) {
        parts.push(format!("accuracy {x}"));
    }
    // The playhead can reproduce the failure only when time is all that changed.
    let on_inputs = !other_case && p["params"].as_object().is_none_or(|params| params.keys().all(|k| k == "t"));
    Some((parts.join(", "), on_inputs, note))
}

pub(super) fn lacks(fact: &Fact) -> J {
    fact.lacks.iter().map(|l| json!({"figure": l.figure, "of": l.of})).collect()
}

pub(super) fn row(node: &Node, placement_said: &str) -> J {
    let fact = &node.fact;
    let mut r = json!({"name": node.asked.what});
    if node.covered.is_some() || matches!(node.kind, Kind::Factored) {
        let said = said_first(node).unwrap_or_default();
        r["headline"] = json!(format!("{said}{}", headline(node, placement_said)));
    } else if node.proof.is_some() && !fact.left_out.is_empty() {
        r["headline"] = json!(format!("{} — {}", said_first(node).unwrap_or_default(), fact.left_out.join(". ")));
    }
    if !node.asked.on.is_empty() {
        r["on"] = json!(node.asked.on);
    }
    if !node.lead.is_empty() {
        r["size"] = json!(true);
    }
    match (fact.held, fact.value) {
        (Some(v), _) => {
            r["verdict"] = json!(verdict(v));
            if let Some((_, why)) = v.to_string().split_once(": ") {
                r["why"] = json!(why);
            }
        }
        (None, Some(value)) => {
            r["value"] = n(value);
            r["unit"] = json!(fact.unit);
        }
        (None, None) => {}
    }
    if let Some((low, high)) = fact.band {
        r["band"] = json!([n(low), n(high)]);
    }
    if let Some(s) = strength(fact) {
        r["strength"] = json!(s);
    }
    let covered: serde_json::Map<String, J> = covers(fact)
        .map(|(variable, covers)| {
            let how = match covers {
                Covers::One => json!("one value"),
                Covers::These(values) => json!(values),
                Covers::Every => json!("every value"),
            };
            (variable.clone(), how)
        })
        .collect();
    if !covered.is_empty() {
        r["covers"] = J::Object(covered);
    }
    if !fact.from.is_empty() {
        r["from"] = json!(fact.from);
    }
    if !fact.lacks.is_empty() {
        r["lacks"] = lacks(fact);
    }
    for (key, lines) in [("warnings", &node.warnings), ("notes", &fact.notes), ("left_out", &fact.left_out)] {
        if !lines.is_empty() {
            r[key] = json!(lines);
        }
    }
    match &node.proof {
        Some(J::Object(proof)) => {
            for (key, value) in proof.iter().filter(|(key, _)| !["name", "source"].contains(&key.as_str())) {
                r[key.as_str()] = value.clone();
            }
        }
        _ if !node.terms.is_empty() => r["terms"] = J::Object(node.terms.iter().map(|(k, x)| (k.clone(), n(*x))).collect()),
        _ => {}
    }
    if fact.held == Some(Verdict::Yes)
        && let Some(note) = passed_near(&r)
    {
        r["near_note"] = json!(note);
    }
    if let Some((detail, on_inputs, _)) = counterexample(&r) {
        r["detail"] = json!(detail);
        r["witness_on_inputs"] = json!(on_inputs);
    }
    if let Some(covered) = &node.covered {
        let cov = &covered.cov;
        if let Some((a, b)) = cov.span {
            r["span"] = json!({"t": [n(a), n(b)]});
        }
        if !covered.pull_unread.is_empty() {
            r["loads_no_rating_reads"] = json!(part_why_json(&covered.pull_unread));
        }
        r["parts"] = json!({
            "rated": covered.rated,
            "not_rated": part_why_json(&covered.unrated),
            "no_limit_stated": part_why_json(&covered.states_none),
            "left_out_on_purpose": covered.excluded,
            "others_not_rated": covered.others,
        });
        if let Some(why) = &cov.goes_on {
            r["motion_goes_on"] = json!(why);
        }
        for (key, lines) in [("not_driven_or_held", &cov.unheld), ("assuming", &cov.assumed), ("books_do_not_balance", &cov.unbalanced)] {
            if !lines.is_empty() {
                r[key] = json!(lines);
            }
        }
        r["books_balanced"] = json!({"forces": cov.balanced, "moments": cov.balanced_moments});
        if !cov.loads_left.is_empty() {
            r["loads_not_applied"] = json!(cov.loads_left);
        }
    }
    match node.kind {
        Kind::Ordered => r["at_most"] = json!(true),
        Kind::Factored => r["factored"] = json!(true),
        Kind::Ratings => r["ratings"] = json!(node.under.len()),
        Kind::Used => {}
    }
    if !node.under.is_empty() {
        let each = node.under.iter().map(|u| match u {
            Under::Number(x, unit) => json!({"number": n(*x), "unit": unit}),
            Under::Fact(node) => row(node, placement_said),
        });
        r["rests_on"] = J::Array(each.collect());
    }
    r
}

fn node_open(node: &Node) -> bool {
    node.fact.held.is_some_and(Verdict::open)
}

pub(super) fn words(text: &mut String, node: &Node, depth: usize, said: &mut std::collections::HashSet<String>, placement_said: &str, all: bool) {
    let (pad, fact) = ("  ".repeat(depth), &node.fact);
    let mut line = format!("{pad}{}{}: ", node.lead, node.asked);
    line += &match (said_first(node), fact.value) {
        (Some(said), _) => said,
        (None, Some(value)) => number(value, &fact.unit),
        (None, None) => "no number".to_string(),
    };
    if let Some((low, high)) = fact.band
        && fact.value.is_none_or(|v| number(low, "") != number(v, "") || number(high, "") != number(v, ""))
    {
        if high == f64::INFINITY && low.is_finite() {
            line += ", no upper bound stated";
        } else {
            line += &format!(", between {} and {}", number(low, ""), number(high, &fact.unit));
        }
    }
    line += &strength(fact).map(|s| format!(", {s}")).unwrap_or_default();
    let example = node.proof.as_ref().and_then(counterexample);
    if let Some((detail, _, note)) = &example {
        line += &format!(", counterexample: {detail}");
        if let Some(note) = note {
            said.insert(format!("note: {note}"));
        }
    }
    for (variable, covers) in covers(fact).filter(|_| example.is_none()) {
        line += &match covers {
            Covers::One | Covers::These(1) => format!(", at one value of {variable}"),
            Covers::These(values) => format!(", at {values} values of {variable}"),
            Covers::Every => format!(", at every value of {variable}"),
        };
        if let Some((a, b)) = node.covered.as_ref().and_then(|c| c.cov.span).filter(|_| variable == "t") {
            line += &format!(" from {} to {}", number(a, ""), number(b, ""));
        }
    }
    line += &headline(node, placement_said);
    if matches!(node.kind, Kind::Factored)
        && let Some(note) = fact.notes.first()
    {
        said.insert(format!("note: {note}"));
    }
    if !fact.from.is_empty() {
        line += &format!("  ({})", fact.from);
    }
    if node.proof.is_some() {
        for omitted in &fact.left_out {
            line += &format!(" — {omitted}");
            said.insert(format!("left out: {omitted}"));
        }
    }
    *text += &format!("{line}\n");
    if let Some(note) = node.proof.as_ref().filter(|_| fact.held == Some(Verdict::Yes)).and_then(passed_near) {
        *text += &format!("{pad}  {note}\n");
    }
    if let Some(setup) = node.proof.as_ref().and_then(|p| p["setup"].as_str()) {
        for part in setup.lines() {
            *text += &format!("{pad}  {part}\n");
        }
    }
    if (node.under.is_empty() || !matches!(node.kind, Kind::Ratings)) && !said.insert(format!("fact: {}", node.asked)) {
        fact.notes.iter().filter(|l| l.starts_with("at t = ")).for_each(|l| *text += &format!("{pad}  note: {l}\n"));
        if !node.under.is_empty() {
            *text += &format!("{pad}  (what it rests on: as above)\n");
        }
        return;
    }
    if let Some(covered) = &node.covered {
        let cov = &covered.cov;
        let loaded = covered.unrated.len() + covered.excluded.len() + covered.states_none.len();
        if !covered.unrated.is_empty() {
            *text += &format!(
                "{pad}  NOT COVERED: {} of the parts the model loads under it carr{} no rating, so nothing here checks {}: {}\n",
                covered.unrated.len(),
                if covered.unrated.len() == 1 { "ies" } else { "y" },
                if covered.unrated.len() == 1 { "it" } else { "them" },
                part_why_words(&covered.unrated)
            );
        }
        if !covered.states_none.is_empty() {
            *text += &format!(
                "{pad}  NOT COVERED, and nothing could: {} of the parts the model loads under it {} no limit stated by {} maker, so there is nothing to hold {} against: {}\n",
                covered.states_none.len(),
                if covered.states_none.len() == 1 { "has" } else { "have" },
                if covered.states_none.len() == 1 { "its" } else { "their" },
                if covered.states_none.len() == 1 { "it" } else { "them" },
                part_why_words(&covered.states_none)
            );
        }
        if !covered.pull_unread.is_empty() {
            *text += &format!(
                "{pad}  NOT COVERED: a load on {} that none of its ratings reads, so nothing here checks it (its record states no limit for a load across or along its \
                 shaft or travel): {}\n",
                if covered.pull_unread.len() == 1 { "a rated part" } else { "rated parts" },
                part_why_words(&covered.pull_unread)
            );
        }
        cov.unbalanced.iter().for_each(|l| *text += &format!("{pad}  THE BOOKS DO NOT BALANCE: {l}. The loads above are not all accounted for: this is no yes\n"));
        cov.assumed.iter().for_each(|l| *text += &format!("{pad}  ASSUMING {l}\n"));
        cov.unheld.iter().chain(&cov.loads_left).chain(&cov.goes_on).for_each(|l| *text += &format!("{pad}  NOT COVERED: {l}\n"));
        if !covered.excluded.is_empty() {
            *text += &format!("{pad}  left out on purpose (excluding): {}\n", covered.excluded.join(", "));
        }
        *text += &format!(
            "{pad}  covers: {} part{} carrying ratings ({}){}{}\n",
            covered.rated.len(),
            if covered.rated.len() == 1 { "" } else { "s" },
            if covered.rated.is_empty() { "none".to_string() } else { covered.rated.join(", ") },
            if loaded > 0 { format!("; of the {} it loads without one, {} left out on purpose", loaded, covered.excluded.len()) } else { String::new() },
            if covered.others == 1 {
                "; 1 other body under it carries none, and the model puts no demand a maker rates on it".to_string()
            } else if covered.others > 0 {
                format!("; {} other bodies under it carry none, and the model puts no demand a maker rates on them", covered.others)
            } else {
                String::new()
            },
        );
    }
    node.warnings.iter().for_each(|l| *text += &format!("{pad}  warning: {l}\n"));
    // What the answer rests on and nothing declares is said here as it is in JSON.
    let said_by_proof = ["warnings", "notes"].map(|k| node.proof.as_ref().and_then(|p| p[k].as_array()));
    for l in said_by_proof.into_iter().flatten().flatten().filter_map(J::as_str).filter(|l| !fact.notes.iter().any(|x| x == l)) {
        *text += &format!("{pad}  note: {l}\n");
    }
    let proof = node.proof.as_ref().filter(|p| p["value"].is_null());
    let why = proof.and_then(|p| p["unavailable"].as_str());
    if let Some(p) = proof
        && let (Some(lo), Some(hi)) = (p["band"]["low"].as_f64(), p["band"]["high"].as_f64())
    {
        let (lo, hi) = (number(lo, ""), number(hi, ""));
        *text += &if lo == hi { format!("{pad}  with: value {lo}\n") } else { format!("{pad}  with: value between {lo} and {hi}\n") };
    }
    if let Some(why) = why.filter(|w| !fact.notes.iter().any(|l| l == w)) {
        *text += &format!("{pad}  note: {why}\n");
    }
    for (what, lines) in [("note", &fact.notes), ("left out", &fact.left_out)] {
        let mut unique = std::collections::HashSet::new();
        for l in lines.iter().filter(|l| unique.insert(*l)) {
            if node.asked.what.starts_with("wiring:") || l.starts_with("at t = ") || Some(l.as_str()) == why || said.insert(format!("{what}: {l}")) {
                *text += &format!("{pad}  {what}: {l}\n");
            }
        }
    }
    match node.kind {
        Kind::Ratings => {
            let open = node.under.iter().filter(|u| !all && matches!(u, Under::Fact(n) if node_open(n))).count();
            let told = if open > 0 { format!("; the {open} with no answer are told above, under OPEN") } else { String::new() };
            *text += &format!("{pad}  the {} rating{} its parts carry, each checked{told}:\n", node.under.len(), if node.under.len() == 1 { "" } else { "s" });
        }
        Kind::Used if !node.terms.is_empty() => {
            let terms: Vec<_> = node
                .terms
                .iter()
                .filter(|(name, x)| example.is_none() || !(name == "value" || name == "accuracy" && *x > 0.))
                .map(|(name, x)| format!("{name} {}", number(*x, "")))
                .collect();
            if !terms.is_empty() {
                *text += &format!("{pad}  with: {}\n", terms.join(", "));
            }
        }
        _ => {}
    }
    let rated = &node.kind;
    for (i, under) in node.under.iter().enumerate() {
        if i > 0 && matches!(node.kind, Kind::Ordered) {
            *text += &format!("{pad}  at most\n");
        }
        match under {
            Under::Number(x, unit) => *text += &format!("{pad}  {}\n", number(*x, unit)),
            Under::Fact(node) if !all && matches!(rated, Kind::Ratings) && node_open(node) => {}
            Under::Fact(node) => words(text, node, depth + 1, said, placement_said, all),
        }
    }
}
