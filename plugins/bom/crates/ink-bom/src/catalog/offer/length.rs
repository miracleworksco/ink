//! Prices per length of cut-to-length stock (`"USD 0.49 per 100 mm on 2026-12-22; sold in 100 mm steps"`).

use super::price::parse_currency_price_text;
use super::{StatedBasis, ambiguous_comma, parse_amount, priced};
use crate::types::ObservedPrice;

/// What one step of a cut-to-length offer costs. The supplier sells whole steps only.
#[derive(Clone, Debug, PartialEq)]
pub struct LengthPrice {
    pub step_mm: f64,
    /// The price of one step, as an each price.
    pub price: ObservedPrice,
    /// The rate as the supplier states it (`USD 0.49 per 100 mm`).
    pub stated: String,
}

/// `100 mm`, `1 m`, `foot`: a length in mm. `None` for any other unit, or a count that may read two ways.
fn length_mm(text: &str) -> Option<f64> {
    let text = text.trim();
    let digits = text.find(|c: char| !matches!(c, '0'..='9' | '.' | ','))?;
    let (count, unit) = text.split_at(digits);
    if ambiguous_comma(count) {
        return None;
    }
    let unit_mm = match unit.trim().to_ascii_lowercase().as_str() {
        "mm" | "millimeter" | "millimeters" | "millimetre" | "millimetres" => 1.0,
        "cm" | "centimeter" | "centimeters" | "centimetre" | "centimetres" => 10.0,
        "m" | "meter" | "meters" | "metre" | "metres" => 1000.0,
        "in" | "inch" | "inches" => 25.4,
        "ft" | "foot" | "feet" => 304.8,
        "yd" | "yard" | "yards" => 914.4,
        _ => return None,
    };
    let count = if count.is_empty() { 1.0 } else { parse_amount(count)? };
    Some(count * unit_mm)
}

fn is_date(s: &str) -> bool {
    s.len() == 10 && s.bytes().enumerate().all(|(i, b)| if matches!(i, 4 | 7) { b == b'-' } else { b.is_ascii_digit() })
}

/// `CURRENCY AMOUNT per LENGTH[ on DATE]`, then any of `sold in LENGTH steps` and `supplied as one
/// piece`. The note is prose, so every clause must be understood: one that is not (a minimum, a
/// cutting fee) can change the cost, and leaves the offer unpriced. So does a number that may read
/// two ways (`0,49`, `1,000`), or a second step that is not the first. With no step stated, the length
/// the price is for is the least sold.
pub(super) fn parse_length_price(note: &str) -> Option<LengthPrice> {
    let mut clauses = note.split(';').flat_map(|c| c.split(" and ")).map(str::trim);
    let head = clauses.next()?;
    let (stated, date) = match head.split_once(" on ") {
        Some((rate, date)) => (rate.trim(), Some(date.trim()).filter(|d| is_date(d))?),
        None => (head, ""),
    };
    let (money, per) = stated.split_once(" per ")?;
    if ambiguous_comma(money) {
        return None;
    }
    let (currency, rate) = parse_currency_price_text(money, None, false).ok()?;
    let per_mm = length_mm(per)?;
    let mut stated_step: Option<f64> = None;
    let mut one_piece = false;
    for clause in clauses {
        if clause == "supplied as one piece" {
            one_piece = true;
        } else {
            let step = clause.strip_prefix("sold in ")?;
            let mm = length_mm(step.strip_suffix(" steps").or_else(|| step.strip_suffix(" increments"))?)?;
            if stated_step.is_some_and(|first| (first - mm).abs() > 1e-9 * mm) {
                return None;
            }
            stated_step = Some(mm);
        }
    }
    let step_mm = stated_step.unwrap_or(per_mm);
    // Scaling a decimal rate leaves binary dust (4.9 per m is 0.49000000000000005 per 100 mm).
    let each = if step_mm == per_mm { rate } else { (rate * step_mm / per_mm * 1e9).round() / 1e9 };
    let supplied = if one_piece { "supplied as one piece" } else { "confirm each cut is supplied as one piece" };
    let observed_at = Some(date.to_owned()).filter(|d| !d.is_empty());
    let price = priced(&currency, each, StatedBasis::Each, None, observed_at, Some(format!("priced per {} mm step, {supplied}", crate::catalog::stock::fmt_size(step_mm))));
    (each > 0.0).then(|| LengthPrice { step_mm, price, stated: stated.to_owned() })
}
