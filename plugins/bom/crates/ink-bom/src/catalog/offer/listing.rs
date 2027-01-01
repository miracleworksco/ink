//! Storefront family-table `listing` prices (McMaster-Carr columns, listing-level observations).

use super::price::parse_record_observation;
use super::{StatedBasis, count, leading_int, number, parse_amount, priced, resolve_explicit_basis, text};
use crate::catalog::PriceTier;
use crate::types::{ObservedPrice, PriceBasis};
use serde_json::{Map, Value};

/// A price read from a record's tabular `listing`.
#[derive(Debug)]
pub(super) struct ListedPrice {
    pub(super) price: ObservedPrice,
    pub(super) tiers: Vec<PriceTier>,
    pub(super) pack_qty: Option<usize>,
}

/// One priced column of a storefront family table, after its optional `"<group> > "` prefix.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ListingCol<'a> {
    Each,
    /// `"Each > 1-49"`: an each price from the tier's lowest quantity.
    Tier(&'a str),
    /// `"Pkg."` / `"Pkg. Price"`: the price of one package.
    Pack,
    /// `"Pkg. Qty."`: the package size.
    PackQty,
    /// Some other `Each…` column (`"Each [column 354]"`): a price this table does not label.
    Unlabeled,
}

fn listing_col(k: &str) -> Option<ListingCol<'_>> {
    match k {
        "Each" => Some(ListingCol::Each),
        "Pkg." | "Pkg. Price" => Some(ListingCol::Pack),
        "Pkg. Qty." => Some(ListingCol::PackQty),
        _ => match k.strip_prefix("Each > ") {
            Some(tier) => Some(ListingCol::Tier(tier)),
            None if k.starts_with("Each ") || k.starts_with("Each[") => Some(ListingCol::Unlabeled),
            None => None,
        },
    }
}

/// `(group, column)` for a listing key: `""` for unprefixed columns, else the leading group
/// (`"304 Stainless Steel > Each"` -> `("304 Stainless Steel", Each)`).
fn split_listing_key(k: &str) -> Option<(&str, ListingCol<'_>)> {
    if let Some(c) = listing_col(k) {
        return Some(("", c));
    }
    let (group, rest) = k.split_once(" > ")?;
    listing_col(rest).map(|c| (group, c))
}

/// One table cell as a dollar amount: `"$5.42"` (stated dollars) or `"7.91"` (dollars only on a
/// USD-only storefront). Anything else is not a price this BOM reads.
fn listing_cell(v: &Value, usd_store: bool) -> Result<f64, String> {
    let (amount, dollars) = match v {
        Value::Number(_) => (number(v), false),
        Value::String(s) => {
            let t = s.trim();
            let dollars = t.starts_with('$');
            if t.starts_with(['€', '£']) {
                return Err(format!("listing price {t:?} is not in US dollars"));
            }
            (parse_amount(t.trim_start_matches('$')), dollars)
        }
        _ => (None, false),
    };
    let amount = amount.ok_or_else(|| format!("listing cell {v} is not an exact price"))?;
    if dollars || usd_store { Ok(amount) } else { Err(format!("listing price {amount} has no currency")) }
}

/// A storefront family-table `listing`: only columns this record's SKU unambiguously owns are read.
/// Several material groups (`"Galvanized Steel > Each"` + `"304 Stainless Steel > Each"`) are read
/// only through an explicit `"Offer column"`; unlabeled duplicate price columns are never guessed.
pub(super) fn parse_listing_table(lst: &Map<String, Value>, vendor: &str, usd_store: bool, pack_qty: Option<usize>, date: Option<&str>) -> Result<Option<ListedPrice>, String> {
    if let Some(Value::Object(po)) = lst.get("price-observed").or_else(|| lst.get("price_observed")) {
        return listing_observation(po, vendor, pack_qty).map(Some);
    }
    if let Some(amount) = lst.get("price_usd_each").or_else(|| lst.get("price-usd-each")).and_then(number) {
        let price = priced("USD", amount, StatedBasis::Each, pack_qty, date.map(str::to_owned), None);
        return Ok(Some(ListedPrice { price, tiers: Vec::new(), pack_qty: None }));
    }

    let cols: Vec<(&str, ListingCol<'_>, &Value)> = lst.iter().filter_map(|(k, v)| split_listing_key(k).map(|(g, c)| (g, c, v))).collect();
    let mut groups: Vec<&str> = cols.iter().filter(|(_, c, _)| *c != ListingCol::PackQty).map(|(g, _, _)| *g).collect();
    groups.sort_unstable();
    groups.dedup();
    let offer_col = text(lst, "Offer column");
    let group = match (offer_col.as_deref(), groups.as_slice()) {
        (_, []) => return Ok(None),
        (Some(oc), _) if groups.contains(&oc) => oc,
        (_, [only]) => *only,
        (_, many) => {
            let named: Vec<String> = many.iter().map(|g| if g.is_empty() { "unprefixed".to_owned() } else { format!("{g:?}") }).collect();
            return Err(format!("listing prices {} column groups ({}) and no matching `Offer column`; not guessing which one this SKU is", many.len(), named.join(", ")));
        }
    };
    let in_group: Vec<(ListingCol<'_>, &Value)> = cols.iter().filter(|(g, _, _)| *g == group).map(|(_, c, v)| (*c, *v)).collect();
    if in_group.iter().filter(|(c, _)| matches!(c, ListingCol::Each | ListingCol::Unlabeled)).count() > 1 || in_group.iter().any(|(c, _)| *c == ListingCol::Unlabeled) {
        return Err("listing has several unlabeled each-price columns; not guessing which one this SKU is".to_owned());
    }
    let at = date.map(str::to_owned);

    let mut tiers: Vec<PriceTier> = Vec::new();
    for (c, v) in &in_group {
        if let ListingCol::Tier(label) = c {
            let min_qty = leading_int(label).filter(|n| *n >= 1).ok_or_else(|| format!("listing tier {label:?} has no starting quantity"))?;
            tiers.push(PriceTier { min_qty, max_qty: None, unit_price: listing_cell(v, usd_store)? });
        }
    }
    if !tiers.is_empty() {
        tiers.sort_by_key(|t| t.min_qty);
        if tiers.windows(2).any(|w| w[0].min_qty == w[1].min_qty) {
            return Err("listing repeats a quantity-break tier; not guessing which price applies".to_owned());
        }
        let price = priced("USD", tiers[0].unit_price, StatedBasis::Each, pack_qty, at, None);
        let tiers = if price.basis == PriceBasis::Each && tiers.len() > 1 { tiers } else { Vec::new() };
        return Ok(Some(ListedPrice { price, tiers, pack_qty: None }));
    }
    if let Some((_, v)) = in_group.iter().find(|(c, _)| *c == ListingCol::Each) {
        let price = priced("USD", listing_cell(v, usd_store)?, StatedBasis::Each, pack_qty, at, None);
        return Ok(Some(ListedPrice { price, tiers: Vec::new(), pack_qty: None }));
    }
    if let Some((_, v)) = in_group.iter().find(|(c, _)| *c == ListingCol::Pack) {
        let pq = in_group.iter().find(|(c, _)| *c == ListingCol::PackQty).and_then(|(_, q)| count(Some(q))).or(pack_qty);
        let basis = resolve_explicit_basis(StatedBasis::Pack, pq);
        let price = priced("USD", listing_cell(v, usd_store)?, basis, pq, at, None);
        return Ok(Some(ListedPrice { price, tiers: Vec::new(), pack_qty: pq }));
    }
    Ok(None)
}

/// A listing-level `price-observed` (`{prices_text: ["8.54", "7.29"], pack: "Each",
/// quantity_breaks: ["1-19", "20-Up"]}`): the record observation, plus each-basis quantity breaks
/// when every break has exactly one stated price.
fn listing_observation(po: &Map<String, Value>, vendor: &str, pack_qty: Option<usize>) -> Result<ListedPrice, String> {
    let (mut price, pq) = parse_record_observation(po, vendor, pack_qty)?;
    let texts: Vec<&str> = po.get("prices_text").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let breaks: Vec<&str> = po.get("quantity_breaks").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let mut tiers: Vec<PriceTier> = Vec::new();
    if price.basis == PriceBasis::Each && texts.len() > 1 && texts.len() == breaks.len() {
        let parsed: Option<Vec<PriceTier>> =
            texts.iter().zip(&breaks).map(|(t, b)| Some(PriceTier { min_qty: leading_int(b).filter(|n| *n >= 1)?, max_qty: None, unit_price: parse_amount(t)? })).collect();
        if let Some(mut ts) = parsed {
            ts.sort_by_key(|t| t.min_qty);
            if ts.windows(2).all(|w| w[0].min_qty < w[1].min_qty) {
                price.unit_price = Some(ts[0].unit_price);
                tiers = ts;
            }
        }
    }
    Ok(ListedPrice { price, tiers, pack_qty: pq })
}
