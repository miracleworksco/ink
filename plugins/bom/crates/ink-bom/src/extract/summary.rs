//! Report roll-ups: buy lines grouped by vendor, and the totals and completeness summary.

use crate::catalog::UNMATCHED_VENDOR;
use crate::mass::{range_grams, round_grams};
use crate::types::*;
use ink::interval::{I, add_o};
use std::collections::BTreeMap;

/// The lines no number says how to order, and the wire nobody is named for.
fn cannot_be_ordered(buys: &[&BuyItem], wires: &[HarnessCutEntry]) -> Vec<String> {
    let parts = buys.iter().filter(|b| b.unnumbered()).map(|b| format!("{} × {}", b.quantity, b.name));
    let wires = wires
        .iter()
        .filter(|w| w.supplied_with.is_none() && w.sku.is_none() && w.mpn.is_none() && w.or_equal.is_none())
        .map(|w| format!("{:.1} m of {}", w.total_spool_length_mm / 1000.0, w.name));
    parts.chain(wires).collect()
}

/// Group buy lines by vendor: matched vendors by descending order cost then name, unmatched last.
pub fn vendor_groups(items: Vec<BuyItem>) -> Vec<VendorGroup> {
    let mut by: BTreeMap<String, Vec<BuyItem>> = BTreeMap::new();
    for it in items {
        by.entry(it.vendor.clone()).or_default().push(it);
    }
    let mut groups: Vec<VendorGroup> = by
        .into_iter()
        .map(|(vendor, mut items)| {
            items.sort_by(|a, b| (a.category, &a.name, &a.sku).cmp(&(b.category, &b.name, &b.sku)));
            let usd = |b: &&BuyItem| b.price.as_ref().is_some_and(|p| p.currency.eq_ignore_ascii_case("USD"));
            let priced = |b: &&BuyItem| b.order_cost.is_some() || b.extended_cost.is_some();
            let sum = |f: fn(&BuyItem) -> Option<f64>| -> Option<f64> {
                let xs: Vec<f64> = items.iter().filter(usd).filter_map(f).collect();
                (!xs.is_empty()).then(|| round_money(xs.iter().sum()))
            };
            let mut non_usd: BTreeMap<String, f64> = BTreeMap::new();
            for b in items.iter().filter(|b| !usd(b)) {
                if let (Some(p), Some(c)) = (&b.price, b.order_cost.or(b.extended_cost)) {
                    let cur = p.currency.trim().to_ascii_uppercase();
                    if !cur.is_empty() {
                        *non_usd.entry(cur).or_default() += c;
                    }
                }
            }
            non_usd.values_mut().for_each(|v| *v = round_money(*v));
            let priced_lines = items.iter().filter(priced).count();
            VendorGroup {
                matched_vendor: vendor != UNMATCHED_VENDOR,
                line_count: items.len(),
                total_quantity: items.iter().map(|b| b.quantity).sum(),
                priced_subtotal_usd: sum(|b| b.extended_cost),
                order_subtotal_usd: sum(|b| b.order_cost),
                non_usd_subtotals: non_usd,
                priced_lines,
                unpriced_lines: items.len() - priced_lines,
                vendor,
                items,
            }
        })
        .collect();
    groups.sort_by(|a, b| {
        let cost = |g: &VendorGroup| g.order_subtotal_usd.unwrap_or(0.0);
        b.matched_vendor.cmp(&a.matched_vendor).then_with(|| cost(b).total_cmp(&cost(a))).then_with(|| a.vendor.cmp(&b.vendor))
    });
    groups
}

/// The sum when every line's value is known (`Some(0.0)` for no lines), else `None`: a partial
/// sum reported as the total would claim the unknown lines weigh or take nothing.
fn known_total(values: impl Iterator<Item = Option<f64>>) -> Option<f64> {
    values.sum::<Option<f64>>().map(round_money)
}

/// Only a complete total that includes geometry estimates has an integration range.
fn machined_range(parts: &[MachinedPart]) -> Option<[f64; 2]> {
    if !parts.iter().any(|p| p.mass_estimate.is_some()) {
        return None;
    }
    let mut sum = I::point(0.0);
    for part in parts {
        let [lo, hi] = part.mass_estimate.map_or([part.total_mass_g?; 2], |m| m.total_range_g);
        sum = add_o(sum, I::new(lo, hi));
    }
    Some(range_grams(sum))
}

/// Totals and completeness counts, from the report's own lines (nothing estimated here).
pub fn summarize(r: &BomReport) -> BomSummary {
    let buys: Vec<&BuyItem> = r.buy_by_vendor.iter().flat_map(|g| &g.items).collect();
    let usd = |b: &&&BuyItem| b.price.as_ref().is_some_and(|p| p.currency.eq_ignore_ascii_case("USD"));
    let mut non_usd: BTreeMap<String, f64> = BTreeMap::new();
    for b in &buys {
        if let Some(p) = &b.price
            && !p.currency.eq_ignore_ascii_case("USD")
            && let Some(cost) = b.order_cost
        {
            let cur = p.currency.trim().to_ascii_uppercase();
            if !cur.is_empty() {
                *non_usd.entry(cur).or_default() += cost;
            }
        }
    }
    non_usd.values_mut().for_each(|v| *v = round_money(*v));
    let with_vendor_sku = buys.iter().filter(|b| b.has_vendor && b.sku.is_some()).count();
    let with_price = buys.iter().filter(|b| b.price.is_some()).count();
    let missing_mass = buys.iter().filter(|b| b.unit_mass_g.is_none()).count()
        + r.print_3d.iter().filter(|p| p.est_filament_mass_g.is_none()).count()
        + r.cnc_laser.iter().filter(|m| m.unit_mass_g.is_none()).count()
        + r.unclassified.iter().filter(|u| u.unit_mass_g.is_none()).count();
    let category_breakdown = summarize_categories(r);
    let harness_summary = super::harness::summarize_harnesses(&r.harness_cut_list);
    let known_cots_order_cost_usd = round_money(buys.iter().filter(usd).filter_map(|b| b.order_cost).sum());
    let custom_fab_estimate = estimate_custom_fab_parts(&r.print_3d, &r.cnc_laser, &r.pcb_fab, r.effective_batch_units(), known_cots_order_cost_usd);
    let mut summary = BomSummary {
        cots_line_items: buys.len(),
        cots_total_qty: buys.iter().map(|b| b.quantity).sum(),
        cots_with_vendor_and_sku: with_vendor_sku,
        cots_missing_vendor_or_sku: buys.len() - with_vendor_sku,
        cannot_be_ordered: cannot_be_ordered(&buys, &r.harness_cut_list),
        cots_with_observed_price: with_price,
        cots_missing_price: buys.len() - with_price,
        known_cots_unit_cost_usd: round_money(buys.iter().filter(usd).filter_map(|b| b.extended_cost).sum()),
        known_cots_order_cost_usd,
        known_cots_non_usd: non_usd,
        vendor_count: r.buy_by_vendor.iter().filter(|g| g.matched_vendor).count(),
        print_3d_line_items: r.print_3d.len(),
        print_3d_total_qty: r.print_3d.iter().map(|p| p.quantity).sum(),
        total_print_filament_g: known_total(r.print_3d.iter().map(|p| p.total_filament_mass_g)),
        total_print_time_min: known_total(r.print_3d.iter().map(|p| p.total_print_time_min)),
        cnc_laser_line_items: r.cnc_laser.len(),
        cnc_laser_total_qty: r.cnc_laser.iter().map(|m| m.quantity).sum(),
        total_machined_mass_g: r.cnc_laser.iter().map(|m| m.total_mass_g).sum::<Option<f64>>().map(round_grams),
        total_machined_mass_range_g: machined_range(&r.cnc_laser),
        total_raw_stock_mass_g: known_total(r.cnc_laser.iter().map(|m| m.raw_stock_mass_g.map(|g| g * m.quantity as f64))),
        cnc_laser_assumed_process_line_items: r.cnc_laser.iter().filter(|m| m.process_inferred).count(),
        pcb_fab_count: r.pcb_fab.len(),
        unclassified_line_items: r.unclassified.len(),
        unclassified_total_qty: r.unclassified.iter().map(|u| u.quantity).sum(),
        missing_mass_line_items: missing_mass,
        harness_summary,
        category_breakdown,
        batch_scaling: r.summary.batch_scaling.clone(),
        custom_fab_estimate,
        sourcing_readiness: None,
    };
    let mut temp = r.clone();
    temp.summary = summary.clone();
    summary.sourcing_readiness = Some(compute_sourcing_readiness_for_bom(&temp));
    summary
}

fn summarize_categories(r: &BomReport) -> Vec<CategoryCostRow> {
    let mut buckets: BTreeMap<CostCategory, CategoryCostRow> = BTreeMap::new();
    for item in r.buy_by_vendor.iter().flat_map(|g| &g.items) {
        let cat = CostCategory::for_buy_item(item);
        let row = buckets.entry(cat).or_insert_with(|| CategoryCostRow { category: cat, ..Default::default() });
        row.line_items += 1;
        row.total_quantity += item.quantity;
        if let (Some(p), Some(cost)) = (&item.price, item.order_cost.filter(|c| c.is_finite() && *c >= 0.0)) {
            row.priced_lines += 1;
            if p.currency.eq_ignore_ascii_case("USD") {
                row.known_usd += cost;
            } else {
                let cur = p.currency.trim().to_ascii_uppercase();
                if !cur.is_empty() {
                    *row.non_usd_subtotals.entry(cur).or_default() += cost;
                }
            }
        } else {
            row.unpriced_lines += 1;
        }
    }
    for qty in r.print_3d.iter().map(|p| p.quantity).chain(r.cnc_laser.iter().map(|m| m.quantity)).chain(r.pcb_fab.iter().map(|b| b.quantity)) {
        let row = buckets.entry(CostCategory::Fabrication).or_insert_with(|| CategoryCostRow { category: CostCategory::Fabrication, ..Default::default() });
        row.line_items += 1;
        row.total_quantity += qty;
        row.unpriced_lines += 1;
    }
    finalize_category_breakdown(buckets)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(vendor: &str, currency: &str, order: Option<f64>) -> BuyItem {
        BuyItem {
            catalog_path: None,
            trust: None,
            catalog_match: None,
            id: format!("{vendor}:x"),
            name: "x".into(),
            category: BuyCategory::Mechanical,
            family: None,
            manufacturer: None,
            mpn: None,
            or_equal: None,
            vendor: vendor.into(),
            has_vendor: vendor != UNMATCHED_VENDOR,
            sku: Some("1".into()),
            quantity: 2,
            packs_to_order: None,
            min_order_qty: None,
            pack_qty: None,
            price: order.map(|o| ObservedPrice {
                currency: currency.into(),
                basis: PriceBasis::Each,
                unit_price: Some(o / 2.0),
                pack_price: None,
                pack_qty: None,
                observed_at: None,
                note: None,
            }),
            price_tiers: Vec::new(),
            tier_metadata: None,
            offer_index: 0,
            extended_cost: order,
            order_cost: order,
            purchase_url: None,
            lookup_url: None,
            footprint: None,
            designators: Vec::new(),
            unit_mass_g: None,
            mass_estimate: None,
            total_mass_g: None,
            instance_paths: Vec::new(),
            alternate_suppliers: Vec::new(),
            source: "catalog_scope".into(),
            source_ref_in_definition: false,
            notes: None,
            design_notes: Vec::new(),
            shop_prep: None,
            cuts_mm: Vec::new(),
            purchase_hold: None,
            discontinued: None,
            ended_numbers: Vec::new(),
            stock_requirement: None,
            on_bench: None,
            image_url: None,
            status: None,
        }
    }

    #[test]
    fn vendor_groups_sort_by_cost_with_unmatched_last_and_currencies_apart() {
        let g = vendor_groups(vec![
            line(UNMATCHED_VENDOR, "USD", None),
            line("Cheap", "USD", Some(2.0)),
            line("Dear", "USD", Some(50.0)),
            line("Evelta", "INR", Some(7245.0)),
            line("Dear", "USD", None),
        ]);
        assert_eq!(g.iter().map(|g| g.vendor.as_str()).collect::<Vec<_>>(), vec!["Dear", "Cheap", "Evelta", UNMATCHED_VENDOR]);
        assert_eq!((g[0].order_subtotal_usd, g[0].priced_lines, g[0].unpriced_lines, g[0].total_quantity), (Some(50.0), 1, 1, 4));
        assert_eq!((g[2].order_subtotal_usd, g[2].non_usd_subtotals.get("INR").copied()), (None, Some(7245.0)));
        assert!(!g[3].matched_vendor);
    }
}
