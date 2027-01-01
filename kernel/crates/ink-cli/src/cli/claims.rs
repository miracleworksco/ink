use crate::*;
use ink::claims::{AccuracyBy, AssertResult, ResBy};
pub(crate) use ink::lang::answer::{ASK_FINER, Names, check_json, proof_json};

use ink::lang::interfere::{self, Answer, Pair};

pub(crate) fn param_names(s: &Session) -> Vec<String> {
    s.doc.params.iter().map(|p| p.name.clone()).collect()
}

pub(crate) fn assert_json(a: &AssertResult, names: &[String]) -> J {
    let mut r = check_json(&a.check, names);
    r["name"] = json!(a.name);
    r["claim"] = json!(a.claim);
    r["source"] = json!(a.source);
    if let Some(setup) = &a.setup {
        r["setup"] = json!(setup);
    }
    if let Some(site) = &a.declared_at {
        r["declared_at"] = json!(site);
    }
    if !a.at_witness.is_empty() {
        r["at_witness"] = json!(a.at_witness);
    }
    r["ms"] = n(a.ms);
    r["cached"] = json!(a.cached);
    if !a.terms.is_empty() {
        r["terms"] = J::Object(a.terms.iter().map(|(k, x)| (k.clone(), n(*x))).collect());
    }
    if let Some((h, by)) = a.res {
        r["res_given"] = n(h);
        r["res_given_by"] = json!(match by {
            ResBy::Claim => "require",
            ResBy::Run => "--res",
        });
    }
    if let Some(by) = &a.accuracy_by {
        accuracy_by_json(&mut r, by);
    }
    r
}

fn accuracy_by_json(r: &mut J, by: &AccuracyBy) {
    r["accuracy_given_by"] = json!(match by {
        AccuracyBy::Claim => "require",
        AccuracyBy::Run => "--accuracy",
        AccuracyBy::Tolerance(_) => "tolerance",
    });
    if let AccuracyBy::Tolerance(parts) = by {
        r["tolerances"] = J::Object(parts.iter().map(|(k, x)| (k.clone(), n(*x))).collect());
    }
}

pub(crate) fn unchecked_fields<'a>(out: &mut J, claims: impl Iterator<Item = (&'a str, &'a str)>) {
    let mut names = Vec::new();
    let mut notes = Vec::new();
    for (name, reason) in claims {
        if !names.contains(&name) {
            names.push(name);
        }
        if !notes.contains(&reason) {
            notes.push(reason);
        }
    }
    if !names.is_empty() {
        out["not_checked"] = json!(names);
        out["not_checked_note"] = json!(notes.join(" "));
    }
}

const NOT_BEGUN: &str = "not checked: the call's time limit (timeout_s) had passed. A call on just the assembly holding it (target) checks it";

struct Rows<'a> {
    names: &'a [String],
    wires: std::collections::HashSet<&'a str>,
    zones: Vec<J>,
    kinds: Vec<Option<J>>,
    /// What to change of two that clash all the same.
    mends: Vec<Option<String>>,
}

fn pair_json(p: &Pair, rows: &Rows) -> J {
    let names = rows.names;
    let mut r = match &p.answer {
        Answer::Still { check, volume } => {
            let mut r = check_json(check, names);
            if let Some(h) = r["hint"].as_str().filter(|_| r.get("undecided_cell").is_some()) {
                r["hint"] = json!(format!(
                    "{h}. If the pair touches there by design, declare it: (contact A B ZONE), or (relate A B KIND) with a zone: a simple shape about undecided_cell, clipped to the contact"
                ));
            }
            if let Some(v) = volume {
                r["overlap_volume"] = json!({"estimate": if p.whole { n(v.estimate) } else { J::Null }});
            }
            r
        }
        Answer::Moving { check } => check_json(check, names),
        Answer::Open { .. } | Answer::NotBegun => json!({"status": "unknown", "accuracy": null, "hint": NOT_BEGUN}),
        Answer::Unsolved(why) => json!({"status": "unknown", "accuracy": null, "unavailable": why}),
    };
    if let Some(t) = p.level {
        r["hint"] = json!(format!(
            "Too close to call at t = {}: refined to its finest size, the search showed neither that the parts are clear there nor that they overlap by more than \
             the accuracy asked. A smaller --accuracy looks finer. If they meet there by design, declare it: (contact A B ZONE), or (relate A B KIND) with a zone",
            ink::claims::sig(t)
        ));
    }
    // Of two parts clear by an estimate as well: no proof says how far.
    if (r["status"] == "unknown" || r["status"] == "holds" && r["accuracy"].is_null())
        && let Some(x) = p.near
    {
        r["seen_apart"] = n(x);
    }
    if let Some(ms) = p.ms {
        r["ms"] = n(ms);
    }
    if let Some(c) = p.cached {
        r["cached"] = json!(c);
    }
    if let Some(t) = p.one_moment {
        r["one_moment"] = n(t);
    }
    if let Some(by) = &p.accuracy_by {
        accuracy_by_json(&mut r, by);
    }
    if !p.whole && matches!(p.answer, Answer::Unsolved(_)) {
        r["unbounded"] = json!(true);
    }
    let mut f = json!({});
    inexact_fields(&mut f, if let Answer::Moving { check } = &p.answer { &check.inexact } else { &p.inexact }, names);
    f["pair"] = json!(p.items);
    if !p.zones.is_empty() {
        f["contact_zones"] = J::Array(p.zones.iter().map(|&z| rows.zones[z].clone()).collect());
    }
    if p.excused {
        f["auto_fastener_contact"] = json!(true);
    }
    if p.set_aside {
        f["contact_set_aside"] = json!(super::fastener::OTHER_THREAD);
    }
    let mut note = None;
    let mut kinds: Vec<J> = p.relations.iter().filter_map(|&z| rows.kinds[z].clone()).collect();
    if r["status"] == "fails" && kinds.iter().any(|k| k["kind"] == "wired") {
        for k in kinds.iter_mut().filter(|k| k["kind"] == "wired") {
            if let Some(zone) = k.as_object_mut().and_then(|k| k.remove("skipped")) {
                k["excluded_zone"] = zone;
            }
        }
        note = Some(
            "The overlap extends outside the wire’s allowed seating zone. Check the terminal and wire exit. If the screw terminal takes a fork or ring lug, use a compatible lug at that end of the wire",
        );
    } else if r["status"] == "fails" && p.items.iter().any(|name| rows.wires.contains(name.as_str())) {
        note = Some("Route the wire clear of the other part or move the part");
    }
    // (What is known of these two before what goes for any.)
    let mend = p.relations.iter().find_map(|&z| rows.mends[z].as_deref()).filter(|_| r["status"] == "fails");
    if let Some(how) = mend.or(note) {
        f["note"] = json!(how);
    }
    if !kinds.is_empty() {
        f["relations"] = J::Array(kinds);
    }
    extend(&mut r, f);
    if let Some(h) = r["hint"].as_str().filter(|h| h.contains(ASK_FINER)) {
        r["hint"] = json!(h.replace(ASK_FINER, PAIR_FINER));
    }
    r
}

const PAIR_FINER: &str = "A smaller --accuracy looks finer";

/// Fixed placements that `interfere::plan` can box as `Still` (no refused inputs, no time
/// dependency over motion, and no speed reads that `FieldMotion::of_item` could classify as
/// `UnboundedSpeed` even at a fixed moment).
pub(crate) fn interfere_prefetch_items(s: &mut Session, all: &[Item]) -> Vec<Item> {
    let has_speed = s.doc.g.has_speed_reads();
    all.iter()
        .filter(|it| {
            // The planner can sweep a local box over a slider without ever searching the placed field.
            if it.instance.as_ref().is_some_and(|(_, at)| !s.placement_is_fixed(at)) {
                return false;
            }
            let (f, reads) = (s.doc.placed_field(it), s.doc.placed_reads(std::slice::from_ref(it)));
            s.refusal(&reads).is_none()
                && (s.motion.is_none() || !ink::claims::reads_t(s, &[f]))
                && !(has_speed && (reads.iter().any(|&r| !s.doc.g.motion_reads(r).is_empty()) || ink::claims::reads_t(s, &reads)))
        })
        .cloned()
        .collect()
}

pub(crate) fn cmd_interfere(s: &mut Session, a: &Args) -> Result<J, InkError> {
    let mut out = clearance(s, a, true, None)?;
    if out["motion_at_one_pose"] == true {
        out["all_pairs_proven_clear"] = json!(false);
    }
    if let Some(springs) = s.doc.spring_motion_for(ink::lang::command::targets(a)) {
        out["spring_motion"] = json!(springs.warning());
    }
    Ok(out)
}

/// The assembly whose contacts are between these targets: of several, the innermost they are all placed in.
fn shared(targets: &[&str]) -> Result<String, InkError> {
    let Some((first, rest)) = targets.split_first() else { return Ok("root".into()) };
    let mut path: Vec<&str> = first.split('/').collect();
    for t in rest {
        let same = path.iter().zip(t.split('/')).take_while(|(a, b)| *a == b).count();
        path.truncate(same);
    }
    if path.is_empty() {
        let hint = "name each as it is placed: --target root/a,root/b".to_string();
        return Err(InkError {
            hint: Some(hint),
            ..InkError::msg(format!("{} are placed in no one assembly, so nothing says where they stand to each other", targets.join(" and ")))
        });
    }
    Ok(path.join("/"))
}

pub(crate) fn clearance(s: &mut Session, a: &Args, full: bool, told: Option<&dyn Fn(J)>) -> Result<J, InkError> {
    let asked: Vec<&str> = ink::lang::command::targets(a).collect();
    let target = s.doc.target(&shared(&asked)?);
    s.motion_over(s.doc.spans_hull())?;
    let all = if asked.is_empty() { interfere::default_items(s)? } else { ink::lang::command::items(s, a)? };
    let res = a.cell("res")?;
    let accuracy = accuracy_asked(a)?;
    let gap = a.f64("min-clearance")?;
    if let Some(x) = gap.filter(|x| !(*x > 0.0 && x.is_finite())) {
        return Err(InkError::msg(format!("--min-clearance expects a gap above 0, got '{x}': without it, interfere asks that nothing overlaps")));
    }
    let keep_outs = keep_outs(a)?;
    // The solids alone: no contact the file declares excuses anything, and no fastener's own.
    let bare = a.flag("no-contact-zones")?;
    if bare {
        s.doc.assemblies.iter_mut().for_each(|a| a.relations.iter_mut().for_each(|r| r.zone = None));
    }
    let whole = asked.is_empty() || asked.len() == 1 && target.as_ref().is_some_and(|t| t.above.is_empty() && !s.doc.placed(&t.def));
    let loose_items = (full && whole).then(|| all.clone());
    let items = all.clone();
    let unlaid = s.doc.wires_not_laid(&items);
    // Only prefetch parts that `interfere::plan` is guaranteed to box as `Still`: at least two
    // instances, no refused inputs, no time dependency over motion, and no speed reads that
    // `FieldMotion::of_item` could classify as `UnboundedSpeed` even at a fixed moment.
    if all.len() >= 2 && !ink::stop::reached() {
        s.scope_question()?;
        let still = interfere_prefetch_items(s, &all);
        bound_all(s, &still);
    }
    // Record the question before refinement can narrow the session to a time slice.
    let mut scope = json!({"instances": items.len(), "target": (!asked.is_empty()).then(|| asked.join(",")), "outside_contact_zones": !bare});
    if let Some((start, end)) = s.motion {
        scope["t_span"] = json!([n(start), n(end)]);
    } else {
        scope["at_time"] = n(s.ctx.t);
    }
    let sources = format!("{:032x}", s.doc.sources());
    // A part alone has no pair to ask, and may still be kept out of a volume.
    if all.len() == 1 && !keep_outs.is_empty() {
        let names = param_names(s);
        let kept = keep_outs.iter().map(|k| kept_out(s, &items, k, res, accuracy, &names)).collect::<Result<Vec<_>, _>>()?;
        let clear = kept.iter().all(|k| k["status"] == "holds");
        let reads = s.doc.placed_reads(&items);
        let one_moment: Vec<(String, f64)> = ink::claims::one_moment_of(s, &reads).map(|t| (format!("instance {}", items[0].label), t)).into_iter().collect();
        let accuracy = accuracy.unwrap_or_else(|| interfere::accuracy(s));
        let mut out = json!({"all_pairs_proven_clear": clear, "verification_scope": scope, "sources": sources, "accuracy": n(accuracy), "overlap_passed": n(2.0 * accuracy), "pairs": [],
            "overlapping_pairs": 0, "undecided_pairs": 0, "near_pairs": 0, "keepouts": kept});
        scope_fields(&mut out, s);
        if let Some(note) = ink::claims::one_moment_note(&one_moment) {
            out["motion_at_one_pose"] = json!(true);
            out["note"] = json!(note);
        }
        near_note(&mut out);
        return Ok(out);
    }
    let plan = super::fastener::plan(s, all, target.as_ref(), res, accuracy)?;
    // The progress snapshot is provisional, even when every first-pass row holds.
    let mut out = json!({"all_pairs_proven_clear": false});
    told_unlaid(&mut out, &unlaid);
    extend(&mut out, json!({"verification_scope": scope, "sources": sources, "accuracy": n(plan.accuracy), "overlap_passed": n(2.0 * plan.accuracy)}));
    if plan.planning_incomplete {
        out["planning_incomplete"] = json!(true);
        out["pairs"] = json!([]);
        if !plan.unplanned.is_empty() {
            finish_pairs(&mut out, plan.unplanned.iter().map(|pair| json!({"status": "unknown", "accuracy": null, "hint": NOT_BEGUN, "pair": pair})).collect());
        }
        scope_fields(&mut out, s);
        return Ok(out);
    }
    if s.motion.is_some() {
        let _ = s.t_param();
    }
    let names = param_names(s);
    let rows = Rows {
        names: &names,
        wires: items.iter().filter(|i| i.attrs.iter().any(|(key, _)| key == "section-mm")).map(|i| i.label.as_str()).collect(),
        zones: plan.relations.iter().map(|r| json!([r.a, r.b])).collect(),
        kinds: plan.relations.iter().map(|r| r.kind.as_ref().map(|k| s.kind_json(k))).collect(),
        mends: plan.relations.iter().map(|r| r.kind.as_ref()?.mend.clone()).collect(),
    };
    out["pairs_apart_by_bounding_boxes"] = json!(plan.apart);
    if !plan.unsolved_items.is_empty() {
        out["unsolved_items"] = J::Array(plan.unsolved_items.iter().map(|(it, e)| json!({"item": it, "unavailable": e.message})).collect());
    }
    if !plan.unbounded_items.is_empty() {
        out["unbounded_items"] = json!(plan.unbounded_items);
    }
    if plan.boxed_apart > plan.apart {
        out["pairs_apart_by_estimated_boxes"] = json!(plan.boxed_apart - plan.apart);
    }
    if !plan.within.is_empty() {
        out["pairs_not_asked"] = json!(plan.within.iter().map(|w| w.1).sum::<usize>());
        out["not_asked"] = plan
            .within
            .iter()
            .map(|(path, pairs, why, claims)| {
                let mut one = json!({"within": path, "pairs": pairs, "why": why});
                if !claims.is_empty() {
                    one["claimed_by"] = json!(claims);
                }
                one
            })
            .collect();
    }
    scope_fields(&mut out, s);
    if let Some(note) = ink::claims::one_moment_note(&plan.one_moment) {
        out["motion_at_one_pose"] = json!(true);
        out["note"] = json!(note);
    }
    if let Some(told) = told {
        told(out.clone());
    }
    let reporting = ink::progress::reporting();
    if reporting {
        ink::claims::progress(json!({"answer": out}));
    }
    let related: Vec<ink::lang::loose::Tied> = plan.relations.iter().map(Into::into).collect();
    let zones: Vec<Option<u32>> = plan.relations.iter().map(|r| r.zone).collect();
    let zoned: Vec<(String, String, u32)> = plan.relations.iter().filter_map(|r| Some((r.a.clone(), r.b.clone(), r.zone?))).collect();
    // Each relation with a zone, and whether it is a plain contact, which says nothing else.
    let declared: Vec<(usize, bool)> = plan.relations.iter().enumerate().filter(|(_, r)| r.zone.is_some()).map(|(k, r)| (k, r.kind.is_none())).collect();
    let row = |p: &Pair| pair_json(p, &rows);
    let asked_accuracy = plan.accuracy;
    // (What is not asked is told: not_asked.)
    let apart = plan.apart + plan.within.iter().map(|w| w.1).sum::<usize>();
    let began = std::time::Instant::now();
    // A clash is said once no fastener excuses it, and each answer as it comes: a stop then leaves what was found.
    let pairs = plan.unasked();
    if plan.spring_unchecked > 0 {
        out["pairs_unchecked_by_springs"] = json!(plan.spring_unchecked);
    }
    if plan.spring_unchecked > 0 || pairs.iter().any(|p| p.spring_motion) {
        out["spring_motion"] = json!(ink::lang::SPRING_WARNING);
    }
    let asked = pairs.len();
    let snapshots = told.map(|tell| (tell, pairs.iter().map(row).collect::<Vec<_>>()));
    drop(pairs);
    super::watched::at(format!("asking {asked} pairs of parts"));
    let mut fastened: Vec<super::fastener::Allowed> = Vec::new();
    let mut excused = vec![false; asked];
    let mut excuse = |s: &mut Session, rows: &mut [Option<Pair>], clashes: bool| {
        let asked: Vec<usize> =
            (0..rows.len()).filter(|&k| !excused[k] && rows[k].as_ref().is_some_and(|p| !clashes || p.overlaps() || matches!(p.answer, Answer::Open { .. }))).collect();
        let mut pairs: Vec<Pair> = asked.iter().map(|&k| rows[k].take().expect("answered")).collect();
        let allowed = if bare { vec![] } else { super::fastener::exempt(s, &items, &mut pairs, asked_accuracy) };
        fastened.extend(allowed.into_iter().map(|f| super::fastener::Allowed { pair: asked[f.pair], ..f }));
        for (k, p) in asked.into_iter().zip(pairs) {
            // One still open is searched to its end, and asked again with what that finds.
            excused[k] = !matches!(p.answer, Answer::Open { .. });
            rows[k] = Some(p);
        }
    };
    let overlaps = |rows: &[Option<Pair>]| rows.iter().flatten().filter(|p| p.overlaps()).count();
    let mut found = |s: &mut Session, rows: &mut [Option<Pair>], near: &[Option<f64>]| {
        excuse(s, rows, true);
        let done = rows.iter().flatten().filter(|p| !matches!(p.answer, Answer::NotBegun | Answer::Open { .. })).count();
        super::watched::at(format!("{done} of {asked} pairs checked, {} overlap", overlaps(rows)));
        let Some((told, unasked)) = &snapshots else { return };
        let mut now = out.clone();
        let near = near.iter().copied().chain(std::iter::repeat(None));
        let so_far = rows.iter().zip(unasked).zip(near).map(|((p, none), near)| {
            let mut r = p.as_ref().map_or_else(|| none.clone(), row);
            if let (true, Some(x)) = (r["status"] == "unknown", near) {
                r["seen_apart"] = n(x);
            }
            r
        });
        finish_pairs(&mut now, so_far.collect());
        told(now);
    };
    let mut rechecking = |rows: &[Option<Pair>], left: usize| {
        let n = overlaps(rows);
        let noun = if n == 1 { "overlap" } else { "overlaps" };
        super::watched::at(format!("rechecking motion, {left} left, {n} {noun} so far"));
    };
    let checked = plan.run_with_progress(s, res, &|p| reporting.then(|| row(p)), &mut found, &mut rechecking)?;
    let mut checked: Vec<Option<Pair>> = checked.into_iter().map(Some).collect();
    excuse(s, &mut checked, false);
    let checked: Vec<Pair> = checked.into_iter().flatten().collect();
    let mut pairs: Vec<J> = checked.iter().map(row).collect();
    for f in &fastened {
        if let Some(overlap) = f.overlap_json(&names) {
            pairs[f.pair]["allowed_overlap"] = overlap;
        }
        if let Some(c) = f.certificate {
            pairs[f.pair]["rigid_carrier_proof"] = json!(format!("{c:032x}"));
        }
    }
    out["auto_fastener_contact_pairs"] = json!(fastened.len());
    if !fastened.is_empty() {
        out["auto_fastener_contact_note"] = json!(super::fastener::NOTE);
    }
    let mut used = super::overlap::explain(s, &items, &checked, &zones, &mut pairs, asked_accuracy, began.elapsed().as_secs_f64(), full);
    // A contact set aside is told on its pair's row.
    used.extend(checked.iter().filter(|p| p.set_aside).flat_map(|p| &p.relations));
    // A stated fit is idle only where its parts no longer meet.
    let still = full && s.motion.is_none() && !ink::stop::reached();
    let idle: Vec<&J> =
        declared.iter().filter(|(r, plain)| still && !used.contains(r) && (*plain || !checked.iter().any(|p| p.zones.contains(r)))).map(|(r, _)| &rows.zones[*r]).collect();
    if !idle.is_empty() {
        out["contacts_holding_nothing"] = json!(idle);
        out["contacts_holding_nothing_note"] = json!("At this moment and these values: a contact named here may be needed at others.");
    }
    let met: std::collections::HashSet<[String; 2]> = fastened.iter().map(|f| checked[f.pair].items.clone()).collect();
    let before_gap = pairs.len();
    let (spaced, spacing_one_moment) = match gap {
        Some(gap) => {
            let (m, ones) = spacing(s, &items, gap, &zoned, &met, &mut pairs, res, accuracy, &names)?;
            (Some(m), ones)
        }
        None => (None, Vec::new()),
    };
    // Count only proven boxes against the original selection. An omitted body or
    // estimated box leaves a gap even if all the rows we got are proven.
    let covered = apart + checked.len() == items.len() * (items.len() - 1) / 2;
    let proven = pairs.iter().zip(&checked).all(|(r, p)| {
        let asked = match &p.accuracy_by {
            Some(AccuracyBy::Tolerance(parts)) => parts.iter().map(|(_, t)| *t).reduce(f64::min).unwrap_or(asked_accuracy),
            _ => asked_accuracy,
        };
        r["status"] == "holds" && r["accuracy"].as_f64().is_some_and(|a| a <= asked)
    });
    let kept = keep_outs.iter().map(|k| kept_out(s, &items, k, res, accuracy, &names)).collect::<Result<Vec<_>, _>>()?;
    if out["motion_at_one_pose"] != true
        && let Some(note) = ink::claims::one_moment_note(&spacing_one_moment)
    {
        out["motion_at_one_pose"] = json!(true);
        out["note"] = json!(note);
    }
    let apart_as_asked = spaced.as_ref().is_none_or(|m| m["all_pairs_proven"] == true) && kept.iter().all(|k| k["status"] == "holds");
    out["all_pairs_proven_clear"] = json!(covered && proven && apart_as_asked);
    if let Some(m) = spaced {
        out["min_clearance"] = m;
    }
    if !kept.is_empty() {
        out["keepouts"] = J::Array(kept);
    }
    // The wider gap can bring an omitted pair back as a named answer.
    if let Some(n) = out["pairs_unchecked_by_springs"].as_u64() {
        let named = pairs[before_gap..].iter().filter(|p| p["status"] == "unknown").count();
        if named >= n as usize {
            out.as_object_mut().unwrap().remove("pairs_unchecked_by_springs");
        } else {
            out["pairs_unchecked_by_springs"] = json!(n as usize - named);
        }
    }
    finish_pairs(&mut out, pairs);
    near_note(&mut out);
    if let Some(items) = loose_items {
        loose_fields(&mut out, s, &items, &related);
    }
    Ok(out)
}

/// Says of an answer, before what it counts, which wires it is without.
pub(crate) fn told_unlaid(out: &mut J, unlaid: &[ink::lang::NotLaid]) {
    if let Some(note) = ink::lang::not_laid_note(unlaid) {
        out["wires_not_laid"] = json!({"note": note, "wires": unlaid.iter().map(|w| &w.wire).collect::<Vec<_>>()});
    }
}

/// A pair's parts can set a different allowance from the run's default.
fn near_note(out: &mut J) {
    let pairs = out["pairs"].as_array().into_iter().flatten();
    let parts = out["keepouts"].as_array().into_iter().flatten().flat_map(|k| k["parts"].as_array().into_iter().flatten());
    let deepest = pairs.clone().map(near_depth).fold(0.0, f64::max);
    let entered = parts.clone().map(near_depth).fold(0.0, f64::max);
    let who = match (deepest > 0.0, entered > 0.0) {
        (false, false) => return,
        (true, false) => "Some parts overlap",
        (false, true) => "Parts enter a keep-out",
        (true, true) => "Some parts overlap, and parts enter a keep-out",
    };
    let mut limits = pairs.chain(parts).filter(|r| near_depth(r) > 0.0).map(|r| r["accuracy"].as_f64());
    let why = match limits.next() {
        Some(Some(a)) if limits.all(|x| x == Some(a)) => format!("The allowed depth is {a} mm. Flat faces may overlap by {} mm.", 2.0 * a),
        _ => "Allowances vary. See each pair or keep-out row in the full report. Flat faces may overlap by twice the listed accuracy.".into(),
    };
    out["near_note"] = json!(format!("{who}. {why} The deepest point found is {} mm inside. With ink interfere, a smaller --accuracy is stricter.", deepest.max(entered)));
}

/// Asks each pair to keep `gap` apart, puts what it finds in the pair's row under `clearance`, and sums it up. A pair
/// apart by its boxes has no row until it comes within the gap. Where the file says two parts meet, in a zone, they may;
/// everywhere else the gap counts. A relation with no zone says no place, so it excuses none. A catalog screw in what it
/// holds is left out, and a pair that overlaps fails already.
#[allow(clippy::too_many_arguments)]
fn spacing(
    s: &mut Session,
    items: &[Item],
    gap: f64,
    zoned: &[(String, String, u32)],
    met: &std::collections::HashSet<[String; 2]>,
    rows: &mut Vec<J>,
    res: Option<f64>,
    accuracy: Option<f64>,
    names: &[String],
) -> Result<(J, Vec<(String, f64)>), InkError> {
    let covers =
        |end: &str| -> Vec<usize> { (0..items.len()).filter(|&i| items[i].label.strip_prefix(end).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))).collect() };
    let ordered = |i: usize, j: usize| (i.min(j), i.max(j));
    let pairs_of = |p: &str, q: &str| {
        let (p, q) = (covers(p), covers(q));
        p.into_iter().flat_map(move |i| q.clone().into_iter().map(move |j| ordered(i, j)))
    };
    let mut meet: HashMap<(usize, usize), interfere::Ask> = HashMap::new();
    for (p, q, zone) in zoned {
        for pair in pairs_of(p, q) {
            match meet.entry(pair).or_insert_with(|| interfere::Ask::Outside(Vec::new())) {
                interfere::Ask::Outside(zones) => zones.push(*zone),
                _ => unreachable!("only zones so far"),
            }
        }
    }
    meet.extend(met.iter().flat_map(|[p, q]| pairs_of(p, q)).map(|pair| (pair, interfere::Ask::Nowhere)));
    let index: HashMap<&str, usize> = items.iter().enumerate().map(|(i, it)| (it.label.as_str(), i)).collect();
    let mut at: HashMap<(usize, usize), usize> = HashMap::new();
    let mut overlap = std::collections::HashSet::new();
    for (k, row) in rows.iter().enumerate() {
        let [Some(&i), Some(&j)] = [0, 1].map(|e| row["pair"][e].as_str().and_then(|label| index.get(label))) else { continue };
        at.insert(ordered(i, j), k);
        if row["status"] == "fails" {
            overlap.insert(ordered(i, j));
        }
    }
    let asked = |i: usize, j: usize| match overlap.contains(&(i, j)) {
        true => interfere::Ask::Nowhere,
        false => meet.get(&(i, j)).cloned().unwrap_or(interfere::Ask::Everywhere),
    };
    let found = interfere::keep_apart(s, items, gap, &asked, res, accuracy)?;
    let (mut close, mut unknown, mut level) = (0, found.spring_unchecked, 0);
    let mut one_moment = Vec::new();
    for near in &found.near {
        let mut row = match &near.check {
            Some(check) => check_json(check, names),
            None => json!({"status": "unknown", "accuracy": null, "hint": NOT_BEGUN}),
        };
        close += usize::from(row["status"] == "fails");
        let at_it = near.check.as_ref().is_some_and(|c| c.at_gap.is_some());
        level += usize::from(at_it);
        unknown += usize::from(row["status"] == "unknown" && !at_it);
        row["required"] = n(gap);
        if let Some(ms) = near.ms {
            row["ms"] = n(ms);
        }
        let [i, j] = near.items;
        if let Some(interfere::Ask::Outside(zones)) = meet.get(&ordered(i, j))
            && let Some(t) = ink::claims::one_moment_of(s, zones)
        {
            one_moment.push((format!("pair {} & {}", items[i].label, items[j].label), t));
        }
        match at.get(&ordered(i, j)) {
            Some(&k) => rows[k]["clearance"] = row,
            None if near.spring_motion => rows.push(json!({"status": "unknown", "accuracy": null, "unavailable": ink::lang::SPRING_WARNING, "pair": [items[i].label, items[j].label], "clearance": row})),
            None => rows.push(json!({"status": "holds", "accuracy": n(accuracy.unwrap_or_else(|| interfere::accuracy(s))), "note": "the parts' boxes are apart", "pair": [items[i].label, items[j].label], "clearance": row})),
        }
    }
    let accuracy = accuracy.unwrap_or_else(|| interfere::gap_accuracy(s));
    let mut out = json!({"required": n(gap), "accuracy": n(accuracy), "too_close": close, "undecided": unknown + found.estimated, "meet_by_design": meet.len(),
        "all_pairs_proven": overlap.is_empty() && close + unknown + level + found.estimated == 0 && !found.incomplete});
    if level > 0 {
        out["on_limit"] = json!(level);
        out["on_limit_note"] =
            json!("These pairs are exactly as far apart as asked, as near as can be told: neither proven nor too close. Each row's hint says the gap that is proven.");
    }
    if found.incomplete {
        out["planning_incomplete"] = json!(true);
    }
    if close > 0 {
        out["note"] = json!(
            "Two parts that touch are too close, unless the file says where they meet: (contact A B ZONE), or a zone in the kind they (relate) by. Outside the zone the gap counts."
        );
    }
    Ok((out, one_moment))
}

/// A `--keepout-box` or `--keepout-cyl`, and how far parts keep from it.
struct KeptOut {
    name: String,
    kind: &'static str,
    volume: interfere::KeepOut,
    gap: f64,
}

fn keep_outs(a: &Args) -> Result<Vec<KeptOut>, InkError> {
    const FORMS: [(&str, &str, &[usize], &str); 2] =
        [("keepout-box", "box", &[3, 3], "NAME:X,Y,Z:X,Y,Z[:MM]"), ("keepout-cyl", "cylinder", &[3, 3, 1, 1], "NAME:X,Y,Z:DX,DY,DZ:R:LENGTH[:MM]")];
    let mut out = Vec::new();
    for (option, kind, sizes, form) in FORMS {
        for given in a.opts.get(option).into_iter().flatten() {
            let wrong = || InkError::msg(format!("--{option} expects {form} in mm, got '{given}'"));
            let (name, rest) = given.split_once(':').filter(|(name, _)| !name.is_empty()).ok_or_else(wrong)?;
            let numbers = |part: &str| part.split(',').map(|x| x.trim().parse::<f64>().ok().filter(|x| x.is_finite())).collect::<Option<Vec<f64>>>();
            let parts: Vec<Vec<f64>> = rest.split(':').map(numbers).collect::<Option<_>>().ok_or_else(wrong)?;
            let sized = parts.iter().map(Vec::len).eq(sizes.iter().copied().chain((parts.len() > sizes.len()).then_some(1)));
            if !sized {
                return Err(wrong());
            }
            let v3 = |k: usize| -> V3 { std::array::from_fn(|i| parts[k][i]) };
            let gap = parts.get(sizes.len()).map_or(0.0, |p| p[0]);
            if gap < 0.0 {
                return Err(wrong());
            }
            let volume = match kind {
                "box" => interfere::KeepOut::Box { lo: std::array::from_fn(|i| parts[0][i].min(parts[1][i])), hi: std::array::from_fn(|i| parts[0][i].max(parts[1][i])) },
                _ => interfere::KeepOut::Cylinder { origin: v3(0), axis: v3(1), radius: parts[2][0], length: parts[3][0] },
            };
            out.push(KeptOut { name: name.to_owned(), kind, volume, gap });
        }
    }
    Ok(out)
}

/// Whether every part stays out of `k`, over the motion if there is one, and each that does not, is not shown to, or is
/// in it by less than the accuracy.
fn kept_out(s: &mut Session, items: &[Item], k: &KeptOut, res: Option<f64>, accuracy: Option<f64>, names: &[String]) -> Result<J, InkError> {
    let last = items.len();
    let all: Vec<Item> = items.iter().cloned().chain([interfere::keep_out_item(s, format!("keep-out {}", k.name), &k.volume)?]).collect();
    let found = interfere::keep_apart(s, &all, k.gap, &|i, j| if i == last || j == last { interfere::Ask::Everywhere } else { interfere::Ask::Nowhere }, res, accuracy)?;
    let mut in_it = Vec::new();
    for near in &found.near {
        let mut row = near.check.as_ref().map_or_else(|| json!({"status": "unknown", "hint": NOT_BEGUN}), |c| check_json(c, names));
        if row["status"] == "holds" && near_depth(&row) == 0.0 {
            continue;
        }
        row["part"] = json!(items[near.items[0].min(near.items[1])].label);
        in_it.push(row);
    }
    let rank = |r: &J| ["fails", "unknown"].iter().position(|s| r["status"] == *s);
    in_it.sort_by_key(|r| rank(r).unwrap_or(2));
    let status = match in_it.first().filter(|r| rank(r).is_some()) {
        Some(r) => r["status"].clone(),
        None if found.incomplete || found.estimated > 0 => json!("unknown"),
        None => json!("holds"),
    };
    Ok(json!({"name": k.name, "kind": k.kind, "required": n(k.gap), "status": status, "parts": in_it}))
}

/// Of the time left after the pairs, what the loose check may take.
const LOOSE_SHARE: f64 = 0.9;

/// What `ink require` names under `placement.loose`, for a whole design (no `--target`, or one naming a top-level
/// assembly nothing places): asked after the pairs, so it takes none of their time and changes no verdict, and within
/// `LOOSE_SHARE` of the time left, so a limit it reaches stops it alone. Where the limit comes first, or the check cannot
/// be asked, `loose` is left out and `loose_note` says why; the pairs stand as found.
fn loose_fields(out: &mut J, s: &mut Session, items: &[ink::lang::Item], related: &[ink::lang::loose::Tied]) {
    const UNCHECKED: &str = "Loose parts were not checked";
    let found = match ink::stop::reached() {
        true => Ok(None),
        false => ink::stop::within(LOOSE_SHARE, || ink::lang::loose::at_start(s, items, related, ink::lang::loose::GAP)).0,
    };
    match found {
        Ok(Some(found)) => {
            let said = found.said(ink::lang::loose::GAP);
            if !said.is_empty() {
                let when = if s.motion.or(s.doc.t_span).is_some() { " Checked at the start of the motion." } else { "" };
                out["loose_note"] = json!(format!("{said}{when}"));
            }
            out["loose"] = json!(found.loose);
            if !found.open.is_empty() {
                out["loose_open"] = json!(found.open);
            }
        }
        Ok(None) => out["loose_note"] = json!(format!("{UNCHECKED}: {} first.", ink::stop::why())),
        Err(e) => out["loose_note"] = json!(format!("{UNCHECKED}: {}", e.message)),
    }
}

pub(crate) fn near_depth(row: &J) -> f64 {
    row["near"]["depth"].as_f64().unwrap_or(0.)
}

/// Where a point was found that breaks a claim its accuracy let pass: the deepest of its cases, and what that leaves unsaid.
/// Seated faces have none, and no more has a claim that Ink writes itself (a belt on its wheel): its accuracy is not the design's.
pub(crate) fn passed_near(row: &J) -> Option<String> {
    let given = &row["at_values_result"];
    let cases = row["cases"].as_array().into_iter().flatten();
    let p = std::iter::once(row).chain([given]).chain(cases).filter(|p| near_depth(p) > 0.).max_by(|a, b| near_depth(a).total_cmp(&near_depth(b)))?;
    let claim = p["claim"].as_str().or(row["claim"].as_str()).filter(|c| c.starts_with('('))?;
    // (A row of cases gives the loosest accuracy of them all.)
    let accuracy = if std::ptr::eq(p, row) { given["accuracy"].as_f64() } else { None }.or(p["accuracy"].as_f64())?;
    let near = &p["near"];
    // To 1e-4 mm: a fifth of the least depth said, so the point as written is still past the surface.
    let at: Vec<String> = near["at"].as_array()?.iter().filter_map(J::as_f64).map(|x| ((x * 1e4).round() / 1e4).to_string()).collect();
    let mut when: Vec<String> = near["params"].as_object().into_iter().flatten().map(|(k, x)| format!("{k} = {x}")).collect();
    when.extend(p.get("case").map(|case| format!("the case {case}")));
    let when = if when.is_empty() { String::new() } else { format!(", at {}", when.join(", ")) };
    let (at, depth) = (at.join(" "), ink::claims::sig_down(near_depth(p)));
    let (found, passes) = match ["(disjoint ", "(touches "].iter().any(|of| claim.starts_with(of)) {
        true => (
            "OVERLAP FOUND",
            format!("reads at least {depth} mm inside both shapes{when}. Points up to {accuracy} mm inside both pass, so a flat face may enter another by {} mm", 2.0 * accuracy),
        ),
        false => ("MISS FOUND", format!("breaks it by at least {depth} mm{when}. Points that break it by up to {accuracy} mm pass")),
    };
    Some(format!("{found}, within the accuracy asked: ({at}) {passes}. How far it goes in all was not measured. A smaller (accuracy x) is stricter"))
}

/// Parts seen nearer than this are said to touch, mm.
const TOUCH: f64 = 0.05;

/// The pairs that an estimate alone answers, as where a free wire hangs, in one line: what they come to by it. They stay
/// open however often they are asked, and are none of those still undecided. Each is counted once, by what is known of
/// it, and how near is said only of those that were looked at.
fn by_estimate(out: &mut J, pairs: &[J]) {
    let rows: Vec<&J> = pairs.iter().filter(|r| r["accuracy"].is_null() && matches!(r["status"].as_str(), Some("holds" | "fails"))).collect();
    let boxed = out["pairs_apart_by_estimated_boxes"].as_u64().unwrap_or(0);
    if rows.is_empty() && boxed == 0 {
        return;
    }
    let named = |r: &J| format!("{} and {}", r["pair"][0].as_str().unwrap_or_default(), r["pair"][1].as_str().unwrap_or_default());
    let some = |of: &[&J]| {
        let more = if of.len() > 4 { format!(" and {} more", of.len() - 4) } else { String::new() };
        of.iter().take(4).map(|r| named(r)).collect::<Vec<_>>().join("; ") + &more
    };
    let (overlap, clear): (Vec<&J>, Vec<&J>) = rows.iter().partition(|r| r["status"] == "fails");
    // Two that the design says meet may be as near as they like.
    let (meet, clear): (Vec<&J>, Vec<&J>) = clear.into_iter().partition(|r| r.get("contact_zones").is_some());
    let (mut seen, unseen): (Vec<&J>, Vec<&J>) = clear.into_iter().partition(|r| r["seen_apart"].is_number());
    let mm = |r: &J| r["seen_apart"].as_f64().unwrap_or(f64::INFINITY);
    seen.sort_by(|a, b| mm(a).total_cmp(&mm(b)));
    let (touch, near) = seen.split_at(seen.partition_point(|r| mm(r) < TOUCH));
    let mut sum = json!({"pairs": rows.len(), "apart_by_boxes": boxed, "overlapping": overlap.len(), "meet_by_design": meet.len(), "touching": touch.len(), "seen_apart": near.len(), "not_measured": unseen.len()});
    let mut said = out["wires_not_laid"]["note"].as_str().map_or(String::new(), |note| format!("{note} "));
    said +=
        &format!("{} pairs are answered by an estimate alone, as where a free wire hangs or a motion is simulated, and none of them is proven. By it ", rows.len() as u64 + boxed);
    said += &match overlap.len() {
        0 => "none overlaps".to_string(),
        1 => format!("1 overlaps: {}", some(&overlap)),
        n => format!("{n} overlap: {}", some(&overlap)),
    };
    let mut kinds = Vec::new();
    if boxed > 0 {
        kinds.push(format!("{boxed} apart by the boxes round them, how far was not measured"));
    }
    if !meet.is_empty() {
        kinds.push(format!("{} clear but where the design says they meet", meet.len()));
    }
    if !touch.is_empty() {
        kinds.push(format!("{} seen within {TOUCH} mm of touching", touch.len()));
    }
    if let Some(r) = near.first() {
        (sum["nearest_mm"], sum["nearest"]) = (n(mm(r)), r["pair"].clone());
        kinds.push(format!("{} seen {} mm apart or more, the nearest {}", near.len(), short(mm(r)), named(r)));
    }
    if !unseen.is_empty() {
        sum["not_measured_pairs"] = unseen.iter().take(8).map(|r| r["pair"].clone()).collect();
        kinds.push(format!("{} clear, how far was not measured: {}", unseen.len(), some(&unseen)));
    }
    if !kinds.is_empty() {
        said += &format!(". {}: {}", if overlap.is_empty() { "They are" } else { "The others are" }, kinds.join("; "));
    }
    // A part's own estimate says what would settle it.
    let whys = rows.iter().flat_map(|r| r["estimated"].as_array().into_iter().flatten()).filter_map(|why| why.as_str()?.strip_prefix("feature "));
    let whys: std::collections::BTreeSet<&str> = whys.collect();
    if !whys.is_empty() {
        let more = if whys.len() > 3 { format!("; and {} more", whys.len() - 3) } else { String::new() };
        said += &format!(". What is estimated: {}{more}", whys.into_iter().take(3).collect::<Vec<_>>().join("; "));
    }
    sum["note"] = json!(said);
    out["by_estimate"] = sum;
}

/// A distance to two figures or so.
fn short(mm: f64) -> String {
    if mm < 1.0 { format!("{mm:.2}") } else { format!("{mm:.1}") }
}

fn finish_pairs(out: &mut J, mut pairs: Vec<J>) {
    let (mut overlaps, mut estimated_overlaps, mut estimated_holds, mut undecided, mut near) = (0, 0, 0, 0, 0);
    for r in &pairs {
        match r["status"].as_str() {
            Some("fails") => {
                overlaps += 1;
                estimated_overlaps += usize::from(r["accuracy"].is_null());
            }
            Some("holds") => {
                estimated_holds += usize::from(r["accuracy"].is_null());
                near += usize::from(near_depth(r) > 0.);
            }
            Some("unknown") => undecided += 1,
            _ => unreachable!("every pair row has a status"),
        }
    }
    out["overlapping_pairs"] = json!(overlaps);
    out["undecided_pairs"] = json!(undecided + out["pairs_unchecked_by_springs"].as_u64().unwrap_or(0));
    out["near_pairs"] = json!(near);
    if estimated_overlaps > 0 {
        out["overlapping_pairs_estimated"] = json!(estimated_overlaps);
    }
    if estimated_holds > 0 {
        out["holding_pairs_estimated"] = json!(estimated_holds);
    }
    by_estimate(out, &pairs);
    let rank = |r: &J| match (r["status"].as_str(), r["clearance"]["status"].as_str()) {
        (Some("fails"), _) => 0,
        (_, Some("fails")) => 1,
        (Some("unknown"), _) | (_, Some("unknown")) => 2,
        _ => 3,
    };
    // Of those that hold, the ones a contact holds deepest first; of those left open, the nearest.
    let hidden = |r: &J| r["allowed_overlap"]["depth"].as_f64().unwrap_or(0.0);
    let apart = |r: &J| r["seen_apart"].as_f64().unwrap_or(f64::INFINITY);
    pairs.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| apart(a).total_cmp(&apart(b))).then_with(|| hidden(b).total_cmp(&hidden(a))));
    out["pairs"] = J::Array(pairs);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink::claims::Status;
    use ink::lang::answer::motion_fields;

    #[test]
    fn an_interfere_stopped_during_moving_pairs_keeps_the_pair_counts() {
        // Re-runs itself alone: the deadline is process-wide.
        const CHILD: &str = "INK_TEST_STOP_MOVING_PAIRS";
        if std::env::var_os(CHILD).is_none() {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "cli::claims::tests::an_interfere_stopped_during_moving_pairs_keeps_the_pair_counts"])
                .env(CHILD, "1")
                .env("INK_NO_CACHE", "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&result.stdout);
            assert!(result.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&result.stderr));
            return;
        }

        let src = r#"(import "std")
(t-span 0 1s)
(body block (shape (box 2 2 2)))
(body sampled (shape (grid-bake (box 2 2 2) (res 0.25))))
(assembly root
  (instance m block (at (move (* 28 (/ t 1s)) 0 1.5)))
  (instance s0 block)
  (instance s1 block (at (move 4 0 0)))
  (instance s2 block (at (move 8 0 0)))
  (instance s3 block (at (move 12 0 0)))
  (instance s4 block (at (move 16 0 0)))
  (instance s5 sampled (at (move 21 0 0)))
  (instance s6 sampled (at (move 25 0 0)))
  (instance s7 block (at (move 28 0 0))))"#;
        let doc = ink::lang::Doc::load_str_in(ink::registry(), src, "slide.ink", std::path::Path::new("."), &[]).unwrap();
        let mut view = doc.pose(&[], 0.0).unwrap().view(doc);
        view.set_motion(view.doc.spans_hull()).unwrap();
        let (items, target) = (view.doc.items("root").unwrap(), view.doc.target("root"));
        let plan = interfere::plan(&mut view, items, target.as_ref(), None, None).unwrap();
        assert!(!plan.planning_incomplete);
        assert_eq!((plan.apart, plan.boxed_apart), (15, 28));

        let rows = Rows { names: &[], wires: Default::default(), zones: vec![], kinds: vec![], mends: vec![] };
        let checked = plan
            .run(&mut view, None, &|p| {
                // The exact pairs clash and are told first. Of the two sampled ones, whichever is first stops the other.
                if ["root/s5", "root/s6"].contains(&p.items[1].as_str()) {
                    ink::stop::at(1.0);
                }
                None
            })
            .unwrap();
        assert!(ink::stop::reached());
        let mut answer = json!({});
        finish_pairs(&mut answer, checked.iter().map(|p| pair_json(p, &rows)).collect());
        let pairs = answer["pairs"].as_array().unwrap();
        assert_eq!(pairs.len(), 8);
        let count = |status| pairs.iter().filter(|r| r["status"] == status).count();
        assert_eq!(answer["overlapping_pairs"], count("fails"));
        assert_eq!(answer["undecided_pairs"], count("unknown"));
        assert_eq!(answer["overlapping_pairs"], 7);
        assert_eq!(answer["overlapping_pairs_estimated"], 1);
        assert_eq!(answer["undecided_pairs"], 1);
        assert_eq!(answer["near_pairs"], 0);
        assert!(pairs[7..].iter().all(|p| p["hint"] == NOT_BEGUN), "{answer}");
    }

    #[test]
    fn a_stopped_claim_says_what_the_limit_left_and_keeps_the_other_hints() {
        const DEAD: &str = "a dead point: the solve has no rate at t = 0";
        let hint = |stopped: usize, undecided: usize, own: Option<&str>| {
            let motion = ink::motion::Motion {
                steps: 2,
                undecided: (0..undecided).map(|k| (k as f64, k as f64)).collect(),
                stopped,
                ..ink::motion::Motion::none(ink::ranged::Status::Unknown, (0.0, 1.0))
            };
            let mut r = own.map_or(json!({}), |h| json!({"hint": h}));
            motion_fields(
                &mut r,
                &ink::motion::Stepped {
                    motion,
                    bound: false,
                    ranged: false,
                    rigid: false,
                    step: None,
                    basis: Some("a provider's".into()),
                    strays: Vec::new(),
                    left: None,
                    left_answer: None,
                    between: None,
                },
            );
            r["hint"].as_str().unwrap_or_default().to_string()
        };
        let some = hint(2, 3, Some(DEAD));
        assert!(some.contains("stopped 2 of the 3 in motion.undecided before") && some.ends_with(&format!("The rest: {DEAD}")), "{some}");
        let bare = hint(1, 2, None);
        assert!(bare.contains("stopped 1 of the 2") && bare.contains("The others are undecided for their own reason"), "{bare}");
        let all = hint(3, 3, Some(DEAD));
        assert!(all.contains("stopped it: those in motion.undecided were not decided") && !all.contains("dead point"), "{all}");
        let many = hint(9, 10, None);
        assert!(many.contains("9 of the 10 in motion.undecided (the first 8 listed)"), "{many}");
        assert_eq!(hint(0, 3, Some(DEAD)), DEAD);
    }

    #[test]
    fn an_attained_accuracy_is_printed_with_its_scope() {
        for unbounded in [false, true] {
            let tail = if unbounded { "(- 2000 x)" } else { "1000000" };
            let src = format!(
                "(param u 1)
(fn tiny (cx cy) (max (- (abs (* (+ (- x cx) (- y cy)) .7071067811865476)) .005) (- (abs (* (- (- x cx) (- y cy)) .7071067811865476)) .005) (- (abs (- z .345)) .005)))
(fn ball (cx) (- (sqrt (+ (square (- x cx)) (square y) (square z))) 1))
(def a (min (tiny .123 .234) (ball 50) {tail}))
(def b (min (tiny 3.657 .234) (ball (+ 59 (* 1e-6 u))) {tail}))"
            );
            let doc = ink::load_str(&src, "attained", Path::new(".")).unwrap();
            let field = |name: &str| match doc.def(name).unwrap() {
                Value::Field(f, _) => *f,
                _ => panic!("{name}"),
            };
            let (a, b) = (field("a"), field("b"));
            let ctx = doc.ctx(&[], 0.0).unwrap();
            let mut v = ModelView::new(doc, ctx);
            let c = ink::claims::check(&mut v, ink::lang::Claim::Clearance(a, b, 3.5198), None, ink::claims::ClaimOptions::default()).unwrap();
            assert_eq!(c.status, Status::Unknown, "{c:?}");
            let row = check_json(&c, &["u".into()]);
            let (key, other) = if unbounded { ("accuracy_attained_in_window", "accuracy_attained") } else { ("accuracy_attained", "accuracy_attained_in_window") };
            assert!(row[key].as_f64().is_some_and(|a| a > 0.0) && row.get(other).is_none(), "{row}");
        }
    }
}
