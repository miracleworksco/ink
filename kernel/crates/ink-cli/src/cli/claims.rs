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
    zones: Vec<J>,
    kinds: Vec<Option<J>>,
    ranged: bool,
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
                r["overlap_volume"] = json!({"estimate": if p.whole && !rows.ranged { n(v.estimate) } else { J::Null }});
            }
            r
        }
        Answer::Moving { check } => check_json(check, names),
        Answer::NotBegun => json!({"status": "unknown", "accuracy": null, "hint": NOT_BEGUN}),
        Answer::Unsolved(why) => json!({"status": "unknown", "accuracy": null, "unavailable": why}),
    };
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
    let kinds: Vec<J> = p.relations.iter().filter_map(|&z| rows.kinds[z].clone()).collect();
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

/// Items that `interfere::plan` is guaranteed to box as `Still` (no refused inputs, no time
/// dependency over motion, and no speed reads that `FieldMotion::of_item` could classify as
/// `UnboundedSpeed` even at a fixed moment).
pub(crate) fn interfere_prefetch_items(s: &mut Session, all: &[Item]) -> Vec<Item> {
    let has_speed = s.doc.g.has_speed_reads();
    all.iter()
        .filter(|it| {
            let (f, reads) = (s.doc.placed_field(it), s.doc.placed_reads(std::slice::from_ref(it)));
            s.refusal(&reads).is_none()
                && (s.motion.is_none() || !ink::claims::reads_t(s, &[f]))
                && !(has_speed && (reads.iter().any(|&r| !s.doc.g.motion_reads(r).is_empty()) || ink::claims::reads_t(s, &reads)))
        })
        .cloned()
        .collect()
}

pub(crate) fn cmd_interfere(s: &mut Session, a: &Args) -> Result<J, InkError> {
    clearance(s, a, true, &|_| {})
}

pub(crate) fn clearance(s: &mut Session, a: &Args, check_loose: bool, planned: &dyn Fn(&J)) -> Result<J, InkError> {
    let target = s.doc.target(a.get("target").unwrap_or("root"));
    s.motion_over(s.doc.spans_hull())?;
    let all = match a.get("target") {
        Some(t) => s.doc.items(t)?,
        None => interfere::default_items(s)?,
    };
    let res = a.cell("res")?;
    let accuracy = match a.f64("accuracy")? {
        Some(x) if !(x > 0.0 && x.is_finite()) => return Err(InkError::msg(format!("--accuracy expects a depth above 0, got '{}'", a.get("accuracy").unwrap_or_default()))),
        Some(x) if ink::graph::wild(x) => return Err(InkError::msg(format!("--accuracy {x:e} is outside ink's range (0, or 1e-100 to 1e100 in size)"))),
        x => x,
    };
    let whole = a.get("target").is_none() || target.as_ref().is_some_and(|t| t.above.is_empty() && !s.doc.placed(&t.def));
    let loose_items = (check_loose && whole).then(|| all.clone());
    let items = all.clone();
    // Only prefetch parts that `interfere::plan` is guaranteed to box as `Still`: at least two
    // instances, no refused inputs, no time dependency over motion, and no speed reads that
    // `FieldMotion::of_item` could classify as `UnboundedSpeed` even at a fixed moment.
    if all.len() >= 2 && !ink::stop::reached() {
        s.scope_question()?;
        let still = interfere_prefetch_items(s, &all);
        bound_all(s, &still);
    }
    // Record the question before refinement can narrow the session to a time slice.
    let mut scope = json!({"instances": items.len(), "target": a.get("target"), "outside_contact_zones": true});
    if let Some((start, end)) = s.motion {
        scope["t_span"] = json!([n(start), n(end)]);
    } else {
        scope["at_time"] = n(s.ctx.t);
    }
    let plan = interfere::plan(s, all, target.as_ref(), res, accuracy)?;
    // The progress snapshot is provisional, even when every first-pass row holds.
    let mut out = json!({"all_pairs_proven_clear": false, "verification_scope": scope, "accuracy": n(plan.accuracy)});
    if plan.planning_incomplete {
        out["planning_incomplete"] = json!(true);
        out["pairs"] = json!([]);
        scope_fields(&mut out, s);
        return Ok(out);
    }
    if s.motion.is_some() {
        let _ = s.t_param();
    }
    let names = param_names(s);
    let rows = Rows {
        names: &names,
        zones: plan.relations.iter().map(|r| json!([r.a, r.b])).collect(),
        kinds: plan.relations.iter().map(|r| r.kind.as_ref().map(|k| s.kind_json(k))).collect(),
        ranged: !s.ctx.p_spans.is_empty(),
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
    scope_fields(&mut out, s);
    if let Some(note) = ink::claims::one_moment_note(&plan.one_moment) {
        out["note"] = json!(note);
    }
    planned(&out);
    ink::claims::progress(json!({"answer": out.clone()}));
    let related: Vec<(String, String)> = plan.relations.iter().map(|r| (r.a.clone(), r.b.clone())).collect();
    // Each relation with a zone, and whether it is a plain contact, which says nothing else.
    let declared: Vec<(usize, bool)> = plan.relations.iter().enumerate().filter(|(_, r)| r.zone.is_some()).map(|(k, r)| (k, r.kind.is_none())).collect();
    let row = |p: &Pair| pair_json(p, &rows);
    let asked_accuracy = plan.accuracy;
    let apart = plan.apart;
    let began = std::time::Instant::now();
    let mut checked = plan.run(s, res, &|p| Some(row(p)))?;
    let fastened = super::fastener::exempt(s, &items, &mut checked, asked_accuracy);
    let mut pairs: Vec<J> = checked.iter().map(row).collect();
    for f in &fastened {
        pairs[f.pair]["auto_fastener_contact"] = json!(true);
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
    let sliced = super::sliced::slice_undecided(s, &checked, &mut pairs, &mut |s, sl, pair| slice_one(s, &items, target.as_ref(), res, accuracy, &names, sl, pair));
    if sliced > 0 {
        out["sliced_pairs"] = json!(sliced);
    }
    let used = super::overlap::explain(s, &items, &checked, &mut pairs, asked_accuracy, began.elapsed().as_secs_f64());
    // A stated fit is idle only where its parts no longer meet.
    let still = s.motion.is_none() && !ink::stop::reached();
    let idle: Vec<&J> =
        declared.iter().filter(|(r, plain)| still && !used.contains(r) && (*plain || !checked.iter().any(|p| p.zones.contains(r)))).map(|(r, _)| &rows.zones[*r]).collect();
    if !idle.is_empty() {
        out["contacts_holding_nothing"] = json!(idle);
        out["contacts_holding_nothing_note"] = json!("At this moment and these values: a contact named here may be needed at others.");
    }
    // Count only proven boxes against the original selection. An omitted body or
    // estimated box leaves a gap even if all the rows we got are proven.
    let covered = apart + pairs.len() == items.len() * (items.len() - 1) / 2;
    let proven = pairs.iter().zip(&checked).all(|(r, p)| {
        let asked = match &p.accuracy_by {
            Some(AccuracyBy::Tolerance(parts)) => parts.iter().map(|(_, t)| *t).reduce(f64::min).unwrap_or(asked_accuracy),
            _ => asked_accuracy,
        };
        r["status"] == "holds" && r["accuracy"].as_f64().is_some_and(|a| a <= asked)
    });
    out["all_pairs_proven_clear"] = json!(covered && proven);
    finish_pairs(&mut out, pairs);
    if let Some(items) = loose_items {
        loose_fields(&mut out, s, &items, &related);
    }
    Ok(out)
}

/// Checks one undecided moving pair over a time sub-slice in-process (reusing the already-loaded `Session`).
fn slice_one(
    s: &mut Session,
    all: &[Item],
    target: Option<&ink::lang::Target>,
    res: Option<f64>,
    accuracy: Option<f64>,
    names: &[String],
    sl: (f64, f64),
    pair: &[String; 2],
) -> Option<J> {
    if ink::stop::reached() {
        return None;
    }
    let items: Vec<Item> = all.iter().filter(|it| pair.contains(&it.label)).cloned().collect();
    if items.len() != 2 {
        return None;
    }
    s.set_motion(Some(sl)).ok()?;
    let plan = interfere::plan(s, items, target, res, accuracy).ok()?;
    if plan.planning_incomplete {
        return None;
    }
    let rows = Rows {
        names,
        zones: plan.relations.iter().map(|r| json!([r.a, r.b])).collect(),
        kinds: plan.relations.iter().map(|r| r.kind.as_ref().map(|k| s.kind_json(k))).collect(),
        ranged: !s.ctx.p_spans.is_empty(),
    };
    let (apart, acc) = (plan.apart == 1, plan.accuracy);
    match plan.run_ranged(s, res, &|_| None).ok()?.first() {
        Some(p) => Some(pair_json(p, &rows)),
        None if apart => Some(json!({"status": "holds", "accuracy": n(acc), "pair": pair, "apart": true})),
        None => None,
    }
}

/// Of the time left after the pairs, what the loose check may take.
const LOOSE_SHARE: f64 = 0.9;

/// What `ink require` names under `placement.loose`, for a whole design (no `--target`, or one naming a top-level
/// assembly nothing places): asked after the pairs, so it takes none of their time and changes no verdict, and within
/// `LOOSE_SHARE` of the time left, so a limit it reaches stops it alone. Where the limit comes first, or the check cannot
/// be asked, `loose` is left out and `loose_note` says why; the pairs stand as found.
fn loose_fields(out: &mut J, s: &mut Session, items: &[ink::lang::Item], related: &[(String, String)]) {
    const UNCHECKED: &str = "Loose parts were not checked";
    let found = match ink::stop::reached() {
        true => Ok(None),
        false => ink::stop::within(LOOSE_SHARE, || ink::lang::loose::at_start(s, items, related, ink::lang::loose::GAP)).0,
    };
    match found {
        Ok(Some(groups)) => {
            if !groups.is_empty() {
                let when = if s.motion.or(s.doc.t_span).is_some() { " Checked at the start of the motion." } else { "" };
                out["loose_note"] = json!(format!("{}{when}", ink::lang::loose::said(&groups, ink::lang::loose::GAP)));
            }
            out["loose"] = json!(groups);
        }
        Ok(None) => out["loose_note"] = json!(format!("{UNCHECKED}: the time limit came first.")),
        Err(e) => out["loose_note"] = json!(format!("{UNCHECKED}: {}", e.message)),
    }
}

pub(crate) fn near_depth(row: &J) -> f64 {
    row["near"]["depth"].as_f64().unwrap_or(0.)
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
    out["undecided_pairs"] = json!(undecided);
    out["near_pairs"] = json!(near);
    if estimated_overlaps > 0 {
        out["overlapping_pairs_estimated"] = json!(estimated_overlaps);
    }
    if estimated_holds > 0 {
        out["holding_pairs_estimated"] = json!(estimated_holds);
    }
    let rank = |r: &J| match r["status"].as_str() {
        Some("fails") => 0,
        Some("unknown") => 1,
        _ => 2,
    };
    // Of those that hold, the ones a contact holds deepest first.
    let hidden = |r: &J| r["allowed_overlap"]["depth"].as_f64().unwrap_or(0.0);
    pairs.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| hidden(b).total_cmp(&hidden(a))));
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
  (instance s6 block (at (move 24 0 0)))
  (instance s7 block (at (move 28 0 0))))"#;
        let doc = ink::lang::Doc::load_str_in(ink::registry(), src, "slide.ink", std::path::Path::new("."), &[]).unwrap();
        let (ctx, _) = doc.ctx_at(&[], 0.0).unwrap();
        let mut view = ink::lang::view::ModelView::new(doc, ctx);
        view.set_motion(view.doc.spans_hull()).unwrap();
        let (items, target) = (view.doc.items("root").unwrap(), view.doc.target("root"));
        let plan = interfere::plan(&mut view, items, target.as_ref(), None, None).unwrap();
        assert!(!plan.planning_incomplete);
        assert_eq!((plan.apart, plan.boxed_apart), (21, 28));

        let rows = Rows { names: &[], zones: vec![], kinds: vec![], ranged: false };
        let checked = plan
            .run(&mut view, None, &|p| {
                if p.items == ["root/m", "root/s5"] {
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
        assert_eq!(answer["overlapping_pairs"], 6);
        assert_eq!(answer["overlapping_pairs_estimated"], 1);
        assert_eq!(answer["undecided_pairs"], 2);
        assert_eq!(answer["near_pairs"], 0);
        assert!(pairs[6..].iter().all(|p| p["hint"] == NOT_BEGUN), "{answer}");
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
            let c = ink::claims::check(&mut v, ink::lang::Claim::Clearance(a, b, 3.5), None, ink::claims::ClaimOptions::default()).unwrap();
            assert_eq!(c.status, Status::Unknown, "{c:?}");
            let row = check_json(&c, &["u".into()]);
            let (key, other) = if unbounded { ("accuracy_attained_in_window", "accuracy_attained") } else { ("accuracy_attained", "accuracy_attained_in_window") };
            assert!(row[key].as_f64().is_some_and(|a| a > 0.0) && row.get(other).is_none(), "{row}");
        }
    }
}
