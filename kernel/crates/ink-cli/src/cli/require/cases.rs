use super::*;
use ink::claims::{ClaimOptions, progress, run_asserts_starting, run_asserts_with};

struct CasesAsked {
    asked: Vec<J>,
    /// Resolved values at the given inputs, then at each asked case in order.
    values: Vec<(String, Vec<J>)>,
    not_allowed: Vec<J>,
    not_loaded: Vec<J>,
    stop_reason: Option<String>,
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
    let resolved = |v: &Session, name: &str| {
        v.doc.param_index(name).map(|k| n(v.ctx.params[k])).or_else(|| v.doc.texts.iter().find(|t| t.name == name).map(|t| json!(t.value))).unwrap_or(J::Null)
    };
    let mut values: Vec<_> = root.iter().map(|&(name, _)| (name.to_string(), vec![resolved(s, name)])).collect();
    let mut stop_reason = None;
    let by_place = |c: &Combo| J::Object(c.iter().map(|(k, c)| (k.clone(), json!({"case": c + 1}))).collect());
    // Cases may load different imports, but one answer must never combine
    // two revisions of the same source, even across an edit and undo.
    let mut revisions: std::collections::HashMap<_, _> = s.doc.files_to_watch().cloned().collect();
    let moment = a.moment()?;
    for (i, combo) in combos.iter().enumerate() {
        if ink::stop::reached() {
            break;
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
            Err(_) if ink::stop::reached() => break,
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
        // Scope can itself search (for example, for the bounds of a contact zone).
        // Only count a case once we have its answers to combine with earlier ones.
        let readings: Vec<_> = root.iter().map(|&(name, _)| resolved(&v, name)).collect();
        let scoped = ink::lang::command::claim_scope(&v, a).and_then(|scope| v.set_claim_scope(&scope));
        let checked = scoped.map_err(|e| InkError { message: here(&e.message), ..e }).and_then(|()| at_case(&at, v, waiting));
        if let Err(e) = checked {
            if e.open != Some(ink::lang::Open::Stopped) {
                return Err(e);
            }
            stop_reason = Some(e.message);
            break;
        }
        asked.push(J::Object(at));
        for ((_, seen), value) in values.iter_mut().zip(readings) {
            seen.push(value);
        }
    }
    let not_loaded = combos[asked.len() + not_allowed.len()..].iter().map(by_place).collect();
    Ok(Some(CasesAsked { asked, values, not_allowed, not_loaded, stop_reason }))
}

#[test]
fn stopping_at_an_alternate_case_keeps_the_earlier_cases() {
    let file = std::env::temp_dir().join(format!("ink-case-stop-{}.ink", std::process::id()));
    std::fs::write(&file, "(param n 1 (cases 3 4 5))").unwrap();
    let a = Args::parse(&["require".into(), file.to_string_lossy().into_owned()]);
    let view = session(registry(), &a).unwrap();
    let result = each_case(
        &view,
        &a,
        &mut json!({}),
        |_| {},
        |at, _, _| {
            if at["n"] == 4.0 {
                return Err(InkError::time_limit("case preparation"));
            }
            Ok(())
        },
    );
    std::fs::remove_file(file).unwrap();
    let cases = result.unwrap().unwrap();
    assert_eq!(cases.asked, [json!({"n": 3.0})]);
    assert_eq!(cases.values[0].1, [json!(1.0), json!(3.0)]);
    assert_eq!(cases.not_loaded, [json!({"n": {"case": 2}}), json!({"n": {"case": 3}})]);
}

/// The faults the electrical check looked for in what is wired in the design, beside the wirings' own claims.
fn electrical(v: &Session, a: &Args) -> Vec<Node> {
    let Some(root) = machine(v, a) else { return vec![] };
    let claim = |(name, mut fact): (Option<String>, Fact)| {
        fact.about = about(&name.unwrap_or_else(|| format!("wiring:{}/{}", fact.about.what, fact.about.on)), "");
        Node { asked: fact.about.clone(), lead: "", fact, terms: vec![], kind: Kind::Used, under: vec![], warnings: vec![], proof: None, covered: None, search: true }
    };
    crate::cli::wired::answers(v, &root).into_iter().map(claim).collect()
}

const NOT_LOADED: &str = "not checked at this case: the call's time limit (timeout_s) passed. A call with --param set to it checks it";

pub(super) struct Report {
    pub nodes: Vec<Node>,
    pub said: J,
    pub placed: Option<Result<Placed, String>>,
    pub unasked: Vec<(String, String)>,
    /// What is placed at each path that ratings were asked of, by its record.
    pub parts: HashMap<String, super::open::Part>,
    /// What a proof asks of the motors that no requirement does.
    pub motors: Vec<Node>,
    /// The motors placed at each case, beside those at the given inputs: `Package::motors`.
    pub placed_at: Vec<J>,
}

/// The motors at the given inputs and at every case, each claim the worst of them.
fn motors(v: &mut Session, a: &Args, inputs: &mut J, targets: &[String]) -> Result<(Vec<Node>, Vec<J>), InkError> {
    let first = asked_of_motors(v, targets)?;
    let (mut others, mut placed) = (vec![], vec![]);
    let cases = each_case(
        v,
        a,
        inputs,
        |_| (),
        |at, mut v, _| {
            let here: Vec<J> = targets.iter().flat_map(|of| registry().packages.iter().flat_map(|p| p.motors(&mut v, of)).collect::<Vec<_>>()).collect();
            placed.push(json!({"case": at, "motors": here}));
            others.push(asked_of_motors(&mut v, targets)?);
            Ok(())
        },
    )?;
    let Some(cases) = cases else { return Ok((first, placed)) };
    placed.extend(cases.not_loaded.iter().map(|at| json!({"case":at,"not_loaded":true})));
    let value = |n: &Node| n.proof.as_ref().and_then(|p| p["value"].as_f64());
    let mut least: Vec<(String, f64)> = vec![];
    for (name, x) in first.iter().chain(others.iter().flatten()).filter_map(|n| Some((&n.asked.what, value(n)?))) {
        match least.iter_mut().find(|(of, _)| of == name) {
            Some((_, low)) => *low = low.min(x),
            None => least.push((name.clone(), x)),
        }
    }
    let mut nodes = over_cases(first, others, &cases);
    for node in &mut nodes {
        if let (Some((_, low)), Some(proof)) = (least.iter().find(|(of, _)| *of == node.asked.what), &mut node.proof) {
            proof["value"] = json!(low);
        }
    }
    Ok((nodes, placed))
}

/// Asked beside the requirements, and none of them: `Package::motor_claims`.
fn asked_of_motors(v: &mut Session, targets: &[String]) -> Result<Vec<Node>, InkError> {
    let packages = &registry().packages;
    let claims: Vec<_> = targets.iter().flat_map(|of| packages.iter().flat_map(|p| p.motor_claims(v, of)).collect::<Vec<_>>()).collect();
    if claims.is_empty() {
        return Ok(vec![]);
    }
    let names: Vec<String> = claims.iter().map(|c| c.name.clone()).collect();
    let (params, before, own) = (param_names(v), v.held(), v.doc.asserts.len());
    v.doc.asserts.extend(claims);
    let report = run_asserts_with(v, &names, false, ClaimOptions::default(), None, |_| None);
    v.doc.asserts.truncate(own);
    v.put_back(before);
    Ok(report?.asserts.iter().map(|ans| proven(ans, &params)).collect())
}

/// Ask both kinds of requirement on the same loaded inputs. A case can add
/// or remove declarations, or even change the kind of a named requirement.
pub(super) fn ask(mut view: Session, a: &Args, imports: bool, inputs: &mut J, mut budget: Option<f64>) -> Result<Report, InkError> {
    let only: &[String] = a.opts.get("name").map_or(&[], Vec::as_slice);
    let res = a.cell("res")?;
    let mut said = json!({});
    scope_fields(&mut said, &view);
    progress(json!({"answer": said}));
    let mut omitted = std::collections::HashSet::new();
    let mut moments = vec![];
    let mut rails = Vec::new();
    let mut proofs = |v: &mut Session, case: Option<&J>| -> Result<Vec<Node>, InkError> {
        if !imports {
            let asks = v.doc.asked_of_file();
            omitted.extend(v.doc.asserts.iter().filter(|x| !asks(x)).map(|x| x.name.clone()));
            let mut requires = std::mem::take(&mut v.doc.requires);
            requires.retain(|r| {
                if r.within.is_none() && r.wired.is_none() || v.doc.is_own_file(&r.file) {
                    return true;
                }
                omitted.insert(r.name.clone());
                false
            });
            v.doc.requires = requires;
        }
        if a.get("stage") == Some("proof")
            && let Some(top) = a.get("target").or_else(|| v.doc.default_target_name()).map(str::to_owned)
        {
            for why in v.rail_travel(&top)? {
                rails.push(case.map_or_else(|| why.clone(), |at| format!("case {at}: {why}")));
            }
        }
        let mut wired = electrical(v, a);
        // Ratings and wirings are asked elsewhere: what is left names a proof, or nothing at all.
        let rated = v.doc.requires.iter().filter(|r| r.within.is_some()).map(|r| r.name.clone());
        let elsewhere: Vec<String> = rated.chain(wired.iter().map(|w| w.asked.what.clone())).collect();
        let is = |n: &str, names: &[String]| names.iter().any(|name| ink::lang::matches(n, name));
        let proofs: Vec<String> = v.doc.asserts.iter().map(|x| x.name.clone()).collect();
        let picked: Vec<String> = only.iter().filter(|n| is(n, &proofs) || !is(n, &elsewhere)).cloned().collect();
        if case.is_none() && picked.iter().any(|n| !is(n, &proofs)) {
            let unchecked: Vec<String> = v.doc.unchecked_claims()?.into_iter().map(|x| x.name).collect();
            if let Some(n) = picked.iter().find(|n| !is(n, &proofs) && !is(n, &unchecked)) {
                return Err(ink::claims::no_requirement(n, proofs.iter().chain(&unchecked).chain(&elsewhere).map(String::as_str)));
            }
        }
        wired.retain(|n| ink::claims::picked(only, &n.asked.what));
        if !only.is_empty() && picked.is_empty() {
            return Ok(wired);
        }
        let names = param_names(v);
        // Imported proofs use their declaring file's clock. Restore this case's
        // start pose and span before checking placement and load ratings.
        let before = v.held();
        // The editor budgets the search, once across all cases. Loading and
        // scoping the model happen before that budget starts.
        let begin = || {
            if let Some(seconds) = budget.take() {
                crate::set_deadline(Some(seconds));
            }
        };
        let report =
            run_asserts_starting(v, &picked, !imports, ClaimOptions { res, ..Default::default() }, case, begin, |ans| case.is_none().then(|| row(&proven(ans, &names), "")))?;
        v.put_back(before);
        for ans in &report.asserts {
            if let Some(t) = ans.check.one_moment {
                let at = (format!("claim {}", ans.name), t);
                if !moments.contains(&at) {
                    moments.push(at);
                }
            }
        }
        Ok(report.asserts.iter().map(|ans| proven(ans, &names)).chain(wired).collect())
    };
    let mut placed = None;
    let mut unasked = vec![];
    let mut ratings = |mut v: Session, given: bool| -> Result<(Vec<Node>, Session), InkError> {
        if !v.doc.requires.iter().any(|r| r.within.is_some() && ink::claims::picked(only, &r.name)) {
            return Ok((vec![], v));
        }
        if a.get("t").is_some() {
            return Err(InkError::msg("ink require answers a requirement of ratings over the file's (t-span) or --t-span A:B, not at one moment: --t is not read"));
        }
        if given {
            placed = Some(placement(&mut v, a.get("target")));
        } else if placed.is_none() {
            placed = Some(Err("ratings declared only at alternate inputs".into()));
        }
        let (nodes, left, v) = answer(v, only)?;
        for part in left {
            if !unasked.contains(&part) {
                unasked.push(part);
            }
        }
        Ok((nodes, v))
    };
    let mut parts = HashMap::new();
    let mut tops: Vec<String> = view.doc.requires.iter().filter_map(|r| Some(r.within.as_ref()?.split('/').next()?.to_string())).chain(machine(&view, a)).collect();
    tops.dedup();
    tops.iter().for_each(|top| open::parts(&view.doc, top, top, &mut parts));
    let ours = |a: &&ink::lang::Assembly| a.unlaid && (imports || view.doc.is_own_file(&a.file));
    let unlaid: Vec<String> = view.doc.assemblies.iter().filter(ours).map(|a| a.name.clone()).collect();
    let first = proofs(&mut view, None)?;
    let rows = first.len();
    let done = std::cell::Cell::new(rows);
    let total = |waiting: usize| progress(json!({"total": done.get() + waiting * rows, "of": "requirements", "kept": true}));
    let mut alternatives = vec![];
    let cases = each_case(&view, a, inputs, total, |at, mut v, waiting| {
        let checks = proofs(&mut v, Some(&J::Object(at.clone())))?;
        done.set(done.get() + checks.len());
        total(waiting);
        let (mut nodes, _) = ratings(v, false)?;
        nodes.extend(checks);
        alternatives.push(nodes);
        Ok(())
    })?;
    if !rails.is_empty() {
        said["rail_travel_unchecked"] = json!(rails);
    }
    let (before, own) = (view.held(), view.doc.asserts.len());
    let (mut nodes, mut view) = ratings(view, true)?;
    // Last: nobody wrote these down, and what time is left is theirs.
    view.doc.asserts.truncate(own);
    view.put_back(before);
    let (motors, placed_at) = match a.opts.get("motors") {
        Some(of) => motors(&mut view, a, inputs, of)?,
        None => (vec![], vec![]),
    };
    nodes.extend(first);
    if let Some(note) = ink::claims::one_moment_note(&moments) {
        said["motion_at_one_pose"] = json!(true);
        said["note"] = json!(note);
    }
    if !omitted.is_empty() {
        said["imported_not_run"] = json!(omitted.len());
    }
    if !unlaid.is_empty() {
        said["wires_not_laid"] = json!(unlaid);
        said["wires_not_laid_note"] = json!("The design places these assemblies nowhere, so their wires were not laid, and nothing was asked of them.");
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
        if let Some(reason) = cases.stop_reason {
            said["reason"] = json!(reason);
        }
    }
    Ok(Report { nodes, said, placed, unasked, parts, motors, placed_at })
}

// Keep the first declaration on ties. Within a pass, a limitation in any
// case must survive even when the default answer needed no such caveat.
fn priority(n: &Node, critical: bool) -> u8 {
    match n.fact.held {
        Some(Verdict::No) => 6,
        Some(Verdict::NotSettled(Unsettled::Hangs)) if critical => 5,
        Some(Verdict::NotAvailable(_)) if n.fact.safety_critical => 4,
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
    // An alternate supply can put an otherwise routine contact on mains.
    // Preserve a conditional fault ahead of the missing rating in that case.
    let critical = group.iter().any(|(_, n)| n.fact.safety_critical);
    let selected = group.iter().enumerate().min_by_key(|(_, (_, n))| std::cmp::Reverse(priority(n, critical))).expect("a declaration").0;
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
    let proof = evidence(&mut group, selected, cases, critical);
    let (index, mut node) = group.swap_remove(selected);
    node.proof = Some(proof);
    // The same contact can need a different manufacturer's rating at each
    // supply voltage. A lower voltage still needs its own answer before
    // the contact is covered across all of the design's cases.
    if node.fact.safety_critical {
        for (_, other) in group.into_iter().filter(|(_, n)| matches!(n.fact.held, Some(Verdict::NotAvailable(_)))) {
            node.fact.lacks.extend(other.fact.lacks);
            node.fact.after.extend(other.fact.after);
        }
        node.fact.lacks.sort();
        node.fact.lacks.dedup();
        node.fact.after.sort();
        node.fact.after.dedup();
    }
    if index > 0 {
        let case = &cases.asked[index - 1];
        node.fact.notes.push(if at_values { format!("the worst of its cases: at the case {case}") } else { format!("made at the case {case}, not at the params' values") });
    }
    node.fact.covers = covers;
    left.extend(cases.not_allowed.iter().map(|c| format!("the case {}: not asked there, {}", c["case"], c["why"].as_str().unwrap_or_default())));
    left.extend(cases.not_loaded.iter().map(|c| format!("the case {c}: not checked before the call's time limit passed")));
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
fn evidence(group: &mut [(usize, Node)], selected: usize, cases: &CasesAsked, critical: bool) -> J {
    let (first, default) = &group[0];
    let chosen = &group[selected].1;
    let at_values = *first == 0;
    fn claim(n: &Node) -> Option<&J> {
        n.proof.as_ref().map(|r| &r["claim"])
    }
    let same = group.iter().all(|(_, n)| claim(n) == claim(chosen));
    // Inconclusive answers carry their own reason and retry advice.
    let open = |n: &Node| n.fact.held.is_some_and(Verdict::open);
    // A case may change the applied load without changing the claim.
    let same_setup = default.proof.as_ref().and_then(|p| p.get("setup")) == chosen.proof.as_ref().and_then(|p| p.get("setup"));
    let use_default = selected == 0 || (at_values && same_setup && claim(default) == claim(chosen) && !open(default) && !open(chosen));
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
        if critical && !node.fact.lacks.is_empty() {
            child["lacks"] = say::lacks(&node.fact);
            child["notes"] = json!(node.fact.notes);
        }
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
