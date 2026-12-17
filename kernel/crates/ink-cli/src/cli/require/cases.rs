use super::*;
use ink::claims::{ClaimOptions, progress, run_asserts_with};

struct CasesAsked {
    asked: Vec<J>,
    /// Resolved values at the given inputs, then at each loaded case in order.
    values: Vec<(String, Vec<J>)>,
    not_allowed: Vec<J>,
    not_loaded: Vec<J>,
}

fn each_case(
    s: &Session,
    a: &Args,
    inputs: &mut J,
    total: impl Fn(usize),
    mut at_case: impl FnMut(&serde_json::Map<String, J>, Session, usize) -> Result<(), InkError>,
) -> Result<Option<CasesAsked>, InkError> {
    type Combo = std::collections::BTreeMap<String, usize>;
    let given = ink::lang::command::param_args(a)?;
    let set = |n: &str| given.values.iter().any(|(k, _)| k == n);
    let root: Vec<(&str, usize)> = s.doc.cases.iter().filter(|(n, _)| !set(n)).map(|(n, c)| (n.as_str(), c.len())).collect();
    if root.is_empty() {
        return Ok(None);
    }
    if root.iter().try_fold(1usize, |k, (_, c)| k.checked_mul(c + 1)).is_none_or(|k| k - 1 > ink::claims::MOST_CASES) {
        return Err(InkError::msg(format!("the params' cases make more than the {} combinations one run asks: declare fewer, or set one with --param", ink::claims::MOST_CASES)));
    }
    let mut combos = vec![Combo::new()];
    for (p, k) in &root {
        combos = combos
            .iter()
            .flat_map(|c| {
                std::iter::once(c.clone()).chain((0..*k).map(|i| {
                    let mut c = c.clone();
                    c.insert(p.to_string(), i);
                    c
                }))
            })
            .collect();
    }
    combos.remove(0);
    combos.sort_by_key(Combo::len);
    let shown = |g: &ink::lang::Given| g.text.as_deref().map_or_else(|| n(g.value), |t| json!(t));
    total(combos.len());
    let (mut asked, mut not_allowed): (Vec<J>, Vec<J>) = (Vec::new(), Vec::new());
    let mut values: Vec<_> = root.iter().map(|&(name, _)| (name.to_string(), vec![])).collect();
    let mut record = |v: &Session| {
        for (name, seen) in &mut values {
            let value = v.doc.param_index(name).map(|k| n(v.ctx.params[k])).or_else(|| v.doc.texts.iter().find(|t| t.name == *name).map(|t| json!(t.value)));
            seen.push(value.unwrap_or(J::Null));
        }
    };
    record(s);
    let mut not_loaded: Vec<J> = Vec::new();
    let by_place = |c: &Combo| J::Object(c.iter().map(|(k, c)| (k.clone(), json!({"case": c + 1}))).collect());
    // Cases may load different imports, but one answer must never combine
    // two revisions of the same source, even across an edit and undo.
    let mut revisions: std::collections::HashMap<_, _> = s.doc.files_to_watch().cloned().collect();
    let moment = a.moment()?;
    for (i, combo) in combos.iter().enumerate() {
        if ink::stop::reached() {
            not_loaded.push(by_place(combo));
            continue;
        }
        let waiting = combos.len() - i - 1;
        let changes: Vec<(String, ink::lang::Given)> = combo.iter().map(|(k, c)| (k.clone(), ink::lang::Given::case(*c))).collect();
        let load = json!({"load": by_place(combo)});
        ink::claims::progress(json!({"running": load}));
        let start = std::time::Instant::now();
        let here = |m: &str| format!("at the cases {}: {m}", load["load"]);
        let loaded = s.reload_at_reading(&changes, moment, |(path, key)| {
            match revisions.get(path) {
                Some(prior) if prior != key => return Err(InkError::msg(format!("{} changed while checking cases. Run the check again", path.display()))),
                Some(_) => {}
                None => {
                    let name = path.to_str().ok_or_else(|| InkError::msg("case source path is not UTF-8"))?;
                    inputs["case_sources"][name] = json!(key.map(|k| format!("{k:032x}")));
                    revisions.insert(path.clone(), *key);
                }
            }
            Ok(())
        });
        let mut v = match loaded {
            Err(_) if ink::stop::reached() => {
                not_loaded.push(by_place(combo));
                continue;
            }
            r => r.map_err(|e| InkError { message: here(&e.message), ..e })?,
        };
        let refused = !v.doc.refused.is_empty();
        let declares = |p: &str| v.doc.cases.iter().any(|(c, _)| c == p);
        if let Some((p, _)) = v.doc.cases.iter().find(|(p, _)| !set(p) && !root.iter().any(|(r, _)| r == p)) {
            return Err(InkError::msg(here(&ink::claims::cases_not_everywhere(p, "is declared at this combination but not at the params' values"))));
        }
        if let Some((p, first, at_load)) = v.doc.cases.iter().find_map(|(p, c)| root.iter().find(|(r, k)| r == p && *k != c.len()).map(|(_, k)| (p, *k, c.len()))) {
            return Err(InkError::msg(here(&ink::claims::cases_count_changes(p, first, at_load))));
        }
        if let Some((p, _)) = root.iter().find(|(p, _)| !refused && !declares(p)) {
            return Err(InkError::msg(here(&ink::claims::cases_not_everywhere(p, "is declared at the params' values but not at this combination"))));
        }
        let took: std::collections::BTreeMap<&String, ink::lang::Given> =
            v.overrides.iter().filter(|(_, g)| g.case.is_some() && (g.text.is_some() || g.value.is_finite())).map(|(k, g)| (k, g.clone())).collect();
        let at: serde_json::Map<String, J> = combo.iter().map(|(k, c)| (k.clone(), took.get(k).map_or_else(|| json!({"case": c + 1}), shown))).collect();
        ink::claims::progress(json!({"loaded": load, "values": J::Object(at.clone()), "ms": start.elapsed().as_secs_f64() * 1e3}));
        if refused {
            let why: Vec<String> = v.doc.refused.iter().map(|(p, t, r)| r.said(p, t)).collect();
            not_allowed.push(json!({"case": J::Object(at), "why": why.join("; ")}));
            total(waiting);
            continue;
        }
        asked.push(J::Object(at.clone()));
        record(&v);
        let scoped = ink::lang::command::claim_scope(&v, a).and_then(|scope| v.set_claim_scope(&scope));
        scoped.map_err(|e| InkError { message: here(&e.message), ..e })?;
        at_case(&at, v, waiting)?;
    }
    Ok(Some(CasesAsked { asked, values, not_allowed, not_loaded }))
}

const NOT_LOADED: &str = "not checked at this case: the call's time limit (timeout_s) passed before it was loaded. A call with --param set to it checks it";

pub(super) struct Report {
    pub nodes: Vec<Node>,
    pub said: J,
    pub placed: Option<Result<Placed, String>>,
    pub unasked: Vec<(String, String)>,
}

/// Ask both kinds of requirement on the same loaded inputs. A case can add
/// or remove declarations, or even change the kind of a named requirement.
pub(super) fn ask(mut view: Session, a: &Args, imports: bool, inputs: &mut J) -> Result<Report, InkError> {
    let only: &[String] = a.opts.get("name").map_or(&[], Vec::as_slice);
    let res = a.cell("res")?;
    let mut said = json!({});
    scope_fields(&mut said, &view);
    progress(json!({"answer": said}));
    let mut omitted = std::collections::HashSet::new();
    let mut moments = vec![];
    let mut proofs = |v: &mut Session, case: Option<&J>| -> Result<Vec<Node>, InkError> {
        if !imports {
            omitted.extend(v.doc.asserts.iter().filter(|x| !v.doc.is_own(x)).map(|x| x.name.clone()));
            let mut requires = std::mem::take(&mut v.doc.requires);
            requires.retain(|r| {
                if r.within.is_none() || v.doc.is_own_file(&r.file) {
                    return true;
                }
                omitted.insert(r.name.clone());
                false
            });
            v.doc.requires = requires;
        }
        let picked: Vec<_> = only.iter().filter(|n| !v.doc.requires.iter().any(|r| r.within.is_some() && r.name == **n)).cloned().collect();
        if !only.is_empty() && picked.is_empty() {
            return Ok(vec![]);
        }
        let names = param_names(v);
        // Imported proofs use their declaring file's clock. Restore this case's
        // start pose and span before checking placement and load ratings.
        let before = imports.then(|| v.held());
        let report = run_asserts_with(v, &picked, !imports, ClaimOptions { res, ..Default::default() }, case, |ans| case.is_none().then(|| row(&proven(ans, &names), "")))?;
        if let Some(before) = before {
            v.put_back(before);
        }
        for ans in &report.asserts {
            if let Some(t) = ans.check.one_moment {
                let at = (format!("claim {}", ans.name), t);
                if !moments.contains(&at) {
                    moments.push(at);
                }
            }
        }
        Ok(report.asserts.iter().map(|ans| proven(ans, &names)).collect())
    };
    let mut placed = None;
    let mut unasked = vec![];
    let mut ratings = |mut v: Session, given: bool| -> Result<Vec<Node>, InkError> {
        if !v.doc.requires.iter().any(|r| r.within.is_some() && ink::claims::picked(only, &r.name)) {
            return Ok(vec![]);
        }
        if a.get("t").is_some() {
            return Err(InkError::msg("ink require answers a requirement of ratings over the file's (t-span) or --t-span A:B, not at one moment: --t is not read"));
        }
        if given {
            placed = Some(placement(&mut v));
        } else if placed.is_none() {
            placed = Some(Err("ratings declared only at alternate inputs".into()));
        }
        let (nodes, left) = answer(v, only)?;
        for part in left {
            if !unasked.contains(&part) {
                unasked.push(part);
            }
        }
        Ok(nodes)
    };
    let first = proofs(&mut view, None)?;
    let rows = first.len();
    let done = std::cell::Cell::new(rows);
    let total = |waiting: usize| progress(json!({"total": done.get() + waiting * rows, "of": "requirements", "kept": true}));
    let mut alternatives = vec![];
    let cases = each_case(&view, a, inputs, total, |at, mut v, waiting| {
        let checks = proofs(&mut v, Some(&J::Object(at.clone())))?;
        done.set(done.get() + checks.len());
        total(waiting);
        let mut nodes = ratings(v, false)?;
        nodes.extend(checks);
        alternatives.push(nodes);
        Ok(())
    })?;
    let mut nodes = ratings(view, true)?;
    nodes.extend(first);
    if let Some(note) = ink::claims::one_moment_note(&moments) {
        said["note"] = json!(note);
    }
    if !omitted.is_empty() {
        said["imported_not_run"] = json!(omitted.len());
    }
    if let Some(cases) = cases {
        nodes = over_cases(nodes, alternatives, &cases);
        said["cases"] = J::Array(cases.asked);
        if !cases.not_allowed.is_empty() {
            said["cases_not_allowed"] = J::Array(cases.not_allowed);
        }
        if !cases.not_loaded.is_empty() {
            said["cases_not_loaded"] = J::Array(cases.not_loaded);
        }
    }
    Ok(Report { nodes, said, placed, unasked })
}

// Keep the first declaration on ties. Within a pass, a limitation in any
// case must survive even when the default answer needed no such caveat.
fn priority(n: &Node) -> u8 {
    match n.fact.held {
        Some(Verdict::No) => 4,
        Some(Verdict::Yes) if n.covered.as_ref().is_some_and(|c| !c.whole()) => 2,
        Some(Verdict::Yes) if n.fact.covers.iter().any(|(_, c)| *c == Covers::One) => 1,
        Some(Verdict::Yes) => 0,
        _ => 3,
    }
}

fn over_cases(first: Vec<Node>, alternatives: Vec<Vec<Node>>, cases: &CasesAsked) -> Vec<Node> {
    let mut groups: Vec<Vec<(usize, Node)>> = vec![];
    for (i, batch) in std::iter::once(first).chain(alternatives).enumerate() {
        for node in batch {
            if let Some(group) = groups.iter_mut().find(|g| g[0].1.asked == node.asked) {
                group.push((i, node));
            } else {
                groups.push(vec![(i, node)]);
            }
        }
    }
    groups.into_iter().map(|g| combine(g, cases)).collect()
}

fn combine(mut group: Vec<(usize, Node)>, cases: &CasesAsked) -> Node {
    let selected = group.iter().enumerate().min_by_key(|(_, (_, n))| std::cmp::Reverse(priority(n))).expect("a declaration").0;
    let strength = group
        .iter()
        .map(|(_, n)| n.fact.strength)
        .min_by_key(|s| match s {
            Some(Strength::Estimated) => 0,
            None => 1,
            Some(Strength::ToAccuracy) => 2,
            Some(Strength::Proven) => 3,
        })
        .flatten();
    let mut covers: Vec<(String, Covers)> = vec![];
    let mut left = Vec::new();
    for (_, n) in &group {
        for (variable, how) in &n.fact.covers {
            match covers.iter_mut().find(|(name, _)| name == variable) {
                Some((_, c)) => *c = (*c).min(*how),
                None => covers.push((variable.clone(), *how)),
            }
        }
        left.extend(n.fact.left_out.iter().cloned());
    }
    for (param, values) in &cases.values {
        if covers.iter().any(|(key, c)| key == param && *c == Covers::One) {
            continue;
        }
        let distinct = group.iter().map(|(i, _)| &values[*i]).collect::<std::collections::HashSet<_>>();
        covers.retain(|(key, _)| key != param);
        if !distinct.contains(&J::Null) {
            covers.push((param.clone(), Covers::These(distinct.len())));
        }
    }
    let at_values = group[0].0 == 0;
    let proof = evidence(&mut group, selected, cases);
    let (index, mut node) = group.swap_remove(selected);
    node.proof = Some(proof);
    if index > 0 {
        let case = &cases.asked[index - 1];
        node.fact.notes.push(if at_values { format!("the worst of its cases: at the case {case}") } else { format!("made at the case {case}, not at the params' values") });
    }
    node.fact.covers = covers;
    left.extend(cases.not_allowed.iter().map(|c| format!("the case {}: not asked there, {}", c["case"], c["why"].as_str().unwrap_or_default())));
    left.extend(cases.not_loaded.iter().map(|c| format!("the case {c}: not loaded before the call's time limit passed")));
    node.fact.left_out = dedup(left);
    if !cases.not_loaded.is_empty() && node.fact.held == Some(Verdict::Yes) {
        node.fact.held = Some(Verdict::Stopped);
    }
    // A pass needs every case. One counterexample suffices for a failure.
    node.fact.strength = match node.fact.held {
        Some(Verdict::Yes) => strength,
        Some(Verdict::No) => node.fact.strength,
        _ => None,
    };
    node
}

// The summary keeps the measurement at the given inputs when the expression
// is unchanged. A different declaration must travel with its own evidence.
fn evidence(group: &mut [(usize, Node)], selected: usize, cases: &CasesAsked) -> J {
    let (first, default) = &group[0];
    let chosen = &group[selected].1;
    let at_values = *first == 0;
    fn claim(n: &Node) -> Option<&J> {
        n.proof.as_ref().map(|r| &r["claim"])
    }
    let same = group.iter().all(|(_, n)| claim(n) == claim(chosen));
    // Inconclusive answers carry their own reason and retry advice.
    let open = |n: &Node| n.fact.held.is_some_and(Verdict::open);
    let use_default = selected == 0 || (at_values && claim(default) == claim(chosen) && !open(default) && !open(chosen));
    let mut row = (if use_default { default } else { chosen }).proof.clone().unwrap_or_else(|| json!({}));
    let mut accuracy = row["accuracy"].as_f64();
    if let Some(proof) = &chosen.proof {
        let status = if !cases.not_loaded.is_empty() && proof["status"] == "holds" { json!("unknown") } else { proof["status"].clone() };
        if !at_values || row["status"] != status {
            let fields = row.as_object_mut().expect("a proof");
            fields.remove("held");
            fields.remove("near");
        }
        row["status"] = status;
    }
    if !at_values {
        row["at_values"] = json!(false);
        let fields = row.as_object_mut().expect("a row");
        fields.remove("ms");
        fields.remove("cached");
    }
    let mut children = vec![];
    for (index, node) in group {
        let mut child = node.proof.take().unwrap_or_else(|| json!({"verdict": node.fact.held.map(verdict), "source": node.fact.from}));
        accuracy = accuracy.zip(child["accuracy"].as_f64()).map(|(a, b)| a.max(b));
        if *index == 0 {
            row["at_values_result"] = if use_default && child["status"].is_string() { json!({"status": child["status"], "accuracy": child["accuracy"]}) } else { child };
            continue;
        }
        let repeated = child["source"] == row["source"];
        let fields = child.as_object_mut().expect("a row");
        if repeated {
            fields.remove("source");
        }
        if same {
            fields.remove("claim");
        }
        for k in ["name", "ms", "cached"] {
            fields.remove(k);
        }
        child["case"] = cases.asked[*index - 1].clone();
        children.push(child);
    }
    if row["status"].is_string() {
        row["accuracy"] = if cases.not_loaded.is_empty() { json!(accuracy) } else { J::Null };
    }
    children.extend(cases.not_loaded.iter().map(|case| json!({"case": case, "status": "unknown", "accuracy": null, "hint": NOT_LOADED})));
    if !children.is_empty() {
        row["cases"] = J::Array(children);
    }
    row
}
