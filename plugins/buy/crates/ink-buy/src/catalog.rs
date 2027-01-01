//! Rung 1 — Automatic Catalog Fallback adapter.
//!
//! Handles every vendor in `ink bom` with zero custom code (KHK, Pololu, MISUMI, REV Robotics,
//! DigiKey, Adafruit, RobotShop, etc.) using direct product/lookup links and honest
//! `observed_catalog` (or `quote_required`) pricing.

use std::collections::BTreeMap;

use crate::adapter::{AdapterContext, OrderFormat, QuoteRequest, QuoteResponse, VendorAuth, VendorCategory, VendorDescriptor};
use crate::bom::{BuyItem, PriceBasis, VendorGroup};
use crate::schema::{HandoffAction, ItemLink, PreflightReport, PriceFreshness, PricingInfo, ProcurementHandoff, ProcurementItem, Rung, SafetyInvariant, round_money};

pub struct CatalogLinks;

impl OrderFormat for CatalogLinks {
    fn descriptor(&self) -> VendorDescriptor {
        VendorDescriptor {
            categories: &[VendorCategory::GeneralCatalog],
            ..VendorDescriptor::new(
                "catalog_fallback",
                "Catalog Fallback (Any Vendor)",
                Rung::Rung1,
                "Automatic Rung 1 fallback for any vendor in `ink bom`: direct product/search links and honest observed catalog pricing.",
                VendorAuth::keyless("No API key required; emits direct catalog product and search links."),
            )
        }
    }

    fn quote(&self, req: &QuoteRequest<'_>, ctx: &AdapterContext<'_>) -> Result<QuoteResponse, String> {
        match req {
            QuoteRequest::Cots(r) => self.run_cots(r, ctx).map(QuoteResponse::keyless),
            other => Err(other.unsupported(self.id())),
        }
    }
}

impl CatalogLinks {
    fn run_cots(&self, group: &VendorGroup, _ctx: &AdapterContext<'_>) -> Result<ProcurementHandoff, String> {
        let items: Vec<ProcurementItem> = group.items.iter().map(buy_item_to_observed_procurement_item).collect();
        let mut pricing = summarize_observed_pricing(&group.items);
        let held = !group.items.is_empty() && group.items.iter().all(|i| i.purchase_hold.is_some());
        let mut warnings = Vec::new();
        let mut links = Vec::new();
        let unsourced = crate::bom::holds::is_unsourced(&group.vendor);

        for item in &group.items {
            if let Some(reason) = &item.purchase_hold {
                warnings.push(format!("HOLD: {reason}"));
                continue;
            }
            if item.pack_size_problem().is_some() {
                continue;
            }
            let order_qty = item.order_quantity();
            if let Some((url, is_direct)) = item.best_url() {
                links.push(ItemLink { name: item.name.clone(), sku: item.sku.clone(), quantity: order_qty, url: url.to_owned(), is_direct_product_url: is_direct });
            } else {
                warnings.push(format!("No product or search URL in catalog for '{}' (SKU: {}).", item.name, item.sku.as_deref().unwrap_or("none")));
            }
            if !unsourced && item.sku.as_deref().is_none_or(|s| s.trim().is_empty()) {
                warnings.push(format!("Missing vendor SKU for '{}' — verify part number manually on {}.", item.name, group.vendor));
            }
        }
        if held {
            pricing.note = Some("Held lines are not ready to price.".to_owned());
        } else if unsourced {
            warnings.push("No supplier has been matched for these parts.".to_owned());
        } else if pricing.unpriced_items > 0 {
            warnings.push(format!("{} of {} line(s) have no observed catalog price; check live pricing on {}.", pricing.unpriced_items, group.items.len(), group.vendor));
        }

        let preflight = if warnings.is_empty() { PreflightReport::not_applicable() } else { PreflightReport::from_checks(Vec::new(), Vec::new(), warnings, Vec::new()) };

        let instructions = if held {
            "Do not order these or look for a seller yet. Settle the reason given on each line, then make the order again.".to_owned()
        } else if unsourced {
            "Find a supplier for each part using the manufacturer part number or description. Confirm the specification, pack size, stock and price before ordering.".to_owned()
        } else {
            let cuts = !group.items.is_empty() && group.items.iter().all(BuyItem::is_cuts);
            if cuts {
                format!("Open each {} link, see how the shop sells it, by the length or by the reel, and order enough for the cuts listed.", group.vendor)
            } else {
                format!(
                    "Open each {} link, confirm live stock and pricing (catalog figures are observed snapshots), and add the listed order quantities to your cart.",
                    group.vendor
                )
            }
        };

        Ok(ProcurementHandoff {
            rung: Rung::Rung1,
            vendor: group.vendor.clone(),
            adapter: self.id().to_owned(),
            preflight,
            pricing,
            handoff: HandoffAction::OpenLinks { links, instructions },
            items,
            safety: SafetyInvariant::enforced(),
        })
    }
}

/// What ordering this line costs: `ink bom`'s own figure, else computed from the line's observed
/// price (whole packs at a stated pack price, or each at a stated unit price) — never a guess.
pub fn observed_order_cost(item: &BuyItem) -> Option<f64> {
    let p = item.price.as_ref().filter(|_| item.pack_size_problem().is_none())?;
    crate::bom::currency_code(&p.currency)?;
    let ok = |v: &f64| v.is_finite() && *v >= 0.0 && round_money(*v).is_finite();
    if item.order_cost.is_some() || item.effective_pack_qty().is_some() {
        return item.reconciled_order_cost();
    }
    match p.basis {
        // An each price on a line ordered in packs of unstated price is not an order cost.
        PriceBasis::Each if item.packs_to_order.is_none() => p.unit_price.filter(ok).map(|u| round_money(u * item.order_quantity() as f64)).filter(ok),
        _ => None,
    }
}

/// Convert a BOM [`BuyItem`] to a [`ProcurementItem`] with honest observed-catalog pricing.
pub fn buy_item_to_observed_procurement_item(item: &BuyItem) -> ProcurementItem {
    let currency = item.price.as_ref().and_then(|p| crate::bom::currency_code(&p.currency));
    let unit_price = item.price.as_ref().and_then(|p| p.unit_price).filter(|v| currency.is_some() && v.is_finite() && *v >= 0.0);
    let order_cost = observed_order_cost(item);
    let has_price = order_cost.is_some();
    let mut notes = Vec::new();
    if let Some(n) = &item.notes
        && !n.trim().is_empty()
    {
        notes.push(n.clone());
    }
    // An unresolved pack size cannot support an order or a shop link.
    let disputed = item.pack_size_problem().is_some();
    let effective_pack = item.effective_pack_qty().filter(|_| !disputed);
    if let Some(pack_qty) = effective_pack {
        notes.push(format!("Sold in packs of {pack_qty}; ordering {} pack(s) for {} pcs", item.order_quantity(), item.quantity));
    }
    if let Some(moq) = item.min_order_qty
        && !disputed
        && moq > item.quantity
    {
        notes.push(format!("Vendor MOQ {moq} exceeds design qty {}", item.quantity));
    }

    ProcurementItem {
        purchase_hold: item.purchase_hold.clone(),
        sheet_ops_review: false,
        print_technology: None,
        id: item.id.clone(),
        name: item.name.clone(),
        sku: item.sku.clone(),
        manufacturer: item.manufacturer.clone(),
        mpn: item.mpn.clone(),
        or_equal: item.or_equal.clone(),
        order_note: if disputed { Some("Held until pack size is confirmed".into()) } else { item.order_note() },
        quantity: item.quantity,
        order_quantity: if disputed { 0 } else { item.order_quantity() },
        pack_qty: effective_pack.or(item.pack_qty).filter(|_| !disputed),
        variant_id: None,
        in_stock: None,
        unit_price: unit_price.filter(|_| !disputed),
        order_cost,
        currency,
        price_freshness: if has_price { PriceFreshness::ObservedCatalog } else { PriceFreshness::QuoteRequired },
        observed_at: item.price.as_ref().and_then(|p| p.observed_at.clone()),
        price_note: item.price.as_ref().and_then(|p| p.note.as_deref()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
        url: item.best_url().filter(|_| !disputed && item.purchase_hold.is_none()).map(|(u, _)| u.to_owned()),
        notes,
        design_notes: item.design_notes.clone(),
        shop_prep: item.shop_prep.clone(),
        assumed_process: None,
        image_url: item.image_url.clone(),
        instance_paths: item.instance_paths.clone(),
        alternate_suppliers: Vec::new(),
        source: None,
    }
}

/// Summarize observed catalog pricing across a slice of BOM items without fabricating missing numbers.
pub fn summarize_observed_pricing(items: &[BuyItem]) -> PricingInfo {
    let mut usd_subtotal = 0.0;
    let mut usd_order = 0.0;
    let mut has_usd = false;
    let mut non_usd: BTreeMap<String, f64> = BTreeMap::new();
    let mut priced = 0usize;
    let mut unpriced = 0usize;
    let mut observed_at = None;

    for item in items {
        let Some(price) = &item.price else {
            unpriced += 1;
            continue;
        };
        let Some(order_cost) = observed_order_cost(item) else {
            unpriced += 1;
            continue;
        };
        if priced == 0 {
            observed_at = price.observed_at.clone();
        } else if observed_at != price.observed_at {
            observed_at = None;
        }
        priced += 1;
        if price.currency.trim().eq_ignore_ascii_case("USD") {
            has_usd = true;
            usd_subtotal += item.extended_cost.filter(|v| v.is_finite() && *v >= 0.0 && round_money(*v).is_finite()).unwrap_or(order_cost);
            usd_order += order_cost;
        } else {
            *non_usd.entry(crate::bom::normalize_currency(&price.currency)).or_insert(0.0) += order_cost;
        }
    }

    for val in non_usd.values_mut() {
        *val = round_money(*val);
    }

    let freshness = if priced > 0 { PriceFreshness::ObservedCatalog } else { PriceFreshness::QuoteRequired };
    let note = match (priced, unpriced) {
        (0, _) => Some("No observed catalog prices for these items. Confirm prices with a supplier.".to_owned()),
        (_, 0) => Some("Prices are observed catalog snapshots from `ink bom`, not live vendor quotes.".to_owned()),
        (p, u) => Some(format!("Partial observed catalog subtotal ({p} priced, {u} unpriced); verify live prices before checkout.")),
    };

    PricingInfo {
        freshness,
        currency: if has_usd { Some("USD".to_owned()) } else { non_usd.keys().next().cloned() },
        subtotal: has_usd.then(|| round_money(usd_subtotal)),
        order_total: has_usd.then(|| round_money(usd_order)),
        non_usd_subtotals: non_usd,
        priced_items: priced,
        unpriced_items: unpriced,
        quantity_breaks: Vec::new(),
        lead_times: Vec::new(),
        observed_at,
        expires_at: None,
        note,
    }
}

/// Pricing for a distributor handoff: live, catalog-snapshot, and unpriced lines counted apart, and
/// freshness `live_store_price` only when at least one line really got a live price. Non-USD live
/// or catalog subtotals are normalized to uppercase ISO codes and kept separate from USD.
pub fn summarize_live_items(items: &[ProcurementItem], vendor: &str) -> PricingInfo {
    let priced = |i: &&ProcurementItem| i.order_cost.is_some();
    let live = items.iter().filter(priced).filter(|i| i.price_freshness == PriceFreshness::LiveStorePrice).count();
    let catalog = items.iter().filter(priced).filter(|i| i.price_freshness != PriceFreshness::LiveStorePrice).count();
    let unpriced = items.len() - live - catalog;
    let mut usd_total = 0.0;
    let mut has_usd = false;
    let mut non_usd: std::collections::BTreeMap<String, f64> = std::collections::BTreeMap::new();
    for item in items.iter().filter(priced) {
        let Some(cost) = item.order_cost.filter(|c| c.is_finite() && *c >= 0.0) else {
            continue;
        };
        let cur = item.currency.as_deref().map(crate::bom::normalize_currency).unwrap_or_default();
        if cur == "USD" {
            has_usd = true;
            usd_total += cost;
        } else if !cur.is_empty() {
            *non_usd.entry(cur).or_insert(0.0) += cost;
        }
    }
    for amt in non_usd.values_mut() {
        *amt = round_money(*amt);
    }
    let mut pricing = PricingInfo::quote_required(items.len(), "");
    pricing.freshness = if live > 0 {
        PriceFreshness::LiveStorePrice
    } else if catalog > 0 {
        PriceFreshness::ObservedCatalog
    } else {
        PriceFreshness::QuoteRequired
    };
    pricing.priced_items = live + catalog;
    pricing.unpriced_items = unpriced;
    pricing.non_usd_subtotals = non_usd;
    if has_usd {
        let total = round_money(usd_total);
        pricing.currency = Some("USD".to_owned());
        pricing.subtotal = Some(total);
        pricing.order_total = Some(total);
    } else if let Some((cur, &amt)) = pricing.non_usd_subtotals.iter().next() {
        pricing.currency = Some(cur.clone());
        if pricing.non_usd_subtotals.len() == 1 {
            pricing.subtotal = Some(amt);
            pricing.order_total = Some(amt);
        }
    }
    pricing.quantity_breaks = Vec::new();
    let n = items.len();
    pricing.note = Some(if live == 0 {
        format!("No live {vendor} prices returned for {n} line(s): {catalog} keep catalog snapshot prices, {unpriced} unpriced (open each link for the current price).")
    } else {
        format!("{live} of {n} line(s) priced live from {vendor}; {catalog} catalog snapshot price(s); {unpriced} unpriced.")
    });
    pricing
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bom::ObservedPrice;

    fn price(basis: PriceBasis, unit: Option<f64>, pack: Option<f64>, pack_qty: Option<usize>) -> Option<ObservedPrice> {
        Some(ObservedPrice { currency: "USD".to_owned(), basis, unit_price: unit, pack_price: pack, pack_qty, observed_at: None, note: None })
    }

    #[test]
    fn observed_prices_without_precomputed_costs_are_still_counted() {
        // Each: unit price x order quantity (raised to the MOQ).
        let each = BuyItem {
            name: "standoff".into(),
            vendor: "Keystone".into(),
            quantity: 4,
            min_order_qty: Some(10),
            price: price(PriceBasis::Each, Some(0.42), None, None),
            ..Default::default()
        };
        let pi = buy_item_to_observed_procurement_item(&each);
        assert_eq!((pi.order_cost, pi.price_freshness), (Some(4.2), PriceFreshness::ObservedCatalog));
        // Pack: whole packs at the pack price.
        let pack = BuyItem {
            name: "rings".into(),
            vendor: "McMaster-Carr".into(),
            quantity: 30,
            pack_qty: Some(25),
            price: price(PriceBasis::Pack, Some(0.4068), Some(10.17), Some(25)),
            ..Default::default()
        };
        assert_eq!(observed_order_cost(&pack), Some(20.34));
        assert_eq!(observed_order_cost(&BuyItem { packs_to_order: Some(3), order_cost: Some(10.17), ..pack.clone() }), Some(30.51));
        let p = summarize_observed_pricing(&[each.clone(), pack.clone()]);
        assert_eq!((p.priced_items, p.unpriced_items, p.order_total, p.freshness), (2, 0, Some(24.54), PriceFreshness::ObservedCatalog));
        // A precomputed `ink bom` cost always wins.
        assert_eq!(observed_order_cost(&BuyItem { order_cost: Some(9.99), ..each.clone() }), Some(9.99));
        // Never guessed: pack of unknown size, pack with no pack price, per-length prices, each price on a packed line.
        for unpriced in [
            BuyItem { pack_qty: None, price: price(PriceBasis::Pack, None, Some(12.0), None), ..pack.clone() },
            BuyItem { price: price(PriceBasis::Pack, Some(0.5), None, Some(25)), extended_cost: Some(15.), ..pack.clone() },
            BuyItem { price: price(PriceBasis::PerLb, Some(3.0), None, None), ..each.clone() },
            BuyItem { price: price(PriceBasis::Each, Some(0.5), None, None), ..pack.clone() },
            BuyItem { price: None, ..each.clone() },
        ] {
            assert_eq!(observed_order_cost(&unpriced), None, "{:?}", unpriced.price);
            assert_eq!(buy_item_to_observed_procurement_item(&unpriced).price_freshness, PriceFreshness::QuoteRequired);
        }
    }

    #[test]
    fn observed_cost_requires_a_currency_and_normalizes_it_before_summing() {
        let line = |currency: &str| BuyItem {
            quantity: 1,
            order_cost: Some(2.),
            price: Some(ObservedPrice { currency: currency.into(), ..price(PriceBasis::Each, Some(2.), None, None).unwrap() }),
            ..Default::default()
        };
        for currency in ["", "US$", "12"] {
            assert_eq!(buy_item_to_observed_procurement_item(&line(currency)).order_cost, None);
            assert_eq!(summarize_observed_pricing(&[line(currency)]).unpriced_items, 1);
        }
        assert_eq!(summarize_observed_pricing(&[line(" usd ")]).order_total, Some(2.));
    }

    #[test]
    fn corrupt_or_overflowing_observed_costs_never_enter_totals() {
        let huge = BuyItem { quantity: 1, price: price(PriceBasis::Each, Some(1e307), None, None), ..Default::default() };
        assert_eq!(observed_order_cost(&huge), None);
        assert_eq!(summarize_observed_pricing(&[huge]).unpriced_items, 1);

        let negative_precomputed = BuyItem { quantity: 1, order_cost: Some(-5.0), price: price(PriceBasis::Each, Some(2.0), None, None), ..Default::default() };
        assert_eq!(observed_order_cost(&negative_precomputed), None);
        assert_eq!(buy_item_to_observed_procurement_item(&negative_precomputed).price_freshness, PriceFreshness::QuoteRequired);

        let huge_extended = BuyItem { quantity: 1, extended_cost: Some(1e307), order_cost: Some(2.0), price: price(PriceBasis::Each, Some(2.0), None, None), ..Default::default() };
        let summary = summarize_observed_pricing(&[huge_extended]);
        assert!(summary.subtotal.is_some_and(f64::is_finite), "{summary:?}");
    }
}
