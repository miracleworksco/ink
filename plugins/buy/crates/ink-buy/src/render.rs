//! Human-readable Markdown rendering and file export for [`OrderPacket`] and [`ProcurementHandoff`].

use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::bom::markdown;
use crate::bom::parts_ui::pack_note;
use crate::bom::{
    AttentionChecklistItem, BomReport, BuildPacket, BuildPacketBenchLine, BuildPacketVendor, BuildPacketVendorLine, SourcingReadiness, VendorCartLine, build_fab_schedule_from_bom,
    compute_critical_path, compute_mass_coverage_from_bom, compute_sourcing_readiness, estimate_custom_fab_parts, normalize_currency, render_build_packet_html,
    render_build_packet_markdown, render_vendor_cart_csvs, summarize_harness_entries,
};
use crate::schema::{
    FabBatchDiscount, Had, HandoffAction, OrderPacket, PreflightStatus, PriceFreshness, ProcurementHandoff, ProcurementItem, ProcurementOptimization, round_money,
};

pub use crate::render_html::render_order_packet_html;

/// Render a complete [`OrderPacket`] as a crisp, buyer-ready Markdown packet.
pub fn render_order_packet_markdown(packet: &OrderPacket) -> String {
    let mut md = String::new();
    let batch_title = if packet.summary.batch_units > 1 { format!(" ({} units)", packet.summary.batch_units) } else { String::new() };
    let _ = writeln!(md, "# Ink Order Packet — {}{batch_title}", packet.assembly_name);
    let _ = writeln!(md);
    if let Some(headline) = packet.summary.incomplete_headline() {
        let see = if packet.unclassified.is_empty() { "review them in `ink bom`" } else { "see Unclassified Parts below" };
        let _ = writeln!(md, "> **{headline}.** Every count and total below leaves them out; {see}.");
        for w in packet.summary.wires_not_cut.iter().flatten() {
            let _ = writeln!(md, ">\n> Do not cut {}: {}.", crate::bom::markdown::text(&w.wire), crate::bom::markdown::text(&w.why));
        }
        let _ = writeln!(md);
    }
    let _ = writeln!(
        md,
        "> **Safety:** No paid order has been placed (`order_placed: {}`, `payment_submitted: {}`). Human review and checkout approval are required.",
        packet.safety.order_placed, packet.safety.payment_submitted
    );
    let _ = writeln!(md);
    let _ = writeln!(md, "> **{}**", crate::schema::NOT_CHECKED);
    let _ = writeln!(md);
    let _ = writeln!(md, "- **Source:** {}", markdown::code(&packet.source_file));
    if let Some(line) = markdown::made_with(packet.made_with.as_ref()) {
        let _ = writeln!(md, "{line}");
    }
    let _ = writeln!(md, "- **Network mode:** {}", if packet.live_network_used { "live vendor checks enabled" } else { "offline (pass `--live` for live carts & specs)" });
    if let Some(hold) = packet.summary.procurement_hold() {
        let _ = writeln!(md, "- **{hold}**");
    }
    for warning in &packet.summary.stock_warnings {
        let _ = writeln!(md, "- {warning}");
    }
    let _ = writeln!(
        md,
        "- **Totals to order:** {} COTS vendor handoff(s), {} custom fab handoff(s), {} line(s), {} qty",
        packet.summary.vendor_handoffs, packet.summary.custom_fab_handoffs, packet.summary.total_items_to_buy, packet.summary.total_qty_to_buy
    );
    if packet.summary.vendor_handoffs > 1 && !packet.summary.vendor_split_note.is_empty() {
        let _ = writeln!(md, "- {}", packet.summary.vendor_split_note);
    }
    if packet.summary.unclassified_parts > 0 {
        let where_to = if packet.unclassified.iter().any(|u| !u.fixes.is_empty()) { "not in this order; fixes below" } else { "review in `ink bom`" };
        let _ = writeln!(md, "- **Unclassified parts:** {} ({where_to})", packet.summary.unclassified_parts);
    }
    if let Some(cost) = packet.summary.cost_note() {
        let _ = writeln!(md, "- **Cost known:** {cost}");
    }
    let to_make = packet.custom_fabrication.iter().flat_map(|h| &h.items).filter(|i| i.source.as_ref().is_some_and(|s| s.how == Had::Make)).map(|i| i.quantity).sum::<usize>();
    let made = [(to_make, "part"), (packet.summary.solder_joints, "solder joint")];
    let made: Vec<String> = made.into_iter().filter(|(n, _)| *n > 0).map(|(n, what)| format!("{n} {what}{}", if n == 1 { "" } else { "s" })).collect();
    if !made.is_empty() {
        let _ = writeln!(md, "- **Make this:** {}", made.join(", "));
    }
    if packet.summary.live_priced_usd > 0.0 {
        let _ = writeln!(md, "- **Live verified USD subtotal:** ${:.2} (excluding shipping/tax)", packet.summary.live_priced_usd);
    }
    if packet.summary.observed_catalog_usd > 0.0 {
        let _ = writeln!(md, "- **Observed catalog USD subtotal:** ${:.2} (static catalog snapshot — verify before checkout)", packet.summary.observed_catalog_usd);
    }
    if !packet.summary.non_usd_subtotals.is_empty() {
        let parts: Vec<String> = packet.summary.non_usd_subtotals.iter().map(|(cur, amt)| format!("{amt:.2} {cur}")).collect();
        let _ = writeln!(md, "- **Other currencies subtotal:** {} (verify exchange rates before checkout)", parts.join(", "));
    }
    if packet.summary.budgetary_estimate_usd > 0.0 {
        let _ = writeln!(md, "- **Budgetary estimate USD subtotal:** ${:.2} (vendor estimator range midpoint — not a firm quote)", packet.summary.budgetary_estimate_usd);
    }
    if packet.summary.quote_required_handoffs > 0 {
        let _ = writeln!(md, "- **Quote-required handoffs:** {} (no estimated/fabricated prices)", packet.summary.quote_required_handoffs);
    }
    let cots_lines = packet.handoffs.iter().map(|h| h.items.len()).sum::<usize>();
    let unpriced_cots = packet.handoffs.iter().flat_map(|h| &h.items).filter(|i| i.order_cost.is_none()).count();
    if unpriced_cots > 0 {
        let _ = writeln!(md, "- **Unpriced COTS lines:** {unpriced_cots} of {cots_lines} have no verified catalog or live price (shown as —). Confirm pricing with a supplier.");
    }
    if let Some(hs) = &packet.summary.harness_summary {
        let _ = writeln!(
            md,
            "- **Harness cut list:** {} harness(es), {} conductor(s), {:.1} mm ({:.2} m / {:.1} ft) total spool length",
            hs.harness_count,
            hs.total_conductors,
            hs.total_spool_length_mm,
            hs.total_spool_length_mm / 1000.0,
            hs.total_spool_length_mm / 304.8
        );
    }
    if let Some(bs) = &packet.summary.batch_scaling {
        markdown::write_batch_scaling(&mut md, bs);
    }
    if !packet.summary.fab_batch_discounts.is_empty() {
        write_fab_batch_discounts_md(&mut md, &packet.summary.fab_batch_discounts);
    }
    if !packet.summary.category_breakdown.is_empty() {
        markdown::write_category_breakdown(&mut md, &packet.summary.category_breakdown);
    }
    if let Some(est) = &packet.summary.custom_fab_estimate {
        markdown::write_custom_fab_estimate(&mut md, est);
    }
    if let Some(opt) = &packet.optimization {
        write_optimization_md(&mut md, opt);
    }
    if !packet.unclassified.is_empty() {
        let _ = writeln!(md);
        let _ = writeln!(md, "## Unclassified Parts (Not In This Order)");
        let _ = writeln!(md);
        let joints = crate::bom::solder_gap_note(packet.unclassified.iter().map(|u| (u.name.as_str(), u.quantity, &u.fixes[..])));
        if let Some(joints) = &joints {
            let _ = writeln!(md, "- {joints}");
        }
        for part in packet.unclassified.iter().filter(|u| !crate::bom::may_be_solder(&u.fixes)) {
            let _ = writeln!(md, "- **{}** ×{}: {}", part.name, part.quantity, part.reason);
            for fix in &part.fixes {
                let _ = writeln!(md, "  - {}: add `{}` — {}", fix.route, fix.add.join(" "), fix.effect);
            }
        }
    }

    if let Some(bench) = &packet.bench_subtracted
        && bench.subtracted_lines > 0
    {
        let _ = writeln!(md);
        let _ = writeln!(md, "## Bench Items Already Owned (Subtracted Automatically)");
        let _ = writeln!(md);
        let saved = if let Some(saving) = bench.saved_order_cost_usd.filter(|s| *s > 0.) { format!(", est. **${:.2}** saved", saving) } else { String::new() };
        let _ = writeln!(md, "Subtracted **{} line(s)** ({} pcs{saved}) from `{}`:", bench.subtracted_lines, bench.subtracted_qty, bench.profile_path);
        for item in &bench.subtracted_items {
            let sku = item.sku.as_deref().unwrap_or("-");
            let _ = writeln!(md, "- {}x **{}** ({}, SKU `{}`) — matched bench `{}` ({})", item.quantity, item.name, item.vendor, sku, item.bench_id, item.bench_name);
        }
    }

    if !packet.handoffs.is_empty() {
        let _ = writeln!(md);
        let _ = writeln!(md, "## Catalog Parts (COTS)");
        for handoff in &packet.handoffs {
            let _ = writeln!(md);
            write_handoff_section(&mut md, handoff);
        }
    }

    if !packet.custom_fabrication.is_empty() {
        let _ = writeln!(md);
        let _ = writeln!(md, "## Custom Fabrication Handoffs");
        for handoff in &packet.custom_fabrication {
            let _ = writeln!(md);
            write_handoff_section(&mut md, handoff);
        }
    }

    if !packet.harness_cut_list.is_empty() {
        markdown::write_harness_cut_list(&mut md, &packet.harness_cut_list, packet.summary.harness_summary.as_ref());
    }

    md
}

/// Render a single [`ProcurementHandoff`] as Markdown.
pub fn render_handoff_markdown(handoff: &ProcurementHandoff) -> String {
    let mut md = String::new();
    write_handoff_section(&mut md, handoff);
    md
}

/// Buy's own lines keep `->` readable; `<` is what would open raw HTML.
fn table_text(value: &str) -> String {
    value.replace('\\', "\\\\").replace('|', "\\|").replace('<', "&lt;").replace(['\r', '\n'], " ")
}

fn write_fab_batch_discounts_md(md: &mut String, discounts: &[FabBatchDiscount]) {
    let _ = writeln!(md);
    let _ = writeln!(md, "## Fabrication Batch Discounts");
    let _ = writeln!(md);
    let _ = writeln!(md, "| Vendor | Part | Qty | 1-Unit Price | Batch Unit | Linear Total | Batch Total | Savings | Freshness |");
    let _ = writeln!(md, "|---|---|---:|---:|---:|---:|---:|---:|---|");
    for d in discounts {
        let pct = d.savings_pct.map_or_else(String::new, |p| format!(" ({p:.1}%)"));
        let _ = writeln!(
            md,
            "| {} | {} | {} | {:.2} {} | {:.2} {} | {:.2} {} | {:.2} {} | {:.2} {}{pct} | `{}` |",
            table_text(&d.vendor),
            table_text(&d.part_name),
            d.quantity,
            d.single_unit_price,
            d.currency,
            d.batch_unit_price,
            d.currency,
            d.linear_total,
            d.currency,
            d.batch_total,
            d.currency,
            d.savings,
            d.currency,
            d.freshness.as_str()
        );
    }
}

fn write_optimization_md(md: &mut String, opt: &ProcurementOptimization) {
    let has_sourcing = !opt.price_break_opportunities.is_empty() || !opt.consolidation_opportunities.is_empty() || !opt.alternate_suggestions.is_empty();
    if has_sourcing {
        let _ = writeln!(md);
        let _ = writeln!(md, "## Optimization & Sourcing Insights");
        if !opt.price_break_opportunities.is_empty() {
            let _ = writeln!(md);
            let _ = writeln!(md, "### Price-Break Opportunities");
            for pb in &opt.price_break_opportunities {
                let tag = if pb.applied { "[APPLIED]" } else { "[TIP]" };
                let _ = writeln!(md, "- {tag} **{}** ({}): {}", table_text(&pb.item_name), table_text(&pb.vendor), pb.note);
            }
        }
        if !opt.consolidation_opportunities.is_empty() {
            let _ = writeln!(md);
            let _ = writeln!(md, "### Vendor Consolidation vs Split Shipping");
            for c in &opt.consolidation_opportunities {
                let _ = writeln!(md, "- **{} → {}** ({} line(s)): {}", table_text(&c.from_vendor), table_text(&c.to_vendor), c.line_count, c.recommendation);
            }
        }
        if !opt.alternate_suggestions.is_empty() {
            let _ = writeln!(md);
            let _ = writeln!(md, "### Alternate Vendor & SKU Comparisons");
            let _ = writeln!(md);
            let _ = writeln!(md, "| Part | Current | Alternate | Alt Order Qty | Alt Cost | Note |");
            let _ = writeln!(md, "|---|---|---|---:|---:|---|");
            for a in &opt.alternate_suggestions {
                let cur_sku = a.current_sku.as_deref().unwrap_or("-");
                let cur_price = money(a.current_order_cost, a.current_currency.as_deref());
                let alt_sku = a.alt_sku.as_deref().unwrap_or("-");
                let alt_price = money(a.alt_order_cost, a.alt_currency.as_deref());
                let _ = writeln!(
                    md,
                    "| {} | {} {} ({cur_price}) | {} {} | {} | {alt_price} | {} |",
                    table_text(&a.item_name),
                    table_text(&a.current_vendor),
                    markdown::cell_code(cur_sku),
                    table_text(&a.alt_vendor),
                    markdown::cell_code(alt_sku),
                    a.alt_order_qty,
                    table_text(&a.reason)
                );
            }
        }
    }

    if !opt.out_of_stock_items.is_empty() {
        let _ = writeln!(md);
        let _ = writeln!(md, "## Out-of-Stock Lines ({})", opt.out_of_stock_items.len());
        let _ = writeln!(md);
        for oos in &opt.out_of_stock_items {
            let sku = oos.sku.as_deref().or(oos.mpn.as_deref()).unwrap_or("-");
            let alts = if oos.suggested_alternates.is_empty() { "no alternate in catalog".to_owned() } else { format!("alternates: {}", oos.suggested_alternates.join(", ")) };
            let _ =
                writeln!(md, "- **{}** ({} at {}, need qty {}): OUT OF STOCK — {alts}", table_text(&oos.name), markdown::code(sku), table_text(&oos.vendor), oos.order_quantity);
        }
    }

    if !opt.unquoted_items.is_empty() {
        let mut by_reason: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
        for u in &opt.unquoted_items {
            *by_reason.entry(u.reason.as_str()).or_insert(0) += 1;
        }
        let breakdown: Vec<String> = by_reason.into_iter().map(|(r, n)| format!("{n} `{r}`")).collect();
        let _ = writeln!(md);
        let _ = writeln!(md, "## Unquoted / Unpriced Lines ({} — {})", opt.unquoted_items.len(), breakdown.join(", "));
        let _ = writeln!(md);
        let _ = writeln!(md, "| Vendor | Part | SKU / MPN | Qty | Reason |");
        let _ = writeln!(md, "|---|---|---|---:|---|");
        for u in &opt.unquoted_items {
            let code = u.sku.as_deref().or(u.mpn.as_deref()).unwrap_or("-");
            let _ = writeln!(md, "| {} | {} | {} | {} | {} |", table_text(&u.vendor), table_text(&u.name), markdown::cell_code(code), u.quantity, markdown::cell_code(&u.reason));
        }
    }
}

/// Build an enriched [`BuildPacket`] combining [`OrderPacket`] (live/offline vendor handoffs,
/// stock, freshness, lead times, bench subtractions, safety invariant) with the underlying
/// [`BomReport`] custom-part geometry, mass, and harness metadata.
pub fn build_packet_from_order_packet(packet: &OrderPacket, bom: &BomReport) -> BuildPacket {
    let units = packet.summary.batch_units.max(1);
    let mut vendors = Vec::new();
    let mut cots_line_count = 0usize;
    let mut cots_total_qty = 0usize;
    let mut cots_priced_lines = 0usize;
    let mut cots_unpriced_lines = 0usize;
    let mut cots_live_usd = 0.0;
    let mut cots_observed_usd = 0.0;
    let mut cots_non_usd: BTreeMap<String, f64> = BTreeMap::new();

    for h in &packet.handoffs {
        let mut lines = Vec::with_capacity(h.items.len());
        let mut g_usd = 0.0;
        let mut has_usd = false;
        let mut g_non_usd: BTreeMap<String, f64> = BTreeMap::new();
        let mut g_priced = 0usize;
        let mut g_design_qty = 0usize;

        for item in &h.items {
            cots_line_count += 1;
            cots_total_qty += item.quantity;
            g_design_qty += item.quantity;
            let cur = item.currency.as_deref().map(normalize_currency).filter(|c| !c.is_empty());
            let verified = matches!(item.price_freshness, PriceFreshness::LiveQuote | PriceFreshness::LiveStorePrice | PriceFreshness::ObservedCatalog);
            if verified && let (Some(cost), Some(c)) = (item.order_cost.filter(|x| x.is_finite() && *x >= 0.0), cur.as_deref()) {
                g_priced += 1;
                cots_priced_lines += 1;
                let here = item.purchase_hold.is_none();
                if c == "USD" {
                    if here {
                        g_usd += cost;
                        has_usd = true;
                    }
                    if matches!(item.price_freshness, PriceFreshness::LiveQuote | PriceFreshness::LiveStorePrice) {
                        cots_live_usd += cost;
                    } else {
                        cots_observed_usd += cost;
                    }
                } else {
                    if here {
                        *g_non_usd.entry(c.to_owned()).or_default() += cost;
                    }
                    *cots_non_usd.entry(c.to_owned()).or_default() += cost;
                }
            } else {
                cots_unpriced_lines += 1;
            }
            lines.push(
                BuildPacketVendorLine {
                    name: item.name.clone(),
                    sku: item.sku.clone(),
                    manufacturer: item.manufacturer.clone(),
                    mpn: item.mpn.clone(),
                    or_equal: item.or_equal.clone(),
                    order_note: item.order_note.clone(),
                    design_qty: item.quantity,
                    order_qty: item.order_quantity,
                    pack_qty: item.pack_qty,
                    unit_price: item.unit_price,
                    order_cost: item.order_cost,
                    currency: cur,
                    freshness: item.price_freshness.as_str().to_owned(),
                    in_stock: item.in_stock,
                    shop_prep: item.shop_prep.clone(),
                    purchase_hold: item.purchase_hold.clone(),
                    url: item.url.clone(),
                    notes: item.price_note.iter().cloned().collect(),
                    alternate_suppliers: item.alternate_suppliers.clone(),
                }
                .withhold(),
            );
        }
        g_non_usd.values_mut().for_each(|v| *v = round_money(*v));
        let line_count = lines.len();
        let action_kind = Some(
            match &h.handoff {
                HandoffAction::OpenCartUrl { .. } | HandoffAction::OpenCheckoutUrl { .. } => "cart_url",
                HandoffAction::CopyOrderPad { .. } => "order_pad",
                HandoffAction::OpenLinks { .. } => "vendor_csv",
                HandoffAction::UploadBundle { .. } => "upload_bundle",
            }
            .to_owned(),
        );
        vendors.push(BuildPacketVendor {
            vendor: if crate::bom::holds::is_unsourced(&h.vendor) { "No seller named".to_owned() } else { h.vendor.clone() },
            matched_vendor: !crate::bom::holds::is_unsourced(&h.vendor),
            rung_label: Some(h.rung.label().to_owned()),
            action_kind,
            line_count,
            total_design_qty: g_design_qty,
            usd_subtotal: has_usd.then(|| round_money(g_usd)),
            non_usd_subtotals: g_non_usd,
            priced_lines: g_priced,
            unpriced_lines: line_count.saturating_sub(g_priced),
            items: lines,
        });
    }
    cots_non_usd.values_mut().for_each(|v| *v = round_money(*v));
    cots_live_usd = round_money(cots_live_usd);
    cots_observed_usd = round_money(cots_observed_usd);
    let cots_verified_usd = round_money(cots_live_usd + cots_observed_usd);

    let custom_fab = packet.summary.custom_fab_estimate.clone().or_else(|| estimate_custom_fab_parts(&bom.print_3d, &bom.cnc_laser, &bom.pcb_fab, units, cots_verified_usd));
    let mut fab_schedule = build_fab_schedule_from_bom(bom, custom_fab.as_ref());

    // Enrich fab schedule with live vendor quotes & lead times when present.
    let mut live_lead_override: Option<(u32, String)> = None;
    for h in &packet.custom_fabrication {
        if let Some(lt) = h.pricing.lead_times.iter().filter_map(|o| o.business_days.map(|d| (d, &o.label))).min_by_key(|(d, _)| *d)
            && live_lead_override.as_ref().is_none_or(|(prev, _)| lt.0 > *prev)
        {
            live_lead_override = Some((lt.0, format!("{} — {} (live quote: {} business days)", h.vendor, lt.1, lt.0)));
        }
        if matches!(h.pricing.freshness, PriceFreshness::LiveQuote | PriceFreshness::LiveStorePrice)
            && let Some(tot) = h.pricing.order_total
        {
            let cur = h.pricing.currency.as_deref().unwrap_or("USD");
            let tag = format!("{} live {tot:.2} {cur}", h.vendor);
            for item in &h.items {
                if let Some(row) = fab_schedule.iter_mut().find(|r| r.name == item.name) {
                    row.live_vendor_quote = Some(tag.clone());
                }
            }
        }
    }
    let (critical_path_days, critical_path_driver) = compute_critical_path(&fab_schedule, cots_line_count, live_lead_override);

    let mut warnings = vec![crate::schema::NOT_CHECKED.to_owned()];
    if let Some(headline) = packet.summary.incomplete_headline() {
        warnings.push(headline);
    }
    if let Some(hold) = packet.summary.procurement_hold() {
        warnings.push(hold);
    }
    if !cots_non_usd.is_empty() {
        let list: Vec<String> = cots_non_usd.iter().map(|(c, a)| format!("{a:.2} {c}")).collect();
        warnings.push(format!("Non-USD COTS subtotals kept isolated (never mixed into USD): {}.", list.join(", ")));
    }
    if packet.summary.out_of_stock_lines > 0 {
        warnings.push(format!("{} line(s) reported OUT OF STOCK by live vendor check.", packet.summary.out_of_stock_lines));
    }
    if let Some(bs) = &packet.summary.batch_scaling
        && bs.excluded_tier_overflow_lines > 0
    {
        let names = if bs.excluded_tier_overflow_names.is_empty() { String::new() } else { format!(": {}", bs.excluded_tier_overflow_names.join(", ")) };
        warnings.push(format!(
            "{} line(s) priced at 1 unit exceeded published quantity-break ceilings at {} units and are excluded from apples-to-apples batch totals{names}.",
            bs.excluded_tier_overflow_lines, bs.units
        ));
    }
    warnings.extend(packet.summary.batch_scaling.as_ref().and_then(|bs| bs.currency_change_warning()));
    warnings.extend(packet.summary.stock_warnings.iter().cloned());
    warnings.extend(packet.summary.wires_not_cut.iter().flatten().map(|w| format!("Do not cut {}: {}.", w.wire, w.why)));
    warnings.extend(crate::bom::incomplete_cut_note(&packet.harness_cut_list));

    let bench_saved_usd = packet.bench_subtracted.as_ref().and_then(|b| b.saved_order_cost_usd);
    let bench_lines = packet
        .bench_subtracted
        .as_ref()
        .map(|b| {
            b.subtracted_items
                .iter()
                .map(|i| BuildPacketBenchLine { quantity: i.quantity, name: i.name.clone(), vendor: i.vendor.clone(), bench_name: i.bench_name.clone() })
                .collect()
        })
        .unwrap_or_default();

    let mut out = BuildPacket {
        generator: format!("ink-buy {}", packet.schema_version),
        assembly_name: packet.assembly_name.clone(),
        source_file: packet.source_file.clone(),
        made_with: packet.made_with.clone(),
        batch_units: units,
        live_network_used: packet.live_network_used,
        safety_notice: Some(format!(
            "No paid order has been placed (order_placed: {}, payment_submitted: {}). Human review and checkout approval are required.",
            packet.safety.order_placed, packet.safety.payment_submitted
        )),
        cots_verified_usd,
        cots_live_usd,
        cots_observed_usd,
        cots_non_usd,
        cots_line_count,
        cots_total_qty,
        cots_priced_lines,
        cots_unpriced_lines,
        cots_missing_vendor_or_sku: packet.summary.missing_sku_lines + packet.summary.unmatched_vendor_lines - packet.summary.unsaid_make_lines,
        out_of_stock_lines: packet.summary.out_of_stock_lines,
        purchase_holds: packet.summary.purchase_holds,
        assumed_process_lines: bom.summary.cnc_laser_assumed_process_line_items,
        unclassified_count: packet.summary.unclassified_parts,
        critical_path_days,
        critical_path_driver,
        warnings,
        batch_scaling: packet.summary.batch_scaling.clone(),
        custom_fab_estimate: custom_fab,
        category_breakdown: packet.summary.category_breakdown.clone(),
        bench_saved_usd,
        bench_lines,
        vendors,
        harness_cut_list: packet.harness_cut_list.clone(),
        harness_summary: packet.summary.harness_summary.clone().or_else(|| summarize_harness_entries(&packet.harness_cut_list)),
        fab_schedule,
        unclassified: bom.unclassified.clone(),
        readiness: SourcingReadiness::default(),
    };
    out.readiness = compute_sourcing_readiness(&out, compute_mass_coverage_from_bom(bom));
    out.readiness.ready = Some(packet.summary.ready_to_order);
    let attention = &mut out.readiness.needs_attention;
    for (item, source) in packet.custom_fabrication.iter().flat_map(|h| &h.items).filter_map(|i| Some((i, i.source.as_ref()?))) {
        if source.how == Had::Open {
            attention.line_count += 1;
            attention.total_qty += item.quantity;
            attention.items.push(AttentionChecklistItem {
                name: item.name.clone(),
                quantity: item.quantity,
                issue: "left_open".into(),
                vendor: None,
                mpn: None,
                action_hint: source.say.clone(),
            });
        }
    }
    out
}

/// Render per-vendor CSV cart files (`cart-digikey.csv`, `cart-mouser.csv`, `cart-mcmaster-carr.csv`,
/// `cart-lcsc.csv`, and generic `cart-<vendor>.csv`) from an [`OrderPacket`]'s COTS handoffs.
///
/// Honors live-resolved SKUs, pack/MOQ/price-break order quantities, multi-unit `--units N`,
/// bench subtractions, and excludes purchase holds and unmatched vendors.
pub fn render_order_packet_vendor_carts(packet: &OrderPacket) -> BTreeMap<String, String> {
    let lines: Vec<VendorCartLine> = packet
        .handoffs
        .iter()
        .filter(|h| !crate::bom::holds::is_unsourced(&h.vendor))
        .flat_map(|h| {
            h.items.iter().map(move |item| VendorCartLine {
                vendor: h.vendor.clone(),
                matched_vendor: true,
                sku: item.sku.clone(),
                mpn: item.mpn.clone(),
                name: item.name.clone(),
                order_qty: item.order_quantity,
                pack_qty: item.pack_qty,
                designators: Vec::new(),
                footprint: None,
                url: item.url.clone(),
                // (A count of cuts is no quantity that a cart could take.)
                purchase_hold: item.purchase_hold.clone().or_else(|| item.order_note.clone().filter(|n| n.contains("cut"))),
            })
        })
        .collect();
    render_vendor_cart_csvs(&lines)
}

/// Render an [`OrderPacket`] + [`BomReport`] as a Complete Build Procurement Packet (Markdown).
pub fn render_order_build_packet_markdown(packet: &OrderPacket, bom: &BomReport) -> String {
    if let Some(reason) = crate::render_html::safety_violation(packet) {
        return format!("# Refused to render build packet\n\n{reason}.\n");
    }
    render_build_packet_markdown(&build_packet_from_order_packet(packet, bom))
}

/// Render an [`OrderPacket`] + [`BomReport`] as a Complete Build Procurement Packet (self-contained, XSS-safe HTML).
pub fn render_order_build_packet_html(packet: &OrderPacket, bom: &BomReport) -> String {
    if let Some(reason) = crate::render_html::safety_violation(packet) {
        let title = crate::parts_ui::humanize(&packet.assembly_name);
        return crate::parts_ui::render_refusal(
            &format!("{title} — Build Procurement Packet"),
            &format!("ink-buy {}", packet.schema_version),
            &title,
            "Build Procurement Packet",
            &reason,
        );
    }
    render_build_packet_html(&build_packet_from_order_packet(packet, bom))
}

fn write_handoff_section(md: &mut String, h: &ProcurementHandoff) {
    let vendor = if crate::bom::holds::is_unsourced(&h.vendor) { "No seller named" } else { &h.vendor };
    let _ = writeln!(md, "### {} — {}", vendor, h.rung.label());
    let _ = writeln!(md);
    let status_label = match h.preflight.status {
        PreflightStatus::Pass => "pass",
        PreflightStatus::Warn => "warn",
        PreflightStatus::Fail => "fail",
        PreflightStatus::NotApplicable => "not_applicable",
    };
    let pricing_line = match (h.pricing.freshness, h.pricing.order_total, h.pricing.currency.as_deref()) {
        (PriceFreshness::LiveQuote, Some(tot), Some(cur)) => format!("**Live Quote:** {tot:.2} {cur}"),
        (PriceFreshness::LiveStorePrice, Some(tot), Some(cur)) => format!("**Live Store Price:** {tot:.2} {cur}"),
        (PriceFreshness::ObservedCatalog, Some(tot), Some(cur)) => format!("**Observed Catalog:** {tot:.2} {cur} (snapshot)"),
        (PriceFreshness::BudgetaryEstimate, Some(tot), Some(cur)) => format!("**Budgetary Estimate:** {tot:.2} {cur} (not a firm quote)"),
        (PriceFreshness::ObservedCatalog, None, _) if !h.pricing.non_usd_subtotals.is_empty() => {
            let parts: Vec<String> = h.pricing.non_usd_subtotals.iter().map(|(cur, amt)| format!("{amt:.2} {cur}")).collect();
            format!("**Observed Catalog:** {} (snapshot)", parts.join(", "))
        }
        (fresh, _, _) => format!("**Pricing:** `{}`", fresh.as_str()),
    };
    let _ = writeln!(md, "- **Adapter:** `{}` | **Preflight:** `{status_label}` | {}", h.adapter, pricing_line);
    if let Some(exp) = &h.pricing.expires_at {
        let _ = writeln!(md, "- **Quote expires:** {exp}");
    }
    if let Some(note) = &h.pricing.note {
        let _ = writeln!(md, "- **Pricing note:** {note}");
    }

    if !h.pricing.lead_times.is_empty() {
        let _ = writeln!(md, "- **Lead-time options:**");
        for lt in &h.pricing.lead_times {
            let ship = lt.ship_date.as_deref().map(|d| format!(" (ships {d})")).unwrap_or_default();
            let _ = writeln!(md, "  - {}: {:.2} {}{}", lt.label, lt.total, lt.currency, ship);
        }
    }
    if !h.pricing.quantity_breaks.is_empty() {
        let _ = writeln!(md, "- **Quantity breaks:**");
        for qb in &h.pricing.quantity_breaks {
            let _ = writeln!(md, "  - Qty {}: {:.2} {} ea (subtotal {:.2} {})", qb.quantity, qb.unit_price, qb.currency, qb.subtotal, qb.currency);
        }
    }

    // Handoff action
    match &h.handoff {
        HandoffAction::OpenCheckoutUrl { url, quote_id, is_private_link, instructions } => {
            let priv_note = if *is_private_link { " *(private link — do not publish)*" } else { "" };
            let _ = writeln!(md, "- **Checkout URL:** {url}{priv_note}");
            if let Some(qid) = quote_id {
                let _ = writeln!(md, "- **Quote ID:** `{qid}`");
            }
            let _ = writeln!(md, "- **Next step:** {instructions}");
        }
        HandoffAction::OpenCartUrl { url, order_guid, is_private_link, unresolved_skus, instructions } => {
            let priv_note = if *is_private_link { " *(private edit link — do not publish)*" } else { "" };
            let _ = writeln!(md, "- **Pre-filled Cart URL:** [Cart]({url}){priv_note}");
            if let Some(guid) = order_guid {
                let _ = writeln!(md, "- **Draft Order GUID:** `{guid}`");
            }
            if !unresolved_skus.is_empty() {
                let _ = writeln!(md, "- **Unresolved SKUs:** {}", unresolved_skus.join(", "));
            }
            let _ = writeln!(md, "- **Next step:** {instructions}");
        }
        HandoffAction::CopyOrderPad { format, paste_text, upload_url, filename, instructions, .. } => {
            let _ = writeln!(md, "- **Order Pad URL:** {upload_url} (`{format}`, file `{filename}`)");
            let _ = writeln!(md, "- **Next step:** {instructions}");
            if !paste_text.is_empty() {
                let _ = writeln!(md);
                let _ = writeln!(md, "```text");
                let _ = writeln!(md, "{paste_text}");
                let _ = writeln!(md, "```");
            }
        }
        HandoffAction::UploadBundle { upload_url, material_sku, files, configurator_steps, instructions } => {
            if !upload_url.is_empty() {
                let _ = writeln!(md, "- **Upload URL:** {upload_url}");
            }
            if let Some(sku) = material_sku {
                let _ = writeln!(md, "- **Matched Material SKU:** `{sku}`");
            }
            let _ = writeln!(md, "- **Next step:** {instructions}");
            for f in files {
                let _ = writeln!(md, "  - File `{}` ({}) — {}", f.path, f.format, f.purpose);
            }
            for (idx, step) in configurator_steps.iter().enumerate() {
                let _ = writeln!(md, "  {}. {step}", idx + 1);
            }
        }
        HandoffAction::OpenLinks { links, instructions } => {
            let _ = writeln!(md, "- **Next step:** {instructions}");
            for link in links {
                let sku = link.sku.as_deref().unwrap_or("-");
                let note = h.items.iter().find(|i| i.name == link.name && i.sku == link.sku).and_then(|i| i.order_note.as_deref());
                let count = note.map_or_else(|| format!("{}x", link.quantity), |note| format!("{note}:"));
                let _ = writeln!(md, "  - {count} **{}** (`{}`): {}", link.name, sku, link.url);
            }
        }
    }

    // Preflight findings
    if h.preflight.status != PreflightStatus::NotApplicable {
        if !h.preflight.errors.is_empty() {
            let _ = writeln!(md, "- **Preflight Errors:**");
            for err in &h.preflight.errors {
                let _ = writeln!(md, "  - FAIL: {err}");
            }
        }
        if !h.preflight.warnings.is_empty() {
            let _ = writeln!(md, "- **Preflight Warnings:**");
            for warn in &h.preflight.warnings {
                let _ = writeln!(md, "  - WARN: {warn}");
            }
        }
        if !h.preflight.cited_rules.is_empty() {
            let _ = writeln!(md, "- **Checked Rules ({}):**", h.preflight.cited_rules.len());
            for rule in &h.preflight.cited_rules {
                let mark = if rule.passed { "PASS" } else { "FAIL" };
                let detail = rule.detail.as_deref().map(|d| format!(" — {d}")).unwrap_or_default();
                let _ = writeln!(md, "  - [{mark}] `{}` (limit: {}){} ([source]({}))", rule.rule, rule.limit, detail, rule.source_url);
            }
        }
    }

    // Items table
    if !h.items.is_empty() {
        let _ = writeln!(md);
        let _ = writeln!(md, "| Item | How to get it | SKU | Design Qty | Order Qty | Stock | Unit | Order Cost | Freshness | Link |");
        let _ = writeln!(md, "|---|---|---|---:|---:|---|---:|---:|---|---|");
        for item in &h.items {
            let mut name = table_text(&item.name);
            if let Some(mpn) = item.mpn.as_deref().map(str::trim).filter(|s| !s.is_empty())
                && item.sku.as_deref().is_none_or(|s| s.trim() != mpn)
            {
                let _ = write!(name, " (MPN {})", table_text(mpn));
            }
            if let Some(process) = item.assumed_process {
                let _ = write!(name, " ({} assumed)", process.label());
            }
            if let Some(note) = &item.price_note {
                let _ = write!(name, " — {}", table_text(note));
            }
            if let Some(prep) = &item.shop_prep {
                let _ = write!(name, " — Shop prep: {}", table_text(prep));
            }
            if !item.design_notes.is_empty() {
                let _ = write!(name, " — The design says: {}", table_text(&item.design_notes.join("; ")));
            }
            let sku = item.sku.as_deref().unwrap_or("-");
            let stock = match item.in_stock {
                Some(true) => "in stock",
                Some(false) => "OUT OF STOCK",
                None => "not checked",
            };
            let order = item
                .pack_qty
                .filter(|&size| size > 1)
                .map_or_else(|| item.order_note.as_deref().map_or_else(|| item.order_quantity.to_string(), table_text), |size| pack_note(item.order_quantity, Some(size)));
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} | {} | {} | `{}` | {} |",
                name,
                item.source.as_ref().map_or_else(|| "-".to_owned(), |s| table_text(&s.say)),
                markdown::cell_code(sku),
                item.quantity,
                order,
                stock,
                money(item.unit_price, item.currency.as_deref()),
                money(item.order_cost, item.currency.as_deref()),
                item.price_freshness.as_str(),
                item_link(h, item)
            );
        }
    }
}

/// An amount with its currency, small unit prices to the tenth of a cent; `—` when unpriced.
fn money(amount: Option<f64>, currency: Option<&str>) -> String {
    let Some(a) = amount.filter(|a| a.is_finite()) else {
        return "—".to_owned();
    };
    let mut n = if a.abs() >= 1.0 || a == 0.0 { format!("{a:.2}") } else { format!("{a:.4}") };
    while n.contains('.') && n.ends_with('0') && n.split('.').nth(1).is_some_and(|d| d.len() > 2) {
        n.pop();
    }
    match currency {
        Some(c) => format!("{n} {c}"),
        None => n,
    }
}

/// The line's link: `[Cart]` for the handoff's own draft cart, `[Buy]` for a product page,
/// `[Search]` for a search/lookup page; `—` when the line has none.
fn item_link(h: &ProcurementHandoff, item: &ProcurementItem) -> String {
    let Some(url) = item.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) else {
        return "—".to_owned();
    };
    let label = match &h.handoff {
        HandoffAction::OpenCartUrl { url: cart, .. } if cart == url => "Cart",
        HandoffAction::OpenLinks { links, .. } => match links.iter().find(|l| l.url == url) {
            Some(l) if l.is_direct_product_url => "Buy",
            Some(_) => "Search",
            None if looks_like_search(url) => "Search",
            None => "Buy",
        },
        _ if looks_like_search(url) => "Search",
        _ => "Buy",
    };
    format!("[{label}]({})", url.replace('|', "%7C").replace(')', "%29").replace(' ', "%20"))
}

fn looks_like_search(url: &str) -> bool {
    let l = url.to_ascii_lowercase();
    ["/search", "search?", "?q=", "&q=", "keywords=", "keyword=", "?s=", "search_query="].iter().any(|k| l.contains(k))
}

// Recognize both files for a pad, including the numbered copies from order_pads.
fn is_order_pad(name: &str) -> bool {
    use crate::manual::{lcsc, order_pad::OrderPad as Pad};
    let Some(stem) = name.strip_suffix(".csv").or_else(|| name.strip_suffix(".txt")) else { return false };
    let stem = stem.rsplit_once('-').filter(|(_, n)| n.parse::<usize>().is_ok_and(|i| i >= 2)).map_or(stem, |(base, _)| base);
    [lcsc::FILENAME, Pad::mcmaster_carr().filename(), Pad::gobilda().filename(), Pad::servocity().filename(), Pad::thorlabs().filename()]
        .iter()
        .any(|file| file.strip_suffix(".csv") == Some(stem))
}

fn order_pads(packet: &OrderPacket) -> BTreeMap<String, String> {
    let mut pads = BTreeMap::new();
    for handoff in packet.handoffs.iter().chain(&packet.custom_fabrication) {
        let HandoffAction::CopyOrderPad { filename, csv_content, paste_text, .. } = &handoff.handoff else { continue };
        let stem = filename.trim_end_matches(".csv");
        let mut key = stem.to_owned();
        let mut suffix = 2;
        while pads.contains_key(&format!("{key}.csv")) {
            key = format!("{stem}-{suffix}");
            suffix += 1;
        }
        pads.insert(format!("{key}.csv"), csv_content.clone());
        if !paste_text.is_empty() {
            pads.insert(format!("{key}.txt"), format!("{paste_text}\n"));
        }
    }
    pads
}

/// Write an [`OrderPacket`] (JSON, Markdown, HTML, and any Rung 2 order-pad CSV/paste files) into `out_dir`.
/// Returns a JSON map of logical key -> written file path for the plugin `--json` contract.
///
/// Refuses, writing nothing, a packet that claims an order was placed or paid.
pub fn export_order_packet(packet: &OrderPacket, out_dir: &Path) -> Result<Map<String, Value>, String> {
    export_order_packet_in_place(&mut packet.clone(), out_dir)
}

/// Keep the CLI response and the packet on disk pointing to the same exported files.
pub fn export_order_packet_in_place(packet: &mut OrderPacket, out_dir: &Path) -> Result<Map<String, Value>, String> {
    export_order_files(packet, Some(out_dir), None)
}

/// Plan both destinations before writing either. They can be the same folder.
pub fn export_order_files(packet: &mut OrderPacket, out: Option<&Path>, vendor_csv: Option<&Path>) -> Result<Map<String, Value>, String> {
    if let Some(reason) = crate::render_html::safety_violation(packet) {
        return Err(format!("refusing to export: {reason}"));
    }
    let mut carts = BTreeMap::new();
    if let Some(dir) = out {
        carts.insert(dir, order_pads(packet));
    }
    if let Some(dir) = vendor_csv {
        carts.entry(dir).or_default().extend(render_order_packet_vendor_carts(packet));
    }
    for (dir, current) in &carts {
        crate::bom::check_previous_carts(dir, current, is_order_pad)?;
    }
    for dir in carts.keys() {
        fs::create_dir_all(dir).map_err(|e| format!("failed to create {}: {e}", dir.display()))?;
    }
    let mut files = Map::new();
    if let Some(dir) = out {
        write_packet(packet, dir, &mut files)?;
    }
    for (dir, current) in carts {
        for (name, contents) in current {
            let path = dir.join(&name);
            fs::write(&path, contents).map_err(|e| format!("failed to write {}: {e}", path.display()))?;
            let key = name.strip_suffix(".txt").map_or_else(|| name.trim_end_matches(".csv").to_owned(), |stem| format!("{stem}-paste"));
            files.insert(key, Value::String(path.display().to_string()));
        }
    }
    Ok(files)
}

fn write_packet(packet: &mut OrderPacket, out_dir: &Path, files: &mut Map<String, Value>) -> Result<(), String> {
    let mut board_number = 0;
    for h in packet.custom_fabrication.iter_mut().filter(|h| h.adapter == "jlcpcb") {
        let HandoffAction::UploadBundle { files: bundle, .. } = &mut h.handoff else { continue };
        if bundle.is_empty() {
            continue;
        }
        // Never mix a fresh board with a previous export's placement files.
        let (key, dir) = loop {
            board_number += 1;
            let key = format!("jlcpcb-{board_number}");
            let dir = out_dir.join(&key);
            match fs::create_dir(&dir) {
                Ok(()) => break (key, dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("Creating {}: {e}", dir.display())),
            }
        };
        for (file, name) in bundle.iter_mut().zip(["Gerbers.zip", "BOM.csv", "CPL.csv"]) {
            let dest = dir.join(name);
            if let Some(contents) = &file.csv_content {
                fs::write(&dest, contents).map_err(|e| e.to_string())?;
            } else if Path::new(&file.path) != dest {
                fs::copy(&file.path, &dest).map_err(|e| format!("Copying {}: {e}", file.path))?;
            }
            file.path = dest.display().to_string();
            file.exists = true;
            files.insert(format!("{key}-{name}"), Value::String(file.path.clone()));
        }
    }
    let json_path = out_dir.join("order-packet.json");
    let json_body = serde_json::to_string_pretty(packet).map_err(|e| e.to_string())?;
    fs::write(&json_path, format!("{json_body}\n")).map_err(|e| format!("failed to write {}: {e}", json_path.display()))?;
    files.insert("json".to_owned(), Value::String(json_path.display().to_string()));

    let md_path = out_dir.join("order-packet.md");
    fs::write(&md_path, render_order_packet_markdown(packet)).map_err(|e| format!("failed to write {}: {e}", md_path.display()))?;
    files.insert("md".to_owned(), Value::String(md_path.display().to_string()));

    let html_path = out_dir.join("order-packet.html");
    fs::write(&html_path, render_order_packet_html(packet)).map_err(|e| format!("failed to write {}: {e}", html_path.display()))?;
    files.insert("html".to_owned(), Value::String(html_path.display().to_string()));

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{ItemLink, PreflightReport, PricingInfo, Rung, SafetyInvariant};

    fn line(name: &str, unit: Option<f64>, cost: Option<f64>, url: Option<&str>) -> ProcurementItem {
        ProcurementItem {
            purchase_hold: None,
            sheet_ops_review: false,
            print_technology: None,
            id: name.into(),
            name: name.into(),
            sku: None,
            manufacturer: None,
            mpn: None,
            quantity: 4,
            order_quantity: 4,
            pack_qty: None,
            variant_id: None,
            in_stock: None,
            unit_price: unit,
            order_cost: cost,
            currency: cost.map(|_| "USD".to_owned()),
            price_freshness: if cost.is_some() { PriceFreshness::LiveStorePrice } else { PriceFreshness::QuoteRequired },
            observed_at: None,
            price_note: None,
            url: url.map(str::to_owned),
            notes: Vec::new(),
            design_notes: Vec::new(),
            shop_prep: None,
            image_url: None,
            assumed_process: None,
            instance_paths: Vec::new(),
            alternate_suppliers: Vec::new(),
            or_equal: None,
            order_note: None,
            source: None,
        }
    }

    #[test]
    fn items_table_shows_unit_price_and_buy_or_search_links() {
        let h = ProcurementHandoff {
            rung: Rung::Rung1,
            vendor: "Unmatched Vendor".into(),
            adapter: "catalog_fallback".into(),
            preflight: PreflightReport::not_applicable(),
            pricing: PricingInfo::quote_required(3, ""),
            handoff: HandoffAction::OpenLinks {
                links: vec![ItemLink { name: "standoff".into(), sku: None, quantity: 4, url: "https://www.digikey.com/p/24383".into(), is_direct_product_url: true }],
                instructions: String::new(),
            },
            items: vec![
                line("standoff", Some(0.415), Some(1.66), Some("https://www.digikey.com/p/24383")),
                line("bumper", None, None, Some("https://octopart.com/search?q=SJ5027")),
                line("mystery", None, None, None),
            ],
            safety: SafetyInvariant::enforced(),
        };
        let md = render_handoff_markdown(&h);
        assert!(md.contains("| Item | How to get it | SKU | Design Qty | Order Qty | Stock | Unit | Order Cost | Freshness | Link |"), "{md}");
        assert!(md.contains("| 0.415 USD | 1.66 USD | `live_store_price` | [Buy](https://www.digikey.com/p/24383) |"), "{md}");
        assert!(md.contains("| — | — | `quote_required` | [Search](https://octopart.com/search?q=SJ5027) |"), "{md}");
        assert!(md.contains("| mystery | - | `-` | 4 | 4 | not checked | — | — | `quote_required` | — |"), "{md}");
        assert_eq!(money(Some(0.025), Some("USD")), "0.025 USD");
        assert_eq!(money(Some(0.0019), None), "0.0019");
        assert_eq!(money(Some(92.14), Some("USD")), "92.14 USD");
        assert_eq!(money(Some(0.5), Some("USD")), "0.50 USD");
    }

    #[test]
    fn markdown_table_preserves_arrows_and_apostrophes_and_shows_non_usd_totals() {
        let mut item = line("Bob's drag chain", Some(42.0), Some(42.0), None);
        item.currency = Some("EUR".to_owned());
        item.shop_prep = Some("Custom size (length 260 mm -> 390 mm)".to_owned());
        let h = ProcurementHandoff {
            rung: Rung::Rung1,
            vendor: "BerryBase".into(),
            adapter: "catalog_fallback".into(),
            preflight: PreflightReport::not_applicable(),
            pricing: PricingInfo::priced(PriceFreshness::ObservedCatalog, "EUR", 42.0, 1, None),
            handoff: HandoffAction::OpenLinks { links: Vec::new(), instructions: String::new() },
            items: vec![item],
            safety: SafetyInvariant::enforced(),
        };
        let mut non_usd = std::collections::BTreeMap::new();
        non_usd.insert("EUR".to_owned(), 189.0);
        non_usd.insert("CHF".to_owned(), 1.2);
        let packet = OrderPacket {
            summary: crate::schema::OrderPacketSummary {
                vendor_handoffs: 1,
                total_items_to_buy: 1,
                total_qty_to_buy: 4,
                observed_catalog_usd: 91.34,
                non_usd_subtotals: non_usd,
                ..Default::default()
            },
            schema_version: "1.0.0".into(),
            assembly_name: "enclosure".into(),
            source_file: "enclosure.ink".into(),
            made_with: None,
            live_network_used: false,
            bench_subtracted: None,
            handoffs: vec![h],
            custom_fabrication: Vec::new(),
            unclassified: Vec::new(),
            harness_cut_list: Vec::new(),
            optimization: None,
            safety: SafetyInvariant::enforced(),
        };
        let md = render_order_packet_markdown(&packet);
        assert!(md.contains("Other currencies subtotal:** 1.20 CHF, 189.00 EUR"), "{md}");
        assert!(md.contains("Bob's drag chain — Shop prep: Custom size (length 260 mm -> 390 mm)"), "{md}");
        assert!(!md.contains("-&gt;") && !md.contains("&#39;"), "{md}");
        assert_eq!(table_text("a | b <tag> \\ c\nd"), "a \\| b &lt;tag> \\\\ c d");
    }

    #[test]
    fn order_build_packet_refuses_unsafe_packet_and_preserves_safety_notice() {
        let bom = BomReport { schema_version: "1.0.0".into(), assembly_name: "demo".into(), ..Default::default() };
        let mut packet = OrderPacket {
            summary: crate::schema::OrderPacketSummary::default(),
            schema_version: "1.0.0".into(),
            assembly_name: "demo".into(),
            source_file: "demo.ink".into(),
            made_with: None,
            live_network_used: false,
            bench_subtracted: None,
            handoffs: Vec::new(),
            custom_fabrication: Vec::new(),
            unclassified: Vec::new(),
            harness_cut_list: Vec::new(),
            optimization: None,
            safety: SafetyInvariant::enforced(),
        };
        let safe_html = render_order_build_packet_html(&packet, &bom);
        assert!(safe_html.contains("order_placed: false") && !safe_html.contains("data-refused"));
        packet.safety.order_placed = true;
        let refused_html = render_order_build_packet_html(&packet, &bom);
        assert!(refused_html.contains("data-refused") && refused_html.contains("Refused to render this packet"));
        let refused_md = render_order_build_packet_markdown(&packet, &bom);
        assert!(refused_md.contains("Refused to render build packet"));
    }

    #[test]
    fn order_build_packet_surfaces_tier_overflow_warning_with_xss_escaping() {
        let bom = BomReport { schema_version: "1.0.0".into(), assembly_name: "stage".into(), batch_units: 10, ..Default::default() };
        let packet = OrderPacket {
            summary: crate::schema::OrderPacketSummary {
                batch_units: 10,
                batch_scaling: Some(crate::bom::BatchScalingSummary {
                    units: 10,
                    excluded_tier_overflow_lines: 1,
                    excluded_tier_overflow_names: vec!["Motedis <script>x</script> idler".into()],
                    ..Default::default()
                }),
                ..Default::default()
            },
            schema_version: "1.0.0".into(),
            assembly_name: "stage".into(),
            source_file: "stage.ink".into(),
            made_with: None,
            live_network_used: false,
            bench_subtracted: None,
            handoffs: Vec::new(),
            custom_fabrication: Vec::new(),
            unclassified: Vec::new(),
            harness_cut_list: Vec::new(),
            optimization: None,
            safety: SafetyInvariant::enforced(),
        };
        let md = render_order_packet_markdown(&packet);
        assert!(md.contains("exceeded published quantity-break ceilings at 10 units"), "{md}");
        let html = render_order_build_packet_html(&packet, &bom);
        assert!(html.contains("exceeded published quantity-break ceilings at 10 units"), "{html}");
        assert!(html.contains("Motedis &lt;script&gt;x&lt;/script&gt; idler"), "{html}");
        assert!(!html.contains("<script>x</script>"), "XSS leaked in tier overflow warning");
    }

    #[test]
    fn order_packet_carries_backup_suppliers_and_exact_tier_overflow_part_qty() {
        let bom = BomReport {
            schema_version: "1.0.0".into(),
            assembly_name: "carriage".into(),
            batch_units: 10,
            buy_by_vendor: vec![
                crate::bom::VendorGroup {
                    vendor: "FindTape".into(),
                    matched_vendor: true,
                    line_count: 1,
                    total_quantity: 20,
                    items: vec![crate::bom::BuyItem {
                        id: "findtape:17206-es".into(),
                        name: "3M 17206 Command strip".into(),
                        vendor: "FindTape".into(),
                        has_vendor: true,
                        sku: Some("17206-ES".into()),
                        quantity: 20,
                        pack_qty: Some(4),
                        packs_to_order: Some(5),
                        price: Some(crate::bom::ObservedPrice {
                            currency: "USD".into(),
                            basis: crate::bom::PriceBasis::Pack,
                            unit_price: Some(0.8175),
                            pack_price: Some(3.27),
                            pack_qty: Some(4),
                            observed_at: None,
                            note: None,
                        }),
                        order_cost: Some(16.35),
                        alternate_suppliers: vec![crate::bom::AlternateSupplier {
                            vendor: "Uline".into(),
                            sku: Some("S-19702".into()),
                            url: Some("https://www.uline.com/S-19702".into()),
                            price: Some(crate::bom::ObservedPrice {
                                currency: "USD".into(),
                                basis: crate::bom::PriceBasis::Pack,
                                unit_price: Some(1.45),
                                pack_price: Some(5.80),
                                pack_qty: Some(4),
                                observed_at: None,
                                note: None,
                            }),
                            min_order_qty: None,
                            min_packs: Some(6),
                            order_cost: Some(34.80),
                            price_tiers: Vec::new(),
                            tier_metadata: None,
                            interchangeable: true,
                        }],
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                crate::bom::VendorGroup {
                    vendor: "Motedis".into(),
                    matched_vendor: true,
                    line_count: 1,
                    total_quantity: 20,
                    items: vec![crate::bom::BuyItem {
                        id: "motedis:iw-gt2".into(),
                        name: "Motedis IW-GT2-6-20T-5B-WB bearing idler".into(),
                        mpn: Some("IW-GT2-6-20T-5B-WB".into()),
                        vendor: "Motedis".into(),
                        has_vendor: true,
                        sku: Some("IW-GT2-6-20T-5B-WB".into()),
                        quantity: 20,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ],
            summary: crate::bom::BomSummary {
                batch_scaling: Some(crate::bom::BatchScalingSummary {
                    units: 10,
                    excluded_tier_overflow_lines: 1,
                    excluded_tier_overflow_names: vec!["Motedis IW-GT2-6-20T-5B-WB bearing idler".into()],
                    excluded_tier_overflow_quantities: BTreeMap::from([("Motedis IW-GT2-6-20T-5B-WB bearing idler".into(), 20)]),
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        };
        let registry = crate::default_registry();
        let ctx = crate::adapter::AdapterContext::offline();
        let packet = crate::plan::plan_from_bom(&bom, &registry, &ctx);

        // OrderPacket carries Uline backup supplier on FindTape item, and readiness reports qty 20 (NOT 10)!
        let ft = packet.handoffs.iter().flat_map(|h| &h.items).find(|i| i.id == "findtape:17206-es").expect("FindTape line");
        assert_eq!(ft.alternate_suppliers.len(), 1);
        assert_eq!(ft.alternate_suppliers[0].vendor, "Uline");
        assert_eq!(ft.alternate_suppliers[0].order_cost, Some(34.80));

        let sr = packet.summary.sourcing_readiness.as_ref().expect("sourcing_readiness");
        let to = sr.needs_attention.items.iter().find(|i| i.issue == "tier_overflow").expect("tier_overflow");
        assert_eq!(to.quantity, 20, "must report exact part/order qty 20, not 10 units: {to:#?}");
        assert_eq!(to.vendor.as_deref(), Some("Motedis"));

        let md = render_order_build_packet_markdown(&packet, &bom);
        assert!(md.contains("Backup: Uline S-19702 ($34.80)"), "{md}");
        assert!(md.contains("(qty 20)"), "{md}");
        let html = render_order_build_packet_html(&packet, &bom);
        assert!(html.contains("Backup: <a href=\"https://www.uline.com/S-19702\""), "{html}");
        assert!(html.contains("<td class=\"num\" data-label=\"Qty\">20</td>"), "{html}");
    }
}
