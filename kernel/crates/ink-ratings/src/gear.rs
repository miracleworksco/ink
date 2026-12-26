//! A shorter engagement cannot qualify a catalog torque or say how to scale it.
use super::*;
use ink_lang::{Claim, Cmp, Item, Kind, claims};
use std::collections::HashMap;

fn data<'a>(item: &'a Item, key: &str) -> Option<&'a Json> {
    item.attrs.iter().find_map(|(k, v)| match v {
        Value::Data(d) if k == key => Some(d.value()),
        _ => None,
    })
}

pub(super) fn guard(view: &mut ModelView, items: &[Item], rules: &mut [Rule], warnings: &mut HashMap<About, String>) {
    for item in items {
        let Some(spec) = data(item, "spec").filter(|s| s.get("gearing").is_some()) else { continue };
        let Some(ratings) = data(item, "ratings") else { continue };
        let mut reason = None;
        for rule in rules.iter_mut().filter(|r| r.about.on == item.label) {
            let (Says::Ordered(terms) | Says::WorkingLimit(terms)) = &mut rule.says else { continue };
            // The maker's figure identifies the rating, even with a lower
            // bound or another name for the demand.
            let rating = &ratings[&rule.about.what];
            let Some(limit) = rating.get("ordered").or_else(|| rating.get("working-limit")).and_then(Json::as_array).and_then(|ts| ts.last()) else { continue };
            let Some([group, key]) = limit["number"]["record"].as_array().map(Vec::as_slice) else { continue };
            if group != "gearing" || !matches!(key.as_str(), Some("bending-torque-Nm" | "surface-torque-Nm")) {
                continue;
            }
            if let Some(why) = reason.get_or_insert_with(|| missing_face(view, &item.label, spec)) {
                rule.says = Says::RejectAbove(std::mem::take(terms));
                warnings.insert(rule.about.clone(), why.clone());
            }
        }
    }
}

fn width(spec: &Json) -> Option<f64> {
    spec["geometry"]["face-width"].as_f64().filter(|w| *w > 0. && spec["units"] == "mm")
}

fn missing_face(view: &mut ModelView, part: &str, spec: &Json) -> Option<String> {
    let top = part.split('/').next()?;
    for r in view.doc.relations_under(top) {
        let Some(k) = r.kind.filter(|k| k.name == "gear-mesh" && (part == r.a || part == r.b)) else { continue };
        let Some(face) = width(spec) else { return Some(format!("No rated face width in mm is given for {part}")) };
        if !shown(view, &k, "centre-distance", None).0 {
            return Some("Check the gear centre distance before using the tooth torque rating".into());
        }
        if !shown(view, &k, "parallel-axes", Some((Cmp::Le, 0.))).0 {
            return Some(format!("The {face} mm face rating needs parallel axes"));
        }
        let (full, example) = shown(view, &k, "faces-meet", Some((Cmp::Ge, face)));
        if !full {
            let detail = example.unwrap_or_default();
            return Some(format!("Full {face} mm face engagement is unproven{detail}. Check torque for the engaged width"));
        }
        // A hub extending into either working band can simulate full
        // engagement, even if only the other gear's rating was asked for.
        for (end, key) in [(&r.a, "band-a"), (&r.b, "band-b")] {
            let items = view.doc.items(end).unwrap_or_default();
            let Some(w) = items.first().and_then(|i| data(i, "spec")).and_then(width) else {
                return Some(format!("The {face} mm face rating needs the tooth width of {end} to distinguish teeth from other material"));
            };
            let band = k.data.iter().find_map(|(name, v)| match v {
                Value::Field(f, _) if name == key => view.doc.g.as_const(*f),
                _ => None,
            });
            if band != Some(w) {
                return Some(format!("The material on {end} does not establish its {w} mm tooth width. Check for a hub in the tooth band"));
            }
        }
    }
    None
}

// Reuse the relation's expression and its restrictions on motion and
// dimensions fixed at load. A counterexample need not be the worst pose.
fn shown(view: &mut ModelView, kind: &Kind, name: &str, limit: Option<(Cmp, f64)>) -> (bool, Option<String>) {
    let Some(a) = view.doc.asserts.iter().find(|a| a.terms.first().is_some_and(|(n, _)| n == name) && kind.claims.contains(&a.name)) else { return (false, None) };
    let claim = limit.map_or_else(|| a.claim.clone(), |(cmp, bound)| Claim::Value(a.terms[0].1, cmp, bound));
    let (fixed, terms) = (a.fixed.clone(), a.terms.clone());
    let Ok((c, values)) = claims::asserted(view, claim, None, None, (Some(0.), None), &fixed, &terms, Default::default()) else { return (false, None) };
    let proven = c.holds_guaranteed() && c.accuracy == Some(0.) && c.one_moment.is_none() && !c.inexact.any() && c.motion.as_ref().is_none_or(|m| m.bound);
    let Some((Cmp::Ge, bound)) = limit else { return (proven, None) };
    let example = values.first().filter(|(_, x)| *x < bound).map(|(_, x)| {
        let t = c.motion.as_ref().and_then(|m| m.motion.t).map(|t| format!(" at {t} s")).unwrap_or_default();
        let x = x.max(0.);
        let rounded = (x * 1e6).round() / 1e6;
        let overlap = if rounded < bound && rounded > 0. { rounded } else { x };
        format!(" (overlap {overlap} mm{t})")
    });
    (proven, example)
}
