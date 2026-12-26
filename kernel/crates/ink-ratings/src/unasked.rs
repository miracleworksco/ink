//! The parts whose ratings no requirement asks about, for a proof to name.
use ink_lang::Value;
use ink_lang::view::ModelView;
use serde_json::{Value as J, json};

/// A row for each of `targets` with parts whose ratings no requirement asks about: its `ask`, its `why_not`, and how many
/// parts (`ratings`). A part a requirement leaves out on purpose is not named.
pub fn unasked(view: &mut ModelView, targets: &[String]) -> Vec<J> {
    let under = |path: &str, top: &str| path == top || path.strip_prefix(top).is_some_and(|rest| rest.starts_with('/'));
    let asked: Vec<String> = view.doc.requires.iter().filter_map(|r| r.within.clone()).collect();
    let mut out = vec![];
    for target in targets {
        let Ok(items) = view.doc.items(target) else { continue };
        let rated = |it: &ink_lang::Item| it.attrs.iter().any(|(k, v)| k == "ratings" && matches!(v, Value::Data(d) if d.value().as_object().is_some_and(|o| !o.is_empty())));
        // By kind, so forty bearings are one name.
        let mut kinds: Vec<(&str, Vec<&str>)> = vec![];
        for item in items.iter().filter(|it| rated(it) && !asked.iter().any(|top| under(&it.label, top))) {
            let kind = item.instance.as_ref().map_or(item.label.as_str(), |(body, _)| body.as_str());
            match kinds.iter_mut().find(|(k, _)| *k == kind) {
                Some((_, at)) => at.push(&item.label),
                None => kinds.push((kind, vec![&item.label])),
            }
        }
        let count: usize = kinds.iter().map(|(_, at)| at.len()).sum();
        if count == 0 {
            continue;
        }
        kinds.sort_by_key(|(_, at)| std::cmp::Reverse(at.len()));
        let named: Vec<String> = kinds.iter().take(4).map(|(kind, at)| if at.len() == 1 { at[0].to_string() } else { format!("{} of {kind}", at.len()) }).collect();
        let more: usize = kinds.iter().skip(4).map(|(_, at)| at.len()).sum();
        let more = if more > 0 { format!(" and {more} more") } else { String::new() };
        out.push(json!({"ask": "Are its parts within their ratings?", "ratings": count,
            "why_not": format!("no requirement asks the ratings of {}{more}. (require ratings (within-ratings {target})) asks them", named.join(", "))}));
    }
    out
}
