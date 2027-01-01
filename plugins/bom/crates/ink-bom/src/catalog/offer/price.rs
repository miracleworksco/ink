//! The catalog's price spellings: `price` values, observed prices, tiered observations, and verbatim listing text.

use super::{
    StatedBasis, basis_word, count, dollar_amount, int_after, is_range, leading_int, number, observed, pack_size, parse_amount, plain_number, priced, resolve_explicit_basis, text,
    usd_only_storefront,
};
use crate::catalog::PriceTier;
use crate::types::{ObservedPrice, PriceBasis};
use serde_json::{Map, Value};

/// Parse a `price` value (object, bare number, or strict single-SKU currency string like `"USD $5.50"`).
#[allow(clippy::too_many_arguments)]
pub(super) fn parse_price_value(
    pv: &Value,
    fallback_currency: Option<&str>,
    usd_store: bool,
    fallback_date: Option<&str>,
    pack_qty: &mut Option<usize>,
    tiers: &mut Vec<PriceTier>,
    price: &mut Option<ObservedPrice>,
    notes: &mut Vec<String>,
) {
    match pv {
        Value::Object(p) => {
            let pq = pack_size(p).or(*pack_qty);
            let currency = text(p, "currency")
                .or_else(|| (p.contains_key("amount-usd") || p.contains_key("amount_usd")).then(|| "USD".to_owned()))
                .or_else(|| fallback_currency.map(str::to_owned))
                .or_else(|| usd_store.then(|| "USD".to_owned()));
            let at = observed(p, &["observed", "retrieved", "date-seen", "as_of_utc", "seen", "date"]).or_else(|| fallback_date.map(str::to_owned));
            let note = text(p, "note");
            let explicit_sale_basis = p.get("sale_unit").or_else(|| p.get("sale-unit")).and_then(Value::as_str).and_then(basis_word);
            let stated: Option<(f64, StatedBasis, bool)> = [
                ("each", StatedBasis::Each, true),
                ("pack", StatedBasis::Pack, true),
                ("package-price", StatedBasis::Pack, true),
                ("package_price", StatedBasis::Pack, true),
                ("each-link", StatedBasis::PerLink, true),
                ("per-lb", StatedBasis::PerLb, true),
            ]
            .into_iter()
            .find_map(|(k, b, explicit)| Some((p.get(k).and_then(number)?, b, explicit)))
            .or_else(|| {
                let amt = p.get("amount-usd").or_else(|| p.get("amount_usd")).or_else(|| p.get("amount")).and_then(number)?;
                let (b, explicit) = match explicit_sale_basis {
                    Some(sb) => (sb, true),
                    None => (StatedBasis::Pack, false),
                };
                Some((amt, b, explicit))
            });
            if let Some(Value::Array(ts)) = p.get("tiers") {
                let mut uses_unit_price_key = false;
                let mut parsed_tiers: Vec<PriceTier> = ts
                    .iter()
                    .filter_map(|t| {
                        let q = t
                            .get("quantity_min")
                            .or_else(|| t.get("quantity-min"))
                            .or_else(|| t.get("quantity"))
                            .and_then(|q| q.as_u64().map(|n| n as usize).or_else(|| q.as_str().and_then(leading_int)))?;
                        let up = if let Some(u) = t.get("unit_price").or_else(|| t.get("unit-price")).and_then(number) {
                            uses_unit_price_key = true;
                            u
                        } else {
                            t.get("price").and_then(number)?
                        };
                        Some(PriceTier { min_qty: q.max(1), max_qty: count(t.get("quantity_max")), unit_price: up })
                    })
                    .collect();
                parsed_tiers.sort_by_key(|t| t.min_qty);
                if !parsed_tiers.is_empty() && stated.is_none() {
                    let raw_basis = explicit_sale_basis.unwrap_or_else(|| if !uses_unit_price_key && pq.is_some_and(|n| n > 1) { StatedBasis::Pack } else { StatedBasis::Each });
                    let basis = if explicit_sale_basis.is_some() { resolve_explicit_basis(raw_basis, pq) } else { raw_basis };
                    if let Some(c) = currency {
                        *pack_qty = pq.or(*pack_qty);
                        let first = parsed_tiers[0].unit_price;
                        *price = Some(priced(&c, first, basis, *pack_qty, at, note));
                        if matches!(price.as_ref().map(|x| x.basis), Some(PriceBasis::Each)) {
                            *tiers = parsed_tiers;
                        }
                    } else {
                        notes.push(format!("observed tiered price {} has no currency", parsed_tiers[0].unit_price));
                    }
                    return;
                }
            }
            match (currency, stated) {
                (Some(c), Some((amount, b, explicit))) => {
                    let final_b = if explicit { resolve_explicit_basis(b, pq) } else { b };
                    *pack_qty = pq.or(*pack_qty);
                    *price = Some(priced(&c, amount, final_b, *pack_qty, at, note));
                }
                (None, Some((amount, _, _))) => notes.push(format!("observed price {amount} has no currency")),
                _ => {}
            }
        }
        Value::Number(_) => {
            if let Some(amount) = number(pv) {
                match fallback_currency.map(str::to_owned).or_else(|| usd_store.then(|| "USD".to_owned())) {
                    // A bare price on a packed offer is the pack's price (VEX, Nordson, Tequipment listings).
                    Some(c) => *price = Some(priced(&c, amount, StatedBasis::Pack, *pack_qty, fallback_date.map(str::to_owned), None)),
                    None => notes.push(format!("observed price {amount} has no currency")),
                }
            }
        }
        Value::String(raw) => match parse_currency_price_text(raw, fallback_currency, usd_store) {
            Ok((cur, amount)) => {
                *price = Some(priced(&cur, amount, StatedBasis::Pack, *pack_qty, fallback_date.map(str::to_owned), None));
            }
            Err(Some(why)) => notes.push(why),
            Err(None) => {}
        },
        _ => {}
    }
}

/// Strictly parse an exact single-SKU price string: `<optional currency/symbol> <amount> <optional currency>`.
/// Accepts `"USD $5.50"`, `"USD 17.99"`, `"USD 75"`, `"$11.00"`, `"C$10.00"`, `"EUR 69.00"`, `"17.99 USD"`.
/// Rejects ranges (`"$5.40-$9.20"`, `"USD 5.40 - 9.20"`, `"USD 5.40–9.20 family range"`, `"$5 to $9"`),
/// kit/multi-unit prose (`"USD $58.50 (the kit of six)"`, `"10-pack $20.00"`, `"2 for $5.00"`),
/// and approximations (`"from $5.00"`, `"~$5.00"`, `"$5.00+"`).
pub(super) fn parse_currency_price_text(raw: &str, fallback_currency: Option<&str>, usd_store: bool) -> Result<(String, f64), Option<String>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(None);
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("range") || trimmed.contains('–') || trimmed.contains('—') || trimmed.contains('~') || trimmed.contains('-') {
        return Err(Some(format!("non-exact price {trimmed:?} not used as a single-SKU price")));
    }

    let mut currency: Option<String> = None;
    let mut amount: Option<f64> = None;

    for tok in trimmed.split_whitespace() {
        let up = tok.to_ascii_uppercase();
        if matches!(up.as_str(), "USD" | "EUR" | "CAD" | "AUD" | "GBP" | "INR" | "JPY") {
            if currency.as_deref().is_some_and(|c| c != up) {
                return Err(Some(format!("ambiguous currency in price {trimmed:?}")));
            }
            currency = Some(up);
            continue;
        }
        let (sym_cur, num_part) = if let Some(rest) = tok.strip_prefix("US$").or_else(|| tok.strip_prefix("us$")) {
            (Some("USD"), rest)
        } else if let Some(rest) = tok.strip_prefix("CA$").or_else(|| tok.strip_prefix("C$")).or_else(|| tok.strip_prefix("ca$")).or_else(|| tok.strip_prefix("c$")) {
            (Some("CAD"), rest)
        } else if let Some(rest) = tok.strip_prefix("AU$").or_else(|| tok.strip_prefix("A$")).or_else(|| tok.strip_prefix("au$")).or_else(|| tok.strip_prefix("a$")) {
            (Some("AUD"), rest)
        } else if let Some(rest) = tok.strip_prefix('$') {
            (Some(fallback_currency.unwrap_or("USD")), rest)
        } else if let Some(rest) = tok.strip_prefix('€') {
            (Some("EUR"), rest)
        } else if let Some(rest) = tok.strip_prefix('£') {
            (Some("GBP"), rest)
        } else {
            (None, tok)
        };
        if let Some(sc) = sym_cur {
            if currency.is_none() {
                currency = Some(sc.to_owned());
            } else if currency.as_deref() != Some(sc) {
                return Err(Some(format!("conflicting currency in price {trimmed:?}")));
            }
        }
        if num_part.is_empty() {
            if sym_cur.is_some() {
                continue;
            }
            return Err(Some(format!("unrecognized price text {trimmed:?}")));
        }
        if let Some(v) = plain_number(num_part).filter(|v| *v > 0.0) {
            if amount.is_some() {
                return Err(Some(format!("multiple numbers in price {trimmed:?}")));
            }
            amount = Some(v);
            continue;
        }
        return Err(Some(format!("non-exact price {trimmed:?} not used as a single-SKU price")));
    }

    let Some(val) = amount else {
        return Err(None);
    };
    let final_cur = currency.or_else(|| fallback_currency.map(str::to_owned)).or_else(|| usd_store.then(|| "USD".to_owned()));
    match final_cur {
        Some(c) => Ok((c, val)),
        None => Err(Some(format!("observed price {trimmed:?} has no currency"))),
    }
}

pub(super) fn parse_supplier_observed(
    po: &Map<String, Value>,
    usd_store: bool,
    fallback_date: Option<&str>,
    pack_qty: &mut Option<usize>,
    price: &mut Option<ObservedPrice>,
    notes: &mut Vec<String>,
    price_notes: &mut Vec<String>,
) {
    let pq = pack_size(po).or(*pack_qty);
    let at = observed(po, &["retrieved", "observed", "date", "seen"]).or_else(|| fallback_date.map(str::to_owned));
    if let Some(a) = text(po, "availability") {
        notes.push(format!("availability when observed: {a}"));
    }
    let currency = text(po, "currency")
        .or_else(|| po.values().filter_map(Value::as_str).any(|s| s.contains('$') || s.to_ascii_lowercase().contains("dollar")).then(|| "USD".to_owned()))
        .or_else(|| usd_store.then(|| "USD".to_owned()));
    if let Some(e) = po.get("each").and_then(number) {
        match currency {
            Some(c) => {
                *pack_qty = pq.or(*pack_qty);
                *price = Some(priced(&c, e, StatedBasis::Each, *pack_qty, at, text(po, "note")));
            }
            None => price_notes.push(format!("observed price {e} has no currency")),
        }
        return;
    }
    let amount = ["amount-text", "amount_text", "amount", "value", "text"].iter().find_map(|k| {
        po.get(*k).and_then(number).or_else(|| {
            let s = po.get(*k)?.as_str()?;
            if is_range(s) {
                return None;
            }
            dollar_amount(s)
        })
    });
    let explicit_basis = po.get("pack").or_else(|| po.get("unit")).and_then(Value::as_str).and_then(basis_word);
    let basis = match explicit_basis {
        Some(b) => resolve_explicit_basis(b, pq),
        None => StatedBasis::Pack,
    };
    match (amount, currency) {
        (Some(a), Some(c)) => {
            *pack_qty = pq.or(*pack_qty);
            *price = Some(priced(&c, a, basis, *pack_qty, at, text(po, "note")));
        }
        (Some(a), None) => price_notes.push(format!("observed price {a} has no currency")),
        _ => {}
    }
}

pub(super) fn parse_price_observation(
    po: &Map<String, Value>,
    usd_store: bool,
    fallback_date: Option<&str>,
    pack_qty: &mut Option<usize>,
    tiers: &mut Vec<PriceTier>,
    price: &mut Option<ObservedPrice>,
    price_notes: &mut Vec<String>,
) {
    let at = observed(po, &["retrieved_at", "retrieved", "observed"]).or_else(|| fallback_date.map(str::to_owned));
    let currency = text(po, "currency").or_else(|| usd_store.then(|| "USD".to_owned()));
    let qty_count = count(po.get("quantity"));
    let pq = pack_size(po).or(qty_count).or(*pack_qty);
    let explicit_basis = po.get("basis").and_then(Value::as_str).and_then(basis_word);
    let basis = explicit_basis.map(|b| resolve_explicit_basis(b, pq)).or_else(|| qty_count.map(|n| if n > 1 { StatedBasis::Pack } else { StatedBasis::Each }));
    if let Some(Value::Array(ts)) = po.get("tiers") {
        *tiers = ts
            .iter()
            .filter_map(|t| {
                let q = t.get("quantity").and_then(|q| q.as_u64().map(|n| n as usize).or_else(|| q.as_str().and_then(leading_int)))?;
                Some(PriceTier { min_qty: q.max(1), max_qty: count(t.get("quantity_max")), unit_price: t.get("price").and_then(number)? })
            })
            .collect();
        tiers.sort_by_key(|t| t.min_qty);
    }
    let amount = po
        .get("price")
        .and_then(number)
        .or_else(|| {
            let s = po.get("price_text")?.as_array()?.first()?.as_str()?;
            if is_range(s) {
                return None;
            }
            parse_amount(s).or_else(|| dollar_amount(s))
        })
        .or_else(|| tiers.first().map(|t| t.unit_price));
    let inferred_basis =
        basis.or_else(|| (po.contains_key("price") || po.contains_key("price_text")).then(|| pq.map(|n| if n > 1 { StatedBasis::Pack } else { StatedBasis::Each })).flatten());
    let mut obs_note: Option<String> = None;
    match (amount, currency, inferred_basis) {
        (Some(a), Some(c), Some(b)) => {
            *pack_qty = pq.or(*pack_qty);
            *price = Some(priced(&c, a, b, *pack_qty, at.clone(), text(po, "note")));
        }
        (Some(a), _, _) => obs_note = Some(format!("observed price {a} without a stated currency and basis")),
        _ => {}
    }
    if !matches!(price.as_ref().map(|p| p.basis), Some(PriceBasis::Each)) {
        tiers.clear();
    }
    if price.is_none()
        && let Some(Value::Array(lines)) = po.get("verbatim")
    {
        let lines: Vec<&str> = lines.iter().filter_map(Value::as_str).collect();
        match parse_verbatim(&lines) {
            Some(v) => {
                *pack_qty = v.pack_qty.or(*pack_qty);
                *price = Some(v.price(at));
                obs_note = None;
            }
            None if !lines.is_empty() => obs_note = Some(format!("listing text not parsed as a price: {}", lines.join(" | "))),
            None => {}
        }
    }
    if price.is_none()
        && let Some(n) = obs_note
    {
        price_notes.push(n);
    }
}

/// What a verbatim listing (`["$6.93 per pack of 25 /", "$0.28 per piece", "Pack of 25"]`) states.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Verbatim {
    pub(crate) pack_price: Option<f64>,
    pub(crate) each: Option<f64>,
    pub(crate) pack_qty: Option<usize>,
}

impl Verbatim {
    fn price(&self, at: Option<String>) -> ObservedPrice {
        let note = Some("parsed from listing text".to_owned());
        match (self.pack_price, self.pack_qty.filter(|&n| n > 1), self.each) {
            (Some(pp), Some(n), _) => priced("USD", pp, StatedBasis::Pack, Some(n), at, note),
            (None, Some(n), Some(e)) => {
                // Sold in packs, but only the rounded per-piece price is stated: no exact pack price.
                ObservedPrice { currency: "USD".into(), basis: PriceBasis::Pack, unit_price: Some(e), pack_price: None, pack_qty: Some(n), observed_at: at, note }
            }
            (Some(pp), None, _) => priced("USD", pp, StatedBasis::PackUnknownSize, None, at, note),
            (None, None, Some(e)) => priced("USD", e, StatedBasis::Each, None, at, note),
            (None, _, None) => unreachable!("a verbatim parse holds an amount"),
        }
    }
}

pub(crate) fn parse_verbatim(lines: &[&str]) -> Option<Verbatim> {
    let mut v = Verbatim { pack_price: None, each: None, pack_qty: None };
    for line in lines {
        let l = line.to_ascii_lowercase();
        let amount = dollar_amount(line);
        if let Some(a) = amount {
            if l.contains("per pack") || l.contains("/pack") || l.contains("per package") {
                v.pack_price = v.pack_price.or(Some(a));
                v.pack_qty = v.pack_qty.or_else(|| int_after(&l, "of"));
            } else if l.contains("per piece") || l.contains("each") || l.contains("/ea") || l.contains("per item") {
                v.each = v.each.or(Some(a));
            }
        } else if l.trim_start().starts_with("pack of") || l.trim_start().starts_with("package of") {
            v.pack_qty = v.pack_qty.or_else(|| int_after(&l, "of"));
        }
    }
    (v.pack_price.is_some() || v.each.is_some()).then_some(v)
}

/// A record-level `price-observed`: `{text: "$20.90", unit: "Each"}`, `{value, currency-symbol, unit}`,
/// `{amount-text, quantity-tier, currency-context}`, `{amount_text, currency_context, unit, pack_quantity}`,
/// `{prices_text: [..], pack, currency_note}`, `{text, unit, where}`, `{amount-text, date}`.
pub(super) fn parse_record_observation(po: &Map<String, Value>, vendor: &str, pack_qty: Option<usize>) -> Result<(ObservedPrice, Option<usize>), String> {
    let at = observed(po, &["observed-at-utc", "observed_at_utc", "retrieved_at", "retrieved", "observed", "seen", "date"]);
    let own_pack = pack_size(po).or(pack_qty);
    // Structured numeric `each` / `pack` inside `price_observed` (e.g. seal/5154T111.json).
    if let Some(e) = po.get("each").and_then(number) {
        let cur = text(po, "currency").or_else(|| usd_only_storefront(vendor).then(|| "USD".to_owned())).ok_or_else(|| format!("observed {e} without a stated currency"))?;
        return Ok((priced(&cur, e, StatedBasis::Each, own_pack, at, text(po, "note")), own_pack));
    }
    if let Some(pk) = po.get("pack").filter(|v| v.is_number()).and_then(number) {
        let cur = text(po, "currency").or_else(|| usd_only_storefront(vendor).then(|| "USD".to_owned())).ok_or_else(|| format!("observed {pk} without a stated currency"))?;
        let basis = resolve_explicit_basis(StatedBasis::Pack, own_pack);
        return Ok((priced(&cur, pk, basis, own_pack, at, text(po, "note")), own_pack));
    }
    let first_text = |k: &str| po.get(k).and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.as_array()?.first()?.as_str().map(str::to_owned)));
    let raw =
        ["amount-text", "amount_text", "text", "prices_text", "value"].iter().find_map(|k| first_text(k).or_else(|| po.get(*k).filter(|v| v.is_number()).map(|v| v.to_string())));
    let Some(raw) = raw else { return Err("record price observation holds no amount".into()) };
    if is_range(&raw) {
        return Err(format!("record price observation {raw:?} is a range, not an exact price"));
    }
    let Some(amount) = parse_amount(&raw).or_else(|| dollar_amount(&raw)) else { return Err(format!("record price observation {raw:?} is not an amount")) };
    let explicit_cur = text(po, "currency");
    let says_dollar = raw.contains('$') || po.values().filter_map(Value::as_str).any(|s| s.contains('$') || s.to_ascii_lowercase().contains("dollar"));
    let currency =
        explicit_cur.or_else(|| (says_dollar || usd_only_storefront(vendor)).then(|| "USD".to_owned())).ok_or_else(|| format!("observed {amount} without a stated currency"))?;
    let basis_text = ["unit", "quantity-tier", "pack"].iter().find_map(|k| first_text(k));
    let basis = match basis_text.as_deref().map(basis_word) {
        Some(Some(b)) => resolve_explicit_basis(b, own_pack),
        Some(None) => return Err(format!("observed ${amount} per {:?}, a unit this BOM does not price", basis_text.unwrap_or_default())),
        // No unit stated: only an offer recorded as single units is unambiguous.
        None if own_pack == Some(1) => StatedBasis::Each,
        None => return Err(format!("observed ${amount:.2} but the record states neither each nor pack")),
    };
    let tier_note = po.get("quantity-tier").and_then(Value::as_str).filter(|t| leading_int(t).is_some_and(|n| n > 1)).map(|t| format!("tier {t}"));
    Ok((priced(&currency, amount, basis, own_pack, at, tier_note), own_pack))
}
