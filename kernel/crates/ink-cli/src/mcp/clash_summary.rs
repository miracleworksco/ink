//! Compact, high-signal grouped clash/interference summaries for MCP responses.
//!
//! Large assemblies can produce hundreds of raw pairwise rows from `ink interfere` or
//! `ink verify check --json`, blowing up an agent's context window. Over MCP we return a
//! grouped summary by default (counts, subsystem-pair groups, top 15 worst overlaps by
//! penetration depth, and drill-down hints) while preserving exact full JSON on the CLI and
//! when `details: true` is passed.

use serde_json::{Map, Value as J, json};
use std::collections::BTreeMap;

/// Default pair count above which MCP switches `interfere` / `verify check` to grouped summary mode.
pub const SUMMARY_THRESHOLD: usize = 15;
const TOP_OVERLAPS: usize = 15;
const TOP_UNDECIDED: usize = 5;
const MAX_GROUPS: usize = 20;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClashFormatOpts {
    pub details: bool,
    pub filter: Option<String>,
}

/// Extracts MCP-only clash formatting options (`details`, `filter`) before building CLI argv.
/// Only active for `interfere` and `verify` so other commands keep strict option validation.
pub fn extract_opts(cmd: &str, opts: &mut Map<String, J>) -> Result<ClashFormatOpts, String> {
    if !matches!(cmd, "interfere" | "verify") {
        return Ok(ClashFormatOpts::default());
    }
    let details = match opts.remove("details") {
        None | Some(J::Null) => false,
        Some(J::Bool(b)) => b,
        Some(other) => return Err(format!("'details' expects a boolean (true/false), got {other}")),
    };
    let filter = match opts.remove("filter") {
        None | Some(J::Null) => None,
        Some(J::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() { None } else { Some(trimmed.to_string()) }
        }
        Some(other) => return Err(format!("'filter' expects a part/subsystem substring, got {other}")),
    };
    Ok(ClashFormatOpts { details, filter })
}

/// Summarizes or filters an MCP clash/interfere JSON payload when appropriate.
/// Returns `None` when the raw answer should pass through unchanged.
/// Copies the answer only for the commands it summarizes (an `eval` of every
/// target can be 100 MB).
pub fn format_clash_answer(cmd: &str, answer: &J, opts: &ClashFormatOpts) -> Option<J> {
    match cmd {
        "interfere" => format_interfere(answer.clone(), opts),
        "verify" => format_verify_clash(answer.clone(), opts),
        _ => None,
    }
}

#[derive(Clone)]
struct OverlapRow {
    a: String,
    b: String,
    depth_mm: Option<f64>,
    overlap_mm3: Option<f64>,
    witness: Option<J>,
    t: Option<f64>,
}

struct GroupAgg {
    overlaps: usize,
    max_depth_mm: f64,
    has_depth: bool,
    max_overlap_mm3: Option<f64>,
    sample_pair: [String; 2],
    sample_depth: f64,
}

fn round3(x: f64) -> f64 {
    (x * 1e3).round() / 1e3
}

fn matches_filter(a: &str, b: &str, filter_lower: &str) -> bool {
    a.to_ascii_lowercase().contains(filter_lower) || b.to_ascii_lowercase().contains(filter_lower)
}

fn common_root_prefix<'a>(paths: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut first: Option<&str> = None;
    let mut count = 0usize;
    for p in paths {
        let (head, _) = p.split_once('/')?;
        match first {
            None => first = Some(head),
            Some(h) if h != head => return None,
            _ => {}
        }
        count += 1;
    }
    (count > 0).then(|| first.unwrap().to_string())
}

/// Extracts a concise subsystem label for grouping pairwise clashes.
/// E.g. with common root `root`:
/// - `root/robot/fixed/bolt-1/b` -> `robot/fixed`
/// - `root/arm/link1` -> `arm`
/// - `root/plate` -> `plate`
fn subsystem_of(path: &str, common_root: Option<&str>) -> String {
    let mut segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if let Some(root) = common_root
        && segs.len() >= 2
        && segs[0] == root
    {
        segs.remove(0);
    }
    match segs.len() {
        0 => path.to_string(),
        1 => segs[0].to_string(),
        2 => segs[0].to_string(),
        _ => format!("{}/{}", segs[0], segs[1]),
    }
}

fn build_groups(overlaps: &[OverlapRow], common_root: Option<&str>) -> (Vec<J>, usize) {
    let mut by_sub: BTreeMap<(String, String), GroupAgg> = BTreeMap::new();
    for row in overlaps {
        let sa = subsystem_of(&row.a, common_root);
        let sb = subsystem_of(&row.b, common_root);
        let key = if sa <= sb { (sa, sb) } else { (sb, sa) };
        let depth = row.depth_mm.unwrap_or(0.0);
        let entry = by_sub.entry(key).or_insert_with(|| GroupAgg {
            overlaps: 0,
            max_depth_mm: depth,
            has_depth: row.depth_mm.is_some(),
            max_overlap_mm3: row.overlap_mm3,
            sample_pair: [row.a.clone(), row.b.clone()],
            sample_depth: depth,
        });
        entry.overlaps += 1;
        if row.depth_mm.is_some() {
            entry.has_depth = true;
            if depth > entry.max_depth_mm {
                entry.max_depth_mm = depth;
            }
        }
        if let Some(vol) = row.overlap_mm3 {
            entry.max_overlap_mm3 = Some(entry.max_overlap_mm3.map_or(vol, |prev| prev.max(vol)));
        }
        if depth > entry.sample_depth {
            entry.sample_depth = depth;
            entry.sample_pair = [row.a.clone(), row.b.clone()];
        }
    }
    let mut sorted: Vec<((String, String), GroupAgg)> = by_sub.into_iter().collect();
    sorted.sort_by(|a, b| b.1.max_depth_mm.total_cmp(&a.1.max_depth_mm).then_with(|| b.1.overlaps.cmp(&a.1.overlaps)).then_with(|| a.0.cmp(&b.0)));
    let omitted = sorted.len().saturating_sub(MAX_GROUPS);
    let groups = sorted
        .into_iter()
        .take(MAX_GROUPS)
        .map(|((sa, sb), agg)| {
            let mut o = json!({
                "subsystems": [sa, sb],
                "overlaps": agg.overlaps,
                "sample_pair": agg.sample_pair,
            });
            if agg.has_depth {
                o["max_depth_mm"] = json!(round3(agg.max_depth_mm));
            }
            if let Some(vol) = agg.max_overlap_mm3 {
                o["max_overlap_mm3"] = json!(round3(vol));
            }
            o
        })
        .collect();
    (groups, omitted)
}

fn top_overlap_json(row: &OverlapRow) -> J {
    let mut o = json!({ "pair": [&row.a, &row.b] });
    if let Some(d) = row.depth_mm {
        o["depth_mm"] = json!(round3(d));
    }
    if let Some(v) = row.overlap_mm3 {
        o["overlap_mm3"] = json!(round3(v));
    }
    if let Some(w) = &row.witness {
        o["witness"] = w.clone();
    }
    if let Some(t) = row.t {
        o["t"] = json!(round3(t));
    }
    o
}

fn sort_overlaps(overlaps: &mut [OverlapRow]) {
    overlaps.sort_by(|a, b| {
        let da = a.depth_mm.unwrap_or(-1.0);
        let db = b.depth_mm.unwrap_or(-1.0);
        let va = a.overlap_mm3.unwrap_or(-1.0);
        let vb = b.overlap_mm3.unwrap_or(-1.0);
        db.total_cmp(&da).then_with(|| vb.total_cmp(&va)).then_with(|| (&a.a, &a.b).cmp(&(&b.a, &b.b)))
    });
}

fn filter_detail_pairs(mut answer: J, pairs: Vec<J>, filter: &str, pair_names: impl Fn(&J) -> (&str, &str)) -> J {
    let fl = filter.to_ascii_lowercase();
    let filtered: Vec<J> = pairs
        .into_iter()
        .filter(|row| {
            let (a, b) = pair_names(row);
            matches_filter(a, b, &fl)
        })
        .collect();
    answer["filter"] = json!(filter);
    answer["matched_pairs"] = json!(filtered.len());
    answer["pairs"] = J::Array(filtered);
    answer
}

fn apply_grouped_summary(
    obj: &mut Map<String, J>,
    mut overlaps: Vec<OverlapRow>,
    total_pairs_checked: usize,
    matched_total: usize,
    opts: &ClashFormatOpts,
    include_matched_overlapping: bool,
) -> usize {
    sort_overlaps(&mut overlaps);
    let root = common_root_prefix(overlaps.iter().flat_map(|r| [r.a.as_str(), r.b.as_str()]));
    let (groups, groups_omitted) = build_groups(&overlaps, root.as_deref());
    let top_overlaps: Vec<J> = overlaps.iter().take(TOP_OVERLAPS).map(top_overlap_json).collect();

    obj.remove("pairs");
    obj.insert("summary_mode".into(), json!(true));
    obj.insert("total_pairs_checked".into(), json!(total_pairs_checked));
    if let Some(f) = &opts.filter {
        obj.insert("filter".into(), json!(f));
        obj.insert("matched_pairs".into(), json!(matched_total));
        if include_matched_overlapping {
            obj.insert("matched_overlapping_pairs".into(), json!(overlaps.len()));
        }
    }
    obj.insert("groups".into(), J::Array(groups));
    if groups_omitted > 0 {
        obj.insert("groups_omitted".into(), json!(groups_omitted));
    }
    obj.insert("top_overlaps".into(), J::Array(top_overlaps));
    overlaps.len()
}

fn format_interfere(mut answer: J, opts: &ClashFormatOpts) -> Option<J> {
    let pairs = answer.get("pairs")?.as_array()?.clone();
    let filter_lower = opts.filter.as_deref().map(str::to_ascii_lowercase);

    if opts.details {
        let filter = opts.filter.as_deref()?;
        return Some(filter_detail_pairs(answer, pairs, filter, |row| {
            let Some(arr) = row.get("pair").and_then(J::as_array) else { return ("", "") };
            (arr.first().and_then(J::as_str).unwrap_or(""), arr.get(1).and_then(J::as_str).unwrap_or(""))
        }));
    }

    if pairs.len() <= SUMMARY_THRESHOLD && filter_lower.is_none() {
        return None;
    }

    let mut overlaps = Vec::new();
    let mut undecided = Vec::new();
    let mut undecided_count = 0usize;
    let mut holding_pairs = 0usize;
    let mut estimated_holds = 0usize;
    let mut matched_total = 0usize;

    for row in &pairs {
        let Some(arr) = row.get("pair").and_then(J::as_array) else { continue };
        let (Some(a), Some(b)) = (arr.first().and_then(J::as_str), arr.get(1).and_then(J::as_str)) else { continue };
        if let Some(fl) = filter_lower.as_deref()
            && !matches_filter(a, b, fl)
        {
            continue;
        }
        matched_total += 1;
        match row.get("status").and_then(J::as_str) {
            Some("fails") => {
                let depth_mm = row.get("value").and_then(J::as_f64).filter(|v| *v < 0.0).map(|v| -v).or_else(|| row.get("depth").and_then(J::as_f64));
                let overlap_mm3 = row.get("overlap_volume").and_then(|v| v.get("estimate")).and_then(J::as_f64);
                let witness = row.get("witness").cloned();
                let t = row.get("t").and_then(J::as_f64).or_else(|| row.get("one_moment").and_then(J::as_f64));
                overlaps.push(OverlapRow { a: a.to_string(), b: b.to_string(), depth_mm, overlap_mm3, witness, t });
            }
            Some("unknown") => {
                undecided_count += 1;
                if undecided.len() < TOP_UNDECIDED {
                    let mut u = json!({ "pair": [a, b] });
                    if let Some(h) = row.get("hint").and_then(J::as_str) {
                        u["hint"] = json!(h);
                    }
                    if let Some(c) = row.get("undecided_cell") {
                        u["undecided_cell"] = c.clone();
                    }
                    undecided.push(u);
                }
            }
            Some("holds") => {
                holding_pairs += 1;
                estimated_holds += usize::from(row["accuracy"].is_null());
            }
            _ => {}
        }
    }

    let obj = answer.as_object_mut()?;
    let n_overlaps = apply_grouped_summary(obj, overlaps, pairs.len(), matched_total, opts, true);
    obj.insert("holding_pairs".into(), json!(holding_pairs));
    if !undecided.is_empty() {
        obj.insert("top_undecided".into(), J::Array(undecided));
    }
    let hint = format!(
        "Grouped summary of {matched_total} pair rows, with {n_overlaps} overlapping, {undecided_count} undecided and {holding_pairs} holding ({estimated_holds} estimated). \
         all_pairs_proven_clear covers the full verification_scope before filtering. Showing {} overlaps ranked by penetration depth. \
         Pass {{\"details\": true}} for all raw pairs, {{\"filter\": \"<subsystem_or_part>\"}} to drill into one subsystem/part, or {{\"target\": \"<subassembly>\"}} to scope the check.",
        n_overlaps.min(TOP_OVERLAPS),
    );
    obj.insert("hint".into(), json!(hint));
    Some(answer)
}

fn format_verify_clash(mut answer: J, opts: &ClashFormatOpts) -> Option<J> {
    let command = answer.get("command").and_then(J::as_str)?;
    if !matches!(command, "check" | "poses") {
        return None;
    }
    let pairs = answer.get("pairs")?.as_array()?.clone();
    let filter_lower = opts.filter.as_deref().map(str::to_ascii_lowercase);

    if opts.details {
        let filter = opts.filter.as_deref()?;
        return Some(filter_detail_pairs(answer, pairs, filter, |row| (row.get("part_a").and_then(J::as_str).unwrap_or(""), row.get("part_b").and_then(J::as_str).unwrap_or(""))));
    }

    if pairs.len() <= SUMMARY_THRESHOLD && filter_lower.is_none() {
        return None;
    }

    let mut overlaps = Vec::new();
    let mut passing_pairs = 0usize;
    let mut matched_total = 0usize;

    for row in &pairs {
        let (Some(a), Some(b)) = (row.get("part_a").and_then(J::as_str), row.get("part_b").and_then(J::as_str)) else { continue };
        if let Some(fl) = filter_lower.as_deref()
            && !matches_filter(a, b, fl)
        {
            continue;
        }
        matched_total += 1;
        let failed = row.get("passed").and_then(J::as_bool) == Some(false)
            || row.get("is_penetrating").and_then(J::as_bool) == Some(true)
            || row.get("signed_clearance_mm").and_then(J::as_f64).is_some_and(|d| d < 0.0);
        if failed {
            let depth_mm = row.get("signed_clearance_mm").and_then(J::as_f64).map(|d| (-d).max(0.0));
            let overlap_mm3 = row.get("overlap_mm3").and_then(J::as_f64);
            let witness = row.get("witness_a").cloned();
            let t = row.get("worst_time_s").and_then(J::as_f64);
            overlaps.push(OverlapRow { a: a.to_string(), b: b.to_string(), depth_mm, overlap_mm3, witness, t });
        } else {
            passing_pairs += 1;
        }
    }

    let obj = answer.as_object_mut()?;
    if let Some(J::Array(probs)) = obj.get_mut("problems")
        && probs.len() > TOP_OVERLAPS
    {
        let omitted = probs.len() - TOP_OVERLAPS;
        probs.truncate(TOP_OVERLAPS);
        obj.insert("problems_omitted".into(), json!(omitted));
    }
    let n_overlaps = apply_grouped_summary(obj, overlaps, pairs.len(), matched_total, opts, false);
    obj.insert("passing_pairs".into(), json!(passing_pairs));
    let hint = format!(
        "Compact grouped summary ({n_overlaps} failing, {passing_pairs} passing of {matched_total} checked pairs; showing top {} worst clashes by penetration depth). \
         Pass options {{\"details\": true}} for all raw pairs or {{\"filter\": \"<subsystem_or_part>\"}} to inspect a specific subsystem/part.",
        n_overlaps.min(TOP_OVERLAPS),
    );
    obj.insert("hint".into(), json!(hint));
    Some(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_interfere(n_fail: usize, n_hold: usize) -> J {
        let mut pairs = Vec::new();
        for i in 0..n_fail {
            let sub_a = if i % 2 == 0 { "root/robot/fixed" } else { "root/robot/stage1" };
            let sub_b = if i % 3 == 0 { "root/robot/carriage" } else { "root/robot/fixed" };
            let depth = 0.1 + (i as f64) * 0.25;
            pairs.push(json!({
                "pair": [format!("{sub_a}/part-{i}"), format!("{sub_b}/plate-{i}")],
                "status": "fails",
                "value": -depth,
                "witness": [i as f64, 0.0, 1.0],
                "overlap_volume": {"estimate": depth * 10.0},
            }));
        }
        for i in 0..n_hold {
            pairs.push(json!({
                "pair": [format!("root/robot/fixed/clear-{i}"), format!("root/robot/carriage/clear-{i}")],
                "status": "holds",
                "accuracy": 0.05,
            }));
        }
        json!({
            "ok": true,
            "accuracy": 0.05,
            "overlapping_pairs": n_fail,
            "undecided_pairs": 0,
            "near_pairs": 0,
            "loose": [["root/robot/floater"]],
            "loose_note": "LOOSE: 1 part touches no other part",
            "pairs": pairs,
        })
    }

    #[test]
    fn small_interfere_passes_through_unchanged() {
        let raw = make_interfere(3, 5);
        assert!(format_clash_answer("interfere", &raw, &ClashFormatOpts::default()).is_none());
    }

    #[test]
    fn large_interfere_returns_compact_grouped_summary_sorted_by_depth_and_keeps_loose() {
        let mut raw = make_interfere(30, 50);
        raw["pairs"][31]["accuracy"] = J::Null;
        raw["holding_pairs_estimated"] = json!(1);
        raw["pairs"][30]["auto_fastener_contact"] = json!(true);
        raw["auto_fastener_contact_pairs"] = json!(1);
        raw["auto_fastener_contact_note"] = json!("Check the full shapes.");
        let summarized = format_clash_answer("interfere", &raw, &ClashFormatOpts::default()).expect("must summarize");
        assert_eq!(summarized["summary_mode"], true);
        assert_eq!(summarized["total_pairs_checked"], 80);
        assert_eq!(summarized["overlapping_pairs"], 30);
        assert_eq!(summarized["holding_pairs"], 50);
        assert!(summarized["hint"].as_str().unwrap().contains("50 holding (1 estimated)"));
        assert_eq!(summarized["auto_fastener_contact_pairs"], 1);
        assert_eq!(summarized["auto_fastener_contact_note"], raw["auto_fastener_contact_note"]);
        assert_eq!(summarized["loose"], json!([["root/robot/floater"]]));
        assert!(summarized.get("pairs").is_none());

        let top = summarized["top_overlaps"].as_array().unwrap();
        assert_eq!(top.len(), TOP_OVERLAPS);
        // Deepest overlap is i = 29: depth = 0.1 + 29 * 0.25 = 7.35 mm.
        assert_eq!(top[0]["depth_mm"], 7.35);
        assert!(top[0]["depth_mm"].as_f64().unwrap() > top[1]["depth_mm"].as_f64().unwrap());

        let groups = summarized["groups"].as_array().unwrap();
        assert!(!groups.is_empty());
        let grouped_total: usize = groups.iter().map(|g| g["overlaps"].as_u64().unwrap() as usize).sum();
        assert_eq!(grouped_total, 30);
        assert!(summarized["hint"].as_str().unwrap().contains("\"details\": true"));

        // details: true returns raw unchanged when no filter is set.
        assert!(format_clash_answer("interfere", &raw, &ClashFormatOpts { details: true, filter: None }).is_none());

        // filter narrows to matching subsystem/part.
        let filtered = format_clash_answer("interfere", &raw, &ClashFormatOpts { details: false, filter: Some("stage1".into()) }).expect("must filter");
        assert_eq!(filtered["filter"], "stage1");
        assert!(filtered["top_overlaps"].as_array().unwrap().iter().all(|r| r["pair"].to_string().contains("stage1")));
    }

    #[test]
    fn large_verify_check_json_is_summarized_by_subsystem_and_depth() {
        let mut pairs = Vec::new();
        for i in 0..25 {
            pairs.push(json!({
                "part_a": format!("root/s1/bolt-{i}"),
                "part_b": "root/s1/tube",
                "signed_clearance_mm": -(0.05 + i as f64 * 0.1),
                "overlap_mm3": 1.5,
                "is_penetrating": true,
                "passed": false,
                "witness_a": [0.0, 0.0, i as f64],
            }));
        }
        let raw = json!({
            "command": "check",
            "passed": false,
            "n_parts": 30,
            "n_clashes": 25,
            "min_clearance_mm": -2.45,
            "pairs": pairs,
        });
        let out = format_clash_answer("verify", &raw, &ClashFormatOpts::default()).expect("must summarize verify check");
        assert_eq!(out["summary_mode"], true);
        assert_eq!(out["top_overlaps"].as_array().unwrap().len(), TOP_OVERLAPS);
        assert_eq!(out["top_overlaps"][0]["depth_mm"], 2.45);
        assert_eq!(out["groups"][0]["overlaps"], 25);
    }
}
