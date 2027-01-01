//! Deterministic procurement optimizer & diagnostics:
//! 1. Price-break opportunity tracking (applied live bumps + nearby bulk breaks).
//! 2. Alternate-supplier & live runner-up comparisons (cheaper alternates & OOS substitutes,
//!    with exact pack-size rounding and currency normalization).
//! 3. Split-shipping vs single-vendor consolidation math (exact break-even shipping threshold
//!    plus transparent small-parcel reference threshold; never modifies firm/observed subtotals).
//! 4. Fabrication batch discount rollups (comparing qty=1 vs qty=N in `quantity_breaks`).
//! 5. Explicit out-of-stock and unquoted line diagnostics across all vendors.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::bom::{AlternateSupplier, BuyItem, normalize_currency, recompute_alternate_costs};
use crate::parts_ui::canonical_vendor;
use crate::schema::{
    AlternateSuggestion, FabBatchDiscount, OutOfStockLine, PriceBreakSuggestion, PriceFreshness, ProcurementHandoff, ProcurementItem, ProcurementOptimization, UnquotedLine,
    VendorConsolidation, round_money,
};
use crate::suppliers::LiveAlternate;

/// Reference US small-parcel shipping cost used solely to evaluate whether eliminating a
/// separate vendor shipment saves net money. Never added into firm or observed part subtotals.
pub const DEFAULT_REFERENCE_SHIPPING_USD: f64 = 7.99;

/// Exact order quantity, pack size, order cost, and normalized currency for an [`AlternateSupplier`]
/// given `design_qty` pieces (respecting pack rounding, `min_order_qty`, and `min_packs`).
pub(crate) fn evaluate_alternate_offer(alt: &AlternateSupplier, design_qty: usize) -> (usize, Option<usize>, Option<f64>, Option<String>) {
    let (order_qty, pack_qty, _, order_cost, cur) = recompute_alternate_costs(alt, design_qty);
    (order_qty, pack_qty, order_cost, cur)
}

/// Extract fabrication batch-discount savings from any custom fabrication handoff whose
/// `quantity_breaks` include a `quantity == 1` baseline and a `quantity > 1` batch tier.
pub(super) fn collect_fab_batch_discounts(custom: &[ProcurementHandoff]) -> Vec<FabBatchDiscount> {
    let mut out = Vec::new();
    for h in custom {
        let Some(single_break) = h.pricing.quantity_breaks.iter().find(|b| b.quantity == 1) else {
            continue;
        };
        if !single_break.unit_price.is_finite() || single_break.unit_price <= 0.0 {
            continue;
        }
        for item in &h.items {
            if item.quantity <= 1 {
                continue;
            }
            let Some(batch_total) = item.order_cost.or(h.pricing.order_total).filter(|t| t.is_finite() && *t > 0.0) else {
                continue;
            };
            let cur = item.currency.as_deref().or(h.pricing.currency.as_deref()).map(normalize_currency).filter(|c| !c.is_empty()).unwrap_or_else(|| "USD".to_owned());
            let single_cur = normalize_currency(&single_break.currency);
            if !single_cur.is_empty() && single_cur != cur {
                continue;
            }
            let linear_total = round_money(single_break.unit_price * item.quantity as f64);
            let batch_total = round_money(batch_total);
            let savings = round_money(linear_total - batch_total);
            if savings <= 0.0 {
                continue;
            }
            let batch_unit_price = item.unit_price.filter(|u| u.is_finite() && *u > 0.0).unwrap_or_else(|| round_money(batch_total / item.quantity as f64));
            let savings_pct = crate::bom::BatchScalingSummary::compute_pct(linear_total, savings);
            out.push(FabBatchDiscount {
                vendor: h.vendor.clone(),
                part_name: item.name.clone(),
                quantity: item.quantity,
                single_unit_price: round_money(single_break.unit_price),
                batch_unit_price: round_money(batch_unit_price),
                linear_total,
                batch_total,
                savings,
                savings_pct,
                currency: cur,
                freshness: item.price_freshness,
            });
        }
    }
    out
}

/// Build the full deterministic [`ProcurementOptimization`] analysis across COTS & custom handoffs.
pub(super) fn build_optimization(
    bom_items: &HashMap<String, &BuyItem>,
    handoffs: &[ProcurementHandoff],
    custom: &[ProcurementHandoff],
    live_alternates: &[LiveAlternate],
    reference_shipping_usd: f64,
) -> Option<ProcurementOptimization> {
    let mut opt = ProcurementOptimization::default();

    // Map `(item_id) -> Vec<&LiveAlternate>` for live runner-ups.
    let mut live_alt_by_id: HashMap<&str, Vec<&LiveAlternate>> = HashMap::new();
    for la in live_alternates {
        live_alt_by_id.entry(la.item_id.as_str()).or_default().push(la);
    }

    // 1. Price-break opportunities (applied bumps from live_item notes + custom fab next-breaks).
    collect_price_break_opportunities(handoffs, custom, &mut opt.price_break_opportunities);

    // 2. Alternate suggestions (live runner-ups + cheaper or OOS catalog alternate_suppliers).
    for h in handoffs {
        for item in h.items.iter().filter(|i| i.purchase_hold.is_none()) {
            let cur_norm = item.currency.as_deref().map(normalize_currency).filter(|c| !c.is_empty());

            // 2a. Live runner-up comparisons from multi-distributor selection.
            if let Some(las) = live_alt_by_id.get(item.id.as_str()) {
                for la in las {
                    let alt_cur = la.alt_currency.as_deref().map(normalize_currency).filter(|c| !c.is_empty());
                    let same_cur = cur_norm.is_some() && cur_norm == alt_cur;
                    let savings = match (same_cur, item.order_cost, la.alt_order_cost) {
                        (true, Some(cur_c), Some(alt_c)) => Some(round_money(cur_c - alt_c)),
                        _ => None,
                    };
                    let reason = match (item.in_stock, la.alt_in_stock) {
                        (Some(true), Some(false)) => format!("{} is in stock; {} is out of stock (kept as runner-up).", h.vendor, la.alt_vendor),
                        _ => format!("Live comparison: selected {} over {} for the same exact part.", h.vendor, la.alt_vendor),
                    };
                    opt.alternate_suggestions.push(AlternateSuggestion {
                        item_id: item.id.clone(),
                        item_name: item.name.clone(),
                        current_vendor: h.vendor.clone(),
                        current_sku: item.sku.clone(),
                        current_order_cost: item.order_cost,
                        current_currency: cur_norm.clone(),
                        current_in_stock: item.in_stock,
                        alt_vendor: la.alt_vendor.clone(),
                        alt_sku: la.alt_sku.clone(),
                        alt_url: la.alt_url.clone(),
                        alt_order_qty: la.alt_order_qty,
                        alt_pack_qty: None,
                        alt_order_cost: la.alt_order_cost,
                        alt_currency: alt_cur,
                        alt_in_stock: la.alt_in_stock,
                        savings,
                        same_vendor_variant: false,
                        reason,
                    });
                }
            }

            // 2b. Catalog `alternate_suppliers` (cheaper alternates or OOS substitutes).
            if let Some(src) = bom_items.get(item.id.as_str()) {
                for alt in src.alternate_suppliers.iter().filter(|a| a.interchangeable) {
                    let alt_vendor = canonical_vendor(&alt.vendor);
                    if crate::bom::holds::is_unsourced(&alt_vendor) {
                        continue;
                    }
                    let same_vendor = alt_vendor.eq_ignore_ascii_case(&h.vendor);
                    let same_sku = same_vendor && alt.sku.as_deref().is_some_and(|s| item.sku.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(s)));
                    if same_sku {
                        continue;
                    }
                    let (alt_order_qty, alt_pack_qty, alt_cost, alt_cur) = evaluate_alternate_offer(alt, item.quantity);
                    let is_oos = item.in_stock == Some(false);
                    let same_cur = cur_norm.is_some() && cur_norm == alt_cur;
                    let savings = match (same_cur, item.order_cost, alt_cost) {
                        (true, Some(cur_c), Some(a_c)) if a_c < cur_c - 0.005 => Some(round_money(cur_c - a_c)),
                        _ => None,
                    };
                    let unpriced_current_has_priced_alt = item.order_cost.is_none() && alt_cost.is_some();

                    if is_oos || savings.is_some() || unpriced_current_has_priced_alt {
                        let reason = if is_oos {
                            format!("{} is out of stock; {} lists alternate SKU {}.", h.vendor, alt_vendor, alt.sku.as_deref().unwrap_or("-"))
                        } else if let Some(sav) = savings {
                            let c = cur_norm.as_deref().unwrap_or("USD");
                            if same_vendor {
                                format!("Saves {sav:.2} {c} via alternate {} SKU (confirm finish/material compatibility).", alt_vendor)
                            } else {
                                format!("Saves {sav:.2} {c} at {alt_vendor} for qty {}.", item.quantity)
                            }
                        } else {
                            format!("Current line is unpriced; {alt_vendor} has an observed catalog price.")
                        };
                        opt.alternate_suggestions.push(AlternateSuggestion {
                            item_id: item.id.clone(),
                            item_name: item.name.clone(),
                            current_vendor: h.vendor.clone(),
                            current_sku: item.sku.clone(),
                            current_order_cost: item.order_cost,
                            current_currency: cur_norm.clone(),
                            current_in_stock: item.in_stock,
                            alt_vendor,
                            alt_sku: alt.sku.clone(),
                            alt_url: alt.url.clone(),
                            alt_order_qty,
                            alt_pack_qty,
                            alt_order_cost: alt_cost,
                            alt_currency: alt_cur,
                            alt_in_stock: None,
                            savings,
                            same_vendor_variant: same_vendor,
                            reason,
                        });
                    }
                }
            }
        }
    }

    // Sort alternates deterministically: OOS substitutes first, then cross-vendor before same-vendor,
    // then largest savings first, then item name + vendor.
    opt.alternate_suggestions.sort_by(|a, b| {
        let oos_a = a.current_in_stock == Some(false);
        let oos_b = b.current_in_stock == Some(false);
        oos_b
            .cmp(&oos_a)
            .then_with(|| a.same_vendor_variant.cmp(&b.same_vendor_variant))
            .then_with(|| b.savings.unwrap_or(-1.0).total_cmp(&a.savings.unwrap_or(-1.0)))
            .then_with(|| a.item_name.cmp(&b.item_name))
            .then_with(|| a.alt_vendor.cmp(&b.alt_vendor))
            .then_with(|| a.alt_sku.cmp(&b.alt_sku))
    });

    // 3. Split-shipping vs single-vendor consolidation analysis across matched COTS vendors.
    opt.consolidation_opportunities = analyze_vendor_consolidation(handoffs, bom_items, &live_alt_by_id, reference_shipping_usd);

    // 4. Out-of-stock & unquoted line diagnostics across ALL COTS and custom fab handoffs.
    collect_attention_diagnostics(handoffs, custom, &opt.alternate_suggestions, &mut opt.out_of_stock_items, &mut opt.unquoted_items);

    (!opt.is_empty()).then_some(opt)
}

fn collect_price_break_opportunities(handoffs: &[ProcurementHandoff], custom: &[ProcurementHandoff], out: &mut Vec<PriceBreakSuggestion>) {
    // Detect applied live distributor price-break optimizations emitted by `live_item()`.
    for h in handoffs {
        for item in &h.items {
            for note in &item.notes {
                if let Some(parsed) = parse_applied_price_break_note(note, item, &h.vendor) {
                    out.push(parsed);
                }
            }
        }
    }
    // Detect nearby custom-fab quantity breaks that lower unit cost significantly (>= 10% unit drop
    // within 2x quantity, or strictly cheaper total).
    for h in custom {
        if h.pricing.quantity_breaks.len() < 2 {
            continue;
        }
        for item in &h.items {
            let Some(cur_total) = item.order_cost.or(h.pricing.order_total).filter(|t| t.is_finite() && *t > 0.0) else {
                continue;
            };
            let cur_unit = item.unit_price.filter(|u| u.is_finite() && *u > 0.0).unwrap_or(cur_total / item.quantity.max(1) as f64);
            let cur = item.currency.as_deref().or(h.pricing.currency.as_deref()).map(normalize_currency).filter(|c| !c.is_empty()).unwrap_or_else(|| "USD".to_owned());
            for qb in &h.pricing.quantity_breaks {
                if qb.quantity <= item.quantity {
                    continue;
                }
                let qb_cur = normalize_currency(&qb.currency);
                if !qb_cur.is_empty() && qb_cur != cur {
                    continue;
                }
                if qb.subtotal < cur_total {
                    let savings = round_money(cur_total - qb.subtotal);
                    out.push(PriceBreakSuggestion {
                        item_id: item.id.clone(),
                        item_name: item.name.clone(),
                        vendor: h.vendor.clone(),
                        sku: item.sku.clone(),
                        design_qty: item.quantity,
                        order_qty: item.order_quantity,
                        suggested_qty: qb.quantity,
                        current_total: round_money(cur_total),
                        suggested_total: round_money(qb.subtotal),
                        savings,
                        currency: cur.clone(),
                        applied: false,
                        note: format!(
                            "Ordering qty {} ({:.2} {cur} ea) costs {:.2} {cur} total vs {:.2} {cur} at qty {} (saves {:.2} {cur}).",
                            qb.quantity, qb.unit_price, qb.subtotal, cur_total, item.quantity, savings
                        ),
                    });
                    break;
                } else if qb.quantity <= item.quantity.saturating_mul(2) && qb.unit_price <= cur_unit * 0.85 {
                    let drop_pct = ((1.0 - qb.unit_price / cur_unit) * 100.0).round();
                    out.push(PriceBreakSuggestion {
                        item_id: item.id.clone(),
                        item_name: item.name.clone(),
                        vendor: h.vendor.clone(),
                        sku: item.sku.clone(),
                        design_qty: item.quantity,
                        order_qty: item.order_quantity,
                        suggested_qty: qb.quantity,
                        current_total: round_money(cur_total),
                        suggested_total: round_money(qb.subtotal),
                        savings: 0.0,
                        currency: cur.clone(),
                        applied: false,
                        note: format!(
                            "Nearby break at qty {}: unit price drops {drop_pct:.0}% from {:.2} to {:.2} {cur} ea (total {:.2} {cur}).",
                            qb.quantity, cur_unit, qb.unit_price, qb.subtotal
                        ),
                    });
                    break;
                }
            }
        }
    }
}

fn parse_applied_price_break_note(note: &str, item: &ProcurementItem, vendor: &str) -> Option<PriceBreakSuggestion> {
    let (applied, rest) = if let Some((_, r)) = note.split_once("price-break optimization: ordering ") {
        (true, r)
    } else if let Some((_, r)) = note.split_once("price-break opportunity: ordering ") {
        (false, r)
    } else {
        return None;
    };
    let (opt_s, rest) = rest.split_once(" instead of ")?;
    let (base_s, rest) = rest.split_once(" at ")?;
    let (_, after_saves) = rest.split_once(" saves ")?;
    let (sav_s, _) = after_saves.split_once(' ')?;
    let opt_qty: usize = opt_s.trim().parse().ok()?;
    let base_qty: usize = base_s.trim().parse().ok()?;
    let savings: f64 = sav_s.trim().parse().ok()?;
    let item_cost = item.order_cost?;
    let (current_total, suggested_total) =
        if applied { (round_money(item_cost + savings), round_money(item_cost)) } else { (round_money(item_cost), round_money((item_cost - savings).max(0.0))) };
    let currency = item.currency.as_deref().map(normalize_currency).filter(|c| !c.is_empty()).unwrap_or_else(|| "USD".to_owned());
    Some(PriceBreakSuggestion {
        item_id: item.id.clone(),
        item_name: item.name.clone(),
        vendor: vendor.to_owned(),
        sku: item.sku.clone(),
        design_qty: item.quantity,
        order_qty: base_qty,
        suggested_qty: opt_qty,
        current_total,
        suggested_total,
        savings: round_money(savings),
        currency,
        applied,
        note: note.to_owned(),
    })
}

/// Evaluate whether every line in a small COTS vendor handoff `V_from` can be absorbed into
/// another COTS vendor `V_to` already present in the order, computing exact split vs consolidated
/// USD part totals and the exact shipping break-even threshold.
fn analyze_vendor_consolidation(
    handoffs: &[ProcurementHandoff],
    bom_items: &HashMap<String, &BuyItem>,
    live_alt_by_id: &HashMap<&str, Vec<&LiveAlternate>>,
    reference_shipping_usd: f64,
) -> Vec<VendorConsolidation> {
    let active_vendors: BTreeSet<String> = handoffs.iter().filter(|h| !crate::bom::holds::is_unsourced(&h.vendor)).map(|h| canonical_vendor(&h.vendor)).collect();
    if active_vendors.len() < 2 {
        return Vec::new();
    }

    let mut candidates = Vec::new();
    for from_h in handoffs {
        let from_vendor = canonical_vendor(&from_h.vendor);
        if crate::bom::holds::is_unsourced(&from_vendor) || from_h.items.is_empty() {
            continue;
        }
        // Only evaluate consolidation when every item in `from_h` has a known USD order cost.
        let mut split_total = 0.0;
        let mut all_usd_priced = true;
        for item in &from_h.items {
            match (item.order_cost, item.currency.as_deref().map(normalize_currency).as_deref()) {
                (Some(c), Some("USD")) if c.is_finite() && c >= 0.0 => split_total += c,
                _ => {
                    all_usd_priced = false;
                    break;
                }
            }
        }
        if !all_usd_priced {
            continue;
        }
        split_total = round_money(split_total);

        // Try absorbing ALL items of `from_h` into each other active vendor `to_vendor`.
        let mut best_target: Option<VendorConsolidation> = None;
        for to_vendor in &active_vendors {
            if to_vendor == &from_vendor {
                continue;
            }
            let mut consolidated_total = 0.0;
            let mut all_covered = true;
            for item in &from_h.items {
                let Some(alt_usd) = best_usd_alternate_at_vendor(item, to_vendor, bom_items.get(item.id.as_str()).copied(), live_alt_by_id.get(item.id.as_str())) else {
                    all_covered = false;
                    break;
                };
                consolidated_total += alt_usd;
            }
            if !all_covered {
                continue;
            }
            consolidated_total = round_money(consolidated_total);
            let parts_delta = round_money(consolidated_total - split_total);
            let breakeven = round_money(parts_delta.max(0.0));
            let net_savings = round_money(reference_shipping_usd - parts_delta);
            if net_savings <= 0.0 {
                continue;
            }
            let recommendation = if parts_delta <= 0.0 {
                format!(
                    "Consolidate {} ({} line(s)) into {to_vendor}: saves ${:.2} in parts AND eliminates 1 separate shipment.",
                    from_vendor,
                    from_h.items.len(),
                    round_money(-parts_delta)
                )
            } else {
                format!(
                    "Consolidate {} ({} line(s)) into {to_vendor}: +${parts_delta:.2} in parts eliminates 1 shipment (saves money whenever {from_vendor} shipping exceeds ${breakeven:.2}; est. net ${net_savings:.2} saved at ${reference_shipping_usd:.2} ref shipping).",
                    from_vendor,
                    from_h.items.len()
                )
            };
            let cand = VendorConsolidation {
                from_vendor: from_vendor.clone(),
                to_vendor: to_vendor.clone(),
                line_count: from_h.items.len(),
                items: from_h.items.iter().map(|i| i.name.clone()).collect(),
                split_parts_usd: split_total,
                consolidated_parts_usd: consolidated_total,
                parts_delta_usd: parts_delta,
                breakeven_shipping_usd: breakeven,
                reference_shipping_usd: round_money(reference_shipping_usd),
                estimated_net_savings_usd: net_savings,
                recommendation,
            };
            let replace = best_target.as_ref().is_none_or(|b| cand.estimated_net_savings_usd > b.estimated_net_savings_usd);
            if replace {
                best_target = Some(cand);
            }
        }
        if let Some(target) = best_target {
            candidates.push(target);
        }
    }

    candidates.sort_by(|a, b| b.estimated_net_savings_usd.total_cmp(&a.estimated_net_savings_usd).then_with(|| a.from_vendor.cmp(&b.from_vendor)));
    // Keep the highest savings first. Several sources can share a destination,
    // but a destination must keep its shipment and each source can disappear only once.
    let mut destinations = BTreeSet::new();
    let mut eliminated: BTreeSet<String> = BTreeSet::new();
    let mut kept = Vec::new();
    for c in candidates {
        if eliminated.contains(&c.to_vendor) || eliminated.contains(&c.from_vendor) || destinations.contains(&c.from_vendor) {
            continue;
        }
        destinations.insert(c.to_vendor.clone());
        eliminated.insert(c.from_vendor.clone());
        kept.push(c);
    }
    kept
}

fn best_usd_alternate_at_vendor(item: &ProcurementItem, target_vendor: &str, bom_item: Option<&BuyItem>, live_alts: Option<&Vec<&LiveAlternate>>) -> Option<f64> {
    let mut best: Option<f64> = None;
    let mut consider = |cost: f64| {
        if cost.is_finite() && cost >= 0.0 && best.is_none_or(|b| cost < b) {
            best = Some(round_money(cost));
        }
    };
    if let Some(las) = live_alts {
        for la in las {
            if canonical_vendor(&la.alt_vendor) == target_vendor
                && la.alt_in_stock != Some(false)
                && la.alt_currency.as_deref().map(normalize_currency).as_deref() == Some("USD")
                && let Some(c) = la.alt_order_cost
            {
                consider(c);
            }
        }
    }
    if let Some(src) = bom_item {
        for alt in src.alternate_suppliers.iter().filter(|a| a.interchangeable) {
            if canonical_vendor(&alt.vendor) == target_vendor {
                let (_, _, cost, cur) = evaluate_alternate_offer(alt, item.quantity);
                if cur.as_deref() == Some("USD")
                    && let Some(c) = cost
                {
                    consider(c);
                }
            }
        }
    }
    best
}

fn collect_attention_diagnostics(
    handoffs: &[ProcurementHandoff],
    custom: &[ProcurementHandoff],
    alts: &[AlternateSuggestion],
    out_of_stock: &mut Vec<OutOfStockLine>,
    unquoted: &mut Vec<UnquotedLine>,
) {
    let mut alt_labels: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for a in alts {
        if a.alt_in_stock == Some(false) {
            continue;
        }
        let price = match (a.alt_order_cost, a.alt_currency.as_deref()) {
            (Some(c), Some(cur)) => format!(", {c:.2} {cur}"),
            _ => String::new(),
        };
        let sku = a.alt_sku.as_deref().unwrap_or("-");
        let label = format!("{} `{sku}`{price}", a.alt_vendor);
        let entry = alt_labels.entry(a.item_id.as_str()).or_default();
        if !entry.contains(&label) {
            entry.push(label);
        }
    }

    for (h, is_custom) in handoffs.iter().map(|h| (h, false)).chain(custom.iter().map(|h| (h, true))) {
        let handoff_cart_priced = matches!(h.pricing.freshness, PriceFreshness::LiveQuote | PriceFreshness::LiveStorePrice) && h.pricing.order_total.is_some();
        for item in &h.items {
            if item.in_stock == Some(false) {
                out_of_stock.push(OutOfStockLine {
                    vendor: h.vendor.clone(),
                    item_id: item.id.clone(),
                    name: item.name.clone(),
                    sku: item.sku.clone(),
                    mpn: item.mpn.clone(),
                    quantity: item.quantity,
                    order_quantity: item.order_quantity,
                    url: item.url.clone(),
                    suggested_alternates: alt_labels.get(item.id.as_str()).cloned().unwrap_or_default(),
                });
            }
            let item_priced =
                item.order_cost.is_some() && matches!(item.price_freshness, PriceFreshness::LiveQuote | PriceFreshness::LiveStorePrice | PriceFreshness::ObservedCatalog);
            // A held line wants its question answered, not a quote by a number that may be wrong.
            if !item_priced && !handoff_cart_priced && item.purchase_hold.is_none() {
                let reason = if crate::bom::holds::is_unsourced(&h.vendor) {
                    "unmatched_vendor"
                } else if h.preflight.credentials_required {
                    "credentials_required"
                } else if item.price_freshness == PriceFreshness::BudgetaryEstimate || h.pricing.freshness == PriceFreshness::BudgetaryEstimate {
                    "budgetary_estimate_only"
                } else if is_custom {
                    "quote_required_fab"
                } else {
                    "missing_catalog_price"
                };
                unquoted.push(UnquotedLine {
                    vendor: h.vendor.clone(),
                    item_id: item.id.clone(),
                    name: item.name.clone(),
                    sku: item.sku.clone(),
                    mpn: item.mpn.clone(),
                    quantity: item.quantity,
                    url: item.url.clone(),
                    reason: reason.to_owned(),
                });
            }
        }
    }
}
