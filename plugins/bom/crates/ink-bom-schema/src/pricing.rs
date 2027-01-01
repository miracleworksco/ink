//! What ordering a quantity from one supplier offer costs: pack rounding, minimums and published
//! quantity breaks. `ink bom` prices fresh catalog offers with it and the saved-BOM scaler prices the
//! tier tables it wrote, so a rescaled `bom.json` and a direct `ink bom --units N` agree to the cent.

use serde::{Deserialize, Serialize};

use crate::{ObservedPrice, PriceBasis, round_money};

/// One inclusive quantity range for a per-item price.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PriceTier {
    pub min_qty: usize,
    /// Last quantity covered by this rate, inclusive, when the supplier states one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_qty: Option<usize>,
    pub unit_price: f64,
}

/// Costs of ordering `qty` units at `price`.
#[derive(Clone, Debug, PartialEq)]
pub struct Costs {
    /// `qty * unit_price` in the price's currency.
    pub extended: Option<f64>,
    /// What the order costs, honoring whole packs and minimum quantities.
    pub order: Option<f64>,
    pub packs_to_order: Option<usize>,
    /// Exact unit price for the applied quantity break, before rounding the line total.
    pub tier_unit_price: Option<f64>,
    /// The quantity-break tier applied, when tiers exist.
    pub tier_note: Option<String>,
    /// The supplier publishes quantity breaks and none covers this order: a quote, not a price.
    pub tier_overflow: bool,
}

impl Costs {
    /// Nothing known: no price, or a price that cannot be costed at this quantity.
    pub fn none() -> Self {
        Costs { extended: None, order: None, packs_to_order: None, tier_unit_price: None, tier_note: None, tier_overflow: false }
    }
}

/// Prefix of [`Costs::tier_note`] when a published tier applies.
pub const TIER_NOTE_PREFIX: &str = "quantity break ";
/// Prefix of [`Costs::tier_note`] when the order falls outside every published tier.
pub const TIER_OVERFLOW_NOTE_PREFIX: &str = "no published rate for ";

/// Multiply the decimal rate before rounding to cents. Binary multiplication can
/// put a tie just below the boundary, e.g. 15 × 1.007 should round to 15.11.
pub fn each_total(rate: f64, quantity: usize) -> f64 {
    let decimal = rate.abs().to_string();
    let places = decimal.split_once('.').map_or(0, |(_, fraction)| fraction.len());
    if places <= 2 {
        return round_money(rate * quantity as f64);
    }

    // The shortest round-trip decimal has at most 17 significant digits, so
    // even a 64-bit quantity fits in the product. A larger scale rounds to zero.
    let Some(per_cent) = 10_u128.checked_pow((places - 2) as u32) else { return 0.0 };
    let digits: u128 = decimal.replace('.', "").parse().expect("fractional decimal rate");
    let cents = (digits * quantity as u128 + per_cent / 2) / per_cent;
    (cents as f64 / 100.0).copysign(rate)
}

/// Pack-, tier-, and minimum-aware costs; `None` costs for per-link / per-lb prices, which need a
/// length or weight the assembly does not state.
pub fn order_costs(price: &ObservedPrice, tiers: &[PriceTier], min_qty: Option<usize>, qty: usize) -> Costs {
    order_costs_with_min_packs(price, tiers, min_qty, None, qty)
}

/// Like [`order_costs`], also enforcing a supplier minimum number of packs (`minimum-packs`).
pub fn order_costs_with_min_packs(price: &ObservedPrice, tiers: &[PriceTier], min_qty: Option<usize>, min_packs: Option<usize>, qty: usize) -> Costs {
    let none = Costs::none();
    let ok = |v: &f64| v.is_finite() && *v >= 0.0;
    match price.basis {
        PriceBasis::Pack => {
            let Some(n) = price.pack_qty.filter(|&n| n > 1) else {
                // A pack of unknown size: one pack's price is known, but not how many to buy.
                return none;
            };
            let needed_units = qty.max(min_qty.unwrap_or(0));
            let packs = needed_units.div_ceil(n).max(min_packs.unwrap_or(1)).max(1);
            let unit = price.unit_price.or_else(|| price.pack_price.map(|p| p / n as f64)).filter(ok);
            let extended = unit.map(|u| round_money(u * qty as f64));
            let order = price.pack_price.filter(ok).map(|p| round_money(p * packs as f64));
            Costs { extended, order, packs_to_order: Some(packs), ..none }
        }
        PriceBasis::Each => {
            let buy = qty.max(min_qty.unwrap_or(0));
            let tier = tiers.iter().rev().find(|t| t.min_qty <= buy && t.max_qty.is_none_or(|max| buy <= max));
            if tier.is_none() && !tiers.is_empty() {
                return Costs { tier_note: Some(format!("{TIER_OVERFLOW_NOTE_PREFIX}{buy} units")), tier_overflow: true, ..none };
            }
            let Some(unit) = tier.map(|t| t.unit_price).or(price.unit_price).filter(ok) else { return none };
            let tier_note = tier.filter(|t| tiers.len() > 1 || t.max_qty.is_some()).map(|t| {
                let range = match t.max_qty {
                    None => format!("{}+", t.min_qty),
                    Some(max) if max == t.min_qty => max.to_string(),
                    Some(max) => format!("{}–{max}", t.min_qty),
                };
                format!("{TIER_NOTE_PREFIX}{range} at {} {} each", t.unit_price, price.currency)
            });
            let extended = Some(each_total(unit, qty));
            let order = if buy == qty { extended } else { Some(each_total(unit, buy)) };
            Costs { extended, order, tier_unit_price: tier.map(|t| t.unit_price), tier_note, ..none }
        }
        PriceBasis::PerLink | PriceBasis::PerLb => none,
    }
}

/// `notes` with any earlier quantity-break note replaced by `tier_note` (`"; "`-joined segments).
pub fn replace_tier_note(notes: Option<&str>, tier_note: Option<&str>) -> Option<String> {
    let mut parts: Vec<&str> =
        notes.into_iter().flat_map(|n| n.split("; ")).filter(|s| !s.is_empty() && !s.starts_with(TIER_NOTE_PREFIX) && !s.starts_with(TIER_OVERFLOW_NOTE_PREFIX)).collect();
    parts.extend(tier_note);
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// A saved line written before tier tables were serialized, whose own notes say its price was a
/// bounded or stepped quantity break: its rate at any other quantity is unknown.
pub fn has_unrecorded_tiers(price: Option<&ObservedPrice>, tiers: &[PriceTier], notes: Option<&str>) -> bool {
    tiers.is_empty() && price.is_some_and(|p| p.basis == PriceBasis::Each) && notes.is_some_and(|n| n.split("; ").any(|s| s.starts_with(TIER_NOTE_PREFIX)))
}
