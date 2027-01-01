//! A staged check owns one view. Its clearance evidence is always scoped,
//! even when every pair at the selected pose has a proof.
use crate::*;
use ink::lang::{
    brake,
    fabrication::{Process, ProcessKind},
};
use std::borrow::Cow;
use std::collections::BTreeMap;

#[path = "drive_fit.rs"]
mod drive_fit;
#[path = "readiness.rs"]
pub(crate) mod readiness;
use readiness::{Evidence, Making, PROBE, Probe, making};

fn checks(a: &Args) -> impl Iterator<Item = &'static str> {
    let proof = a.get("stage") == Some("proof");
    ["load", "frames", "bom", "connectivity", "fasteners", "retention", "dfm", "clearance", "motors", "requirements", "attachments", "sourcing"].into_iter().filter(move |&name| {
        match name {
            "connectivity" | "motors" => proof,
            "fasteners" | "retention" => proof && PROBE.get().is_some(),
            "attachments" | "sourcing" => a.get("readiness").is_some(),
            _ => true,
        }
    })
}

fn not_applicable(name: &str, row: &J, no_pairs: bool) -> bool {
    row["reason"] == "no_checks_declared"
        || row["reason"] == "no_native_sheet"
        || (name == "clearance" && no_pairs)
        || (name == "requirements" && row["nothing_required"].is_string())
        // A motor no one asked about is named in `not_checked`: only one that cannot do its motion holds a proof up.
        || name == "motors"
}

/// The gears, belts and other parts under `target` that a coupling passes force between and that carry no rating.
fn meshes_unrated(s: &mut Session, target: &str) -> Vec<String> {
    let Ok(items) = s.doc.items(target) else { return Vec::new() };
    let rated = |path: &str| items.iter().any(|it| it.label == path && it.attrs.iter().any(|(k, _)| k == "ratings"));
    let couples = s.doc.relations_under(target).into_iter().filter(|r| r.kind.as_ref().is_some_and(|k| k.clauses.iter().any(|c| c.head == "couple")));
    // A belt, chain or cable whose tension is not stated is no coupling, and its wheels carry it all the same.
    let slack = items.iter().filter_map(|it| {
        let (_, Value::Data(drive)) = it.attrs.iter().find(|(k, _)| k == "drive")? else { return None };
        let drive = drive.value();
        let within = it.label.rsplit_once('/')?.0;
        let wheels = drive["stations"]
            .as_array()?
            .iter()
            .filter(|s| !["clamp", "idler", "anchor", "fairlead"].iter().any(|k| s["kind"] == *k))
            .filter_map(|s| Some(format!("{within}/{}", s["part"].as_str()?)));
        (drive["coupled"] == false).then(|| wheels.collect::<Vec<_>>())
    });
    couples.flat_map(|r| [r.a, r.b]).chain(slack.flatten()).filter(|path| !rated(path)).collect()
}

#[derive(Clone)]
struct Report {
    request: Request,
    revision: Option<String>,
    pending: Option<require::Pending>,
    scope: J,
    checks: J,
    active: &'static str,
    started: Instant,
}

pub(crate) fn answer(a: &Args, start: Instant, standalone: bool, request: Request) -> (String, i32) {
    let mut report = Report { request: request.clone(), revision: None, pending: None, scope: json!({}), checks: json!({}), active: "load", started: start };
    let result = report.configure(a).and_then(|budget| if let Some(budget) = budget.filter(|_| standalone) { report.timed(a, start, budget) } else { report.run(a, None) });
    let out = report.finish(a, result, start);
    let mut text = format_json(&out, a);
    text.push('\n');
    (text, request.exit(&out, i32::from(out["ok"] == false)))
}

/// The assemblies a proof is of: the one asked for, else each the file has at its top.
fn proven_of(s: &Session, a: &Args) -> Vec<String> {
    a.get("target").map(|t| vec![t.to_owned()]).unwrap_or_else(|| s.doc.top_assemblies().into_iter().map(str::to_owned).collect())
}

/// Check shared joint expressions once for the whole batch. Keep the individual
/// reads for solves (which can change the pose) and for diagnosing any failure.
fn placements_finite(s: &mut Session, items: &[Item]) -> bool {
    let mut roots: Vec<_> = items.iter().flat_map(Item::placement).collect();
    if !s.doc.solves.is_empty() {
        let params = s.doc.params_read(&roots);
        if params.iter().any(|&k| s.ctx.params[k].is_nan()) || !s.doc.solves_under(&params).is_empty() {
            return false;
        }
    }
    if s.read(&roots).is_err() {
        return false;
    }
    roots.retain(|&f| !s.doc.g.constant_value(f).is_some_and(f64::is_finite));
    if roots.is_empty() {
        return true;
    }
    let mut values = Vec::new();
    ink::eval::eval_points_many(&Tape::from_roots(&s.doc.g, &roots), &s.ctx, &[[0.; 3]], &mut values);
    values.iter().all(|v| v.is_finite())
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
                // The one-shot load policy is thread-local. Only standalone checks use this worker.
                ink::lang::single_command(true);
                let result = worker.run(
                    &args,
                    Some(&|report| {
                        let _ = tx.send((report.into_owned(), None));
                    }),
                );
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

    fn begin(&mut self, name: &'static str, checkpoint: &dyn Fn(Cow<'_, Self>)) -> Result<(), InkError> {
        self.active = name;
        self.started = Instant::now();
        if name != "load" {
            super::watched::at(match name {
                "bom" => "checking the parts list".into(),
                "dfm" => "checking manufacturability".into(),
                _ => format!("checking {name}"),
            });
        }
        checkpoint(Cow::Borrowed(self));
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
            if !matches!(key.as_str(), "stage" | "target" | "readiness" | "json" | "compact" | "deadline-ms" | "timeout" | "param")
                && (proof || !matches!(key.as_str(), "pose" | "t" | "dfm-process" | "min-bend-radius"))
            {
                return Err(InkError::msg(format!("--{key} is not valid for --stage {}", a.get("stage").unwrap())));
            }
        }
        if a.opts.get("target").is_some_and(|given| given.len() > 1 || given.iter().any(|t| t.contains(','))) {
            return Err(InkError::msg("--stage takes one --target: ask each on its own, or none for the whole file"));
        }
        let process = a.get("dfm-process");
        let route = process
            .map(|name| {
                let route = Process::parse(name).map_err(|why| InkError::msg(format!("--dfm-process {why}")))?;
                if PROBE.get().is_none() && !matches!(route, Process::Print | Process::Fdm | Process::Sheet | Process::Laser | Process::Cut) {
                    return Err(InkError::msg("--dfm-process expects sheet-metal or 3dp in this build"));
                }
                Ok(route.kind())
            })
            .transpose()?;
        let radius = a.f64("min-bend-radius")?;
        if radius.is_some_and(|r| route != Some(ProcessKind::SheetMetal) || !r.is_finite() || r <= 0.) {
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
        self.pending = (proof && (timeout.is_some() || ink::progress::reporting())).then(require::Pending::default);
        // The kernel needs a chance to return finished pairs before the hard
        // cutoff. The gimbal took up to 64 ms just to publish and exit. Cap
        // the reserve at 100 ms and scale it down for shorter calls.
        let search = timeout.map(|s| s - (s * 0.05).min(0.1));
        set_deadline(search.map(|s| (s - self.started.elapsed().as_secs_f64()).max(0.)));
        Ok(timeout.map(|t| std::time::Duration::try_from_secs_f64(t).unwrap_or(std::time::Duration::MAX)))
    }

    fn run(&mut self, a: &Args, save: Option<&dyn Fn(Cow<'_, Self>)>) -> Result<(), InkError> {
        let start = self.started;
        // Stage boundaries borrow the running report. Pair updates already
        // own a snapshot, so the timeout reader can take it directly.
        let checkpoint = &|report: Cow<'_, Self>| {
            if ink::progress::reporting() {
                if let Some(save) = save {
                    save(Cow::Borrowed(report.as_ref()));
                }
                let report = report.into_owned();
                // The progress reader uses "answer" if the process is cancelled.
                // Reserve running/done events for individual pairs and claims.
                let active = report.active;
                let mut event = json!({"status":active, "answer":null});
                event["answer"] = report.finish(a, Err(InkError::time_limit(active)), start);
                ink::claims::progress(event);
            } else if let Some(save) = save {
                save(report);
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
        let target = a.get("target").or_else(|| s.doc.default_target_name()).map(str::to_owned);
        if let Some(target) = &target {
            self.scope["target"] = json!(target);
        }
        self.scope["additional_cases_excluded_from_clearance"] = json!(!s.doc.cases.is_empty());
        let others: Vec<_> = s.doc.top_assemblies().into_iter().filter(|&name| Some(name) != target.as_deref()).collect();
        if !others.is_empty() {
            self.scope["other_top_assemblies"] = json!(others);
        }
        // One named, and there is more in the file: what is answered is of that one alone (`Request::reconcile`).
        if let Some(asked) = a.get("target")
            && (!others.is_empty() || s.doc.default_target_name() != Some(asked))
        {
            let rest = if others.is_empty() { vec!["the file's other bodies"] } else { others };
            self.scope["not_checked"] = json!(rest);
        }
        self.scope["outside_contact_zones"] = json!(true);
        scope_fields(&mut self.scope, &s);
        self.record("passed", json!({"warnings": s.doc.load_warnings, "bodies": s.doc.bodies.len(), "studies": s.doc.ext.iter().filter(|x| x.head == "study").count(), "wires_unasked": s.doc.wires_unasked(true)}))?;
        let asked = target.as_ref().map(|t| format!("{t}/"));
        if proof && let Some(springs) = s.doc.spring_motion_for(asked.as_deref().into_iter()) {
            self.checks["load"]["spring_motion"] = json!(springs.warning());
        }
        let mut tops: Vec<String> = Vec::new();
        if proof {
            tops = proven_of(&s, a);
            let motors: Vec<J> = tops.iter().flat_map(|of| registry().packages.iter().flat_map(|p| p.motors(&mut s, of)).collect::<Vec<_>>()).collect();
            self.checks["load"]["motors"] = json!(motors);
            // Where the file has a root, its other assemblies are pieces of that or cases tried of it.
            let whole = if tops.iter().any(|t| t == "root") { vec!["root".to_string()] } else { tops.clone() };
            let mut unstated: Vec<J> = Vec::new();
            for row in whole.iter().flat_map(|of| registry().packages.iter().flat_map(|p| p.unstated(&mut s, of)).collect::<Vec<_>>()).collect::<Vec<_>>() {
                // One line for each question, by the first assembly that leaves it open.
                if !unstated.iter().any(|r| r["ask"] == row["ask"]) {
                    unstated.push(row);
                }
            }
            unstated.extend(ink_ratings::unasked(&mut s, &whole));
            let mut failed = vec![];
            // A lead that contradicts its screw does so in whichever assembly it stands, as a motor's limits do.
            for top in &tops {
                drive_fit::check(&mut s, top, whole.contains(top), &mut unstated, &mut failed)?;
            }
            if !failed.is_empty() {
                self.checks["load"]["drive_fit"] = json!(failed);
                self.checks["load"]["verdict"] = json!("failed");
            }
            self.checks["load"]["unstated"] = json!(unstated);
        }

        if let Some(pending) = &self.pending {
            require::broken_at_load(&mut s, pending);
        }
        self.begin("frames", checkpoint)?;
        // The loader resolves frame-of and mating names. Check the actual
        // chained placements too, including time-dependent joints.
        ink::lang::command::solved(&s)?;
        let items = match a.get("target") {
            Some(asked) => s.doc.items(asked)?,
            None if s.doc.bodies.is_empty() => vec![],
            None => s.doc.default_items()?,
        };
        if proof && items.len() > 1 {
            let mut nuts: Vec<_> = items
                .iter()
                .filter_map(|item| {
                    let body = s.doc.body(&item.instance.as_ref()?.0)?;
                    body.frames.iter().any(|(n, _)| n == "nut-start").then_some(item.label.as_str())
                })
                .collect();
            if !nuts.is_empty() {
                for r in tops.iter().flat_map(|of| s.doc.relations_under(of)) {
                    if r.kind.is_some_and(|k| k.name == "lead-screw") {
                        nuts.retain(|n| *n != r.b && !n.strip_prefix(&r.b).is_some_and(|tail| tail.starts_with('/')));
                    }
                }
                if !nuts.is_empty() {
                    self.checks["load"]["nuts_unasked"] = json!(nuts);
                }
            }
        }
        if proof {
            let names: Vec<_> = registry().packages.iter().flat_map(|p| p.parts_with_estimates(&s.doc, &items)).collect();
            if !names.is_empty() {
                self.scope["parts_with_estimates"] = json!(names);
            }
        }
        let mut refused = Vec::new();
        // Bound the number of outputs kept live together even for a large pattern.
        for batch in items.chunks(1024) {
            if placements_finite(&mut s, batch) {
                continue;
            }
            for item in batch {
                if let Err(e) = s.read(&item.placement()) {
                    refused.push(json!({"target": item.label, "reason": e.message}));
                    continue;
                }
                if let Some((_, xf)) = &item.instance
                    && xf.t.iter().chain(xf.r.iter().flatten()).any(|&f| !s.doc.scalar(f, &s.ctx).is_finite())
                {
                    return Err(InkError::msg(format!("{} has a non-finite placement", item.label)));
                }
            }
        }
        let mut placed = json!({"placements": items.len() - refused.len(), "at_time": s.ctx.t});
        if !refused.is_empty() {
            placed["detail"] = json!(format!("{} placed by a value that is not available: {}", refused.len(), refused[0]["reason"].as_str().unwrap_or_default()));
            placed["not_available"] = json!(refused);
        }
        self.record(if refused.is_empty() { "passed" } else { "unknown" }, placed)?;

        self.begin("bom", checkpoint)?;
        let mut quantities = BTreeMap::new();
        for item in &items {
            if let Some((name, _)) = &item.instance {
                *quantities.entry(name.as_str()).or_insert(0usize) += 1;
            }
        }
        let mut made_by = std::collections::BTreeSet::new();
        let mut no_process = std::collections::BTreeSet::new();
        let mut unknown_process = std::collections::BTreeSet::new();
        for item in &items {
            let Some((name, _)) = &item.instance else { continue };
            let Some(body) = s.doc.body(name) else { continue };
            let attrs = item.attrs.iter().chain(body.attrs.iter());
            let text = |key: &str| {
                attrs.clone().find(|(k, _)| k == key).and_then(|(_, v)| match v {
                    Value::Str(p) => Some(p.as_str()),
                    _ => None,
                })
            };
            if s.doc.record_of(body.scope()).is_some() {
                continue;
            }
            // List stated processes, even on a stand-in. Keep the command
            // that reports which parts it skipped as references.
            if let Some(p) = text("process").or_else(|| text("fabrication")) {
                if Process::bought(p) {
                    continue;
                }
                match ProcessKind::parse(p) {
                    Ok(kind) => {
                        made_by.insert(kind.as_str());
                    }
                    Err(_) if matches!(text("role"), Some("reference" | "reference-only" | "context")) => {}
                    Err(why) => {
                        unknown_process.insert(format!("{name}: {why}"));
                    }
                }
            } else if !attrs.clone().any(|(k, _)| {
                matches!(k.as_str(), "role" | "flexible-cable" | "mpn" | "sku" | "supplier" | "vendor" | "part_number" | "part-number" | "datasheet" | "spec" | "buy" | "cots")
            }) {
                no_process.insert(name);
            }
        }
        // One that is not laid is to be bought, and nothing here says how much of it.
        let unlaid = s.doc.wires_not_laid(&items);
        let mut counted = quantities.clone();
        for of in items.iter().filter(|it| unlaid.iter().any(|w| w.bodies.contains(&it.label))).filter_map(|it| it.instance.as_ref()) {
            counted.remove(of.0.as_str());
        }
        let mut bill = json!({});
        told_unlaid(&mut bill, &unlaid);
        extend(&mut bill, json!({"instances": items.len(), "distinct_bodies": counted.len(), "quantities": counted, "made_by": made_by, "no_process": no_process}));
        if !unknown_process.is_empty() {
            bill["unknown_process"] = json!(unknown_process);
        }
        self.record("passed", bill)?;

        if proof {
            if let Some(asked) = a.get("target")
                && let Some(wired) = s.doc.unasked_machine_wiring(asked)?
            {
                self.scope["wiring_not_checked"] = json!(wired);
            }
            self.begin("connectivity", checkpoint)?;
            let (verdict, report) = connectivity(&mut s, &items, target.as_deref());
            self.record(verdict, report)?;
        }

        if let Some(process) = a.get("dfm-process") {
            self.begin("dfm", checkpoint)?;
            let radius = a.f64("min-bend-radius")?;
            let named = ProcessKind::parse(process).map_err(InkError::msg)?.as_str();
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
            let all = fastener_command(a, a.get("target"));
            self.probe("fasteners", Probe::Fasteners { target: target.as_deref(), all: &all }, &mut s, &items, checkpoint)?;
            // Never combine independent placements into one scene. A screw in one cannot be held by a part in another.
            for name in tops.iter().filter(|name| Some(name.as_str()) != target.as_deref()) {
                self.begin("fasteners", checkpoint)?;
                let other = s.doc.items(name)?;
                let all = fastener_command(a, Some(name));
                let (verdict, mut details) = Self::evidence("fasteners", Probe::Fasteners { target: Some(name), all: &all }, &mut s, &other);
                details["verdict"] = json!(verdict);
                self.checks["fasteners"]["other_assemblies"][name] = details;
            }
            if items.len() >= 2 {
                self.probe("retention", Probe::Retention, &mut s, &items, checkpoint)?;
            }
        }

        let mut wiring = None;
        if items.len() >= 2 {
            self.begin("clearance", checkpoint)?;
            wiring = self.pending.as_ref().and_then(|pending| require::Electrical::ready(&s, a, pending));
            let before = proof.then(|| s.held());
            let mut query = Args::parse(&["interfere".into()]);
            if let Some(target) = &target {
                query.opts.insert("target".into(), vec![target.clone()]);
            }
            let total = items.len() * (items.len() - 1) / 2;
            // Only the timeout reader, progress log and concurrent wiring check consume provisional answers.
            let snapshots = save.is_some() || ink::progress::reporting() || wiring.is_some();
            let tell = |so_far: J| {
                let answered = so_far["pairs"].as_array().into_iter().flatten().any(|p| p["status"] != "unknown");
                let mut progress = self.clone();
                progress.checks["clearance"] = so_far;
                progress.checks["clearance"]["total_pairs"] = json!(total);
                progress.checks["clearance"].as_object_mut().unwrap().remove("all_pairs_proven_clear");
                checkpoint(Cow::Owned(progress));
                wiring.iter().filter(|_| answered).for_each(require::Electrical::go);
            };
            let mut evidence = clearance(&mut s, &query, false, snapshots.then_some(&tell))?;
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
            self.probe("sourcing", Probe::Sourcing(a.get("target")), &mut s, &items, checkpoint)?;
        }
        if proof {
            self.begin("requirements", checkpoint)?;
            args.opts.insert("stage".into(), vec!["proof".into()]);
            args.opts.insert("imports".into(), vec!["true".into()]);
            args.opts.extend(a.opts.get("target").map(|t| ("target".into(), t.clone())));
            let ink_ratings::Unheard { unread, left_out, unreadable } = ink_ratings::unheard(&mut s, &tops)?;
            self.checks["load"]["meshes_unrated"] = json!(tops.iter().flat_map(|top| meshes_unrated(&mut s, top)).collect::<std::collections::BTreeSet<_>>());
            args.opts.insert("motors".into(), tops);
            let mut report = require::run(s, &args, &mut J::Null, None, self.pending.as_ref(), wiring)?;
            if !unreadable.is_empty() {
                report["ratings_not_checked"] = json!(unreadable);
            }
            if !unread.is_empty() {
                report["facts_not_read"] = unread.into_iter().map(|(on, said)| json!({"on": on, "said": said})).collect();
            }
            if !left_out.is_empty() {
                report["facts_left_out"] = left_out.into_iter().map(|(on, facts)| json!({"on": on, "facts": facts})).collect();
            }
            let motors = report["motors"].take();
            readiness::motors_at_cases(&mut self.checks["load"]["motors"], &report["motors_at"].take());
            let any = |is: &str| motors.as_array().into_iter().flatten().any(|m| m["verdict"] == is);
            if motors.as_array().is_some_and(|m| !m.is_empty()) {
                self.checks["motors"] = json!({"verdict": if any("no") { "failed" } else if motors.as_array().into_iter().flatten().all(|m| m["verdict"] == "yes") { "passed" } else { "unknown" }, "motors": motors});
            }
            let verdict = if report["counts"]["stopped"].as_u64().unwrap_or(0) > 0 {
                "stopped"
            } else if report["counts"]["no"].as_u64().unwrap_or(0) > 0 {
                "failed"
            } else if self.request.met(&report) {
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

    fn probe(&mut self, name: &'static str, probe: Probe, s: &mut Session, items: &[Item], checkpoint: &dyn Fn(Cow<'_, Self>)) -> Result<(), InkError> {
        self.begin(name, checkpoint)?;
        let (status, details) = Self::evidence(name, probe, s, items);
        self.record(status, details)
    }

    fn evidence(name: &str, probe: Probe, s: &mut Session, items: &[Item]) -> (&'static str, J) {
        let Some(run) = PROBE.get() else {
            return ("skipped", json!({"reason":"not_installed"}));
        };
        match run(probe, s, items) {
            Ok(Evidence::Passed(v)) if name == "retention" && v["checked"] == 0 => ("skipped", v),
            Ok(Evidence::Passed(v)) => ("passed", v),
            Ok(Evidence::Failed(v)) => ("failed", v),
            Ok(Evidence::Incomplete(v)) if name == "retention" && v["warnings"] != 0 => ("warning", v),
            Ok(Evidence::Incomplete(v)) => ("unknown", v),
            Ok(Evidence::NotApplicable(left)) => {
                ("skipped", if left.is_empty() { json!({"reason":"no_checks_declared"}) } else { json!({"reason":"no_checks_declared","not_checked":left}) })
            }
            Err(e) => ("unknown", json!({"reason":"probe_error","detail":e})),
        }
    }

    fn finish(mut self, a: &Args, result: Result<(), InkError>, start: Instant) -> J {
        let stopped = ink::stop::reached() || result.as_ref().is_err_and(|e| e.open == Some(ink::lang::Open::Stopped)) || self.checks[self.active]["verdict"] == "stopped";
        let error = result.err().filter(|_| !stopped);
        if error.is_some() || stopped {
            if self.scope["additional_cases_excluded_from_clearance"] == true && self.checks["requirements"]["verdict"].is_null() {
                for motor in self.checks["load"]["motors"].as_array_mut().into_iter().flatten().filter(|m| m["shaft_load"]["status"] == "estimated") {
                    motor["shaft_load"] = json!({"status":"unknown","detail":"the proof stopped before checking every case of the shaft load"});
                }
            }
            if stopped
                && self.checks["requirements"].is_null()
                && let Some(mut rows) = self.pending.as_ref().and_then(require::Pending::report)
            {
                rows["verdict"] = json!("stopped");
                self.checks["requirements"] = rows;
            }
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
            counts[verdict] = json!(counts[verdict].as_u64().unwrap_or_default() + 1);
            let optional = name == "retention" || (name == "dfm" && !self.request.checks.contains(&"dfm")) || not_applicable(name, row, no_pairs);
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
        let in_part = self.scope["not_checked"].is_array();
        let complete = !other_assemblies
            && !in_part
            && self.scope["tolerances_dropped"] != true
            && self.scope["additional_cases_excluded_from_clearance"] == false
            && self.checks["clearance"]["verdict"] == "passed"
            && !stopped
            && error.is_none();
        let sweep = complete && proof && self.scope["t_span"].is_array() && self.checks["clearance"]["verification_scope"]["t_span"] == self.scope["t_span"];
        let static_model = self.scope["motion"] == "none";
        if !static_model && !sweep {
            remaining.push("full_motion_clearance");
        }
        let next = if error.is_some() || counts["failed"] != 0 {
            "fix reported errors and rerun".to_owned()
        } else if stopped {
            "retry with a larger --deadline-ms".to_owned()
        } else if proof && in_part {
            proof_command(a, None, self.request.strict)
        } else if !proof {
            proof_command(a, a.get("target"), self.request.strict)
        } else if !remaining.is_empty() {
            "review unproved checks and declared motion".to_owned()
        } else if no_pairs && self.checks["requirements"]["nothing_required"].is_string() && self.checks["dfm"]["verdict"] == "skipped" {
            "no part pairs or requirements to prove. State a requirement or select a manufacturing check".to_owned()
        } else {
            "answer what not_checked asks, and review release criteria beyond it".to_owned()
        };
        let mut out = json!({"ok":error.is_none(), "revision":self.revision, "stage":a.get("stage"), "applied_scope":self.scope,
            "checks":null, "counts":counts, "remaining":remaining, "next_action":next, "ms":round_ms(start.elapsed().as_secs_f64()*1000.),
            "all_pairs_proven_clear":sweep || (static_model && complete), "release_clear":false, "stopped":stopped});
        out["checks"] = self.checks;
        if stopped {
            out["stopped_why"] = json!(ink::stop::why());
        }
        if out["checks"]["clearance"]["pairs_not_asked"].is_number() {
            // Clear of all but these: a cable chain's links on each other.
            out["pairs_not_asked"] = out["checks"]["clearance"]["pairs_not_asked"].clone();
        }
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
                // Those that an estimate answers are summed up (`by_estimate`): hundreds of them on a wired machine.
                pairs.retain(|p| p["accuracy_given_by"] == "tolerance" || pair_blocker(p, asked).is_some_and(|why| why != "estimated"));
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

/// No part, and no separate piece of one, is left touching nothing at the start pose. A part held only by way of an
/// estimate or a refused value leaves the check open.
///
/// `(contact A B ZONE)` only allows A and B to overlap inside ZONE. It holds nothing, so a part
/// counts as held by what it comes within `loose::GAP` of, by a joint, or by a `(relate ...)`.
/// A body may be several solids on purpose (inserts, feet, a bearing's balls), so each piece is
/// asked what a part is asked rather than the body being asked to be one solid. The largest
/// keeps the part's name, and with it the part's joint and relations. The rest must touch.
fn connectivity(s: &mut Session, items: &[Item], target: Option<&str>) -> (&'static str, J) {
    use ink::lang::loose;
    let target = target.and_then(|t| s.doc.target(t));
    let relations = target.map_or_else(Vec::new, |t| s.doc.relations_of(&t));
    let (relations, contacts): (Vec<_>, Vec<_>) = relations.into_iter().partition(|r| r.kind.is_some());
    let held: Vec<loose::Tied> = relations.iter().map(Into::into).collect();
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
        if asked.len() < 2 { Ok(Some(loose::Found::default())) } else { loose::at_start(s, &asked, &held, loose::GAP) }
    });
    (s.doc.placed, s.doc.placed_labels) = kept;
    let mut out = json!({"gap":loose::GAP, "parts":items.len(), "split":split});
    let verdict = match found {
        Ok(Some(found)) => {
            let groups = &found.loose;
            let mut note = found.said(loose::GAP);
            if !groups.is_empty() {
                let pieces = groups.iter().flatten().any(|part| part.ends_with(')') && !items.iter().any(|it| it.label == *part));
                let part_of = |piece: &str| piece.rsplit_once(" (piece ").map_or(piece, |(part, _)| part).to_owned();
                let covers = |end: &str, label: &str| label.strip_prefix(end).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
                if contacts.iter().any(|r| groups.iter().flatten().any(|part| covers(&r.a, &part_of(part)) || covers(&r.b, &part_of(part)))) {
                    note += " A contact zone only allows overlap there. It holds nothing.";
                }
                if pieces {
                    note += " (piece N) is one of the solids its body is a union of, the Nth box under split.";
                } else if groups.len() > found.hung().len() {
                    note += " See `ink spec --section 'Held parts'`.";
                }
            }
            if !note.is_empty() {
                out["detail"] = json!(note);
            }
            out["loose"] = json!(groups);
            if !found.open.is_empty() {
                out["open"] = json!(found.open);
            }
            match (groups.is_empty(), found.open.is_empty()) {
                (false, _) => "failed",
                (true, false) => "unknown",
                (true, true) => "passed",
            }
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
        Ok(Evidence::NotApplicable(_)) => ("unknown", json!({"reason":"no_parts"})),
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
            Node::Tag(t, a) if !s.doc.g.tag_names[t as usize].starts_with("estimated: ") => open.push(a),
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
            if body.attrs.iter().any(|(k, v)| matches!(k.as_str(), "process" | "fabrication") && matches!(v, Value::Str(p) if Process::read(p) == Some(Process::Sheet))) {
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

/// The verdict of a run where all that was asked is met, some of it by an estimate alone: it must not read as a proof does.
const ON_ESTIMATES: &str = "passed_on_estimates";

/// Capture intent before starting work. In a staged run, pairs and declared
/// requirements are conditional on the inventory, never on which rows finished.
#[derive(Clone)]
pub(crate) struct Request {
    checks: Vec<&'static str>,
    subjects: Vec<String>,
    /// The exit code is the verdict's (`exit`).
    pub enforce: bool,
    /// `--require-proven`: an estimate is no yes, and nothing to prove is no proof.
    strict: bool,
}

impl Request {
    pub fn new(a: &Args) -> Self {
        let checks = match a.cmd.as_str() {
            "check" if a.get("stage").is_some() => checks(a)
                .filter(|&name| match name {
                    // A proven way out is a warning, never a proof blocker.
                    "retention" => false,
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
        let strict = a.get("require-proven").is_some();
        // A check of one named question asks for its verdict as a proof does. Without one, check reports how the work stands.
        let one_question = || ["cable-clearance", "brake-profile", "die-opening"].iter().any(|k| a.get(k).is_some());
        let proof = match a.cmd.as_str() {
            "interfere" | "require" | "print-check" => true,
            "check" => a.get("stage").map_or_else(one_question, |stage| stage == "proof"),
            _ => false,
        };
        Self { checks, subjects, enforce: strict || proof, strict }
    }

    pub fn supported(&self) -> bool {
        !self.checks.is_empty()
    }

    /// Every requirement is met as this command asks it: proven, or with an estimate or a stated number behind some yes where
    /// `--require-proven` is not given. Wiring that is only not settled is said apart (`wiring_not_proven_safe`).
    fn met(&self, requirements: &J) -> bool {
        // The non-wiring proofs may all hold while a conditional wiring fault blocks this stage.
        if requirements["requirements"].as_array().is_some_and(|claims| claims.iter().any(hangs)) {
            return false;
        }
        let is = |key: &str| requirements[key] == true;
        is("all_proven") || is("all_but_wiring_proven") || !self.strict && (is("all_yes") || is("all_but_wiring_yes"))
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
        // Requirements, and screws, whose yes is an estimate: a yes, said to be one, and no proof where one is required.
        let mut estimated = Vec::<J>::new();
        let primary = self.checks.iter().chain(&brake).map(|&name| (name, None, if staged { &out["checks"][name] } else { &*out }));
        let others = out["checks"]["fasteners"]["other_assemblies"].as_object().into_iter().flatten().map(|(name, row)| ("fasteners", Some(name), row));
        for (check, assembly, row) in primary.chain(others) {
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
                    "load" if row["spring_motion"].is_string() => block("unknown", json!(a.file)),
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
                        let guessed: Vec<J> = row["by_estimate"].as_array().into_iter().flatten().map(|f| f["part"].clone()).collect();
                        if !self.strict {
                            estimated.extend(guessed);
                        } else if !guessed.is_empty() {
                            groups.insert("estimated", (guessed.len(), guessed.into_iter().take(8).collect()));
                        }
                    }
                    "bom" if row["instances"] == 0 => block("empty", J::Null),
                    "motors" => {
                        let failed = row["motors"].as_array().into_iter().flatten().filter(|m| m["verdict"] == "no");
                        let mut drives: Vec<&str> = failed.filter_map(|m| Some(m["name"].as_str()?.split_once(':')?.1)).collect();
                        drives.dedup();
                        drives.into_iter().for_each(|path| block("failed", json!(path)));
                    }
                    "connectivity" => {
                        for part in row["loose"].as_array().into_iter().flatten().flat_map(|group| group.as_array().into_iter().flatten()) {
                            block("failed", part.clone());
                        }
                        for part in row["open"].as_array().into_iter().flatten() {
                            block("unknown", part.clone());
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
                        if !staged && row["motion_at_one_pose"] == true {
                            let target = row["verification_scope"]["target"].clone();
                            block("undeclared_motion", if target.is_null() { json!(a.file) } else { target });
                        }
                        if let Some(n) = row["pairs_unchecked_by_springs"].as_u64() {
                            groups.entry("unknown").or_default().0 += n as usize;
                        }
                    }
                    "requirements" => {
                        let claims = row["requirements"].as_array().map_or(&[][..], Vec::as_slice);
                        // A search for faults that found none is open for good: it holds up what asked for it by name alone.
                        let held_up = |c: &&J| {
                            c["searched_for_faults"] != true || c["verdict"] == "no" || c["verdict"] == "stopped" || hangs(c) || self.subjects.iter().any(|s| c["name"] == *s)
                        };
                        for claim in claims.iter().filter(held_up) {
                            let reason = match claim["verdict"].as_str() {
                                Some("no") => "failed",
                                Some("stopped") => "stopped",
                                Some("yes") if claim["strength"] == "estimated" && self.strict => "estimated",
                                Some("yes") if in_part(claim).is_some() => "unknown",
                                Some("yes") if claim["strength"] == "estimated" => {
                                    estimated.push(claim["name"].clone());
                                    continue;
                                }
                                Some("yes") | None => continue,
                                _ => "unknown",
                            };
                            block(reason, claim["name"].clone());
                        }
                        for name in &self.subjects {
                            if !claims.iter().any(|c| c["name"].as_str().is_some_and(|n| ink::lang::matches(name, n))) {
                                block("missing_scope", json!(name));
                            }
                        }
                        if claims.is_empty() && !stopped && (self.strict || !self.subjects.is_empty()) {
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
                    status == Some("passed") || check == "motors"
                } else {
                    match check {
                        "requirements" => self.met(row) || row["nothing_required"].is_string(),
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
                } else if (status == Some("passed") || status == Some("skipped") && scope["other_top_assemblies"].is_array() && scope["not_checked"].is_null())
                    && out["all_pairs_proven_clear"] != true
                    // Clear, and stopped later in another check: that one's blocker says so.
                    && (!stopped || unasked_clearance_detail(scope, "").is_some())
                {
                    groups.insert("missing_scope", (1, vec![scope["target"].clone()]));
                }
            }
            let brake_parts = (check == "press_brake" || (check == "dfm" && row["parts"].is_object())).then(|| if staged { &row["parts"] } else { &row["press_brake"]["parts"] });
            for (reason, (count, subject)) in groups {
                let found = match reason {
                    "failed" if check == "load" => row["drive_fit"].as_array().map(|v| v.iter().filter_map(J::as_str).collect::<Vec<_>>().join(" ")),
                    "unknown" if check == "load" => row["spring_motion"].as_str().map(str::to_owned),
                    "failed" if check == "clearance" => clearance_blocker_detail(row, count).or_else(|| spacing_blocker_detail(row, count)),
                    "failed" if check == "requirements" => failed_requirement_detail(row, count),
                    "unknown" if check == "requirements" => open_requirement_detail(row, &subject, count),
                    "failed" if check == "motors" => readiness::motor_failed(&out["checks"]).map(|said| format!("{said}{}", more(count))),
                    "estimated" if check == "clearance" => row["by_estimate"]["note"].as_str().map(|said| format!("{said}.")),
                    "missing_scope" if check == "clearance" => unasked_clearance_detail(&out["applied_scope"], a.file.as_deref().unwrap_or("FILE")),
                    "unknown" if check == "clearance" => row["wires_not_laid"]["note"].as_str().map(str::to_string).or_else(|| open_blocker_detail(row, count)),
                    "failed" | "unknown" if brake_parts.is_some() => brake_parts
                        .and_then(|parts| brake_blocker_detail(parts, reason, &subject, count))
                        .or_else(|| (reason == "failed").then(|| made_blocker_detail(row, count)).flatten()),
                    "failed" | "unknown" if check == "fasteners" => fastener_blocker_detail(row, reason),
                    "estimated" if check == "fasteners" => row["by_estimate"][0]["detail"].as_str().map(|said| format!("Only an estimate: {said}{}", more(count))),
                    "failed" if check == "dfm" && row["findings"].is_array() => made_blocker_detail(row, count),
                    "failed" | "unknown" if check == "printability" || check == "dfm" => print_blocker_detail(row, &subject, count),
                    _ => None,
                };
                let detail = match reason {
                    "not_installed" => "Offline probe is not installed in this binary.",
                    "failed" | "unknown" if check == "connectivity" && row["detail"].is_string() => row["detail"].as_str().unwrap_or("Evidence contradicts the requested check."),
                    "failed" | "unknown" if found.is_some() => found.as_deref().unwrap_or_default(),
                    "unknown" | "failed" if matches!(check, "frames" | "sourcing" | "attachments" | "fasteners") => {
                        row["detail"].as_str().or_else(|| row["hold"].as_str()).or_else(|| row["findings"][0]["detail"].as_str()).unwrap_or("Offline evidence is incomplete.")
                    }
                    "undeclared_motion" if !staged => row["note"].as_str().unwrap_or("Geometry reads t. Pass --t-span A:B or declare (t-span a b) in the file."),
                    "undeclared_motion" => "Geometry reads t. Declare a t-span for proof.",
                    "missing_scope" => found.as_deref().unwrap_or("Requested scope was not covered."),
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
                    "estimated" if check == "requirements" => {
                        "Only an estimate is available: it stays open. Read each value and band with require --plain, keeping the same overrides."
                    }
                    "estimated" => found.as_deref().unwrap_or("Only an estimate is available."),
                    "stopped" => "Execution stopped before completion.",
                    "skipped" => "Requested check did not run.",
                    "error" => out["error"]["message"].as_str().unwrap_or("Execution error."),
                    _ => "Evidence does not establish the requested check.",
                };
                let mut blocker = json!({ "check":check,"reason":reason,"count":count,"subject":subject,"detail":detail });
                if let Some(name) = assembly {
                    blocker["assembly"] = json!(name);
                }
                blockers.push(blocker);
            }
            // A load somebody wrote down is a question of theirs: a pass that never looked at it would answer it.
            if let Some(unread) = row["facts_not_read"].as_array() {
                let said: Vec<&str> = unread.iter().take(4).filter_map(|f| f["said"].as_str()).collect();
                let more = if unread.len() > 4 { format!("; and {} more", unread.len() - 4) } else { String::new() };
                let on: Vec<&J> = unread.iter().map(|f| &f["on"]).collect();
                blockers.push(json!({ "check":check,"reason":"fact_not_read","count":unread.len(),"subject":on,
                    "detail":format!("Written down and checked by nothing: {}{more}.", said.join("; ")) }));
            }
        }
        if let Some(wired) = out["applied_scope"]["wiring_not_checked"].as_str() {
            blockers.push(json!({"check":"wiring","reason":"missing_scope","count":1,"subject":[wired],"detail":format!(
                "The machine checks for contact capacity, wire fit and wire clearance only run on the main assembly. Make '{wired}' the main assembly in a separate file and check it there.")}));
        }
        for motor in out["checks"]["load"]["motors"].as_array().into_iter().flatten() {
            let shaft = &motor["shaft_load"];
            if shaft["status"] == "failed" {
                blockers.push(json!({"check":"shaft_load","reason":"failed","count":1,"subject":[motor["path"]],"detail":shaft["detail"]}));
            }
        }
        // What is answered of one target is never an answer of the file: whatever became of it, the rest is open.
        let covered = staged.then(|| covered(a, out, &blockers, error, stopped, self.strict)).flatten();
        if let Some(covered) = &covered {
            blockers.retain(|b| !said_by_rest(out, b));
            blockers.push(json!({"check":"scope","reason":"rest_not_checked","count":covered["not_checked"].as_array().map_or(1, Vec::len),
                "subject":covered["not_checked"],"detail":covered["note"]}));
        }
        for gone in out["not_available"].as_array().into_iter().flatten() {
            let detail = format!("Not available: {}", gone["reason"].as_str().unwrap_or_default());
            blockers.push(json!({"check":self.checks[0],"reason":"unknown","count":1,"subject":[gone["target"]],"detail":detail}));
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
        } else if a.get("stage") == Some("proof") && nothing_proven(&out["checks"]) || a.cmd == "require" && out["nothing_required"].is_string() {
            "nothing_to_check"
        } else if !estimated.is_empty() {
            ON_ESTIMATES
        } else {
            "passed"
        });
        // Beside the verdict: what it leaves out, and which yeses are no proof.
        if a.get("stage") == Some("proof") {
            summary["headline"] = J::Null;
        }
        if !estimated.is_empty() {
            summary["estimated_yes"] = json!(estimated);
        }
        if let Some(covered) = covered {
            summary["covered"] = covered;
        }
        summary["requested_checks"] = json!(self.checks);
        let wiring = if staged { &out["checks"]["requirements"] } else { &*out }["wiring_not_proven_safe"].clone();
        if !wiring.is_null() {
            summary["wiring_not_proven_safe"] = wiring;
        }
        summary["blockers"] = J::Array(blockers);
        if summary["verdict"] == ON_ESTIMATES
            && let Some(plain) = out["plain"].as_str()
        {
            let names: Vec<&str> = estimated.iter().filter_map(J::as_str).collect();
            out["plain"] =
                json!(format!("{}\nPASSED ON ESTIMATES, NOT PROVEN: {}. Each is a computed value with a band, not a proof\n", plain.trim_end_matches('\n'), names.join(", ")));
        }
        // (Loading passes a design whose wires short: what it asks of itself, and was not asked, is told.)
        let rows = out["requirements"].as_array().filter(|r| a.cmd == "check" && self.checks == ["load"] && !r.is_empty());
        if let Some(rows) = rows {
            let wired = rows.iter().any(|r| r["name"].as_str().is_some_and(|n| n.starts_with("wiring:")));
            summary["not_asked"] = json!(if wired { "its requirements and its wiring" } else { "its requirements" });
        }
        if a.cmd == "check" && (a.get("stage").is_some() || a.get("brake-profile").is_some() || out["press_brake"].is_object()) {
            readiness::summarize(a, out, &mut summary);
        }
        if !error && !staged && (matches!(a.cmd.as_str(), "interfere" | "require") || a.cmd == "check" && a.get("name").is_none()) {
            summary["next"] = json!(proof_follow_up(a, out, self.strict));
        }
        // A progress checkpoint may already contain a provisional decision.
        let fields = out.as_object_mut().unwrap();
        fields.retain(|key, _| !summary.as_object().unwrap().contains_key(key));
        summary.as_object_mut().unwrap().append(fields);
        *out = summary;
    }

    /// The one rule of exit codes: a command asked for proof exits as its verdict says, 0 passed (on estimates too), 3 failed or incomplete and
    /// 1 an error. One that reports on work in progress exits 0 where it could answer (`interactive`).
    pub fn exit(&self, v: &J, interactive: i32) -> i32 {
        if !self.enforce {
            return interactive;
        }
        match v["verdict"].as_str() {
            Some("passed" | ON_ESTIMATES | "nothing_to_check") => 0,
            Some("failed" | "incomplete") => NOT_PASSED,
            _ => 1,
        }
    }
}

/// Only put simple words into a command someone may paste into a shell.
pub(super) fn simple_word(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"./_+=,:-".contains(&b))
}

/// Keep the original units, grouping and order. Templates come from Ink, never from the design.
pub(super) fn scoped_command(a: &Args, template: &str, target: Option<&str>, strict: bool) -> Option<String> {
    let file = a.file.as_deref()?;
    let params = a.opts.get("param").into_iter().flatten();
    if !simple_word(file) || !params.clone().all(|p| simple_word(p)) || target.is_some_and(|t| !simple_word(t)) {
        return None;
    }
    let mut command = match target {
        Some(t) => template.replace("FILE", &format!("--target {t} {file}")),
        None => template.replace("FILE", file),
    };
    for param in params {
        command.push_str(" --param ");
        command.push_str(param);
    }
    if strict {
        command.push_str(" --require-proven");
    }
    Some(command)
}

fn proof_command(a: &Args, target: Option<&str>, strict: bool) -> String {
    let template = if a.get("readiness").is_some() { "ink check FILE --stage proof --readiness" } else { "ink check FILE --stage proof" };
    let scope = if target.is_some() { "the selected target" } else { "the file" };
    let keep = if strict { " and --require-proven" } else { "" };
    if ["pose", "t", "dfm-process", "min-bend-radius"].iter().any(|k| a.get(k).is_some()) {
        return format!("Run proof on {scope} with the same --param overrides{keep}. Repeat pose or process checks separately.");
    }
    scoped_command(a, template, target, strict).unwrap_or_else(|| format!("Run proof on {scope} with the same --param overrides{keep} and readiness settings."))
}

// A staged check reads motion from the file. It cannot replay a custom sweep or a
// narrower question such as minimum clearance. Never turn arbitrary input into shell text.
fn proof_follow_up(a: &Args, out: &J, strict: bool) -> String {
    let keep = if a.opts.contains_key("param") { " Keep every --param override." } else { "" };
    if a.get("t-span").is_some() {
        return format!("For staged proof, declare the requested t-span in the file. Proof uses the file's motion interval.{keep}");
    }
    if out["motion_at_one_pose"] == true {
        return format!("Motion was checked at only one pose. Pass --t-span A:B or declare (t-span a b) in the file and repeat this check over the intended motion.{keep}");
    }
    if !a.extra.is_empty() || a.opts.keys().any(|k| !matches!(k.as_str(), "param" | "require-proven" | "json" | "compact" | "timeout")) {
        return format!("For a separate whole-file review, use the proof stage. It checks declared motion and does not replace this question.{keep}");
    }
    proof_command(a, None, strict)
}

/// Whether all that `blocker` holds open is that the rest of the file was not asked: not that some of the motion, or of the
/// file's cases, was not.
fn said_by_rest(out: &J, blocker: &J) -> bool {
    let scope = &out["applied_scope"];
    let swept = scope["motion"] == "none" || scope["t_span"].is_array() && out["checks"]["clearance"]["verification_scope"]["t_span"] == scope["t_span"];
    blocker["check"] == "clearance" && blocker["reason"] == "missing_scope" && swept && scope["additional_cases_excluded_from_clearance"] != true
}

/// Of a check of one `--target` in a file that holds more: which it covered, how that alone came out, and what was not
/// checked. The file's requirements are all asked, whichever they are of.
fn covered(a: &Args, out: &J, blockers: &[J], error: bool, stopped: bool, strict: bool) -> Option<J> {
    let rest = out["applied_scope"]["not_checked"].as_array()?;
    let target = out["applied_scope"]["target"].as_str()?;
    let sound = !error && !stopped && blockers.iter().all(|b| said_by_rest(out, b));
    let mut open = readiness::drives_open(&out["checks"]);
    if readiness::motors_open(&out["checks"]) {
        open.insert(0, "all its motors".into());
    }
    let clear = sound && open.is_empty();
    let next = proof_command(a, None, strict);
    let names = rest.iter().filter_map(J::as_str).collect::<Vec<_>>().join(", ");
    let came = match (sound, clear) {
        (true, true) => "no fault was found in what was asked of it. `not_checked` lists what was not asked".to_string(),
        (true, false) => format!("no fault was found in what was asked of it, but it did not settle {}. `not_checked` names them", open.join(", ")),
        _ => "it is not clear yet".to_string(),
    };
    let came = format!("ONLY '{target}' WAS CHECKED for how its parts fit, hold and move, and {came}");
    let asked = "The requirements this file writes were all asked, whichever assembly they are of, so one of another can fail this check";
    let note = format!("{came}. The rest of the file was NOT checked: {names}. {asked}. For a whole-file proof, omit --target. {next}");
    Some(json!({"target": target, "nothing_open_in_it": clear, "not_checked": rest, "note": note}))
}

/// Did a proof that found no fault find nothing to prove either? One part that states no requirement has no other to
/// touch or be fastened to: that it reads is all there is to say of it.
fn nothing_proven(checks: &J) -> bool {
    let alone = checks["bom"]["instances"].as_u64().is_some_and(|n| n < 2);
    let asked = ["fasteners", "dfm", "clearance", "requirements", "attachments", "sourcing"];
    alone && asked.iter().all(|check| checks[*check]["verdict"] != "passed")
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

/// Reproduce this placement, including overridden dimensions. Do not turn arbitrary file names or expressions into shell text.
fn fastener_command(a: &Args, target: Option<&str>) -> String {
    let file = a.file.as_deref().unwrap_or("FILE");
    let params = a.opts.get("param").into_iter().flatten().map(String::as_str);
    let simple = |s: &str| !s.is_empty() && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"./_+=,:-".contains(&b));
    if !simple(file) || !params.clone().all(simple) || !target.into_iter().all(simple) {
        return "Run ink verify fastener-fit with the same file, target and parameters.".into();
    }
    let mut command = format!("ink verify fastener-fit {file}");
    if let Some(name) = target {
        command.push_str(&format!(" --target {name}"));
    }
    for param in params {
        command.push_str(&format!(" --param {param}"));
    }
    command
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
    Some(format!("{a} and {b} come within {} mm, and {required} mm was asked. If they meet by design, say where: (contact A B ZONE).{}", ink::claims::sig_up(gap), more(count)))
}

/// What a proof of the clearance left unasked, and how to ask it.
fn unasked_clearance_detail(scope: &J, file: &str) -> Option<String> {
    let target = scope["target"].as_str()?;
    let others: Vec<&str> = scope["other_top_assemblies"].as_array().into_iter().flatten().filter_map(J::as_str).collect();
    if !others.is_empty() && scope["not_checked"].is_null() {
        let names = others.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", ");
        return Some(format!("Clearance outside '{target}' is still open. Check each separate assembly ({names}) with --target, keeping the same proof options and parameters."));
    }
    (scope["additional_cases_excluded_from_clearance"] == true).then(|| {
        format!("Everything asked of '{target}' at the given values is clear. The file's other (cases ...) were not asked. Ask one with ink interfere {file} --param NAME=VALUE.")
    })
}

/// The first pair not settled, and what its answer says would settle it.
fn open_blocker_detail(row: &J, count: usize) -> Option<String> {
    if let Some(n) = row["pairs_unchecked_by_springs"].as_u64() {
        return Some(format!("{n} pairs are apart by their boxes before spring deflection. {}", ink::lang::SPRING_WARNING));
    }
    row["pairs"].as_array()?.iter().find_map(|p| {
        let open = [p, &p["clearance"]].into_iter().find(|a| a["status"] == "unknown")?;
        let why = ["unavailable", "hint", "note"].iter().find_map(|k| open[*k].as_str())?;
        Some(format!("{} and {} are not settled: {}.{}", p["pair"][0].as_str()?, p["pair"][1].as_str()?, why.trim_end_matches('.'), more(count)))
    })
}

/// A fault that a search found, unless something nobody said is otherwise.
fn hangs(claim: &J) -> bool {
    claim["why"] == "a fault unless something not said is otherwise"
}

/// What a yes leaves out, so that it is none yet: parts or loads none of its ratings covers, or all values but the one asked.
fn in_part(claim: &J) -> Option<&str> {
    let one = claim["covers"].as_object().is_some_and(|c| c.values().any(|how| how == "one value"));
    claim["headline"].as_str().and_then(|said| said.strip_prefix("INCOMPLETE: ")).or_else(|| one.then_some("it is a yes at one value only"))
}

/// The first requirement that fails, in the words of its claim.
fn failed_requirement_detail(row: &J, count: usize) -> Option<String> {
    let no = row["requirements"].as_array()?.iter().find(|c| c["verdict"] == "no")?;
    let said = no["detail"].as_str().or_else(|| no["notes"][0].as_str())?;
    Some(format!("'{}': {}.{}", no["name"].as_str()?, said.trim_end_matches('.'), more(count)))
}

/// The first requirement not settled, and what its answer says would settle it.
fn open_requirement_detail(row: &J, subject: &[J], count: usize) -> Option<String> {
    let requirements = row["requirements"].as_array()?;
    let blocked = || requirements.iter().filter(|c| subject.contains(&c["name"]));
    if let Some(c) = blocked().find(|c| hangs(c) || c["name"].as_str().is_some_and(|name| name.contains("/laid/"))) {
        return Some(format!("'{}': {}.{}", c["name"].as_str()?, c["notes"][0].as_str()?.trim_end_matches('.'), more(count)));
    }
    // (Several are told by what they wait for, as `ink require` tells them.)
    if row["open"]["no_answer"] == count
        && blocked().count() == count
        && blocked().all(|c| c["verdict"] == "not available")
        && let (Some(2..), Some(said)) = (row["open"]["no_answer"].as_u64(), row["open"]["says"].as_str())
    {
        let other = &row["open"]["other_reasons"][0];
        let first = row["open"]["waiting_for"][0]["says"].as_str().map(str::to_string).or_else(|| Some(format!("{}: {}", other["open"][0].as_str()?, other["why"].as_str()?)));
        let first = first.map(|first| format!(" First: {}.", first.trim_end_matches('.'))).unwrap_or_default();
        return Some(format!("{said}{first}"));
    }
    let open = blocked().find_map(|c| {
        if c["verdict"] == "yes" {
            return Some(format!("'{}' is incomplete: {}.{}", c["name"].as_str()?, in_part(c)?, more(count)));
        }
        let why = ["headline", "why", "unavailable", "hint", "undecided", "note"].iter().find_map(|k| c[*k].as_str())?;
        Some(format!("'{}' is not settled: {}.{}", c["name"].as_str()?, why.trim_start_matches("not settled: ").trim_end_matches('.'), more(count)))
    });
    if open.is_some() || requirements.is_empty() || !requirements.iter().all(|c| c["verdict"] == "yes" && in_part(c).is_none()) {
        return open;
    }
    Some(format!("Every requirement asked is met. Left open: {}.", row["not_checked_here"].as_array()?.last()?.as_str()?.trim_end_matches('.')))
}

/// A length to 0.01 mm, or to a micron where that says little.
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
            let when = p["first_clash"]["t"].as_f64().map(|t| (t, p["first_clash"]["proven_clear_until"].as_f64(), p["t"].as_f64()));
            Some((a, b, depth, witness, parted, p["note"].as_str(), when))
        })
        .max_by(|x, y| x.2.unwrap_or(-1.0).total_cmp(&y.2.unwrap_or(-1.0)))?;
    let (a, b, depth, witness, parted, note, when) = worst;
    let depth_s = depth.map_or(String::new(), |d| format!(" by at least {} mm", ink::claims::sig_down(d)));
    // Of a clash in motion, its depth and place are those of the deepest moment.
    let when_s = when.map_or(String::new(), |(first, clear, deepest)| {
        let sig = ink::claims::sig;
        let first =
            clear.map_or(format!("seen from t = {} s", sig(first)), |clear| format!("first at t = {} s, proven clear until {} s", sig(first), ink::claims::sig_down(clear)));
        deepest.map_or(format!(" ({first})"), |t| format!(" at t = {} s ({first})", sig(t)))
    });
    let at_s = witness.map_or(String::new(), |[x, y, z]| format!(" at [{x:.2}, {y:.2}, {z:.2}]"))
        + &parted.filter(|(_, u)| u.len() == 3).map_or(String::new(), |(by, u)| {
            format!("; between these two only, moving {b} {} mm along [{:.2}, {:.2}, {:.2}] parts them", ink::claims::sig_up(by), u[0], u[1], u[2])
        });
    let held = [(a, b), (b, a)].into_iter().find_map(|(x, y)| cuts_its_pocket(x, y)).unwrap_or_default();
    let how = note.unwrap_or("Separate placements, cut clearance, or add (contact ...) for intended mating").trim_end_matches('.').to_owned() + &held;
    let wired = pairs.iter().find(|p| p["status"] == "fails" && p["relations"].as_array().is_some_and(|rs| rs.iter().any(|r| r["kind"] == "wired")));
    let how = match wired {
        Some(p) if p["pair"][0] != a || p["pair"][1] != b => format!("{how}. For {} and {}: {}", p["pair"][0].as_str()?, p["pair"][1].as_str()?, p["note"].as_str()?),
        _ => how,
    };
    Some(if count <= 1 {
        format!("{a} and {b} overlap{depth_s}{when_s}{at_s}. {how}.")
    } else {
        format!("{count} overlapping pairs (worst: {a} and {b}, overlap{depth_s}{when_s}{at_s}). {how}.")
    })
}

/// Of a (bolt-pattern NAME ...)'s bolt or nut `part` in something other than its own mate: which of the two turns to the
/// thread is not read from a pocket, so what keeps this one still is said.
fn cuts_its_pocket(part: &str, other: &str) -> Option<String> {
    let (rest, i) = part.rsplit_once('-')?;
    i.parse::<usize>().ok()?;
    let (pattern, side, mate) = [("bolt", "nut"), ("nut", "bolt")].into_iter().find_map(|(side, mate)| Some((rest.strip_suffix(side)?.strip_suffix('-')?, side, mate)))?;
    if other == format!("{pattern}-{mate}-{i}") {
        return None;
    }
    let name = pattern.rsplit('/').next()?;
    Some(format!(". If a pocket there holds the {side}, and none holds the {mate}, write (held {side}) in (bolt-pattern {name} ...): the {mate} then turns to the thread instead"))
}

#[test]
fn a_bolt_or_nut_that_cuts_its_pocket_is_told_what_holds_it() {
    let said = cuts_its_pocket("root/s/lower-nut-0", "root/s/base").unwrap();
    assert!(said.contains("write (held nut) in (bolt-pattern lower ...)"), "{said}");
    assert!(cuts_its_pocket("root/s/lower-bolt-12", "root/s/base").unwrap().contains("(held bolt)"));
    for (part, other) in [("root/s/lower-nut-0", "root/s/lower-bolt-0"), ("root/s/base", "root/s/lower-nut-0"), ("root/jam-nut", "root/base"), ("root/walnut-2", "root/base")] {
        assert_eq!(cuts_its_pocket(part, other), None, "{part}");
    }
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
