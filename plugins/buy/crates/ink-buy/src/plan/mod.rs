//! End-to-end BOM procurement planning: bench subtraction, parallel COTS + custom fabrication
//! routing, PCB fab handoffs, and packet summarization.

mod custom;
mod notes;
mod optimize;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use crate::suppliers::{self, LiveAlternate};
use custom::{route_cnc_laser, route_print_3d};
use optimize::{DEFAULT_REFERENCE_SHIPPING_USD, build_optimization, collect_fab_batch_discounts};

use crate::adapter::{AdapterContext, OrderFormat, VendorRegistry};
use crate::bom::{BomReport, BuyItem, CategoryCostRow, CostCategory, MachinedPart, PrintPart, VendorGroup, finalize_category_breakdown};
use crate::catalog::CatalogLinks;
use crate::par::{EXPORT_CAP, PER_HOST_HTTP_CAP, Semaphore, spawn_scoped};
use crate::schema::{
    BenchSubtractedItem, BenchSubtraction, Had, HandoffAction, LineSource, OrderPacket, OrderPacketSummary, PROCUREMENT_SCHEMA_VERSION, PreflightReport, PreflightStatus,
    PriceFreshness, PricingInfo, ProcurementHandoff, ProcurementItem, Rung, SafetyInvariant, UnclassifiedNeed, round_money,
};

/// The day a live check of the stock is made.
fn today() -> String {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64);
    crate::adapter::handoff::epoch_ms_to_rfc3339(ms).map_or_else(String::new, |at| at[..10].to_owned())
}

/// Plan procurement for an entire [`BomReport`]:
/// 1. Subtracts every item already owned on `~/.ink/bench.json`.
/// 2. Routes every remaining COTS vendor group to its highest-rung adapter.
/// 3. Routes custom fabrication items (sheet/laser, CNC, 3D print, PCB fab) to their highest-rung adapters.
/// 4. Produces one unified [`OrderPacket`] with honest pricing totals and enforced safety invariants.
pub fn plan_from_bom(bom: &BomReport, registry: &VendorRegistry, ctx: &AdapterContext<'_>) -> OrderPacket {
    plan_from_bom_with_contexts(bom, registry, ctx, ctx)
}

/// Plan procurement using separate [`AdapterContext`]s for COTS catalog stores vs custom fabrication.
///
/// Enables fast read-only `--live-catalog` mode: Rung 3 Shopify stores fetch live prices, stock,
/// 1-click cart links, and product photos in parallel while custom fabrication stays offline until
/// the user explicitly requests a quote.
pub fn plan_from_bom_with_contexts(bom: &BomReport, registry: &VendorRegistry, cots_ctx: &AdapterContext<'_>, custom_ctx: &AdapterContext<'_>) -> OrderPacket {
    plan_from_bom_with_cad_exporter(bom, registry, cots_ctx, custom_ctx, None)
}

/// Exports one custom machined/sheet part to a CAD file for a live Rung 4 upload, in the format
/// [`MachinedPart::sheet_cart_format`] names (1:1 DXF for a flat part, verified STEP for a bent one):
/// `Ok(Some(path))` exported, `Ok(None)` this part has no export (it routes as if none were
/// offered), `Err` the export failed. Called from several threads at once (at most
/// [`crate::par::EXPORT_CAP`] exports in flight), so it must be `Sync`. The part is always a
/// reference into the planned `bom` itself (never a copy), so an exporter may identify the BOM
/// slot by address.
pub type CadExporter<'e> = dyn Fn(&MachinedPart) -> Result<Option<PathBuf>, String> + Sync + 'e;

/// Exports one custom 3D-printed part to an STL mesh for a live Rung 4 upload (Slant 3D):
/// `Ok(Some(path))` exported, `Ok(None)` this part has no export, `Err` the export failed.
/// Called from several threads at once, like [`CadExporter`].
pub type PrintExporter<'e> = dyn Fn(&PrintPart) -> Result<Option<PathBuf>, String> + Sync + 'e;

/// [`plan_from_bom_with_contexts`], plus a CAD exporter for live custom fabrication.
pub fn plan_from_bom_with_cad_exporter(
    bom: &BomReport,
    registry: &VendorRegistry,
    cots_ctx: &AdapterContext<'_>,
    custom_ctx: &AdapterContext<'_>,
    cad_exporter: Option<&CadExporter<'_>>,
) -> OrderPacket {
    plan_from_bom_with_exporters(bom, registry, cots_ctx, custom_ctx, cad_exporter, None)
}

/// [`plan_from_bom_with_contexts`], plus CAD exporters for live custom fabrication (sheet DXF / STEP
/// for OSH Cut and FDM STL meshes for Slant 3D).
///
/// With `custom_ctx.is_live()` and exporters:
/// - Every metal sheet part a sheet-metal Rung 4 adapter (OSH Cut) can make — flat panels as DXF,
///   measured bent parts as verified STEP — is quoted in one combined draft cart
///   with one order-level price, and only once every part passes its DFM and bend check.
/// - Every FDM 3D-printed part is exported to STL and quoted live with the resolved Rung 4 3D print
///   adapter (Slant 3D) using the part's real material (`petg`, `pla`, etc.).
/// - Other parts keep their selected vendor. A failed sheet export or cart quote can fall back
///   to a separate upload preflight unless the user specified a vendor.
///
/// Only selected, eligible stock lines reach the supplier service. It may offer an exact
/// distributor match for an unpriced item. Inventory, held lines and source files stay local.
pub fn plan_from_bom_with_exporters(
    bom: &BomReport,
    registry: &VendorRegistry,
    cots_ctx: &AdapterContext<'_>,
    custom_ctx: &AdapterContext<'_>,
    cad_exporter: Option<&CadExporter<'_>>,
    print_exporter: Option<&PrintExporter<'_>>,
) -> OrderPacket {
    plan_with_in_house_lines(bom, registry, cots_ctx, custom_ctx, cad_exporter, print_exporter, Vec::new())
}

/// Plan the remaining order after the workshop has claimed the listed fabrication lines.
pub fn plan_with_in_house_lines(
    bom: &BomReport,
    registry: &VendorRegistry,
    cots_ctx: &AdapterContext<'_>,
    custom_ctx: &AdapterContext<'_>,
    cad_exporter: Option<&CadExporter<'_>>,
    print_exporter: Option<&PrintExporter<'_>>,
    in_house_line_ids: Vec<String>,
) -> OrderPacket {
    let (groups, batch_scaling) = crate::bom::holds::hold_open_lines(bom);
    let mut subtracted_items = Vec::new();
    let mut subtracted_qty = 0usize;
    let mut active_groups = Vec::new();
    let mut ids = crate::bom::LineIds::default();
    let mut sources = HashMap::new();

    let (mut held, mut held_lines) = (HashMap::new(), Vec::new());
    for group in &groups {
        let mut to_buy = Vec::new();
        for item in &group.items {
            if let Some(m) = &item.on_bench {
                subtracted_qty += item.stocked_qty();
                subtracted_items.push(BenchSubtractedItem {
                    name: item.name.clone(),
                    vendor: group.vendor.clone(),
                    sku: item.sku.clone(),
                    quantity: item.stocked_qty(),
                    bench_id: m.bench_id.clone(),
                    bench_name: m.bench_name.clone(),
                });
            }
            if let Some(net) = item.to_order() {
                // Partial stock in older BOMs can lack the parent configuration suffix.
                let mut line = net.clone();
                if let Some(prep) = net.updated_spool_prep(&bom.harness_cut_list) {
                    line.shop_prep = Some(prep);
                }
                line.id.clone_from(&item.id);
                ids.assign(&mut line.id);
                sources.insert(line.id.clone(), net);
                match net.order_hold() {
                    Some(why) => {
                        // As with any held line, the number is evidence and goes in no shop's cart.
                        (line.purchase_hold, line.has_vendor, line.purchase_url) = (Some(why.clone()), false, None);
                        held.insert(line.id.clone(), why);
                        if !crate::bom::holds::is_unsourced(&group.vendor) {
                            line.notes = Some(line.notes.iter().cloned().chain([format!("The bill lists it at {}", group.vendor)]).collect::<Vec<_>>().join("; "));
                        }
                        held_lines.push(line);
                    }
                    None => to_buy.push(line),
                }
            }
        }
        if !to_buy.is_empty() {
            active_groups.push(VendorGroup {
                vendor: group.vendor.clone(),
                matched_vendor: group.matched_vendor,
                line_count: to_buy.len(),
                total_quantity: to_buy.iter().map(|i| i.quantity).sum(),
                items: to_buy,
                ..Default::default()
            });
        }
    }

    // Changing suppliers clears the old pack terms. Only route lines cleared for purchase.
    crate::manual::lcsc::route(&mut active_groups, registry.region);
    if !held_lines.is_empty() {
        // Apart from lines that only want a seller: what is said to do for those is wrong for these.
        active_groups.push(VendorGroup {
            vendor: "Unmatched Vendor".into(),
            line_count: held_lines.len(),
            total_quantity: held_lines.iter().map(|i| i.quantity).sum(),
            items: held_lines,
            ..Default::default()
        });
    }

    // Cuts go to their shop by a link of their own, and to no cart: a shop takes a count, and nothing says of what length.
    for at in 0..active_groups.len() {
        let group = &mut active_groups[at];
        if !group.items.iter().any(BuyItem::is_cuts) || group.items.iter().all(BuyItem::is_cuts) {
            continue;
        }
        let (cuts, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut group.items).into_iter().partition(BuyItem::is_cuts);
        let of = |items: Vec<BuyItem>, group: &VendorGroup| VendorGroup {
            line_count: items.len(),
            total_quantity: items.iter().map(|i| i.quantity).sum(),
            items,
            vendor: group.vendor.clone(),
            matched_vendor: group.matched_vendor,
            ..Default::default()
        };
        let cuts = of(cuts, group);
        *group = of(rest, group);
        active_groups.push(cuts);
    }
    let bench_subtracted = if bom.bench.is_some() || !subtracted_items.is_empty() {
        let profile_path = bom.bench.as_ref().map(|b| b.profile_path.clone()).unwrap_or_else(|| "~/.ink/bench.json".to_owned());
        Some(BenchSubtraction { profile_path, subtracted_lines: subtracted_items.len(), subtracted_qty, saved_order_cost_usd: bom.savings_usd(), subtracted_items })
    } else {
        None
    };

    let custom_ctx = &custom_ctx.for_plan(bom);
    let exports = Semaphore::new(EXPORT_CAP);

    let (mut handoffs, live_alternates, mut custom_fabrication) = std::thread::scope(|s| {
        let cnc = spawn_scoped(s, || route_cnc_laser(&bom.cnc_laser, registry, custom_ctx, cad_exporter, &exports));
        let print = spawn_scoped(s, || route_print_3d(&bom.print_3d, registry, custom_ctx, print_exporter, &exports));
        let (handoffs, live_alts) = route_cots(active_groups, registry, cots_ctx);
        let mut custom = cnc.join();
        custom.extend(print.join());
        (handoffs, live_alts, custom)
    });

    for board in &bom.pcb_fab {
        if (registry.prefers_jlcpcb() || board.suggested_fab.eq_ignore_ascii_case("JLCPCB") || (board.suggested_fab.is_empty() && board.fab_url.is_empty()))
            && let Some(adapter) = registry.find_by_name("jlcpcb")
        {
            custom_fabrication.push(adapter.quote(&crate::adapter::QuoteRequest::Pcb(board), custom_ctx).expect("JLCPCB reports input errors in preflight").handoff);
            continue;
        }
        let handoff = ProcurementHandoff {
            rung: Rung::Rung1,
            vendor: if board.suggested_fab.is_empty() { "PCB Fab".to_owned() } else { board.suggested_fab.clone() },
            adapter: "catalog_fallback".to_owned(),
            preflight: PreflightReport::not_applicable(),
            pricing: PricingInfo::quote_required(1, format!("Upload Gerbers ({}x{} mm, {}-layer) for live PCB fab quote.", board.width_mm, board.height_mm, board.layers)),
            handoff: HandoffAction::UploadBundle {
                upload_url: board.fab_url.clone(),
                material_sku: None,
                files: vec![],
                configurator_steps: vec![],
                instructions: "Export Gerbers/BOM/CPL via `ink pcb`, upload to the PCB fab, verify live quote, and approve checkout.".to_owned(),
            },
            items: vec![ProcurementItem {
                notes: vec![format!("{}x{}x{} mm, {} layers, {} components", board.width_mm, board.height_mm, board.thickness_mm, board.layers, board.component_count)],
                ..ProcurementItem::base(format!("pcb:{}:{}", board.source_file, board.name), &board.name, board.quantity, PriceFreshness::QuoteRequired)
            }],
            safety: SafetyInvariant::enforced(),
        };
        custom_fabrication.push(handoff);
    }

    // (A board is made from its own files. Another part is, where the design names the process, and a print's material.)
    let mut assumed: HashMap<&str, String> = HashMap::new();
    for p in &bom.print_3d {
        let how = p.technology.as_deref().filter(|how| !crate::bom::missing_identifier(how));
        let what = match (how, custom::material_unsaid(&p.material, p.material_inferred)) {
            (Some(how), false) if !["fdm", "fff", "sla", "sls", "mjf"].iter().any(|known| how.eq_ignore_ascii_case(known)) => {
                format!("it is said to be printed by “{how}”, which is not read here: say fdm, sla, sls or mjf")
            }
            (Some(_), false) => match notes::material_open(&p.material).or_else(|| notes::unread_of_print(p)) {
                Some(open) => open,
                None => continue,
            },
            (Some(how), true) => format!("printed by {how}, and its material is assumed"),
            (None, _) => {
                ["the design does not say how it is made", "a 3D print is assumed", &p.classification_reason].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")
            }
        };
        assumed.insert(custom::line_id(&p.id, &p.name), what);
    }
    for p in &bom.cnc_laser {
        assumed.extend(custom::unsettled(p).map(|what| (custom::line_id(&p.id, &p.name), what)));
    }
    for item in custom_fabrication.iter_mut().flat_map(|h| &mut h.items) {
        item.source = Some(LineSource::made(assumed.get(item.id.as_str()).map(String::as_str)));
        ids.assign(&mut item.id);
    }
    if let Some(region) = registry.region {
        for h in handoffs.iter_mut().chain(&mut custom_fabrication) {
            h.preflight.measured_facts.push(crate::schema::MeasuredFact { name: "sourcing_region".into(), value: region.into(), unit: None, source: "Shop Profile".into() });
            if region == "United States" && h.vendor.to_ascii_lowercase().contains("motedis") {
                h.preflight.warnings.push("Motedis is Europe-based. Check US shipping and import costs before ordering.".into());
                h.preflight.escalate_to_warn();
            }
        }
    }
    for h in &mut handoffs {
        for item in &mut h.items {
            if let Some(source) = sources.get(&item.id) {
                item.purchase_hold = held.get(&item.id).cloned();
                if item.pack_qty.is_none() && item.order_note.is_none() {
                    item.order_note = source.order_note();
                }
                for alt in source.alternate_suppliers.iter().filter(|_| item.purchase_hold.is_none()) {
                    let same_vendor = alt.vendor.eq_ignore_ascii_case(&h.vendor);
                    let same_sku = same_vendor && alt.sku.as_deref().is_some_and(|s| item.sku.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(s)));
                    if !same_sku {
                        item.alternate_suppliers.push(alt.clone());
                    }
                }
            }
            for la in live_alternates.iter().filter(|la| la.item_id == item.id) {
                let already = item.alternate_suppliers.iter().any(|a| a.vendor.eq_ignore_ascii_case(&la.alt_vendor) && a.sku == la.alt_sku);
                if !already {
                    let price = la.alt_currency.as_deref().and_then(|cur| {
                        let order_cost = la.alt_order_cost?;
                        let unit = (la.alt_order_qty > 0).then(|| round_money(order_cost / la.alt_order_qty as f64));
                        Some(crate::bom::ObservedPrice {
                            currency: cur.to_owned(),
                            basis: crate::bom::PriceBasis::Each,
                            unit_price: unit,
                            pack_price: None,
                            pack_qty: None,
                            observed_at: None,
                            note: None,
                        })
                    });
                    item.alternate_suppliers.push(crate::bom::AlternateSupplier {
                        vendor: la.alt_vendor.clone(),
                        sku: la.alt_sku.clone(),
                        url: la.alt_url.clone(),
                        price,
                        min_order_qty: None,
                        min_packs: None,
                        order_cost: la.alt_order_cost,
                        price_tiers: Vec::new(),
                        tier_metadata: None,
                        // Matched live by the line's exact part number.
                        interchangeable: true,
                    });
                }
            }
        }
    }
    let today = today();
    for h in &mut handoffs {
        for item in &mut h.items {
            item.source = Some(LineSource::bought(&h.vendor, item, &today));
        }
    }
    let item_categories: HashMap<&str, CostCategory> = sources.iter().map(|(id, item)| (id.as_str(), CostCategory::for_buy_item(item))).collect();
    let mut summary = summarize_packet(&handoffs, &custom_fabrication, &bom.unclassified, &item_categories);
    summary.batch_units = bom.effective_batch_units();
    summary.batch_scaling = batch_scaling;
    summary.fab_batch_discounts = collect_fab_batch_discounts(&custom_fabrication);
    summary.harness_summary = bom.summary.harness_summary.clone().or_else(|| crate::bom::summarize_harness_entries(&bom.harness_cut_list));
    let cots_verified_usd = round_money(
        handoffs
            .iter()
            .flat_map(|h| &h.items)
            .filter(|i| matches!(i.price_freshness, PriceFreshness::LiveQuote | PriceFreshness::LiveStorePrice | PriceFreshness::ObservedCatalog))
            .filter(|i| i.currency.as_deref().is_some_and(|c| c.trim().eq_ignore_ascii_case("USD")))
            .filter_map(|i| i.order_cost.filter(|c| c.is_finite() && *c >= 0.0))
            .sum(),
    );
    summary.custom_fab_estimate = crate::bom::estimate_custom_fab_parts(&bom.print_3d, &bom.cnc_laser, &bom.pcb_fab, bom.effective_batch_units(), cots_verified_usd);
    summary.stock_warnings = bom.bench.as_ref().map(|s| s.stock_warnings.clone()).unwrap_or_default();
    summary.purchase_holds = handoffs.iter().flat_map(|h| &h.items).filter(|i| i.purchase_hold.is_some()).count();
    // Neither BOM sheet route requests secondary services. A clean preflight
    // therefore says nothing about operations the drawing may require.
    summary.sheet_lines_to_review = bom.cnc_laser.iter().filter(|p| p.process.is_sheet_or_laser()).count();
    // Stock or workshop fabrication can cover the whole design. A reference-only BOM has no destination.
    summary.in_house_line_ids = in_house_line_ids;
    let covered = summary.total_qty_to_buy > 0 || subtracted_qty > 0 || !summary.in_house_line_ids.is_empty();
    summary.not_laid = bom.not_laid.clone();
    summary.wires_not_cut = bom.wires_not_cut.clone();
    let known = covered && summary.unclassified_parts == 0 && summary.not_laid.is_empty();
    summary.order_complete = known && summary.purchase_holds == 0 && summary.unmatched_vendor_lines == 0 && summary.missing_sku_lines == 0;
    summary.pricing_complete = known && summary.unpriced_lines == 0 && summary.quote_required_handoffs == 0 && summary.budgetary_handoffs == 0;
    summary.solder_joints = bom.solder_joints;
    summary.ready_to_order = summary.order_complete
        && !bom.bench.as_ref().is_some_and(|b| b.short_offcut)
        && summary.sheet_lines_to_review == 0
        && summary.preflight_failures == 0
        && summary.out_of_stock_lines == 0
        && !handoffs.iter().chain(&custom_fabrication).any(|h| h.preflight.credentials_required || h.preflight.missing_export || h.partial_coverage());
    summary.ready_to_procure = summary.ready_to_order && summary.pricing_complete;
    let mut unclassified: Vec<_> = bom.unclassified.iter().map(UnclassifiedNeed::from).collect();
    for line in &mut unclassified {
        ids.assign(&mut line.id);
    }
    let optimization = build_optimization(&sources, &handoffs, &custom_fabrication, &live_alternates, DEFAULT_REFERENCE_SHIPPING_USD);

    let mut packet = OrderPacket {
        schema_version: PROCUREMENT_SCHEMA_VERSION.to_owned(),
        assembly_name: bom.assembly_name.clone(),
        source_file: bom.source_file.clone(),
        made_with: bom.made_with.clone(),
        live_network_used: cots_ctx.is_live() || custom_ctx.is_live(),
        bench_subtracted,
        handoffs,
        custom_fabrication,
        unclassified,
        harness_cut_list: bom.harness_cut_list.clone(),
        optimization,
        summary,
        safety: SafetyInvariant::enforced(),
    };
    packet.summary.sourcing_readiness = Some(crate::render::build_packet_from_order_packet(&packet, bom).readiness);
    packet
}

/// Workers per vendor queue for `ctx`: inline offline (pure computation); live, as many as one
/// vendor may have requests in flight.
pub(super) fn lane_workers(ctx: &AdapterContext<'_>) -> usize {
    if ctx.is_live() { PER_HOST_HTTP_CAP } else { 1 }
}

fn route_cots(mut groups: Vec<VendorGroup>, registry: &VendorRegistry, ctx: &AdapterContext<'_>) -> (Vec<ProcurementHandoff>, Vec<LiveAlternate>) {
    let mut warnings = HashMap::new();
    let (mut handoffs, alternates) = if let Some(service) = ctx.suppliers {
        match suppliers::catalog(service, &groups, registry, ctx, &mut warnings) {
            Ok(report) => report,
            Err(error) => {
                for item in groups.iter().flat_map(|g| &g.items) {
                    warnings.insert(item.id.clone(), vec![error.clone()]);
                }
                (Vec::new(), Vec::new())
            }
        }
    } else {
        (Vec::new(), Vec::new())
    };
    // The service returns only quotes it could bind to an eligible line. Keep all
    // other lines with their original links, pack terms and observed prices.
    let quoted: std::collections::HashSet<String> = handoffs.iter().flat_map(|h| &h.items).map(|i| i.id.clone()).collect();
    let local = AdapterContext::offline();
    for group in &mut groups {
        group.items.retain(|item| !quoted.contains(&item.id));
        if group.items.is_empty() {
            continue;
        }
        group.line_count = group.items.len();
        group.total_quantity = group.items.iter().map(|i| i.quantity).sum();
        let shop = if group.items.iter().all(BuyItem::is_cuts) { registry.fallback() } else { registry.resolve_cots(&group.vendor) };
        let mut h = shop.handoff_cots(group, &local).unwrap_or_else(|err| fallback_on_adapter_error(group, shop.id(), err, &local));
        for item in &group.items {
            for message in warnings.remove(&item.id).into_iter().flatten().rev() {
                if !h.preflight.warnings.contains(&message) {
                    h.preflight.prepend_warning(message);
                }
            }
        }
        handoffs.push(h);
    }
    handoffs.sort_by(|a, b| b.rung.cmp(&a.rung).then_with(|| a.vendor.cmp(&b.vendor)));
    (handoffs, alternates)
}

fn fallback_on_adapter_error(group: &VendorGroup, failed_adapter: &str, err: String, ctx: &AdapterContext<'_>) -> ProcurementHandoff {
    let mut h = CatalogLinks.handoff_cots(group, ctx).expect("Rung 1 catalog fallback never fails");
    h.preflight.prepend_warning(format!("Adapter '{failed_adapter}' fell back to Rung 1 catalog links: {err}"));
    h
}

fn summarize_packet(
    handoffs: &[ProcurementHandoff],
    custom: &[ProcurementHandoff],
    unclassified: &[crate::bom::UnclassifiedPart],
    item_categories: &HashMap<&str, CostCategory>,
) -> OrderPacketSummary {
    let mut rung_counts: BTreeMap<u8, usize> = BTreeMap::new();
    let mut total_items_to_buy = 0usize;
    let mut total_qty_to_buy = 0usize;
    let mut live_priced_usd = 0.0;
    let mut observed_catalog_usd = 0.0;
    let mut non_usd_subtotals: BTreeMap<String, f64> = BTreeMap::new();
    let mut budgetary_estimate_usd = 0.0;
    let mut quote_required_handoffs = 0usize;
    let mut out_of_stock_lines = 0;
    let mut budgetary_handoffs = 0;
    let mut preflight_failures = 0usize;
    let mut preflight_warnings = 0usize;
    let mut cat_buckets: BTreeMap<CostCategory, CategoryCostRow> = BTreeMap::new();

    for (h, is_custom) in handoffs.iter().map(|h| (h, false)).chain(custom.iter().map(|h| (h, true))) {
        *rung_counts.entry(h.rung.as_u8()).or_insert(0) += 1;
        total_items_to_buy += h.items.len();
        out_of_stock_lines += h.items.iter().filter(|i| i.in_stock == Some(false)).count();
        if h.pricing.freshness == PriceFreshness::BudgetaryEstimate || h.items.iter().any(|i| i.price_freshness == PriceFreshness::BudgetaryEstimate) {
            budgetary_handoffs += 1;
        }
        total_qty_to_buy += h.items.iter().map(|i| i.quantity).sum::<usize>();
        if h.pricing.freshness == PriceFreshness::QuoteRequired {
            quote_required_handoffs += 1;
        }
        // Roll up per-item USD and non-USD totals by each item's exact freshness so mixed handoffs never drop observed prices.
        let mut handoff_counted_items = false;
        for item in &h.items {
            let cat = if is_custom { CostCategory::Fabrication } else { item_categories.get(item.id.as_str()).copied().unwrap_or_else(|| CostCategory::from_name(&item.name)) };
            let row = cat_buckets.entry(cat).or_insert_with(|| CategoryCostRow { category: cat, ..Default::default() });
            row.line_items += 1;
            row.total_quantity += item.quantity;

            if let Some(cost) = item.order_cost.filter(|c| c.is_finite() && *c >= 0.0)
                && let Some(cur) = item.currency.as_deref().map(str::trim).filter(|c| !c.is_empty())
            {
                handoff_counted_items = true;
                if cur.eq_ignore_ascii_case("USD") {
                    match item.price_freshness {
                        PriceFreshness::LiveQuote | PriceFreshness::LiveStorePrice => {
                            live_priced_usd += cost;
                            row.priced_lines += 1;
                            row.known_usd += cost;
                        }
                        PriceFreshness::ObservedCatalog => {
                            observed_catalog_usd += cost;
                            row.priced_lines += 1;
                            row.known_usd += cost;
                        }
                        PriceFreshness::BudgetaryEstimate => {
                            budgetary_estimate_usd += cost;
                            row.unpriced_lines += 1;
                        }
                        PriceFreshness::QuoteRequired => {
                            row.unpriced_lines += 1;
                        }
                    }
                } else if matches!(item.price_freshness, PriceFreshness::LiveQuote | PriceFreshness::LiveStorePrice | PriceFreshness::ObservedCatalog) {
                    let cur_upper = cur.to_ascii_uppercase();
                    *non_usd_subtotals.entry(cur_upper.clone()).or_insert(0.0) += cost;
                    row.priced_lines += 1;
                    *row.non_usd_subtotals.entry(cur_upper).or_insert(0.0) += cost;
                } else {
                    row.unpriced_lines += 1;
                }
            } else {
                row.unpriced_lines += 1;
            }
        }
        // Cart-level live quotes (e.g. OSH Cut cart quote where parts aren't priced individually).
        if !handoff_counted_items {
            let cart_cat = if is_custom {
                CostCategory::Fabrication
            } else {
                h.items.first().map(|i| item_categories.get(i.id.as_str()).copied().unwrap_or_else(|| CostCategory::from_name(&i.name))).unwrap_or(CostCategory::Other)
            };
            if let Some(cur) = h.pricing.currency.as_deref().map(str::trim).filter(|c| !c.is_empty())
                && let Some(tot) = h.pricing.order_total.filter(|c| c.is_finite() && *c >= 0.0)
            {
                if cur.eq_ignore_ascii_case("USD") {
                    match h.pricing.freshness {
                        PriceFreshness::LiveQuote | PriceFreshness::LiveStorePrice => {
                            live_priced_usd += tot;
                            let row = cat_buckets.entry(cart_cat).or_insert_with(|| CategoryCostRow { category: cart_cat, ..Default::default() });
                            row.known_usd += tot;
                            let moved = h.pricing.priced_items.min(row.unpriced_lines);
                            row.priced_lines += moved;
                            row.unpriced_lines -= moved;
                        }
                        PriceFreshness::ObservedCatalog => {
                            observed_catalog_usd += tot;
                            let row = cat_buckets.entry(cart_cat).or_insert_with(|| CategoryCostRow { category: cart_cat, ..Default::default() });
                            row.known_usd += tot;
                            let moved = h.pricing.priced_items.min(row.unpriced_lines);
                            row.priced_lines += moved;
                            row.unpriced_lines -= moved;
                        }
                        PriceFreshness::BudgetaryEstimate => budgetary_estimate_usd += tot,
                        PriceFreshness::QuoteRequired => {}
                    }
                } else if matches!(h.pricing.freshness, PriceFreshness::LiveQuote | PriceFreshness::LiveStorePrice | PriceFreshness::ObservedCatalog) {
                    let cur_upper = cur.to_ascii_uppercase();
                    *non_usd_subtotals.entry(cur_upper.clone()).or_insert(0.0) += tot;
                    let row = cat_buckets.entry(cart_cat).or_insert_with(|| CategoryCostRow { category: cart_cat, ..Default::default() });
                    *row.non_usd_subtotals.entry(cur_upper).or_insert(0.0) += tot;
                    let moved = h.pricing.priced_items.min(row.unpriced_lines);
                    row.priced_lines += moved;
                    row.unpriced_lines -= moved;
                }
            } else if matches!(h.pricing.freshness, PriceFreshness::LiveQuote | PriceFreshness::LiveStorePrice | PriceFreshness::ObservedCatalog) {
                let mut added_non_usd = false;
                for (cur, &amt) in &h.pricing.non_usd_subtotals {
                    if amt.is_finite() && amt >= 0.0 {
                        let cur_upper = cur.to_ascii_uppercase();
                        *non_usd_subtotals.entry(cur_upper.clone()).or_insert(0.0) += amt;
                        let row = cat_buckets.entry(cart_cat).or_insert_with(|| CategoryCostRow { category: cart_cat, ..Default::default() });
                        *row.non_usd_subtotals.entry(cur_upper).or_insert(0.0) += amt;
                        added_non_usd = true;
                    }
                }
                if added_non_usd {
                    let row = cat_buckets.entry(cart_cat).or_insert_with(|| CategoryCostRow { category: cart_cat, ..Default::default() });
                    let moved = h.pricing.priced_items.min(row.unpriced_lines);
                    row.priced_lines += moved;
                    row.unpriced_lines -= moved;
                }
            }
        }
        match h.preflight.status {
            PreflightStatus::Fail => preflight_failures += 1,
            PreflightStatus::Warn => preflight_warnings += 1,
            PreflightStatus::Pass | PreflightStatus::NotApplicable => {}
        }
    }

    for amt in non_usd_subtotals.values_mut() {
        *amt = round_money(*amt);
    }

    let category_breakdown = finalize_category_breakdown(cat_buckets);

    let unsaid_make_lines = custom.iter().flat_map(|h| &h.items).filter(|i| i.source.as_ref().is_some_and(|s| s.how == Had::Open)).count();
    OrderPacketSummary {
        vendor_split_note: "Vendor ranking excludes shipping. Consolidation estimates use a reference shipping cost for one avoided shipment.".into(),
        vendor_handoffs: handoffs.len(),
        custom_fab_handoffs: custom.len(),
        total_items_to_buy,
        total_qty_to_buy,
        rung_counts,
        live_priced_usd: round_money(live_priced_usd),
        observed_catalog_usd: round_money(observed_catalog_usd),
        non_usd_subtotals,
        budgetary_estimate_usd: round_money(budgetary_estimate_usd),
        category_breakdown,
        quote_required_handoffs,
        out_of_stock_lines,
        budgetary_handoffs,
        preflight_failures,
        preflight_warnings,
        unclassified_parts: unclassified.len(),
        unclassified_units: unclassified.iter().map(|p| p.quantity).sum(),
        unpriced_lines: handoffs.iter().chain(custom).map(|h| h.pricing.unpriced_items).sum(),
        unsaid_make_lines,
        unmatched_vendor_lines: handoffs.iter().filter(|h| crate::bom::holds::is_unsourced(&h.vendor)).flat_map(|h| &h.items).filter(|i| !i.by_maker()).count() + unsaid_make_lines,
        missing_sku_lines: handoffs.iter().filter(|h| !crate::bom::holds::is_unsourced(&h.vendor)).flat_map(|h| &h.items).filter(|i| i.unnumbered()).count(),
        ..Default::default()
    }
}
