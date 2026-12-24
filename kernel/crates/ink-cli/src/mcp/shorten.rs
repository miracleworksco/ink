//! An answer too long for a client, cut to fit: whole JSON with its longest lists summarized, the
//! full answer saved in the server's directory.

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
    let original = answer;
    let mut answer = answer.clone();
    let full = file(dir, "txt");
    let saved = match std::fs::write(&full, text) {
        Ok(()) => format!("the whole answer ({} characters) is in {}: read it with your file tools (jq for JSON)", text.len(), full.display()),
        Err(e) => format!("the whole answer ({} characters) could not be saved ({e}): run the command line for it", text.len()),
    };
    if answer.is_object() {
        let room = max - max / 8;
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
        let note = format!("over {max} characters, so its longest lists are summarized as [{{items, first, rest}}]; {saved}");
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
