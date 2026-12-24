//! A staged check owns one view. Its clearance evidence is always scoped,
//! even when every pair at the selected pose has a proof.
use crate::*;
use ink::lang::brake;
use std::collections::BTreeMap;

#[path = "readiness.rs"]
pub(crate) mod readiness;
use readiness::{Evidence, Making, PROBE, PROCESS, Probe, making};

fn checks(a: &Args) -> impl Iterator<Item = &'static str> {
    let proof = a.get("stage") == Some("proof");
    ["load", "frames", "bom", "connectivity", "fasteners", "dfm", "clearance", "requirements", "attachments", "sourcing"].into_iter().filter(move |&name| match name {
        "connectivity" => proof,
        "fasteners" => proof && PROBE.get().is_some(),
        "attachments" | "sourcing" => a.get("readiness").is_some(),
        _ => true,
    })
}

fn not_applicable(name: &str, row: &J, no_pairs: bool) -> bool {
    row["reason"] == "no_checks_declared"
        || row["reason"] == "no_native_sheet"
        || (name == "clearance" && no_pairs)
        || (name == "requirements" && row["nothing_required"].is_string())
}

#[derive(Clone)]
struct Report {
    request: Request,
    revision: Option<String>,
    scope: J,
    checks: J,
    active: &'static str,
    started: Instant,
}

pub(crate) fn answer(a: &Args, start: Instant, standalone: bool, request: Request) -> (String, i32) {
    let mut report = Report { request: request.clone(), revision: None, scope: json!({}), checks: json!({}), active: "load", started: start };
    let result = report.configure(a).and_then(|budget| if let Some(budget) = budget.filter(|_| standalone) { report.timed(a, start, budget) } else { report.run(a, &|_| {}) });
    let out = report.finish(a, result, start);
    (format!("{}\n", format_json(&out, a)), request.exit(&out, i32::from(out["ok"] == false)))
}

impl Report {
    // Parsing and some geometry operations cannot yield mid-operation. A
    // one-shot CLI can publish the latest checkpoint and exit. A persistent
    // worker must finish cooperatively before it can accept another model.
    fn timed(&mut self, a: &Args, start: Instant, budget: std::time::Duration) -> Result<(), InkError> {
        use std::sync::mpsc::{RecvTimeoutError, channel};
        let (tx, rx) = channel();
        let args = Args { cmd: a.cmd.clone(), opts: a.opts.clone(), file: a.file.clone(), extra: a.extra.clone() };
        let mut worker = self.clone();
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(move || {
                let result = worker.run(&args, &|report| {
                    let _ = tx.send((report.clone(), None));
                });
                let _ = tx.send((worker, Some(result)));
            })
            .map_err(|e| InkError::msg(e.to_string()))?;
        loop {
            match rx.recv_timeout(budget.saturating_sub(start.elapsed())) {
                Ok((progress, result)) => {
                    *self = progress;
                    if let Some(done) = result {
                        return done;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    ink::stop::now();
                    return Err(InkError::time_limit(self.active));
                }
                Err(RecvTimeoutError::Disconnected) => return Err(InkError::msg("staged check worker exited early")),
            }
        }
    }

    fn begin(&mut self, name: &'static str, checkpoint: &dyn Fn(&Self)) -> Result<(), InkError> {
        self.active = name;
        self.started = Instant::now();
        checkpoint(self);
        if ink::stop::reached() {
            return Err(InkError::time_limit(name));
        }
        Ok(())
    }

    fn record(&mut self, verdict: &str, mut details: J) -> Result<(), InkError> {
        let stopped = ink::stop::reached() || details["stopped"] == true;
        details["verdict"] = json!(if stopped { "stopped" } else { verdict });
        details["ms"] = round_ms(self.started.elapsed().as_secs_f64() * 1000.);
        self.checks[self.active] = details;
        if stopped {
            return Err(InkError::time_limit(self.active));
        }
        Ok(())
    }

    fn configure(&mut self, a: &Args) -> Result<Option<std::time::Duration>, InkError> {
        check(registry(), a)?;
        let proof = match a.get("stage") {
            Some("edit") => false,
            Some("proof") => true,
            _ => return Err(InkError::msg("--stage expects edit or proof")),
        };
        for key in a.opts.keys() {
            if !matches!(key.as_str(), "stage" | "readiness" | "json" | "compact" | "deadline-ms" | "timeout" | "param")
                && (proof || !matches!(key.as_str(), "pose" | "t" | "dfm-process" | "min-bend-radius"))
            {
                return Err(InkError::msg(format!("--{key} is not valid for --stage {}", a.get("stage").unwrap())));
            }
        }
        let process = a.get("dfm-process");
        if let Some(named) = process.filter(|p| !matches!(*p, "sheet-metal" | "3dp") && readiness::process(p).is_none()) {
            return Err(InkError::msg(match PROCESS.get() {
                Some(_) => format!("--dfm-process '{named}': 3d-print, cnc, sheet-metal or molded-plastic, as ink verify dfm --process takes it"),
                None => "--dfm-process expects sheet-metal or 3dp".into(),
            }));
        }
        let radius = a.f64("min-bend-radius")?;
        if radius.is_some_and(|r| process.map(readiness::named) != Some("sheet-metal") || !r.is_finite() || r <= 0.) {
            return Err(InkError::msg("--min-bend-radius needs a positive radius in mm and --dfm-process sheet-metal"));
        }
        let budget = match a.get("deadline-ms") {
            Some(raw) => Some(raw.parse::<u64>().map_err(|_| InkError::msg("--deadline-ms expects a non-negative integer"))?),
            None => (!proof).then_some(2000),
        };
        let timeout = budget.map(|ms| ms as f64 / 1000.).into_iter().chain(a.timeout()?).reduce(f64::min);
        let mut scope = serde_json::Map::new();
        if let Some(s) = timeout {
            scope.insert("deadline_ms".into(), round_ms(s * 1000.));
        }
        if let Some(params) = a.opts.get("param") {
            scope.insert("params".into(), json!(params));
        }
        if let Some(p) = process {
            scope.insert("dfm_process".into(), json!(p));
        }
        if let Some(r) = radius {
            scope.insert("min_bend_radius".into(), json!(r));
        }
        self.scope = J::Object(scope);
        // The kernel needs a chance to return finished pairs before the hard
        // cutoff. The gimbal took up to 64 ms just to publish and exit. Cap
        // the reserve at 100 ms and scale it down for shorter calls.
        let search = timeout.map(|s| s - (s * 0.05).min(0.1));
        set_deadline(search.map(|s| (s - self.started.elapsed().as_secs_f64()).max(0.)));
        Ok(timeout.map(|t| std::time::Duration::try_from_secs_f64(t).unwrap_or(std::time::Duration::MAX)))
    }

    fn run(&mut self, a: &Args, save: &dyn Fn(&Self)) -> Result<(), InkError> {
        let start = self.started;
        let checkpoint = &|report: &Self| {
            save(report);
            if ink::progress::reporting() {
                // The progress reader uses "answer" if the process is cancelled.
                // Reserve running/done events for individual pairs and claims.
                let partial = report.clone().finish(a, Err(InkError::time_limit(report.active)), start);
                ink::claims::progress(json!({"status":report.active, "answer":partial}));
            }
        };
        let proof = a.get("stage") == Some("proof");
        self.begin("load", checkpoint)?;
        let mut args = Args { cmd: "require".into(), file: a.file.clone(), opts: HashMap::new(), extra: Vec::new() };
        if let Some(values) = a.opts.get("param") {
            args.opts.insert("param".into(), values.clone());
        }
        let mut s = session(registry(), if proof { &args } else { a })?;
        self.revision = Some(format!("{:032x}", s.doc.sources()));
        let declared = s.doc.spans_hull();
        let span = declared.filter(|_| proof);
        let reads = |n| ink::claims::reads_t(&s, &[n]);
        self.scope["motion"] = json!(if declared.is_some() {
            "declared"
        } else if s.doc.bodies.iter().any(|b| reads(b.shape))
            || s.doc.assemblies.iter().any(|asm| {
                asm.instances.iter().any(|i| i.at.t.iter().chain(i.at.r.iter().flatten()).any(|&n| reads(n)))
                    || asm.relations.iter().filter_map(|r| r.zone).any(|z| reads(z.a) || z.b.is_some_and(reads))
            })
        {
            "undeclared"
        } else {
            "none"
        });
        if let Some(sp) = span {
            self.scope["t_span"] = json!(sp);
        } else {
            self.scope["pose"] = json!(s.ctx.t);
        }
        let target = s.doc.default_target_name();
        if let Some(target) = target {
            self.scope["target"] = json!(target);
        }
        self.scope["additional_cases_excluded_from_clearance"] = json!(!s.doc.cases.is_empty());
        let others: Vec<_> = s.doc.top_assemblies().into_iter().filter(|&name| Some(name) != target).collect();
        if !others.is_empty() {
            self.scope["other_top_assemblies"] = json!(others);
        }
        self.scope["outside_contact_zones"] = json!(true);
        scope_fields(&mut self.scope, &s);
        self.record("passed", json!({"warnings": s.doc.load_warnings, "bodies": s.doc.bodies.len(), "studies": s.doc.ext.iter().filter(|x| x.head == "study").count()}))?;

        self.begin("frames", checkpoint)?;
        // The loader resolves frame-of and mating names. Check the actual
        // chained placements too, including time-dependent joints.
        ink::lang::command::solved(&s)?;
        let items = if s.doc.bodies.is_empty() { vec![] } else { s.doc.default_items()? };
        for item in &items {
            if let Some((_, xf)) = &item.instance
                && xf.t.iter().chain(xf.r.iter().flatten()).any(|&f| !s.doc.scalar(f, &s.ctx).is_finite())
            {
                return Err(InkError::msg(format!("{} has a non-finite placement", item.label)));
            }
        }
        self.record("passed", json!({"placements": items.len(), "at_time": s.ctx.t}))?;

        self.begin("bom", checkpoint)?;
        let mut quantities = BTreeMap::new();
        for item in &items {
            if let Some((name, _)) = &item.instance {
                *quantities.entry(name.as_str()).or_insert(0usize) += 1;
            }
        }
        // A catalog part comes made.
        let own: Vec<_> = quantities.keys().filter_map(|name| Some((*name, s.doc.body(name)?))).filter(|(_, b)| s.doc.record_of(b.scope()).is_none()).collect();
        // Neither how it is made, nor that it is not made here.
        let settled =
            |k: &str| matches!(k, "process" | "fabrication" | "role" | "flexible-cable" | "mpn" | "sku" | "supplier" | "vendor" | "part_number" | "part-number" | "datasheet");
        let no_process: Vec<&str> = own.iter().filter(|(_, b)| !b.attrs.iter().any(|(k, _)| settled(k))).map(|(name, _)| *name).collect();
        let stated = own.iter().flat_map(|(_, b)| b.attrs.iter()).filter_map(|(k, v)| match v {
            Value::Str(p) if k == "process" || k == "fabrication" => PROCESS.get().and_then(|known| known(p.as_str())),
            _ => None,
        });
        let made_by: std::collections::BTreeSet<_> = stated.collect();
        self.record("passed", json!({"instances": items.len(), "distinct_bodies": quantities.len(), "quantities": quantities, "made_by": made_by, "no_process": no_process}))?;

        if proof {
            self.begin("connectivity", checkpoint)?;
            let (verdict, report) = connectivity(&mut s, &items);
            self.record(verdict, report)?;
        }

        if let Some(process) = a.get("dfm-process") {
            self.begin("dfm", checkpoint)?;
            let radius = a.f64("min-bend-radius")?;
            let named = readiness::named(process);
            let asked = making(&mut s, &items, Making { process, min_bend_radius: radius, ..Default::default() });
            let (verdict, report) = match asked {
                Some(found) => made(found, named, || (named == "sheet-metal").then(|| sheets(&s, &quantities, radius))),
                None if named == "sheet-metal" => sheets(&s, &quantities, radius),
                None => printed(&mut s, a, items.len())?,
            };
            self.record(verdict, report)?;
        }

        // Seconds on a printer whose pairs take minutes: ask before they can use up the time.
        if checks(a).any(|c| c == "fasteners") {
            self.probe("fasteners", Probe::Fasteners, &mut s, &items, checkpoint)?;
        }

        if items.len() >= 2 {
            self.begin("clearance", checkpoint)?;
            let before = proof.then(|| s.held());
            let mut query = Args::parse(&["interfere".into()]);
            if let Some(target) = s.doc.default_target_name() {
                query.opts.insert("target".into(), vec![target.into()]);
            }
            let total = items.len() * (items.len() - 1) / 2;
            let mut evidence = clearance(&mut s, &query, false, &|so_far| {
                let mut progress = self.clone();
                progress.checks["clearance"] = so_far.clone();
                progress.checks["clearance"]["total_pairs"] = json!(total);
                progress.checks["clearance"].as_object_mut().unwrap().remove("all_pairs_proven_clear");
                checkpoint(&progress);
            })?;
            if let Some(before) = before {
                s.put_back(before);
            }
            let clear = evidence.as_object_mut().unwrap().remove("all_pairs_proven_clear") == Some(J::Bool(true));
            let verdict = if evidence["overlapping_pairs"].as_u64().unwrap_or(0) > 0 {
                "failed"
            } else if clear {
                "passed"
            } else {
                "unknown"
            };
            evidence["total_pairs"] = json!(total);
            self.record(verdict, evidence)?;
        }
        if a.get("readiness").is_some() {
            self.begin("dfm", checkpoint)?;
            let (status, mut report) = sheets(&s, &quantities, None);
            if report["parts"].as_object().is_some_and(|m| m.is_empty()) && report["without_bend_data"].as_array().is_some_and(Vec::is_empty) {
                self.record("skipped", json!({"reason":"no_native_sheet"}))?;
            } else {
                report["reason"] = json!("native_sheet_only");
                self.record(status, report)?;
            }
            self.probe("attachments", Probe::Attachments, &mut s, &items, checkpoint)?;
            self.probe("sourcing", Probe::Sourcing, &mut s, &items, checkpoint)?;
        }
        if proof {
            self.begin("requirements", checkpoint)?;
            args.opts.insert("imports".into(), vec!["true".into()]);
            let report = cmd_require(s, &args, &mut J::Null)?;
            let verdict = if report["counts"]["stopped"].as_u64().unwrap_or(0) > 0 {
                "stopped"
            } else if report["counts"]["no"].as_u64().unwrap_or(0) > 0 {
                "failed"
            } else if report["all_proven"] == true {
                "passed"
            } else if report["nothing_required"].is_string() {
                "skipped"
            } else {
                "unknown"
            };
            self.record(verdict, report)?;
        }
        Ok(())
    }

    fn probe(&mut self, name: &'static str, probe: Probe, s: &mut Session, items: &[Item], checkpoint: &dyn Fn(&Self)) -> Result<(), InkError> {
        self.begin(name, checkpoint)?;
        let Some(run) = PROBE.get() else {
            return self.record("skipped", json!({"reason":"not_installed"}));
        };
        let (status, details) = match run(probe, s, items) {
            Ok(Evidence::Passed(v)) => ("passed", v),
            Ok(Evidence::Failed(v)) => ("failed", v),
            Ok(Evidence::Incomplete(v)) => ("unknown", v),
            Ok(Evidence::NotApplicable) => ("skipped", json!({"reason":"no_checks_declared"})),
            Err(e) => ("unknown", json!({"reason":"probe_error","detail":e})),
        };
        self.record(status, details)
    }

    fn finish(mut self, a: &Args, result: Result<(), InkError>, start: Instant) -> J {
        let stopped = ink::stop::reached() || result.as_ref().is_err_and(|e| e.open == Some(ink::lang::Open::Stopped)) || self.checks[self.active]["verdict"] == "stopped";
        let error = result.err().filter(|_| !stopped);
        if error.is_some() || stopped {
            self.checks[self.active]["verdict"] = json!(if stopped { "stopped" } else { "failed" });
            self.checks[self.active]["ms"] = round_ms(self.started.elapsed().as_secs_f64() * 1000.);
        }
        let proof = a.get("stage") == Some("proof");
        let mut counts = json!({"passed":0, "failed":0, "stopped":0, "unknown":0, "skipped":0});
        let mut remaining = Vec::new();
        let no_pairs = self.checks["bom"]["instances"].as_u64().is_some_and(|n| n < 2);
        for name in checks(a) {
            let row = &mut self.checks[name];
            if row.is_null() {
                *row = json!({"verdict":"skipped"});
            }
            let verdict = row["verdict"].as_str().unwrap();
            counts[verdict] = json!(counts[verdict].as_u64().unwrap() + 1);
            let optional = (name == "dfm" && !self.request.checks.contains(&"dfm")) || not_applicable(name, row, no_pairs);
            if verdict != "passed" && !optional {
                remaining.push(name);
            }
        }
        if self.scope["additional_cases_excluded_from_clearance"] == true {
            remaining.push("parameter_case_clearance");
        }
        let other_assemblies = self.scope["other_top_assemblies"].as_array().is_some_and(|v| !v.is_empty());
        if other_assemblies {
            remaining.push("other_assemblies");
        }
        let complete = !other_assemblies
            && self.scope["tolerances_dropped"] != true
            && self.scope["additional_cases_excluded_from_clearance"] == false
            && self.checks["clearance"]["verdict"] == "passed"
            && !stopped
            && error.is_none();
        let sweep = complete
            && proof
            && self.scope["target"] == "root"
            && self.scope["t_span"].is_array()
            && self.checks["clearance"]["verification_scope"]["t_span"] == self.scope["t_span"];
        let static_model = self.scope["motion"] == "none";
        if !static_model && !sweep {
            remaining.push("full_motion_clearance");
        }
        let next = if error.is_some() || counts["failed"] != 0 {
            "fix reported errors and rerun"
        } else if stopped {
            "retry with a larger --deadline-ms"
        } else if !proof {
            "run ink check FILE --stage proof"
        } else if !remaining.is_empty() {
            "review unproved checks and declared motion"
        } else if no_pairs && self.checks["requirements"]["nothing_required"].is_string() && self.checks["dfm"]["verdict"] == "skipped" {
            "no part pairs or requirements to prove. State a requirement or select a manufacturing check"
        } else {
            "answer what not_checked asks, and review release criteria beyond it"
        };
        let mut out = json!({"ok":error.is_none(), "revision":self.revision, "stage":a.get("stage"), "applied_scope":self.scope,
            "checks":self.checks, "counts":counts, "remaining":remaining, "next_action":next, "ms":round_ms(start.elapsed().as_secs_f64()*1000.),
            "all_pairs_proven_clear":sweep || (static_model && complete), "release_clear":false, "stopped":stopped});
        if let Some(e) = error {
            out["error"] = e.to_json();
            out["error"]["check"] = json!(self.active);
        }
        self.request.reconcile(a, &mut out);
        // Project only after recording the identities of the blocking pairs.
        let clearance = &mut out["checks"]["clearance"];
        let asked = clearance["accuracy"].as_f64();
        let clear = clearance["verdict"] == "passed";
        if let Some(pairs) = clearance["pairs"].as_array_mut() {
            let count = pairs.len();
            if clear {
                // Keep the strongest near contacts with their accuracy. The full list is in interfere.
                pairs.retain(|p| near_depth(p) > 0.);
                pairs.sort_by(|a, b| near_depth(b).total_cmp(&near_depth(a)));
                pairs.truncate(8);
            } else {
                pairs.retain(|p| p["accuracy_given_by"] == "tolerance" || pair_blocker(p, asked).is_some());
            }
            clearance["candidate_pairs"] = json!(count);
        }
        out
    }
}

/// Of the time left before the pairs, what the loose check may take.
const LOOSE_SHARE: f64 = 0.25;
/// Operands of one union dealt into pieces before the rest stay as written. Each costs a box.
/// The catalog's widest body of separate solids has 16.
const UNION_PARTS: usize = 64;

/// No part, and no separate piece of one, is left touching nothing at the start pose.
///
/// `(contact A B ZONE)` only allows A and B to overlap inside ZONE. It holds nothing, so a part
/// counts as held by what it comes within `loose::GAP` of, by a joint, or by a `(relate ...)`.
/// A body may be several solids on purpose (inserts, feet, a bearing's balls), so each piece is
/// asked what a part is asked rather than the body being asked to be one solid. The largest
/// keeps the part's name, and with it the part's joint and relations. The rest must touch.
fn connectivity(s: &mut Session, items: &[Item]) -> (&'static str, J) {
    use ink::lang::loose;
    let target = s.doc.default_target_name().map(str::to_owned).and_then(|t| s.doc.target(&t));
    let relations = target.map_or_else(Vec::new, |t| s.doc.relations_of(&t));
    let held: Vec<(String, String)> = relations.iter().filter(|r| r.kind.is_some()).map(|r| (r.a.clone(), r.b.clone())).collect();
    // Asking a piece records its field as a placed part. The pairs and requirements see parts alone.
    let kept = (s.doc.placed.clone(), s.doc.placed_labels.clone());
    let mut split = BTreeMap::new();
    let (found, _) = ink::stop::within(LOOSE_SHARE, || {
        let mut dealt: HashMap<u32, Vec<Piece>> = HashMap::new();
        let mut asked = Vec::with_capacity(items.len());
        for it in items {
            let found = dealt.entry(it.shape).or_insert_with(|| pieces(s, it.shape, loose::GAP));
            let Some(largest) = found.first() else {
                asked.push(it.clone());
                continue;
            };
            let body = it.instance.as_ref().map_or(it.label.as_str(), |(body, _)| body.as_str());
            split.entry(body).or_insert_with(|| found.iter().map(|p| json!({"min":p.lo, "max":p.hi})).collect::<Vec<_>>());
            asked.push(Item { shape: largest.shape, ..it.clone() });
            asked.extend(found.iter().enumerate().skip(1).map(|(k, p)| Item { label: format!("{} (piece {})", it.label, k + 1), shape: p.shape, ..it.clone() }));
        }
        if asked.len() < 2 { Ok(Some(Vec::new())) } else { loose::at_start(s, &asked, &held, loose::GAP) }
    });
    (s.doc.placed, s.doc.placed_labels) = kept;
    let mut out = json!({"gap":loose::GAP, "parts":items.len(), "split":split});
    let verdict = match found {
        Ok(Some(groups)) => {
            if !groups.is_empty() {
                let mut note = loose::said(&groups, loose::GAP);
                let pieces = groups.iter().flatten().any(|part| part.ends_with(')') && !items.iter().any(|it| it.label == *part));
                let part_of = |piece: &str| piece.rsplit_once(" (piece ").map_or(piece, |(part, _)| part).to_owned();
                let covers = |end: &str, label: &str| label.strip_prefix(end).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
                if relations.iter().any(|r| r.kind.is_none() && groups.iter().flatten().any(|part| covers(&r.a, &part_of(part)) || covers(&r.b, &part_of(part)))) {
                    note += " A contact zone only allows overlap there. It holds nothing.";
                }
                if pieces {
                    note += " (piece N) is one of the solids its body is a union of, the Nth box under split.";
                }
                out["detail"] = json!(note);
            }
            let verdict = if groups.is_empty() { "passed" } else { "failed" };
            out["loose"] = json!(groups);
            verdict
        }
        Ok(None) => {
            out["reason"] = json!("time_limit");
            "unknown"
        }
        Err(e) => {
            out["reason"] = json!("not_asked");
            out["detail"] = json!(e.message);
            "unknown"
        }
    };
    (verdict, out)
}

/// The process check's answer as a row. A native sheet's forming plan comes with it, and a plan not settled leaves the
/// row unsettled too: the check reports that as a warning.
fn made(found: Result<Evidence, String>, process: &str, plan: impl FnOnce() -> Option<(&'static str, J)>) -> (&'static str, J) {
    let (mut verdict, mut row) = match found {
        Ok(Evidence::Passed(v)) => ("passed", v),
        Ok(Evidence::Failed(v)) => ("failed", v),
        Ok(Evidence::Incomplete(v)) => ("unknown", v),
        Ok(Evidence::NotApplicable) => ("unknown", json!({"reason":"no_parts"})),
        Err(e) => ("unknown", json!({"reason":"probe_error","detail":e})),
    };
    row["process"] = json!(process);
    if let Some((folds, plan)) = plan() {
        // Flat parts, and sheets drawn as plain solids, have no plan: the check measured them.
        let planned = plan["parts"].as_object().is_some_and(|m| !m.is_empty());
        if planned && (folds == "failed" || verdict == "passed") {
            verdict = folds;
        }
        extend(&mut row, plan);
    }
    (verdict, row)
}

/// The mesh's print advice, for an `ink` without the process check: overhangs, bridges and starts in air. It measures no wall.
fn printed(s: &mut Session, a: &Args, placed: usize) -> Result<(&'static str, J), InkError> {
    let mut report = cmd_print_check(s, a)?;
    let whole = report["targets"].as_array().is_some_and(|rows| !rows.is_empty() && rows.len() == placed && rows.iter().all(|t| t["unread"].is_null()));
    let verdict = match (whole, report["printable"] == true) {
        (true, true) if !report["warnings"].is_array() => "passed",
        (true, false) => "failed",
        _ => "unknown",
    };
    report["method"] = json!("FDM print-check, placed orientation");
    Ok((verdict, report))
}

struct Piece {
    shape: u32,
    lo: ink::V3,
    hi: ink::V3,
}

/// A body written as a union, dealt into pieces whose boxes stand more than `gap` apart, largest
/// first, each a field of its own with its box in the body's coordinates. None where it is one
/// piece, or where a piece has no proven box or no proven material: the body stays as written.
///
/// However a union's operands are dealt, the loose check proves what it names. The boxes only
/// keep operands that may touch in one piece, so a body in one piece costs nothing more.
fn pieces(s: &mut Session, shape: u32, gap: f64) -> Vec<Piece> {
    use ink::graph::{BinOp, Node};
    let (mut parts, mut open) = (Vec::new(), vec![shape]);
    while let Some(f) = open.pop() {
        match s.doc.g.nodes[f as usize] {
            Node::Bin(BinOp::Min, a, b) if parts.len() + open.len() < UNION_PARTS => open.extend([b, a]),
            // A tag names material. It moves none.
            Node::Tag(_, a) => open.push(a),
            _ => parts.push(f),
        }
    }
    let mut found: Vec<Piece> = Vec::new();
    if parts.len() < 2 {
        return found;
    }
    let apart = |p: &Piece, q: &Piece| (0..3).map(|a| (p.lo[a] - q.hi[a]).max(q.lo[a] - p.hi[a]).max(0.).powi(2)).sum::<f64>() > gap * gap;
    for shape in parts {
        if ink::stop::reached() || !s.reach(shape).whole {
            return Vec::new();
        }
        let Ok(Some((lo, hi, _))) = s.bounds_checked(shape) else { return Vec::new() };
        let mut piece = Piece { shape, lo, hi };
        // Joining can bring a grown box within the gap of one it stood clear of.
        while let Some(k) = found.iter().position(|p| !apart(p, &piece)) {
            let near = found.remove(k);
            piece = Piece {
                shape: s.doc.g.min(near.shape, piece.shape),
                lo: std::array::from_fn(|k| near.lo[k].min(piece.lo[k])),
                hi: std::array::from_fn(|k| near.hi[k].max(piece.hi[k])),
            };
        }
        found.push(piece);
    }
    // An operand cut away to nothing has a box and no material. Nothing comes near it.
    let solid =
        |s: &mut Session, p: &Piece| ink::claims::check(s, ink::lang::Claim::Empty(p.shape), None, Default::default()).is_ok_and(|c| c.status == ink::claims::Status::Fails);
    if found.len() < 2 || !found.iter().all(|p| solid(s, p)) {
        return Vec::new();
    }
    let size = |p: &Piece| (0..3).map(|a| p.hi[a] - p.lo[a]).product::<f64>();
    found.sort_by(|p, q| size(q).total_cmp(&size(p)).then(p.lo.partial_cmp(&q.lo).unwrap_or(std::cmp::Ordering::Equal)));
    found
}

fn sheets(s: &Session, placed: &BTreeMap<&str, usize>, radius: Option<f64>) -> (&'static str, J) {
    let mut rules = brake::Rules::default();
    if radius.is_some() {
        rules.min_radius_ratio = 0.;
    }
    let mut parts = BTreeMap::new();
    let mut unsupported = Vec::new();
    let mut failed = false;
    let mut unknown = false;
    for name in placed.keys() {
        if ink::stop::reached() {
            break;
        }
        let body = s.doc.body(name).unwrap();
        let Some(mut plan) = brake::plan(&s.doc.g, &s.ctx, body, &rules) else {
            if body.attrs.iter().any(|(k, v)| k == "process" && matches!(v, Value::Str(p) if p.as_str() == "sheet-metal")) {
                unsupported.push(name);
                unknown = true;
            }
            continue;
        };
        if let Some(min) = radius {
            for bend in &plan.bends {
                if bend.inside_radius_mm < min {
                    plan.issues.push(format!("bend {} inside radius {} mm is below {min} mm", bend.bend, bend.inside_radius_mm));
                }
            }
        }
        failed |= plan.issues.iter().any(|i| !i.starts_with("Unverified:"));
        unknown |= !plan.clear();
        parts.insert(name, plan);
    }
    let verdict = if failed {
        "failed"
    } else if unknown || parts.is_empty() {
        "unknown"
    } else {
        "passed"
    };
    (verdict, json!({"method": "press brake, placed native bent sheets only", "parts": parts, "without_bend_data":unsupported}))
}

/// Why a pair is not shown clear: of overlap, then of the gap `--min-clearance` asks for.
fn pair_blocker(pair: &J, accuracy: Option<f64>) -> Option<&'static str> {
    let overlap = overlap_blocker(pair, accuracy);
    match pair["clearance"]["status"].as_str() {
        Some("fails") => Some("failed"),
        Some("unknown") => overlap.or(Some("unknown")),
        _ => overlap,
    }
}

fn overlap_blocker(pair: &J, accuracy: Option<f64>) -> Option<&'static str> {
    let tolerance = pair["tolerances"].as_object().into_iter().flat_map(|m| m.values()).filter_map(J::as_f64).reduce(f64::min);
    match pair["status"].as_str() {
        Some("unknown") if pair["note"] == super::fastener::PENDING => Some("stopped"),
        Some("fails") => Some("failed"),
        Some("holds") if pair["accuracy"].is_null() => Some("estimated"),
        Some("holds") if pair["accuracy"].as_f64().zip(tolerance.or(accuracy)).is_some_and(|(achieved, asked)| achieved <= asked) => None,
        _ => Some("unknown"),
    }
}

/// Capture intent before starting work. In a staged run, pairs and declared
/// requirements are conditional on the inventory, never on which rows finished.
#[derive(Clone)]
pub(crate) struct Request {
    checks: Vec<&'static str>,
    subjects: Vec<String>,
    /// Exit 0 says every requested check was proven.
    pub enforce: bool,
}

impl Request {
    pub fn new(a: &Args) -> Self {
        let checks = match a.cmd.as_str() {
            "check" if a.get("stage").is_some() => checks(a)
                .filter(|&name| match name {
                    "dfm" => a.get("dfm-process").is_some() || a.get("readiness").is_some(),
                    "requirements" => a.get("stage") == Some("proof"),
                    _ => true,
                })
                .collect(),
            "check" if a.get("cable-clearance").is_some() => vec!["load", "cable_clearance"],
            "check" if a.get("brake-profile").is_some() || a.get("die-opening").is_some() => vec!["load", "press_brake"],
            "check" => vec!["load"],
            "interfere" => vec!["clearance"],
            "require" => vec!["requirements"],
            "print-check" => vec!["printability"],
            "parts" if a.get("export").is_none() && a.get("help").is_none() && a.file.as_deref() != Some("help") => vec!["parts"],
            "inspect" => vec!["targets"],
            _ => vec![],
        };
        let subjects = match a.cmd.as_str() {
            "parts" => {
                let words: Vec<_> = a.file.iter().chain(&a.extra).flat_map(|s| s.split_whitespace()).collect();
                let paths = match words.as_slice() {
                    ["info", rest @ ..] => rest,
                    ["search", rest @ ..] | rest if rest.iter().all(|w| w.starts_with("parts/") && w.ends_with(".ink")) => rest,
                    _ => &[][..],
                };
                paths.iter().map(|s| s.to_string()).collect()
            }
            "inspect" => a
                .opts
                .get("targets")
                .into_iter()
                .flatten()
                .chain(&a.extra)
                .flat_map(|raw| serde_json::from_str::<Vec<String>>(raw).unwrap_or_else(|_| raw.split(',').map(|s| s.trim().to_owned()).collect()))
                .collect(),
            "require" => a.opts.get("name").cloned().unwrap_or_default(),
            _ => vec![],
        };
        Self { checks, subjects, enforce: a.cmd == "interfere" || a.get("require-proven").is_some() }
    }

    pub fn supported(&self) -> bool {
        !self.checks.is_empty()
    }

    /// Fold once for JSON, text and strict exit. Each requested subject starts unknown:
    /// only completed evidence at the requested scope and strength clears it. Keep
    /// exclusions explicit and distinguish an empty question from a successful check.
    pub fn reconcile(&self, a: &Args, out: &mut J) {
        if !self.supported() {
            return;
        }
        let staged = a.get("stage").is_some();
        let error = out["ok"] == false;
        let stopped = out["stopped"] == true || out["counts"]["stopped"].as_u64().unwrap_or(0) > 0;
        // A killed worker leaves first-pass geometry rows in the progress log.
        // Explicit contact zones were already checked, automatic ones were not.
        if stopped && a.cmd == "interfere" && out["finished"]["of"] == "pairs" && out["auto_fastener_contact_pairs"].is_null() {
            for row in out["pairs"].as_array_mut().into_iter().flatten() {
                if row["status"] == "fails" && row["contact_zones"].is_null() {
                    row["status"] = json!("unknown");
                    row["note"] = json!(super::fastener::PENDING);
                }
            }
        }
        // A plain check answers for every native sheet it found, asked by a brake flag or not: bends it reports
        // and cannot plan are no pass.
        let brake = (a.cmd == "check" && !staged && out["press_brake"].is_object() && !self.checks.contains(&"press_brake")).then_some("press_brake");
        let mut blockers = Vec::<J>::new();
        for &check in self.checks.iter().chain(&brake) {
            let row = if staged { &out["checks"][check] } else { &*out };
            let mut groups = BTreeMap::<&str, (usize, Vec<J>)>::new();
            let mut block = |reason, id: J| {
                let (count, ids) = groups.entry(reason).or_default();
                *count += 1;
                if !id.is_null() && ids.len() < 8 {
                    ids.push(id);
                }
            };
            let status = row["verdict"].as_str();
            if error && out["error"]["check"].as_str().unwrap_or(self.checks[0]) == check {
                block("error", json!(a.file));
            } else if staged && (status == Some("skipped") || status.is_none()) {
                if row["reason"] == "not_installed" {
                    block("not_installed", J::Null);
                } else if !not_applicable(check, row, out["checks"]["bom"]["instances"].as_u64().is_some_and(|n| n < 2)) {
                    block("skipped", J::Null);
                }
            } else {
                if status == Some("stopped") || (!staged && stopped) {
                    block("stopped", J::Null);
                }
                match check {
                    "cable_clearance" => {
                        let report = &row["cable_clearance"];
                        if report["cables"].as_array().is_none_or(Vec::is_empty) || report["moving_parts"].as_array().is_none_or(Vec::is_empty) {
                            block("empty", J::Null);
                        }
                        for f in report["findings"].as_array().into_iter().flatten() {
                            block(if f["status"] == "failed" { "failed" } else { "unknown" }, json!([f["cable"], f["hazard"]]));
                        }
                    }
                    "attachments" if status == Some("unknown") => {
                        let ids = row["findings"].as_array().into_iter().flatten().map(|finding| finding["part"].clone()).collect();
                        groups.insert("unknown", (row["unknown"].as_u64().unwrap_or(1) as usize, ids));
                    }
                    "fasteners" => {
                        for f in row["findings"].as_array().into_iter().flatten() {
                            let (count, parts) = groups.entry(if f["fails"] == true { "failed" } else { "unknown" }).or_default();
                            *count += f["count"].as_u64().unwrap_or(1) as usize;
                            parts.push(f["part"].clone());
                        }
                    }
                    "bom" if row["instances"] == 0 => block("empty", J::Null),
                    "connectivity" => {
                        for part in row["loose"].as_array().into_iter().flatten().flat_map(|group| group.as_array().into_iter().flatten()) {
                            block("failed", part.clone());
                        }
                    }
                    "clearance" => {
                        for pair in row["pairs"].as_array().into_iter().flatten() {
                            if let Some(reason) = pair_blocker(pair, row["accuracy"].as_f64()) {
                                block(reason, pair["pair"].clone());
                            }
                        }
                        for k in row["keepouts"].as_array().into_iter().flatten().filter(|k| k["status"] != "holds") {
                            block(if k["status"] == "fails" { "failed" } else { "unknown" }, json!([k["parts"][0]["part"], k["name"]]));
                        }
                        if !staged && row["verification_scope"]["instances"].as_u64().is_some_and(|n| n < 2) && !row["keepouts"].is_array() {
                            block("empty", J::Null);
                        }
                        if row["pairs_apart_by_estimated_boxes"].as_u64().unwrap_or(0) > 0 {
                            block("estimated", J::Null);
                        }
                    }
                    "requirements" => {
                        let claims = row["requirements"].as_array().map_or(&[][..], Vec::as_slice);
                        for claim in claims {
                            let reason = match claim["verdict"].as_str() {
                                Some("no") => "failed",
                                Some("stopped") => "stopped",
                                Some("yes") if claim["strength"] == "estimated" => "estimated",
                                Some("yes") | None => continue,
                                _ => "unknown",
                            };
                            block(reason, claim["name"].clone());
                        }
                        for name in &self.subjects {
                            if !claims.iter().any(|c| c["name"] == *name) {
                                block("missing_scope", json!(name));
                            }
                        }
                        if claims.is_empty() && !stopped {
                            block("empty", J::Null);
                        }
                        if row["counts"]["no"].as_u64().unwrap_or(0) > 0 && !claims.iter().any(|c| c["verdict"] == "no") {
                            block("failed", J::Null);
                        }
                        for clash in row["placement"]["clashes"].as_array().into_iter().flatten() {
                            block("failed", clash.clone());
                        }
                    }
                    "dfm" | "press_brake" if check == "press_brake" || row["parts"].is_object() => {
                        let parts = if staged { &row["parts"] } else { &row["press_brake"]["parts"] };
                        if parts.as_object().is_none_or(|m| m.is_empty()) && !row["findings"].is_array() {
                            block("empty", J::Null);
                        }
                        for (id, part) in parts.as_object().into_iter().flatten() {
                            let issues = part["issues"].as_array().map_or(&[][..], Vec::as_slice);
                            if issues.is_empty()
                                && (part["steps"].as_array().is_none_or(Vec::is_empty) || part["steps"].as_array().map(Vec::len) != part["bends"].as_array().map(Vec::len))
                            {
                                block("unknown", json!(id));
                            } else if !issues.is_empty() {
                                block(if issues.iter().any(|i| i.as_str().is_some_and(ink::lang::brake::is_finding)) { "failed" } else { "unknown" }, json!(id));
                            }
                        }
                        for id in row["without_bend_data"].as_array().into_iter().flatten().filter(|_| !row["findings"].is_array()) {
                            block("missing_scope", id.clone());
                        }
                        for f in row["findings"].as_array().into_iter().flatten().filter(|f| f["fails"] == true) {
                            block("failed", f["part"].clone());
                        }
                    }
                    "dfm" if row["findings"].is_array() => {
                        for f in row["findings"].as_array().into_iter().flatten().filter(|f| f["fails"] == true) {
                            block("failed", f["part"].clone());
                        }
                    }
                    "printability" | "dfm" | "targets" => {
                        // print-check reports mesh omissions separately from FDM findings.
                        if check != "targets" && row["warnings"].as_array().is_some_and(|w| !w.is_empty()) {
                            block("unknown", json!(a.file));
                        }
                        let targets = row["targets"].as_array().map_or(&[][..], Vec::as_slice);
                        if targets.is_empty() {
                            block("empty", J::Null);
                        }
                        for name in &self.subjects {
                            if !targets.iter().any(|t| t["target"] == *name) {
                                block("missing_scope", json!(name));
                            }
                        }
                        for target in targets {
                            let key = if check == "targets" { "ok" } else { "printable" };
                            if !target["unread"].is_null() || target[key] != true {
                                block(if target["unread"].is_null() && target[key] == false { "failed" } else { "unknown" }, target["target"].clone());
                            }
                        }
                    }
                    "parts" => {
                        let parts = row["parts"].as_array().map_or(&[][..], Vec::as_slice);
                        if parts.is_empty() && row["families"].as_object().is_none_or(|m| m.is_empty()) {
                            block("empty", J::Null);
                        }
                        for path in &self.subjects {
                            if !parts.iter().any(|p| p["import"] == *path) {
                                block("missing_scope", json!(path));
                            }
                        }
                        for e in row["errors"].as_array().into_iter().flatten() {
                            if !self.subjects.iter().any(|path| e["path"] == *path) {
                                block("missing_scope", e["path"].clone());
                            }
                        }
                        if row["partial"] == true {
                            block("missing_scope", json!(a.file));
                        }
                    }
                    _ => {}
                }
                let passed = if staged {
                    status == Some("passed")
                } else {
                    match check {
                        "requirements" => row["all_proven"] == true,
                        "clearance" => row["all_pairs_proven_clear"] == true,
                        "printability" => row["printable"] == true,
                        _ => true,
                    }
                };
                if status == Some("failed") {
                    groups.entry("failed").or_insert((1, vec![]));
                } else if !passed && groups.is_empty() {
                    groups.insert("unknown", (1, vec![]));
                }
            }
            if check == "clearance" && a.get("stage") == Some("proof") {
                let scope = &out["applied_scope"];
                if scope["motion"] == "undeclared" {
                    groups.insert("undeclared_motion", (1, vec![scope["target"].clone()]));
                } else if status == Some("passed") && out["all_pairs_proven_clear"] != true {
                    groups.insert("missing_scope", (1, vec![scope["target"].clone()]));
                }
            }
            let brake_parts = (check == "press_brake" || (check == "dfm" && row["parts"].is_object())).then(|| if staged { &row["parts"] } else { &row["press_brake"]["parts"] });
            for (reason, (count, subject)) in groups {
                let found = match reason {
                    "failed" if check == "clearance" => clearance_blocker_detail(row, count).or_else(|| spacing_blocker_detail(row, count)),
                    "unknown" if check == "clearance" => open_blocker_detail(row, count),
                    "failed" | "unknown" if brake_parts.is_some() => brake_parts
                        .and_then(|parts| brake_blocker_detail(parts, reason, &subject, count))
                        .or_else(|| (reason == "failed").then(|| made_blocker_detail(row, count)).flatten()),
                    "failed" | "unknown" if check == "fasteners" => fastener_blocker_detail(row, reason),
                    "failed" if check == "dfm" && row["findings"].is_array() => made_blocker_detail(row, count),
                    "failed" | "unknown" if check == "printability" || check == "dfm" => print_blocker_detail(row, &subject, count),
                    _ => None,
                };
                let detail = match reason {
                    "not_installed" => "Offline probe is not installed in this binary.",
                    "failed" if check == "connectivity" => row["detail"].as_str().unwrap_or("Evidence contradicts the requested check."),
                    "failed" | "unknown" if found.is_some() => found.as_deref().unwrap_or_default(),
                    "unknown" | "failed" if matches!(check, "sourcing" | "attachments" | "fasteners") => {
                        row["detail"].as_str().or_else(|| row["hold"].as_str()).or_else(|| row["findings"][0]["detail"].as_str()).unwrap_or("Offline evidence is incomplete.")
                    }
                    "undeclared_motion" => "Geometry reads t. Declare a t-span for proof.",
                    "missing_scope" => "Requested scope was not covered.",
                    "empty" => "No applicable evidence returned.",
                    "failed" if check == "requirements" && count == 1 => row["requirements"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|claim| Some(&claim["name"]) == subject.first())
                        .and_then(|claim| claim["detail"].as_str())
                        .unwrap_or("Evidence contradicts the requested check."),
                    "failed" => "Evidence contradicts the requested check.",
                    // An estimate stays open whatever is rerun here: say where its number and band are read.
                    "estimated" if check == "requirements" => "Only an estimate is available: it stays open. Read each value and band in ink require FILE --plain.",
                    "estimated" => "Only an estimate is available.",
                    "stopped" => "Execution stopped before completion.",
                    "skipped" => "Requested check did not run.",
                    "error" => out["error"]["message"].as_str().unwrap_or("Execution error."),
                    _ => "Evidence does not establish the requested check.",
                };
                blockers.push(json!({ "check":check,"reason":reason,"count":count,"subject":subject,"detail":detail }));
            }
        }
        if stopped && !blockers.iter().any(|b| b["reason"] == "stopped") {
            blockers.push(json!({"check":self.checks[0],"reason":"stopped","count":1,"subject":[],"detail":"Execution stopped before completion."}));
        }
        let mut summary = json!({"ok":out["ok"]});
        summary["execution_status"] = json!(if error {
            "error"
        } else if stopped {
            "stopped"
        } else {
            "complete"
        });
        summary["verdict"] = json!(if error {
            "error"
        } else if blockers.iter().any(|b| b["reason"] == "failed") {
            "failed"
        } else if !blockers.is_empty() {
            "incomplete"
        } else {
            "passed"
        });
        summary["requested_checks"] = json!(self.checks);
        summary["blockers"] = J::Array(blockers);
        if a.cmd == "check" && (a.get("stage").is_some() || a.get("brake-profile").is_some() || out["press_brake"].is_object()) {
            readiness::summarize(a, out, &mut summary);
        }
        if !error && !staged && (matches!(a.cmd.as_str(), "interfere" | "require") || a.cmd == "check" && a.get("name").is_none()) {
            summary["next"] = json!(format!(
                "ink check {} --stage proof: overlaps over the motion, loose parts, {}requirements in one answer, and what it leaves to ask.",
                a.file.as_deref().unwrap_or("FILE"),
                if PROBE.get().is_some() { "screws, " } else { "" }
            ));
        }
        // A progress checkpoint may already contain a provisional decision.
        let fields = out.as_object_mut().unwrap();
        fields.retain(|key, _| !summary.as_object().unwrap().contains_key(key));
        summary.as_object_mut().unwrap().append(fields);
        *out = summary;
    }

    pub fn exit(&self, v: &J, interactive: i32) -> i32 {
        if !self.enforce {
            return interactive;
        }
        match v["verdict"].as_str() {
            Some("passed") => 0,
            Some("failed" | "incomplete") => NOT_ALL_YES,
            _ => 1,
        }
    }
}

/// The first blocked part's own words: its finding when the plan failed, else what was not
/// established; with the first stroke that witnesses it, when the line is the search's.
fn brake_blocker_detail(parts: &J, reason: &str, subject: &[J], count: usize) -> Option<String> {
    use ink::lang::brake::is_finding;
    let (id, said) = subject.iter().find_map(|id| {
        let id = id.as_str()?;
        let issues: Vec<&str> = parts[id]["issues"].as_array()?.iter().filter_map(J::as_str).collect();
        let k = issues.iter().position(|i| if reason == "failed" { is_finding(i) } else { i.starts_with("Unverified:") })?;
        Some((
            id,
            match issues.get(k + 1).filter(|w| !is_finding(w) && !w.starts_with("Unverified:")) {
                Some(witness) => format!("{} ({witness})", issues[k]),
                None => issues[k].to_string(),
            },
        ))
    })?;
    Some(format!("{id}: {said}{}", more(count)))
}

/// The first thing that stops a part being made, in its own words, and what to do.
fn made_blocker_detail(row: &J, count: usize) -> Option<String> {
    let f = row["findings"].as_array()?.iter().find(|f| f["fails"] == true)?;
    Some(format!("{}: {} {}{}", f["part"].as_str()?, f["detail"].as_str()?, f["fix"].as_str()?, more(count)))
}

/// The first blocked target's own words: why it was not read, else its first finding.
fn print_blocker_detail(row: &J, subject: &[J], count: usize) -> Option<String> {
    let (name, said) = subject.iter().find_map(|name| {
        let target = row["targets"].as_array()?.iter().find(|t| t["target"] == *name)?;
        Some((name.as_str()?, target["unread"].as_str().or_else(|| target["issues"][0].as_str())?))
    })?;
    Some(format!("{name}: {said}{}", more(count)))
}

/// The first screw or bearing finding of its kind in its own words, how many there are of each, and the command for all.
fn fastener_blocker_detail(row: &J, reason: &str) -> Option<String> {
    let found: Vec<&J> = row["findings"].as_array()?.iter().filter(|f| (f["fails"] == true) == (reason == "failed")).collect();
    let each: Vec<String> = found.iter().filter_map(|f| Some(format!("{} {}", f["count"], f["code"].as_str()?))).collect();
    let what = if reason == "failed" { "" } else { "To look at, not shown wrong. " };
    Some(format!("{what}{} ({}; all: {})", found.first()?["detail"].as_str()?, each.join(", "), row["all"].as_str()?))
}

fn more(count: usize) -> String {
    if count > 1 { format!(" (+{} more)", count - 1) } else { String::new() }
}

/// Said where nothing overlaps: the first part in a keep-out, or the pair that comes closest.
fn spacing_blocker_detail(row: &J, count: usize) -> Option<String> {
    if let Some((k, part)) = row["keepouts"].as_array().into_iter().flatten().find_map(|k| Some((k, k["parts"].as_array()?.iter().find(|p| p["status"] == "fails")?))) {
        return Some(format!("{} is in the keep-out {}, or within {} mm of it.{}", part["part"].as_str()?, k["name"].as_str()?, k["required"], more(count)));
    }
    let gap = |p: &&J| p["clearance"]["gap"].as_f64().unwrap_or(0.0);
    let close = row["pairs"].as_array()?.iter().filter(|p| p["clearance"]["status"] == "fails").min_by(|p, q| gap(p).total_cmp(&gap(q)))?;
    let (a, b) = (close["pair"][0].as_str()?, close["pair"][1].as_str()?);
    let (gap, required) = (gap(&close), &close["clearance"]["required"]);
    Some(format!("{a} and {b} come within {gap:.3} mm, and {required} mm was asked. If they meet by design, say where: (contact A B ZONE).{}", more(count)))
}

/// The first pair not settled, and what its answer says would settle it.
fn open_blocker_detail(row: &J, count: usize) -> Option<String> {
    row["pairs"].as_array()?.iter().find_map(|p| {
        let open = [p, &p["clearance"]].into_iter().find(|a| a["status"] == "unknown")?;
        let why = ["unavailable", "hint", "note"].iter().find_map(|k| open[*k].as_str())?;
        Some(format!("{} and {} are not settled: {}.{}", p["pair"][0].as_str()?, p["pair"][1].as_str()?, why.trim_end_matches('.'), more(count)))
    })
}

/// A length to 0.01 mm, or to a micron where that says little.
fn short_mm(d: f64) -> String {
    if d.abs() < 0.1 { format!("{d:.3}") } else { format!("{d:.2}") }
}

fn clearance_blocker_detail(row: &J, count: usize) -> Option<String> {
    let pairs = row["pairs"].as_array()?;
    let worst = pairs
        .iter()
        .filter(|p| p["status"] == "fails")
        .filter_map(|p| {
            let arr = p["pair"].as_array()?;
            let (a, b) = (arr.first()?.as_str()?, arr.get(1)?.as_str()?);
            let depth = p["depth"].as_f64().or_else(|| p["value"].as_f64().filter(|v| *v < 0.0).map(|v| -v));
            let witness = p["witness"].as_array().filter(|w| w.len() == 3).and_then(|w| Some([w[0].as_f64()?, w[1].as_f64()?, w[2].as_f64()?]));
            let parted = p.get("parted_by").and_then(|m| Some((m["by"].as_f64()?, m["along"].as_array()?.iter().map(J::as_f64).collect::<Option<Vec<f64>>>()?)));
            Some((a, b, depth, witness, parted))
        })
        .max_by(|x, y| x.2.unwrap_or(-1.0).total_cmp(&y.2.unwrap_or(-1.0)))?;
    let (a, b, depth, witness, parted) = worst;
    let depth_s = depth.map_or(String::new(), |d| format!(" by {} mm", short_mm(d)));
    let at_s = witness.map_or(String::new(), |[x, y, z]| format!(" at [{x:.2}, {y:.2}, {z:.2}]"))
        + &parted
            .filter(|(_, u)| u.len() == 3)
            .map_or(String::new(), |(by, u)| format!("; between these two only, moving {b} {} mm along [{:.2}, {:.2}, {:.2}] parts them", short_mm(by), u[0], u[1], u[2]));
    Some(if count <= 1 {
        format!("{a} and {b} overlap{depth_s}{at_s}. Separate placements, cut clearance, or add (contact ...) for intended mating.")
    } else {
        format!("{count} overlapping pairs (worst: {a} and {b}, overlap{depth_s}{at_s}). Separate placements, cut clearance, or add (contact ...) for intended mating.")
    })
}

#[test]
fn interrupted_pair_progress_only_defers_raw_overlaps() {
    let args = Args::parse(&["interfere".into()]);
    let request = Request::new(&args);
    let mut out = json!({"ok":true,"stopped":true,"finished":{"of":"pairs"},"pairs":[
        {"pair":["bolt","nut"],"status":"fails","witness":[1,2,3]}
    ]});
    request.reconcile(&args, &mut out);
    assert_eq!(out["verdict"], "incomplete");
    assert_eq!(out["pairs"][0]["witness"], json!([1, 2, 3]));
    out["pairs"].as_array_mut().unwrap().push(json!({"pair":["a","b"],"status":"fails","contact_zones":[["a","b"]]}));
    request.reconcile(&args, &mut out);
    assert_eq!(out["verdict"], "failed");
}
