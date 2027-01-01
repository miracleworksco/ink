//! An answer too long for a client, summarized as whole JSON. The full answer is saved in the
//! server's directory.

use serde_json::{Value as J, json};
use std::path::Path;

use super::process::file;

/// Copies the answer only when it is too long.
pub fn shorten(text: &str, answer: &J, structured: bool, max: usize, dir: &Path) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    // A batch is an ordered answer. A shortened first row would look like a one-part result.
    if let Some(parts) = answer["parts"].as_array() {
        if !structured {
            return text.to_owned();
        }
        let mut summary = json!({"ok":answer["ok"],"part_count":parts.len(),
            "error_count":answer["errors"].as_array().map_or(0, Vec::len),"details":"Full records and errors in structuredContent."});
        summary["imports"] = json!(parts.iter().filter_map(|row| row["import"].as_str()).collect::<Vec<_>>());
        if summary.to_string().len() > max {
            summary.as_object_mut().unwrap().remove("imports");
        }
        return summary.to_string();
    }
    let full = file(dir, "txt");
    let saved = match std::fs::write(&full, text) {
        Ok(()) => format!("the whole answer ({} characters) is in {}: read it with your file tools (jq for JSON)", text.len(), full.display()),
        Err(e) => format!("the whole answer ({} characters) could not be saved ({e}): run the command line for it", text.len()),
    };
    if answer.is_object() {
        let original = answer;
        let note = if answer["stage"] == "proof"
            && let Some(questions) = answer["not_checked"].as_array()
        {
            if let Some(text) = proof_summary(answer, max, &saved) {
                return text;
            }
            format!("Proof shortened. For all {} not_checked questions, blockers and evidence, {saved}", questions.len())
        } else if answer.get("require").is_some() || answer.get("all_yes").is_some() {
            format!("Some results omitted. For all measurements, claims and warnings, {saved}")
        } else {
            format!("over {max} characters, so its longest lists are summarized as [{{items, first, rest}}]; {saved}")
        };
        let mut answer = answer.clone();
        let room = max - max / 8;
        // A passing verdict can still carry an overlap warning. Keep that
        // evidence ahead of an inventory of ordinary passes or clear pairs.
        if let Some(check) = answer.get_mut("require") {
            omit_proven_yes(check);
            if answer.get("contacts").is_some()
                && answer.to_string().len() > room
                && let Some(pairs) = answer.get_mut("contacts").and_then(J::as_array_mut)
            {
                let total = pairs.len();
                pairs.retain(|p| p["overlapping"] != false || p["distance"]["lower_proven"].as_f64().is_none_or(|d| d <= 0.));
                if pairs.len() < total {
                    answer["separated_pairs_omitted"] = json!(total - pairs.len());
                }
            }
        } else if answer.get("all_yes").is_some() {
            omit_proven_yes(&mut answer);
        }
        while answer.to_string().len() > room {
            let Some((list, _)) = longest_list(&mut answer) else { break };
            let items = std::mem::take(list);
            let k = items.len();
            let mut first = Vec::new();
            let mut used = 0;
            for x in items {
                used += x.to_string().len();
                if first.len() >= 3 || (!first.is_empty() && used > room / 16) {
                    break;
                }
                first.push(x);
            }
            *list = vec![json!({"items": k, "first": first, "rest": "in the whole answer (shortened)"})];
        }
        if answer.to_string().len() > room {
            // A large object (e.g. BOM quantities) cannot be shortened by
            // trimming arrays. Keep the decision even for text-only clients.
            let mut summary = json!({"ok": original["ok"], "shortened": note});
            for key in ["verdict", "execution_status", "stopped", "passed", "all_proven", "all_pairs_proven_clear", "release_clear"] {
                if let Some(value) = original.get(key) {
                    summary[key] = value.clone();
                }
            }
            if let Some(blockers) = original["blockers"].as_array() {
                summary["blockers"] = json!(blockers.iter().map(|b| json!({"check":b["check"], "reason":b["reason"], "count":b["count"]})).collect::<Vec<_>>());
            }
            let keys: Vec<_> = original.as_object().unwrap().keys().collect();
            if summary.to_string().len() + json!(keys).to_string().len() < room {
                summary["keys"] = json!(keys);
            }
            return summary.to_string();
        }
        answer["shortened"] = json!(note);
        return answer.to_string();
    }
    let mut cut = 0;
    for (i, _) in text.match_indices('\n') {
        if i > max - max / 8 {
            break;
        }
        cut = i;
    }
    format!("{}\n... shortened: over {max} characters; {saved}", &text[..cut])
}

fn omit_proven_yes(check: &mut J) {
    let Some(rows) = check.get_mut("requirements").and_then(J::as_array_mut) else { return };
    let total = rows.len();
    rows.retain(|r| r["verdict"] != "yes" || r["proven"] != true || ["near_note", "warnings", "left_out"].iter().any(|k| !r[*k].is_null()));
    if rows.len() < total {
        check["proven_yes_omitted"] = json!(total - rows.len());
    }
}

/// Prefer the handoff to inventories. Keep the reasons a requirement is open,
/// including an estimated yes or a near miss within the requested accuracy.
fn proof_summary(answer: &J, max: usize, saved: &str) -> Option<String> {
    let mut proof = answer.clone();
    let fits = |p: &J| {
        let text = p.to_string();
        (text.len() <= max).then_some(text)
    };
    proof["shortened"] = json!(format!("Some check details omitted. For the full evidence, {saved}"));
    if let Some(check) = proof.pointer_mut("/checks/requirements") {
        omit_proven_yes(check);
        if let Some(text) = fits(&proof) {
            return Some(text);
        }
    }
    // Drop passing inventories before evidence of an actual problem. A second
    // assembly can still fail when the selected one passed.
    for (name, check) in proof.get_mut("checks")?.as_object_mut()? {
        if let Some(others) = check.get_mut("other_assemblies").and_then(J::as_object_mut) {
            others.retain(|_, v| v["verdict"] != "passed");
        }
        let passed = matches!(check["verdict"].as_str(), Some("passed" | "skipped"));
        if (passed || name == "requirements")
            && let Some(fields) = check.as_object_mut()
        {
            let keep = ["verdict", "reason", "warnings", "findings", "other_assemblies", "requirements", "counts", "proven_yes_omitted", "open", "placement", "yes_at_one_value"];
            fields.retain(|k, _| keep.contains(&k.as_str()));
        }
    }
    if let Some(text) = fits(&proof) {
        return Some(text);
    }
    if let Some(J::Array(rows)) = proof.pointer_mut("/checks/requirements/requirements") {
        for row in rows.iter_mut().filter(|r| r["verdict"] != "no").filter_map(J::as_object_mut) {
            row.remove("rests_on");
        }
        if let Some(text) = fits(&proof) {
            return Some(text);
        }
    }
    // Even a single failed check can exceed the entire budget. Its blocker
    // and the questions still fit on many such designs.
    proof.as_object_mut()?.remove("checks");
    if let Some(text) = fits(&proof) {
        return Some(text);
    }
    for question in proof["not_checked"].as_array_mut()? {
        if let Some(fields) = question.as_object_mut() {
            fields.remove("why_not");
        }
    }
    proof["shortened"] = json!(format!("Check details and question reasons omitted. For the full evidence, {saved}"));
    fits(&proof)
}

fn longest_list(v: &mut J) -> Option<(&mut Vec<J>, usize)> {
    match v {
        J::Array(l) if l.len() > 1 => {
            let k = v.to_string().len();
            let J::Array(l) = v else { unreachable!() };
            Some((l, k))
        }
        J::Array(l) => l.iter_mut().filter_map(longest_list).max_by_key(|x| x.1),
        J::Object(m) => {
            let summary = m.contains_key("rest") && m.contains_key("items");
            m.iter_mut()
                .filter_map(|(k, x)| match (summary, x) {
                    (false, x) => longest_list(x),
                    (true, J::Array(first)) if k == "first" => first.iter_mut().filter_map(longest_list).max_by_key(|x| x.1),
                    (true, _) => None,
                })
                .max_by_key(|x| x.1)
        }
        _ => None,
    }
}

#[test]
fn batch_text_only_clients_keep_every_record() {
    let rows = json!({"parts":[{"import":"a","data":"x".repeat(500)},{"import":"b"}]});
    let raw = rows.to_string();
    let display = |modern| shorten(&raw, &rows, modern, 250, Path::new("."));
    assert_eq!(display(false), raw);
    let summary: J = serde_json::from_str(&display(true)).unwrap();
    assert_eq!(summary["imports"], json!(["a", "b"]));
    assert_eq!(summary["part_count"], 2);
}

#[test]
fn long_descriptions_keep_overlaps_and_qualified_passes() {
    let pass = json!({"name":"size","verdict":"yes","proven":true});
    let close = json!({"name":"fits","verdict":"yes","proven":true,"near_note":"overlap within accuracy"});
    let clear = json!({"overlapping":false,"distance":{"lower_proven":2}});
    let clash = json!({"overlapping":true,"overlap":{"depth":0.1}});
    let mut claims = vec![pass; 100];
    claims.push(close.clone());
    let mut pairs = vec![clear; 100];
    pairs.push(clash.clone());
    let answer = json!({"require":{"verdict":"passed","all_yes":true,"requirements":claims},"contacts":pairs});
    let text = shorten(&answer.to_string(), &answer, false, 3000, &std::env::current_exe().unwrap());
    let shown: J = serde_json::from_str(&text).unwrap();
    assert_eq!(shown["require"]["requirements"], json!([close]));
    assert_eq!(shown["require"]["proven_yes_omitted"], 100);
    assert_eq!(shown["contacts"], json!([clash]));
    assert_eq!(shown["separated_pairs_omitted"], 100);
    let check = &answer["require"];
    let text = shorten(&check.to_string(), check, false, 3000, &std::env::current_exe().unwrap());
    let direct: J = serde_json::from_str(&text).unwrap();
    assert_eq!(direct["requirements"], shown["require"]["requirements"]);
}

#[test]
fn proof_text_keeps_the_questions_and_the_unproven_yes() {
    let estimate = json!({"name":"torque","verdict":"yes","proven":false,"value":2.5,"band":[2,3],"strength":"estimated"});
    let failed = json!({"name":"travel","verdict":"no","proven":false,"detail":"hits the stop"});
    let close = json!({"name":"gap","verdict":"yes","proven":true,"near_note":"miss within accuracy"});
    let mut proof = json!({
        "ok":true, "stage":"proof", "verdict":"failed",
        "blockers":[{"check":"requirements","reason":"failed","count":1,"subject":["travel"],"detail":"hits the stop"}],
        "not_checked":[{"ask":"Will it hold?","why_not":"a".repeat(700)}, {"ask":"Will it hold?","why_not":"b".repeat(700)}, {"ask":"Will it fit?","run":"ink verify"}],
        "checks":{
            "bom":{"verdict":"passed","quantities":{"pin".repeat(4000):1}},
            "requirements":{"verdict":"failed","parts_under_no_requirement":["a".repeat(4000)],"requirements":[{"name":"size","verdict":"yes","proven":true},estimate,failed,close]}
        }
    });
    // A text-only client must see what is missing even if the server cannot save a file.
    let display = |answer: &J| {
        let text = shorten(&answer.to_string(), answer, false, 3000, &std::env::current_exe().unwrap());
        assert!(text.len() <= 3000);
        serde_json::from_str::<J>(&text).unwrap()
    };
    let shown = display(&proof);
    assert_eq!(shown["not_checked"], proof["not_checked"]);
    assert_eq!(shown["blockers"], proof["blockers"]);
    assert_eq!(shown["checks"]["bom"]["verdict"], "passed");
    assert_eq!(shown["checks"]["requirements"]["requirements"], json!([estimate, failed, close]));
    assert_eq!(shown["checks"]["requirements"]["proven_yes_omitted"], 1);
    proof["checks"]["clearance"] = json!({"verdict":"failed","pairs":["x".repeat(4000)]});
    assert_eq!(display(&proof)["not_checked"], proof["not_checked"]);
    proof["not_checked"][0]["why_not"] = json!("x".repeat(4000));
    let questions = display(&proof);
    assert_eq!(questions["not_checked"][2]["run"], "ink verify");
    assert_eq!(questions["not_checked"][0]["ask"], "Will it hold?");
    proof["not_checked"][0]["ask"] = json!("x".repeat(4000));
    let too_long = display(&proof);
    assert_eq!(too_long["verdict"], "failed");
    assert_eq!(too_long["blockers"][0]["reason"], "failed");
    assert!(too_long["shortened"].as_str().unwrap().contains("3 not_checked"));
}
