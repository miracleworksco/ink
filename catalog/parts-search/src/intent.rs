//! Bind hardware phrases to the same record fields as explicit KEY=VALUE.
//! Leave identifiers intact. In particular a digit inside a part number
//! cannot become a dimension, and a length cannot stand in for a tooth count.
use crate::score::{Hit, Kind, Refused, Term, field_key, terms};
use crate::{Part, UNITS, text::number, units::unit_any};
use serde_json::{Value as J, json};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Intent {
    role: Option<&'static str>,
    pub rating: Option<String>,
}

fn dimension(label: &str) -> Option<&'static str> {
    match label {
        "shaft" | "id" | "bore" => Some("bore"),
        "housing" | "od" => Some("outer-diameter"),
        "wide" | "width" => Some("width"),
        "long" | "length" => Some("length"),
        _ => None,
    }
}

fn measurement(words: &[String], i: usize) -> Option<(f64, usize)> {
    let w = words.get(i)?;
    let digits = w.trim_end_matches(char::is_alphabetic);
    let n = number(digits.strip_suffix('-').unwrap_or(digits))?;
    let (unit, count) = if digits == w { (words.get(i + 1)?.as_str(), 2) } else { (&w[digits.len()..], 1) };
    let (_, dim, scale) = UNITS[unit_any(unit)?];
    (dim == "length" && (n * scale).is_finite()).then_some((n * scale, count))
}

impl Intent {
    pub fn parse(text: &[String], family: Option<&str>) -> Result<(Self, Vec<Term>), Refused> {
        let words: Vec<_> = text.iter().map(|w| w.to_ascii_lowercase()).collect();
        let has = |s: &str| words.iter().any(|w| w == s);
        if words.is_empty() {
            return Ok((Self::default(), vec![]));
        }
        let infer = has("shaft") && has("housing");
        let role = if has("pulley") || has("pulleys") || (family == Some("pulley") && !has("belt") && !has("idler")) {
            "pulley"
        } else if has("servo") && (has("hub") || has("horn")) {
            if has("hub") { "servo hub" } else { "servo horn" }
        } else if has("linear") && (has("rail") || has("rails")) {
            "linear rail"
        } else if has("bearing") || has("bearings") || family == Some("bearing") || infer {
            if has("flange") || has("flanged") { "flanged bearing" } else { "bearing" }
        } else {
            return Ok((Self::default(), terms(text)?));
        };
        let mut intent = Self { role: Some(role), rating: None };
        let mut normalized = Vec::new();
        if infer && role == "bearing" && !has("bearing") && !has("bearings") {
            normalized.push("bearing".to_owned());
        }
        let mut i = 0;
        while i < words.len() {
            let w = words[i].as_str();
            let next = words.get(i + 1).map(String::as_str);
            if let Some(rating) = w.strip_prefix("rating=").filter(|s| !s.is_empty()) {
                intent.rating = Some(rating.to_owned());
            } else if w == "rated" {
                intent.rating.get_or_insert("*".to_owned());
            } else if let Some((n, len)) = measurement(&words, i)
                && let Some(field) = words.get(i + len).and_then(|w| dimension(w))
            {
                normalized.push(format!("{field}={n}"));
                i += len;
            } else if let Some(field) = dimension(w)
                && let Some((n, len)) = measurement(&words, i + 1)
            {
                normalized.push(format!("{field}={n}"));
                i += len;
            } else if let Some(n) = w.strip_suffix('t').or_else(|| w.strip_suffix("-tooth")).or_else(|| matches!(next, Some("tooth" | "teeth" | "t")).then_some(w))
                && let Ok(teeth) = n.parse::<u32>()
            {
                let field = if role.starts_with("servo") { "spline-teeth" } else { "teeth" };
                normalized.push(format!("{field}={teeth}"));
                i += usize::from(n == w);
            } else if w == "flange" && role == "flanged bearing" {
                normalized.push("flanged".to_owned());
            } else if (i > 0 && number(&words[i - 1]).is_some()) || !(matches!(w, "for" | "in" | "a" | "an" | "with" | "the") || infer && w == "support") {
                normalized.push(text[i].clone());
            }
            i += 1;
        }
        Ok((intent, terms(&normalized)?))
    }

    // A ServoBlock mentioning a hub shaft and a carriage mentioning a rail
    // are different products. Require the requested noun in the product title.
    pub fn accepts(&self, part: &Part) -> bool {
        let noun = match self.role {
            Some("servo hub") => "hub",
            Some("servo horn") => "horn",
            Some("linear rail") => "rail",
            _ => return true,
        };
        part.data.said(crate::record::LEAD).any(|word| word == noun)
    }

    pub fn describe(&self, terms: &[Term]) -> Option<J> {
        let role = self.role?;
        let hard: Vec<_> = terms
            .iter()
            .filter_map(|t| {
                let Kind::Field(k, lo, hi) = &t.kind else { return None };
                let unit = match k.as_str() {
                    "teeth" | "spline-teeth" => "count",
                    "bore" | "outer-diameter" | "width" | "length" => "mm",
                    _ => "record",
                };
                Some(json!({"field": k, "min": lo, "max": hi, "unit":unit}))
            })
            .collect();
        Some(json!({"role": role, "constraints":hard, "rating":self.rating}))
    }

    pub fn constrained(&self, terms: &[Term]) -> bool {
        self.role.is_some() && terms.iter().any(|t| matches!(t.kind, Kind::Field(..)))
    }
}

/// Only relax one field, never another word or an unknown/ambiguous value.
/// Count distinct candidates per value, with one example to inspect.
pub(crate) fn alternatives(hits: &[(Hit, &Part)], terms: &[Term], counted: usize, limit: usize) -> J {
    let mut by_field = BTreeMap::new();
    for (hit, part) in hits {
        if hit.count + 1 != counted || !hit.ambiguous.is_empty() {
            continue;
        }
        let Some((i, term)) = terms.iter().enumerate().find(|(i, t)| t.counted() && !hit.matched[*i]) else { continue };
        let Kind::Field(k, lo, hi) = &term.kind else { continue };
        let Ok(Some(key)) = field_key(part, k) else { continue };
        if part.data.range(key).is_some() {
            continue;
        }
        let mut values = part.data.fields().filter(|f| f.0 == key);
        let Some((_, v, _)) = values.next() else { continue };
        if values.any(|f| f.1 != v) {
            continue;
        }
        by_field.entry(i).or_insert_with(Vec::new).push(((lo - v).max(v - hi), v, part));
    }
    let mut alternatives = Vec::new();
    for (i, mut choices) in by_field {
        let Kind::Field(k, ..) = &terms[i].kind else { continue };
        choices.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.product_rank.cmp(&b.2.product_rank)).then(a.2.rel.cmp(&b.2.rel)));
        for group in choices.chunk_by(|a, b| a.1 == b.1).take(limit.min(3)) {
            let (_, value, p) = group[0];
            alternatives
                .push(json!({"missed":terms[i].said, "field":k, "value":value, "replace_with": format!("{k}={value}"), "matches":group.len(), "import":format!("parts/{}",p.rel)}));
        }
    }
    J::Array(alternatives)
}

pub(crate) fn supports(rated: Option<&J>, requested: &str) -> bool {
    rated
        .and_then(J::as_object)
        .is_some_and(|bodies| bodies.values().any(|b| b["ratings"].as_array().is_some_and(|rules| rules.iter().any(|r| requested == "*" || r == requested))))
}
