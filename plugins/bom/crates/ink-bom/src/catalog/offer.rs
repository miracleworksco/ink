//! Supplier offer parsing: each of the catalog's price spellings, read for what it states.

mod length;
mod listing;
mod price;

use super::{Offer, PriceTier, UNMATCHED_VENDOR, canonical_vendor};
use crate::types::stock::{ambiguous_comma, plain_number};
use crate::types::{ObservedPrice, PriceBasis};
pub(super) use ink_bom_schema::round_money;
pub use length::LengthPrice;
use length::parse_length_price;
use listing::parse_listing_table;
#[cfg(test)]
pub(super) use price::{Verbatim, parse_verbatim};
use price::{parse_price_observation, parse_price_value, parse_record_observation, parse_supplier_observed};
use serde_json::{Map, Value};

pub(super) fn text(o: &Map<String, Value>, k: &str) -> Option<String> {
    o.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

pub(super) fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        Value::String(s) => parse_amount(s),
        _ => None,
    }
}

pub(super) fn count(v: Option<&Value>) -> Option<usize> {
    let x = number(v?)?;
    (x >= 1.0 && x.fract() == 0.0).then_some(x as usize)
}

/// How far under its nominal a length can come, from a `length-tolerance-mm`: `4` is ± 4 mm, and
/// `[-2, 5]` is its lower and upper deviation. Only numbers are read: text may be in any unit.
pub(super) fn length_minus_mm(v: &Value) -> Option<f64> {
    match v.as_array().map(Vec::as_slice) {
        Some([lo, hi]) => lo.as_f64().zip(hi.as_f64()).filter(|(lo, hi)| lo <= hi).map(|(lo, _)| (-lo).max(0.0)),
        _ => v.as_f64().filter(|t| *t >= 0.0),
    }
}

/// A plain decimal amount, optionally prefixed by `$` and with thousands commas (`"$1,234.50"`).
fn parse_amount(s: &str) -> Option<f64> {
    plain_number(s.trim().trim_start_matches(['$', '€', '£']).trim()).filter(|x| *x > 0.0)
}

/// The first `$`-prefixed amount in `s`.
fn dollar_amount(s: &str) -> Option<f64> {
    let at = s.find('$')?;
    let digits: String = s[at + 1..].chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',').collect();
    parse_amount(digits.trim_end_matches(['.', ',']))
}

/// The first unsigned integer in `s` after `after` (e.g. `"per pack of 25"` with `after = "of"`).
fn int_after(s: &str, after: &str) -> Option<usize> {
    let lower = s.to_ascii_lowercase();
    let at = lower.find(after)? + after.len();
    let digits: String = lower[at..].trim_start().chars().take_while(|c| c.is_ascii_digit() || *c == ',').filter(|c| *c != ',').collect();
    digits.parse().ok().filter(|n| *n >= 1)
}

fn leading_int(s: &str) -> Option<usize> {
    let digits: String = s.trim().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

pub(super) fn material_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_owned()).filter(|s| !s.is_empty()),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().filter_map(material_text).collect();
            (!parts.is_empty()).then(|| parts.join(", "))
        }
        Value::Object(o) => {
            if let Some(d) = o.get("description").and_then(material_text) {
                return Some(d);
            }
            if let Some(d) = o.get("name").and_then(material_text) {
                return Some(d);
            }
            let mut parts: Vec<String> = o.iter().filter_map(|(k, v)| Some(format!("{k}: {}", v.as_str()?.trim()))).collect();
            parts.sort();
            (!parts.is_empty()).then(|| parts.join("; "))
        }
        _ => None,
    }
}
/// Storefronts that sell only in US dollars, so a bare amount they list is a USD amount.
fn usd_only_storefront(vendor: &str) -> bool {
    matches!(vendor, "McMaster-Carr")
}

fn observed(o: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| o.get(*k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned))
}

/// Price for `amount` on `basis` given the offer's pack size; `each` amounts on packed offers are
/// still sold in whole packs, so the pack price is the each price times the pack size.
pub(super) fn priced(currency: &str, amount: f64, stated: StatedBasis, pack_qty: Option<usize>, observed_at: Option<String>, note: Option<String>) -> ObservedPrice {
    let pack = pack_qty.filter(|&n| n > 1);
    let (basis, unit_price, pack_price) = match (stated, pack) {
        (StatedBasis::Each, None) => (PriceBasis::Each, Some(amount), None),
        (StatedBasis::Each, Some(n)) => (PriceBasis::Pack, Some(amount), Some(round_money(amount * n as f64))),
        (StatedBasis::Pack, Some(n)) => (PriceBasis::Pack, Some(amount / n as f64), Some(amount)),
        (StatedBasis::Pack, None) => (PriceBasis::Each, Some(amount), None),
        (StatedBasis::PackUnknownSize, _) => (PriceBasis::Pack, None, Some(amount)),
        (StatedBasis::PerLink, _) => (PriceBasis::PerLink, Some(amount), None),
        (StatedBasis::PerLb, _) => (PriceBasis::PerLb, Some(amount), None),
    };
    ObservedPrice { currency: crate::types::normalize_currency(currency), basis, unit_price, pack_price, pack_qty: pack, observed_at, note }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum StatedBasis {
    Each,
    /// A pack price; with no pack size (or size 1) it is an each price.
    Pack,
    /// A pack price whose pack size the record does not state.
    PackUnknownSize,
    PerLink,
    PerLb,
}

/// Each / pack basis from a unit word in a listing (`"Each"`, `"1–24 each"`, `"Per Pack"`).
fn basis_word(s: &str) -> Option<StatedBasis> {
    let l = s.to_ascii_lowercase();
    if l.contains("pack") || l.contains("package") || l.contains("pkg") {
        Some(StatedBasis::Pack)
    } else if l.contains("each") || l.contains("piece") || l.trim() == "ea" || l.trim() == "1" {
        Some(StatedBasis::Each)
    } else {
        None
    }
}

/// Record-level pricing & listing context attached to a single-supplier or direct-storefront offer.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RecordPricing<'a> {
    pub(super) price: Option<&'a Value>,
    pub(super) obs: Option<&'a Map<String, Value>>,
    pub(super) pob: Option<&'a Map<String, Value>>,
    pub(super) listing: Option<&'a Map<String, Value>>,
    pub(super) url: Option<&'a str>,
    /// The pack size the record states, for offers that state none.
    pub(super) pack_qty: Option<usize>,
}

/// Parse one `suppliers[]` entry (or synthesized direct-storefront offer) with optional record-level pricing.
pub(super) fn parse_offer(s: &Map<String, Value>, record: &RecordPricing<'_>) -> Offer {
    let vendor = text(s, "supplier").map_or_else(|| UNMATCHED_VENDOR.to_owned(), |v| canonical_vendor(&v));
    let raw_sku = text(s, "number").or_else(|| text(s, "sku"));
    let listing_sku = record.listing.and_then(|l| text(l, "ordering-sku").or_else(|| text(l, "listed-sku")));
    let mut sku = raw_sku.clone();
    let mut notes: Vec<String> = Vec::new();
    let mut price_notes: Vec<String> = Vec::new();
    let explicit_pack_qty = pack_size(s).or_else(|| count(s.get("purchase-quantity")));
    let mut pack_qty = explicit_pack_qty;
    if pack_qty.is_none()
        && let Some(n) = count(s.get("quantity"))
        && s.get("unit").and_then(Value::as_str).is_some_and(|u| matches!(u.trim().to_ascii_lowercase().as_str(), "pair" | "pack" | "set" | "pk" | "package"))
    {
        pack_qty = Some(n);
    }
    pack_qty = pack_qty.or(record.pack_qty);
    let min_qty = count(s.get("minimum-quantity"));
    let min_packs = first_count(s, &["minimum-packs", "minimum_packs"]).filter(|&m| m > 1);
    let quote_only = s.get("offer-type").and_then(Value::as_str).is_some_and(|t| t.contains("quote"));
    let date_keys = ["observed", "price-observed", "retrieved", "price-date", "retrieved_at", "date-seen", "as_of_utc", "seen"];
    let date = observed(s, &date_keys);
    let usd_store = usd_only_storefront(&vendor);
    let s_currency = text(s, "currency");
    let mut price: Option<ObservedPrice> = None;
    let mut tiers: Vec<PriceTier> = Vec::new();

    // 1. Supplier `price`: number, currency-tagged string, or structured object.
    if let Some(pv) = s.get("price") {
        parse_price_value(pv, s_currency.as_deref(), usd_store, date.as_deref(), &mut pack_qty, &mut tiers, &mut price, &mut price_notes);
    }
    // 2. Flat currency-suffixed keys.
    let flat: [(&str, &str, StatedBasis); 6] = [
        ("price-usd", "USD", StatedBasis::Pack),
        ("each-usd", "USD", StatedBasis::Each),
        ("price-per-pack-usd", "USD", StatedBasis::Pack),
        ("pack-price-usd", "USD", StatedBasis::Pack),
        ("price-eur", "EUR", StatedBasis::Pack),
        ("price-cad", "CAD", StatedBasis::Pack),
    ];
    if price.is_none() {
        for (k, cur, b) in flat {
            if let Some(amount) = s.get(k).and_then(number) {
                let b = if matches!(k, "price-per-pack-usd" | "pack-price-usd") && pack_qty.is_none() { StatedBasis::PackUnknownSize } else { b };
                let mut note = text(s, "note");
                if s.get("price-includes-vat").and_then(Value::as_bool) == Some(true) {
                    note = Some(note.map_or_else(|| "price includes VAT".to_owned(), |n| format!("{n}; price includes VAT")));
                }
                price = Some(priced(cur, amount, b, pack_qty, date.clone(), note));
                break;
            }
        }
    }
    // 3. Supplier-level `price-observed` / `price_observed` object.
    if price.is_none()
        && let Some(Value::Object(po)) = s.get("price-observed").or_else(|| s.get("price_observed"))
    {
        parse_supplier_observed(po, usd_store, date.as_deref(), &mut pack_qty, &mut price, &mut notes, &mut price_notes);
    }
    // 4. Supplier-level `price-observation` / `price_observation` object.
    if price.is_none()
        && let Some(Value::Object(po)) = s.get("price-observation").or_else(|| s.get("price_observation"))
    {
        if let Some(a) = text(po, "availability") {
            notes.push(format!("availability when observed: {a}"));
        }
        parse_price_observation(po, usd_store, date.as_deref(), &mut pack_qty, &mut tiers, &mut price, &mut price_notes);
    }
    // 5. Record-level `price` (single-supplier or direct-storefront records).
    if price.is_none()
        && let Some(pv) = record.price
    {
        parse_price_value(pv, s_currency.as_deref(), usd_store, date.as_deref(), &mut pack_qty, &mut tiers, &mut price, &mut price_notes);
    }
    // 6. Record-level `price-observed` / `price_observed`.
    if price.is_none()
        && let Some(po) = record.obs
    {
        match parse_record_observation(po, &vendor, pack_qty) {
            Ok((p, pq)) => {
                pack_qty = pq.or(pack_qty);
                price = Some(p);
            }
            Err(why) => price_notes.push(why),
        }
    }
    // 7. Record-level `price-observation` / `price_observation`.
    if price.is_none()
        && let Some(po) = record.pob
    {
        parse_price_observation(po, usd_store, date.as_deref(), &mut pack_qty, &mut tiers, &mut price, &mut price_notes);
    }
    // 8. Record-level `listing` object (`{price: "USD $5.50", seen, pack-quantity, ordering-sku, url}`).
    if price.is_none()
        && let Some(lst) = record.listing
        && let Some(pv) = lst.get("price").filter(|v| !v.is_null())
    {
        let mut lst_pack = pack_size(lst).or(pack_qty);
        let seen = observed(lst, &["seen", "observed", "retrieved"]).or_else(|| date.clone());
        parse_price_value(pv, s_currency.as_deref(), usd_store, seen.as_deref(), &mut lst_pack, &mut tiers, &mut price, &mut price_notes);
        if price.is_some() {
            pack_qty = lst_pack.or(pack_qty);
            // If listing supplied a pack price with a pack ordering SKU extending the base SKU
            // (e.g. `REV-21-2003` -> `REV-21-2003-PK10`), adopt the exact ordering SKU.
            if let Some(lsku) = listing_sku.as_deref() {
                let extends_base = raw_sku.as_deref().is_some_and(|b| lsku.starts_with(b) && lsku.len() > b.len());
                if sku.is_none() || extends_base {
                    sku = Some(lsku.to_owned());
                }
            }
        }
    }
    // 9. Record-level tabular `listing` columns (McMaster-Carr family tables: `"Each"`,
    //    `"Each > 1-49"`, `"<Material> > Each"` picked by `"Offer column"`, `"Pkg."` + `"Pkg. Qty."`)
    //    or a listing-level `price-observed` with one `prices_text` per `quantity_breaks` entry.
    if price.is_none()
        && let Some(lst) = record.listing
        && lst.get("price").is_none_or(Value::is_null)
    {
        match parse_listing_table(lst, &vendor, usd_store, pack_qty, date.as_deref()) {
            Ok(Some(t)) => {
                pack_qty = t.pack_qty.or(pack_qty);
                price = Some(t.price);
                tiers = t.tiers;
            }
            Ok(None) => {}
            Err(why) => price_notes.push(why),
        }
    }
    if sku.is_none() {
        sku = listing_sku;
    }
    if price.is_none() {
        for n in price_notes {
            if !notes.contains(&n) {
                notes.push(n);
            }
        }
    }
    if quote_only {
        notes.push("request-for-quote offer".into());
    }
    if let Some(n) = min_qty {
        notes.push(format!("minimum order {n}"));
    }
    if let Some(m) = min_packs {
        notes.push(format!("minimum order {m} packs"));
    }
    if let Some(u) = s.get("unit").and_then(Value::as_str).map(str::trim).filter(|u| !u.is_empty())
        && let Some(n) = pack_qty.filter(|&n| n > 1)
    {
        let lower = u.to_ascii_lowercase();
        let container_unit = matches!(lower.as_str(), "pack" | "package" | "pkg" | "pk" | "box" | "bag" | "set");
        if explicit_pack_qty.is_some() && !container_unit {
            notes.push(format!("pack of {n} {}", pluralize_unit(u)));
        } else {
            notes.push(format!("sold per {u} of {n}"));
        }
    }
    let url = text(s, "url")
        .or_else(|| record.listing.and_then(|l| text(l, "url")))
        .or_else(|| record.url.map(str::to_owned))
        .or_else(|| sku.as_deref().and_then(|code| super::storefront::canonical_product_url(&vendor, code)));
    if let Some(p) = price.as_mut()
        && p.pack_qty.is_none()
    {
        p.pack_qty = pack_qty.filter(|&n| n > 1);
    }
    // A rate per length is a last resort: an amount stated any other way prices what is ordered.
    let length_price = text(s, "price-note").filter(|_| price.is_none() && pack_qty.is_none_or(|n| n == 1)).and_then(|note| parse_length_price(&note));
    let length_mm = s.get("length-mm").and_then(number).filter(|l| *l > 0.0);
    let length_minus_mm = s.get("length-tolerance-mm").and_then(length_minus_mm);
    let spec = ["material", "finish", "property-class", "grade"]
        .iter()
        .filter_map(|k| {
            let words = s.get(*k).and_then(material_text)?.split(|ch: char| !ch.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect::<Vec<_>>().join("-");
            (!words.is_empty()).then(|| format!("{k}={words}"))
        })
        .collect::<Vec<_>>()
        .join(";");
    Offer { vendor, sku, url, pack_qty, min_qty, min_packs, price, length_price, tiers, notes, quote_only, length_mm, length_minus_mm, spec, ended: None }
}

fn pluralize_unit(unit: &str) -> String {
    let lower = unit.to_ascii_lowercase();
    if lower.ends_with('s') {
        unit.to_owned()
    } else if lower.ends_with('x') || lower.ends_with("ch") || lower.ends_with("sh") {
        format!("{unit}es")
    } else {
        format!("{unit}s")
    }
}

/// The first of `keys` holding a whole count of at least one.
fn first_count(o: &Map<String, Value>, keys: &[&str]) -> Option<usize> {
    keys.iter().find_map(|k| count(o.get(*k)))
}

/// A key with a column prefix belongs to a multi-product shop table. Only
/// parse_listing_table can choose the right product in that case.
pub(super) fn pack_size(o: &Map<String, Value>) -> Option<usize> {
    first_count(o, &["pack-quantity", "pack_quantity", "package-quantity", "package_quantity", "pack-size", "pieces-per-pack", "Pkg. Qty."])
}

/// A price range (`5.40–9.20`, `family range`), never one exact price.
fn is_range(s: &str) -> bool {
    s.contains('–') || s.contains('—') || s.to_ascii_lowercase().contains("range")
}

/// Resolve an explicit `StatedBasis` when the record states `Pack` with or without a known pack quantity.
fn resolve_explicit_basis(basis: StatedBasis, pq: Option<usize>) -> StatedBasis {
    match basis {
        StatedBasis::Pack if pq.is_none() => StatedBasis::PackUnknownSize,
        other => other,
    }
}
