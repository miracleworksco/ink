use super::*;

fn joint_limit<'a>(name: &'a str, terms: &[(String, u32)]) -> Option<&'a str> {
    // User-written requirements can have the same prefix but have no generated terms.
    match terms.first()?.0.as_str() {
        "drive" => name.strip_prefix("limits:"),
        "rate" => name.strip_prefix("speed-limits:"),
        _ => None,
    }
}

/// A coupling can release a joint only when placed. Find all enclosing assemblies
/// even when only one limit was requested, without applying their springs to other claims.
fn released_limits<'a>(doc: &mut crate::Doc, springs: Option<&crate::SpringMotion>, limits: impl Iterator<Item = &'a str>) -> std::collections::HashMap<String, Vec<String>> {
    use std::collections::{HashMap, HashSet};
    let mut released = HashMap::<String, Vec<String>>::new();
    if !doc.ext.iter().any(|e| e.head == "springs") {
        return released;
    }
    let mut todo: Vec<_> = limits.filter_map(|p| p.rsplit_once('/').map(|(owner, _)| owner)).collect();
    if todo.is_empty() {
        return released;
    }
    let mut parents = HashMap::<&str, Vec<&str>>::new();
    for a in &doc.assemblies {
        for i in &a.instances {
            parents.entry(&i.child).or_default().push(&a.name);
        }
    }
    let mut seen = HashSet::new();
    let mut other = Vec::new();
    let default = doc.default_target_name();
    while let Some(owner) = todo.pop() {
        if !seen.insert(owner) {
            continue;
        }
        if let Some(above) = parents.get(owner) {
            todo.extend(above.iter().copied());
        } else if Some(owner) != default {
            other.push(owner.to_owned());
        }
    }
    let extra = if other.is_empty() { None } else { doc.spring_motion_for(other.iter().map(String::as_str)) };
    for path in springs.into_iter().chain(extra.as_ref()).flat_map(|s| &s.joints) {
        if let Some((parent, joint)) = path.rsplit_once('/')
            && let Some(owner) = doc.target(parent)
        {
            let paths = released.entry(format!("{}/{joint}", owner.def)).or_default();
            if !paths.contains(path) {
                paths.push(path.clone());
            }
        }
    }
    released
}

pub fn run_asserts(v: &mut ModelView, only: Option<&str>, own: bool, opts: ClaimOptions) -> Result<AssertReport, InkError> {
    let only: Vec<String> = only.into_iter().map(String::from).collect();
    run_asserts_with(v, &only, own, opts, None, |_| None)
}

/// Whether a requirement is one of those asked for by name, or `only` names none. A `*` in a name stands for any run of characters.
pub fn picked(only: &[String], name: &str) -> bool {
    only.is_empty() || only.iter().any(|n| crate::matches(n, name))
}

/// That none is called so is an error, and says that nothing was asked: it must not read as nothing found wrong.
pub fn no_requirement<'a>(asked: &str, names: impl Iterator<Item = &'a str> + Clone) -> InkError {
    let what = if asked.contains('*') { format!("no requirement's name matches '{asked}'") } else { format!("no requirement named '{asked}'") };
    InkError { hint: Some(crate::nearest(asked, "its requirements", names)), ..InkError::msg(format!("{what}, so nothing was checked")) }
}

pub fn one_moment_note(asked: &[(String, f64)]) -> Option<String> {
    let mut at: Vec<(f64, Vec<&str>)> = Vec::new();
    for (what, t) in asked {
        match at.iter_mut().find(|m| m.0 == *t) {
            Some(m) => m.1.push(what),
            None => at.push((*t, vec![what])),
        }
    }
    let each: Vec<String> = at.iter().map(|(t, ws)| format!("{} at t = {t}", ws.join(", "))).collect();
    (!each.is_empty()).then(|| format!("answered at one moment only, though each reads t and no (t-span) covers it: {}. Add (t-span a b) or use --t-span", each.join("; ")))
}

pub fn run_asserts_with(
    v: &mut ModelView,
    only: &[String],
    own: bool,
    opts: ClaimOptions,
    case: Option<&serde_json::Value>,
    row: impl Fn(&AssertResult) -> Option<serde_json::Value>,
) -> Result<AssertReport, InkError> {
    run_asserts_starting(v, only, own, opts, case, || {}, row)
}

/// Call `begin` at the first claim, after resolving the names and preparing any estimates.
pub fn run_asserts_starting(
    v: &mut ModelView,
    only: &[String],
    own: bool,
    opts: ClaimOptions,
    case: Option<&serde_json::Value>,
    begin: impl FnOnce(),
    row: impl Fn(&AssertResult) -> Option<serde_json::Value>,
) -> Result<AssertReport, InkError> {
    v.scope_question()?;
    let mut not_checked = v.doc.unchecked_claims()?;
    let (asks, span_of) = (v.doc.asked_of_file(), v.doc.claim_span());
    // Resolve requested names once at the given inputs. A conditional
    // declaration need not exist in every alternate case.
    if case.is_none() {
        for n in only {
            let mut meant = v.doc.asserts.iter().filter(|x| crate::matches(n, &x.name)).peekable();
            if let Some(first) = meant.peek().copied() {
                if own && !meant.any(&asks) {
                    let (name, at) = (&first.name, format!("{}:{}", first.file, first.line));
                    return Err(InkError::msg(format!("requirement '{name}' is imported (from {at}): --imports asks its imports' too")));
                }
            } else if !not_checked.iter().any(|x| crate::matches(n, &x.name)) {
                return Err(no_requirement(n, v.doc.asserts.iter().map(|x| x.name.as_str()).chain(not_checked.iter().map(|x| x.name.as_str()))));
            }
        }
    }
    not_checked.retain(|x| picked(only, &x.name));
    let imported_not_run = own.then(|| v.doc.asserts.iter().filter(|x| !asks(x)).count());
    let list: Vec<_> = v.doc.asserts.iter().enumerate().filter(|(_, x)| picked(only, &x.name) && (!own || asks(x))).map(|(k, x)| (k, x.clone(), span_of(x))).collect();
    let springs = v.doc.spring_motion();
    let released = released_limits(&mut v.doc, springs.as_ref(), list.iter().filter_map(|(_, x, _)| joint_limit(&x.name, &x.terms)));
    let mut asserts: Vec<AssertResult> = Vec::new();
    let mut proofs = std::collections::HashMap::new();
    if case.is_none() {
        progress(serde_json::json!({"total": list.len() + not_checked.len(), "of": "requirements", "kept": true}));
        if ink_kernel::progress::reporting() {
            let ks: Vec<usize> = list.iter().map(|x| x.0).collect();
            let fields: Vec<u32> = ks.iter().flat_map(|&k| crate::cost::sketched(v, k)).collect();
            let sk = crate::cost::Sketches::surveyed(v, &fields);
            let mut each = serde_json::Map::new();
            for k in ks {
                let name = v.doc.asserts[k].name.clone();
                each.insert(name, crate::cost::of_assert(v, &sk, k, opts.res).map_or(serde_json::Value::Null, |c| c.json()));
            }
            progress(serde_json::json!({"estimates": each}));
        }
    }
    let report_done = |a: &AssertResult| {
        let mut done = serde_json::json!({"done": a.name, "status": a.check.status.as_str(), "ms": a.ms});
        if let Some(c) = case {
            done["case"] = c.clone();
        }
        if let Some(r) = row(a) {
            if let Some(verdict) = r.get("verdict") {
                done["status"] = verdict.clone();
            }
            done["row"] = r;
        }
        progress(done);
    };
    let unchecked = |name, claim, source, declared_at, evidence| AssertResult {
        name,
        claim,
        setup: None,
        source,
        declared_at,
        check: checked(Status::Unknown, evidence).estimate(),
        ms: 0.0,
        res: None,
        terms: Vec::new(),
        cached: false,
        accuracy_by: None,
        at_witness: Vec::new(),
    };
    if !list.is_empty() {
        begin();
    }
    let mut motion_stopped = false;
    for (k, x, span) in list {
        let source = format!("{}:{}", x.file, x.line);
        let crate::AssertDef { name, text: claim, claim: c, bound, res: own_res, accuracy: tol, quantity, terms, fixed, .. } = x;
        // Switching to an import's clock can time out checking contact zones.
        // Name every remaining claim without using a half-prepared view.
        let skipped = if motion_stopped {
            Some(Evidence::Stopped)
        } else if let Err(e) = v.motion_over(span) {
            if e.open != Some(crate::Open::Stopped) {
                return Err(InkError { message: format!("requirement '{name}' ({source}): {}", e.message), ..e });
            }
            motion_stopped = true;
            Some(Evidence::Unsolved(e))
        } else {
            // What a wire is cut, laid and fitted by was read as numbers: the claim reads none of what they may turn on.
            v.doc.either.as_ref().filter(|_| name.starts_with("wiring:")).map(|why| Evidence::Unsolved(InkError::msg(why.clone())))
        };
        if let Some(reason) = skipped {
            let declared_at = v.doc.claim_declarations.get(&name).cloned();
            let result = unchecked(name, claim, source, declared_at, reason);
            report_done(&result);
            asserts.push(result);
            continue;
        }
        let c = v.doc.claim_at(&c, bound, &v.ctx);
        let roots: Vec<u32> = v.doc.claim_roots(&c).into_iter().chain(bound).collect();
        let mut running = serde_json::json!({"running": name});
        if let Some(c) = case {
            running["case"] = c.clone();
        }
        let ranged = v.ranged_reads(&roots);
        if !ranged.is_empty() {
            running["ranged"] = ranged.iter().map(|&(k, s)| (v.doc.params[k as usize].name.clone(), serde_json::json!([s.0, s.1]))).collect::<serde_json::Map<_, _>>().into();
        }
        progress(running);
        let res = claim_res(own_res, opts.res);
        let accuracy_by = accuracy_by(v, &c, tol, opts.accuracy);
        let start = std::time::Instant::now();
        let count = || {
            use std::sync::atomic::Ordering::Relaxed;
            (ink_kernel::cache::MISSES.load(Relaxed), ink_kernel::cache::HITS.load(Relaxed))
        };
        let before = count();
        let released_joint = joint_limit(&name, &terms).and_then(|joint| released.get(joint));
        let key = match c {
            Claim::Value(f, Cmp::Ge, 0.0) if !terms.is_empty() && bound.is_none() && !own && only.is_empty() && !ink_kernel::stop::reached() => {
                let fields: Vec<_> = std::iter::once(f).chain(terms.iter().map(|(_, n)| *n)).collect();
                v.doc.solves_read(&fields).is_empty().then(|| {
                    (
                        f,
                        terms.clone(),
                        fixed.clone(),
                        tol.map(f64::to_bits),
                        quantity,
                        own_res.map(f64::to_bits),
                        v.ctx.t.to_bits(),
                        v.motion.map(|(a, b)| (a.to_bits(), b.to_bits())),
                    )
                })
            }
            _ => None,
        };
        let previous = key.as_ref().and_then(|k| proofs.get(k)).map(|&i: &usize| &asserts[i]);
        let reused = previous.is_some();
        let operands = match &c {
            Claim::Disjoint(p, q) | Claim::Subset(p, q) | Claim::Touches(p, q) | Claim::Clearance(p, q, _) => vec![*p, *q],
            Claim::Empty(f) | Claim::Point { f, .. } => vec![*f],
            Claim::Print(p) => vec![p.shape],
            _ => Vec::new(),
        };
        let metric = match &c {
            Claim::Metric { metric, .. } if metric.shape.is_none() => Some(metric.clone()),
            _ => None,
        };
        let (check, terms) = if let Some(a) = previous {
            (a.check.clone(), a.terms.clone())
        } else {
            let opts = ClaimOptions { simulated_screw_rate: v.doc.simulated_screw_rates.get(&k).copied(), ..opts };
            let answer = asserted(v, c, bound, res.map(|r| r.0), (tol, quantity), &fixed, &terms, opts)
                .map_err(|e| InkError { message: format!("requirement '{name}' ({source}): {}", e.message), ..e })?;
            // A spring caveat belongs to the joint, not the expression shared with another drive.
            if released_joint.is_none()
                && answer.0.accuracy.is_some()
                && let Some(k) = key
            {
                proofs.insert(k, asserts.len());
            }
            answer
        };
        let check = if check.status == Status::Holds
            && let Some(paths) = released_joint
        {
            let placed: Vec<_> = paths.iter().filter(|p| p.starts_with("root/")).map(String::as_str).collect();
            let hint = if let Some(first) = placed.first() {
                format!("Check the loaded motion of {} including spring deflection, e.g. (following-error {first}).", placed.join(", "))
            } else {
                format!("Check the loaded motion of {} including spring deflection.", paths.join(", "))
            };
            checked(Status::Unknown, Evidence::NotCovered(format!("Only the command is known to be within limits. {hint}")))
        } else if check.status == Status::Holds
            && let Some(s) = &springs
            && let Some((paths, relative)) = v.doc.claim_placements.get(&name)
            && !paths.iter().all(|p| s.fixed(p))
            && !(*relative && paths.len() == 2 && !s.between(&paths[0], &paths[1]))
        {
            checked(Status::Unknown, Evidence::NotCovered(crate::ext::SPRING_WARNING.into()))
        } else {
            check
        };
        let ms = start.elapsed().as_secs_f64() * 1e3;
        let after = count();
        let cached = reused || (after.0 == before.0 && after.1 > before.1 && !matches!(check.evidence, Evidence::Stopped));
        let declared_at = v.doc.claim_declarations.get(&name).cloned();
        let at_witness = bodies_at(v, &operands, &check);
        let setup = match &check.evidence {
            Evidence::Metric { measured, .. } if measured.setup.is_some() => measured.setup.clone(),
            _ => metric.and_then(|m| v.doc.ext_form(Some(m.package), &m.form)?.form.metric_setup(m.metric, None)),
        };
        let a = AssertResult { name, claim, setup, source, declared_at, res, check, ms, cached, terms, accuracy_by, at_witness };
        report_done(&a);
        let one_moment = a.check.one_moment.is_some();
        asserts.push(a);
        if one_moment {
            progress(serde_json::json!({"answer": {"note": assert_note(&asserts)}}));
        }
    }
    for limit in not_checked {
        let result = unchecked(limit.name, limit.claim.into(), format!("{}:{}", limit.file, limit.line), limit.declared_at, Evidence::NotChecked(limit.reason));
        report_done(&result);
        asserts.push(result);
    }
    Ok(AssertReport { asserts, imported_not_run })
}

/// The requirements that compare two constants, and fail: known with no search, so a caller short of time can say them first.
/// Each is asked by itself and no event tells of it. One that cannot be is left to `run_asserts`, which says why.
pub fn broken_constants(v: &mut ModelView) -> Vec<AssertResult> {
    let broken = |x: &crate::AssertDef| {
        let Claim::Value(f, cmp, plain) = x.claim else { return false };
        let bound = x.bound.map_or(Some(plain), |b| v.doc.g.constant_value(b));
        let open = v.doc.either.is_some() && x.name.starts_with("wiring:");
        !open && v.doc.g.constant_value(f).zip(bound).is_some_and(|(value, bound)| !cmp.holds(value, bound))
    };
    let found: Vec<crate::AssertDef> = v.doc.asserts.iter().filter(|x| broken(x)).cloned().collect();
    let answered = found.into_iter().filter_map(|x| {
        let start = std::time::Instant::now();
        let (check, terms) = asserted(v, x.claim, x.bound, x.res, (x.accuracy, x.quantity), &x.fixed, &x.terms, ClaimOptions::default()).ok()?;
        (check.status == Status::Fails).then(|| AssertResult {
            source: format!("{}:{}", x.file, x.line),
            declared_at: v.doc.claim_declarations.get(&x.name).cloned(),
            res: claim_res(x.res, None),
            name: x.name,
            claim: x.text,
            setup: None,
            check,
            ms: start.elapsed().as_secs_f64() * 1e3,
            cached: false,
            terms,
            accuracy_by: None,
            at_witness: Vec::new(),
        })
    });
    answered.collect()
}

pub(crate) const NO_SCREW_MOTION: &str = "no relative screw motion distinguishable from rest in the simulation. Zero slip at rest checks neither pitch nor handedness";

/// A nominal drift inside the solver's own error band is not evidence of travel.
pub(crate) fn screw_moves(v: &ModelView, rate: u32) -> bool {
    let over = over_band(v, &banded_reads(v, &[rate]));
    let speed = eval_interval(&Tape::new(&v.doc.g, rate), &over, [I::point(0.); 3], None);
    speed.is_finite() && !speed.contains(0.)
}

// Public entry shared by assert runner and optimizer; keeps claim metadata explicit.
#[allow(clippy::too_many_arguments)]
pub fn asserted(
    v: &mut ModelView,
    mut c: Claim,
    bound: Option<u32>,
    res: Option<f64>,
    (tol, quantity): (Option<f64>, Option<crate::units::Quantity>),
    fixed: &[usize],
    terms: &[(String, u32)],
    opts: ClaimOptions,
) -> Result<(Check, Vec<(String, f64)>), InkError> {
    if let [(rate, speed), (_, _), (_, hi), (kind, percent)] = terms
        && rate == "rate"
        && kind == "speed spread (%)"
    {
        let g = &mut v.doc.g;
        let (slow, fast) = crate::motor::Tolerance::Spread(g.constant_value(*percent).unwrap()).edges(g.constant_value(*hi).unwrap());
        // Both checks cover the entire motion. A failure at the slow end
        // can be a rejection only if even the fastest unit fails.
        let mut at = |limit: f64| {
            let g = &mut v.doc.g;
            let (lo, hi) = (g.constant(-limit), g.constant(limit));
            let (a, b) = (g.sub(*speed, lo), g.sub(hi, *speed));
            let claim = Claim::Value(g.min(a, b), Cmp::Ge, 0.);
            asserted(v, claim, bound, res, (tol, quantity), fixed, &[(rate.clone(), *speed), ("lo".into(), lo), ("hi".into(), hi)], opts)
        };
        let slow_answer = at(slow)?;
        if slow_answer.0.status != Status::Fails {
            return Ok(slow_answer);
        }
        let (mut check, terms) = at(fast)?;
        if check.status == Status::Holds {
            check.status = Status::Unknown;
            check.note = Some("The slowest motor fails and the fastest passes. Check the actual free speed.");
            check.held = None;
        }
        return Ok((check, terms));
    }
    let roots = v.doc.claim_motion_inputs(&c, bound);
    let wanted = v.doc.wanted.clone();
    let fixed: Vec<usize> = fixed.iter().copied().filter(|&k| v.ctx.p_spans.get(k as u32).is_some()).collect();
    let unsolved = (!fixed.is_empty()).then(|| InkError {
        hint: Some(v.doc.at_one_value(&fixed, &v.ctx.p_spans)),
        ..InkError::msg(format!(
            "it reads ranged {} as one number on loading (its relation's kind reads its parts' shapes). No proof covers the range",
            fixed.iter().map(|&k| v.doc.params[k].name.as_str()).collect::<Vec<_>>().join(", ")
        ))
    });
    let mut note = None;
    let mut beside = bound;
    if let Some(b) = bound.filter(|&b| !v.ranged_reads(&[b]).is_empty()) {
        match c {
            Claim::Value(f, cmp, _) => {
                c = Claim::Value(v.doc.g.sub(f, b), cmp, 0.0);
                beside = None;
                note = Some("its bound reads a ranged param, so the value checked is the expression minus the bound, against 0");
            }
            Claim::Mean { parts, frames, cmp, .. } => {
                let parts = parts.into_iter().map(|(s, w, hs)| (s, w, hs.into_iter().map(|h| v.doc.g.sub(h, b)).collect())).collect();
                c = Claim::Mean { parts, frames, cmp, bound: 0.0 };
                beside = None;
                note = Some("its bound reads a ranged param, so the mean checked is that of the field minus the bound, against 0");
            }
            _ => {
                let ks: Vec<usize> = v.ranged_reads(&[b]).iter().map(|(k, _)| *k as usize).collect();
                let names: Vec<&str> = ks.iter().map(|&k| v.doc.params[k].name.as_str()).collect();
                v.doc.wanted = wanted;
                return Err(InkError {
                    hint: Some(format!("a bound is one number. Write the varying part into the claim, e.g. (value (- e b) > 0), or {}", v.doc.at_one_value(&ks, &v.ctx.p_spans))),
                    ..InkError::msg(format!("its bound reads ranged param(s) {}", names.join(", ")))
                });
            }
        }
    }
    let tol = tol.or(opts.accuracy.filter(|_| c.accuracy_is_length() || v.doc.shape_accuracy(&c)));
    let mut check = match unsolved {
        _ if ink_kernel::stop::reached() => {
            Check { quantity: v.doc.accuracy_quantity(&c), ranged: v.ranged_reads(&roots), ..checked(Status::Unknown, Evidence::Stopped).estimate() }
        }
        Some(e) => Check { quantity: v.doc.accuracy_quantity(&c), ..checked(Status::Unknown, Evidence::Unsolved(e)).estimate() },
        None => ask_bounded(v, c, beside, bound, ClaimOptions { res, accuracy: tol, ..opts })?.wait(v)?,
    };
    check.note = check.note.or(note);
    if check.motion.is_none() {
        if check.status == Status::Holds && opts.simulated_screw_rate.is_some_and(|rate| !screw_moves(v, rate)) {
            check = Check { status: Status::Unknown, evidence: Evidence::NotChecked(NO_SCREW_MOTION), held: None, ..check };
        }
        check.one_moment = one_moment_of(v, &roots);
    }
    check.quantity = check.quantity.or(quantity);
    if let Some(b) = bound {
        for r in v.ranged_reads(&[b]) {
            if !check.ranged.contains(&r) {
                check.ranged.push(r);
            }
        }
        check.ranged.sort_by_key(|r| r.0);
    }
    let at = match &check.evidence {
        Evidence::ValueSpan(ValueSpan { witness: Some((at, _)), .. }) => {
            let mut c = v.ctx.clone();
            c.t = check.motion.as_ref().and_then(|m| m.motion.t).unwrap_or(at.t);
            for &(k, x) in &at.params {
                c.params[k as usize] = x;
            }
            Some(c.point())
        }
        _ if check.motion.as_ref().is_some_and(|m| m.motion.t.is_none()) => None,
        Evidence::Value(_) => {
            let mut c = v.ctx.clone();
            c.t = check.motion.as_ref().and_then(|m| m.motion.t).unwrap_or(c.t);
            Some(c)
        }
        _ => None,
    };
    match (terms.last().map(|(k, _)| k.as_str()), check.status) {
        (Some("typical rpm"), _) => check = check.estimate(),
        (Some("minimum rpm"), Status::Fails) | (Some("maximum rpm"), Status::Holds) => {
            check.status = Status::Unknown;
            check.held = None;
            check.note = Some("The maker gives only one end of the speed range.");
        }
        _ => {}
    }
    let terms = match at {
        Some(c) => terms_at(v, terms, c),
        // An open span has no single witness pose. The catalog dimensions
        // explaining a possible seal overhang are independent of the pose.
        None if check.status == Status::Unknown && terms.last().is_some_and(|(k, _)| k == "sealed-length") => {
            terms.iter().rev().take(2).filter_map(|(k, x)| Some((k.clone(), v.doc.g.constant_value(*x)?))).collect()
        }
        None => vec![],
    };
    v.doc.wanted = wanted;
    Ok((check, terms))
}
