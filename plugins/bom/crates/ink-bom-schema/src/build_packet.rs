//! Complete Build Procurement Packet (`--report md` / `--report html`) shared by `ink bom` and `ink buy`.
//!
//! Renders one crisp, self-contained, XSS-safe executive procurement & fabrication document covering:
//! 1. Executive Summary (`N` units, verified COTS USD + isolated non-USD currencies, offline custom-fab
//!    planning estimate, pack-break/batch savings vs linear `N×`, missing/unquoted warnings, critical-path lead time).
//! 2. Per-Vendor Order Breakdown (COTS lines, pack counts, unit & extended prices, strict currency isolation).
//! 3. Wire & Ribbon Harness Cut-List + Consolidated Reel Lengths (`m / ft`).
//! 4. Custom Fabrication Schedule (every 3D-printed, sheet-metal, laser, CNC, and PCB part with material,
//!    mass, dimensions, raw stock/bends, process, `N=1` vs `N=units` estimate, and formula basis).

use crate::markdown::{self, dimensions};
use crate::parts_ui::pack_note;
use std::collections::BTreeMap;
use std::fmt::Write;

use crate::custom_fab::{CustomFabEstimate, estimate_custom_fab_for_bom};
use crate::readiness::{SourcingReadiness, compute_mass_coverage_from_bom, compute_sourcing_readiness};
use crate::{
    AlternateSupplier, BatchScalingSummary, BomReport, CategoryCostRow, HarnessCutEntry, HarnessCutSummary, UnclassifiedPart, normalize_currency, round_money,
    summarize_harness_entries,
};

/// Report output format selected by `--report md` or `--report html`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildReportFormat {
    Markdown,
    Html,
}

impl BuildReportFormat {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "md" | "markdown" => Ok(Self::Markdown),
            "html" => Ok(Self::Html),
            _ => Err(format!("invalid --report {value:?}, expected md or html")),
        }
    }

    pub const fn ext(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Html => "html",
        }
    }

    pub const fn file_key(self) -> &'static str {
        match self {
            Self::Markdown => "report_md",
            Self::Html => "report_html",
        }
    }
}

/// One COTS line item in a [`BuildPacketVendor`].
#[derive(Clone, Debug, Default)]
pub struct BuildPacketVendorLine {
    pub name: String,
    pub sku: Option<String>,
    pub manufacturer: Option<String>,
    pub mpn: Option<String>,
    /// Of a generic part, one that fits it by its maker's sheet, as [`crate::BuyItem::or_equal`].
    pub or_equal: Option<String>,
    /// As [`crate::BuyItem::order_note`].
    pub order_note: Option<String>,
    pub design_qty: usize,
    pub order_qty: usize,
    pub pack_qty: Option<usize>,
    pub unit_price: Option<f64>,
    pub order_cost: Option<f64>,
    pub currency: Option<String>,
    pub freshness: String,
    pub in_stock: Option<bool>,
    pub shop_prep: Option<String>,
    pub purchase_hold: Option<String>,
    pub url: Option<String>,
    pub notes: Vec<String>,
    /// Verified alternate/backup supplier offers preserved for buyer redundancy.
    pub alternate_suppliers: Vec<AlternateSupplier>,
}

impl BuildPacketVendorLine {
    /// Of a held line, no quantity to order: what the design needs is on the line beside it.
    pub fn withhold(mut self) -> Self {
        if self.purchase_hold.is_some() {
            (self.order_qty, self.pack_qty) = (0, None);
            if !self.order_note.as_deref().is_some_and(|n| n.starts_with("Held")) {
                self.order_note = Some("Held, do not order yet".into());
            }
        }
        self
    }
}

/// One vendor group in the Per-Vendor Order Breakdown.
#[derive(Clone, Debug, Default)]
pub struct BuildPacketVendor {
    pub vendor: String,
    pub matched_vendor: bool,
    pub rung_label: Option<String>,
    /// Checkout / cart handoff mode (`"cart_url"`, `"order_pad"`, `"vendor_csv"`, `"direct_links"`).
    pub action_kind: Option<String>,
    pub line_count: usize,
    pub total_design_qty: usize,
    pub usd_subtotal: Option<f64>,
    pub non_usd_subtotals: BTreeMap<String, f64>,
    pub priced_lines: usize,
    pub unpriced_lines: usize,
    pub items: Vec<BuildPacketVendorLine>,
}

/// One bench-subtracted line shown when a Shop Profile covered items.
#[derive(Clone, Debug, Default)]
pub struct BuildPacketBenchLine {
    pub quantity: usize,
    pub name: String,
    pub vendor: String,
    pub bench_name: String,
}

/// One row in the Custom Fabrication Schedule (unifies print, sheet, laser, CNC, and PCB).
#[derive(Clone, Debug, Default)]
pub struct BuildPacketFabRow {
    pub name: String,
    pub process: String,
    pub process_assumed: bool,
    pub material: String,
    pub qty_per_unit: usize,
    pub quantity: usize,
    pub envelope_mm: [f64; 3],
    pub stock_spec: String,
    pub unit_mass_g: Option<f64>,
    pub total_mass_g: Option<f64>,
    pub raw_stock_mass_g: Option<f64>,
    pub unit_cost_at_1_usd: Option<f64>,
    pub unit_cost_at_batch_usd: Option<f64>,
    pub total_cost_usd: Option<f64>,
    pub est_lead_time_days: u32,
    pub live_vendor_quote: Option<String>,
    pub basis: String,
}

/// Unified input structure rendered by [`render_build_packet_markdown`] and [`render_build_packet_html`].
#[derive(Clone, Debug, Default)]
pub struct BuildPacket {
    pub generator: String,
    pub assembly_name: String,
    pub source_file: String,
    pub made_with: Option<crate::command::MadeWith>,
    pub batch_units: usize,
    pub live_network_used: bool,
    pub safety_notice: Option<String>,
    /// Verified / observed USD COTS order total (strictly separated from custom-fab estimates).
    pub cots_verified_usd: f64,
    pub cots_live_usd: f64,
    pub cots_observed_usd: f64,
    /// Non-USD COTS subtotals keyed by uppercase ISO code (never converted or mixed into USD).
    pub cots_non_usd: BTreeMap<String, f64>,
    pub cots_line_count: usize,
    pub cots_total_qty: usize,
    pub cots_priced_lines: usize,
    pub cots_unpriced_lines: usize,
    pub cots_missing_vendor_or_sku: usize,
    pub out_of_stock_lines: usize,
    pub purchase_holds: usize,
    pub assumed_process_lines: usize,
    pub unclassified_count: usize,
    /// Critical-path lead time (business days) and its driving bottleneck description.
    pub critical_path_days: u32,
    pub critical_path_driver: String,
    /// Actionable warnings surfaced prominently in the Executive Summary.
    pub warnings: Vec<String>,
    /// Optional COTS batch scaling comparison (`N > 1`).
    pub batch_scaling: Option<BatchScalingSummary>,
    /// Offline custom-fabrication cost & mass rollup (`estimated: true`).
    pub custom_fab_estimate: Option<CustomFabEstimate>,
    /// Verified COTS & fab category cost breakdown.
    pub category_breakdown: Vec<CategoryCostRow>,
    /// Bench items already owned (subtracted from orders).
    pub bench_saved_usd: Option<f64>,
    pub bench_lines: Vec<BuildPacketBenchLine>,
    /// Per-vendor COTS order breakdown.
    pub vendors: Vec<BuildPacketVendor>,
    /// Wire & ribbon harness cut-list + summary.
    pub harness_cut_list: Vec<HarnessCutEntry>,
    pub harness_summary: Option<HarnessCutSummary>,
    /// Unified custom fabrication schedule.
    pub fab_schedule: Vec<BuildPacketFabRow>,
    /// Unclassified parts that must be resolved before procurement is complete.
    pub unclassified: Vec<UnclassifiedPart>,
    /// Actionable Sourcing Readiness checklist (Ready to buy, Needs Live Custom-Fab Quote,
    /// Unmatched / Needs Substitution), mass coverage %, and verified vs estimated cost breakdown.
    pub readiness: SourcingReadiness,
}

impl BuildPacket {
    /// Construct a [`BuildPacket`] directly from a [`BomReport`].
    pub fn from_bom(report: &BomReport) -> Self {
        let units = report.effective_batch_units();
        let custom_fab = report.summary.custom_fab_estimate.clone().or_else(|| estimate_custom_fab_for_bom(report));
        let harness_summary = report.summary.harness_summary.clone().or_else(|| summarize_harness_entries(&report.harness_cut_list));

        let mut vendors = Vec::new();
        let mut bench_lines = Vec::new();
        let mut purchase_holds = 0usize;
        let mut cots_line_count = 0usize;
        let mut cots_total_qty = 0usize;
        let mut cots_priced_lines = 0usize;
        let mut cots_unpriced_lines = 0usize;
        let mut cots_usd = 0.0;
        let mut cots_non_usd: BTreeMap<String, f64> = BTreeMap::new();

        for group in &report.buy_by_vendor {
            let mut lines = Vec::new();
            let mut g_usd = 0.0;
            let mut has_usd = false;
            let mut g_non_usd: BTreeMap<String, f64> = BTreeMap::new();
            let mut g_priced = 0usize;
            let mut g_design_qty = 0usize;

            for item in &group.items {
                if let Some(m) = &item.on_bench {
                    bench_lines.push(BuildPacketBenchLine {
                        quantity: item.stocked_qty(),
                        name: item.name.clone(),
                        vendor: group.vendor.clone(),
                        bench_name: m.bench_name.clone(),
                    });
                }
                let Some(order) = item.to_order() else { continue };
                let purchase_hold = order.order_hold();
                let held = order.pack_size_problem().is_some();
                let order_cost = order.reconciled_order_cost();
                if purchase_hold.is_some() {
                    purchase_holds += 1;
                }
                cots_line_count += 1;
                cots_total_qty += order.quantity;
                g_design_qty += order.quantity;
                let cur = order.price.as_ref().map(|p| normalize_currency(&p.currency)).filter(|c| !c.is_empty());
                if let (Some(cost), Some(c)) = (order_cost, cur.as_deref()) {
                    g_priced += 1;
                    cots_priced_lines += 1;
                    // (What the shop's own order comes to leaves out what is held.)
                    let here = purchase_hold.is_none();
                    if c == "USD" {
                        cots_usd += cost;
                        if here {
                            g_usd += cost;
                            has_usd = true;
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
                let mut notes = Vec::new();
                if let Some(n) = order.price_note() {
                    notes.push(n.to_owned());
                }
                if !order.designators.is_empty() {
                    notes.push(format!("RefDes: {}", order.designators.join(", ")));
                }
                // A board's component: says it is bought loose, or by the fab, never both.
                if order.source.starts_with("pcb_") {
                    notes.extend(order.notes.clone());
                }
                lines.push(
                    BuildPacketVendorLine {
                        name: order.name.clone(),
                        sku: order.sku.clone(),
                        manufacturer: order.manufacturer.clone(),
                        mpn: order.mpn.clone(),
                        or_equal: order.or_equal.clone(),
                        order_note: if held { Some("Held until pack size is confirmed".into()) } else { order.order_note() },
                        design_qty: order.quantity,
                        order_qty: if held { 0 } else { order.order_quantity() },
                        pack_qty: order.effective_pack_qty().filter(|_| !held),
                        unit_price: order.price.as_ref().filter(|_| !held).and_then(|p| p.unit_price),
                        order_cost,
                        currency: cur,
                        freshness: if order_cost.is_some() { "observed_catalog".to_owned() } else { "unpriced".to_owned() },
                        in_stock: None,
                        shop_prep: order.updated_spool_prep(&report.harness_cut_list).or_else(|| order.shop_prep.clone()),
                        url: order.best_url().filter(|_| purchase_hold.is_none()).map(|(url, _)| url.to_owned()),
                        notes,
                        alternate_suppliers: if purchase_hold.is_some() { Vec::new() } else { order.alternate_suppliers.clone() },
                        purchase_hold,
                    }
                    .withhold(),
                );
            }
            if lines.is_empty() {
                continue;
            }
            g_non_usd.values_mut().for_each(|v| *v = round_money(*v));
            let line_count = lines.len();
            vendors.push(BuildPacketVendor {
                vendor: group.vendor.clone(),
                matched_vendor: group.matched_vendor,
                rung_label: None,
                action_kind: None,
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
        let cots_verified_usd = round_money(cots_usd);

        let fab_schedule = build_fab_schedule_from_bom(report, custom_fab.as_ref());
        let (critical_path_days, critical_path_driver) = compute_critical_path(&fab_schedule, cots_line_count, None);

        let mut warnings = Vec::new();
        if report.summary.unclassified_line_items > 0 {
            warnings.push(format!(
                "INCOMPLETE BOM: {} unclassified part(s) ({} qty) excluded from order totals — resolve before procurement.",
                report.summary.unclassified_line_items, report.summary.unclassified_total_qty
            ));
        }
        let unready = report.buy_by_vendor.iter().flat_map(|g| &g.items).filter(|b| !b.states_maker_number() && (!b.has_vendor || b.sku.is_none())).count();
        if unready > 0 {
            warnings.push(format!("{unready} COTS line(s) missing a matched vendor or SKU, and a maker's number."));
        }
        if cots_unpriced_lines > 0 {
            warnings.push(format!("{cots_unpriced_lines} of {cots_line_count} COTS line(s) have no verified price (COTS USD total is partial)."));
        }
        if !cots_non_usd.is_empty() {
            let list: Vec<String> = cots_non_usd.iter().map(|(c, a)| format!("{a:.2} {c}")).collect();
            warnings.push(format!("Non-USD COTS subtotals kept isolated (not converted to USD): {}.", list.join(", ")));
        }
        if purchase_holds > 0 {
            warnings.push(format!("{purchase_holds} COTS line(s) on purchase hold — verify substitutions before ordering."));
        }
        if report.summary.cnc_laser_assumed_process_line_items > 0 {
            warnings
                .push(format!("{} custom part(s) use an assumed fabrication process — confirm with (attr process \"...\").", report.summary.cnc_laser_assumed_process_line_items));
        }
        if let Some(bs) = &report.summary.batch_scaling
            && bs.excluded_tier_overflow_lines > 0
        {
            let names = if bs.excluded_tier_overflow_names.is_empty() { String::new() } else { format!(": {}", bs.excluded_tier_overflow_names.join(", ")) };
            warnings.push(format!(
                "{} line(s) priced at 1 unit exceeded published quantity-break ceilings at {} units and are excluded from apples-to-apples batch totals{names}.",
                bs.excluded_tier_overflow_lines, bs.units
            ));
        }
        warnings.splice(0..0, report.not_laid_note.clone());
        warnings.extend(crate::incomplete_cut_note(&report.harness_cut_list));
        warnings.extend(crate::mass_doubt_note(&report.mass_doubts));
        warnings.extend(report.summary.batch_scaling.as_ref().and_then(|bs| bs.currency_change_warning()));
        if let Some(bench) = &report.bench {
            warnings.extend(bench.stock_warnings.iter().cloned());
        }

        let mut packet = Self {
            generator: format!("ink-bom {}", report.schema_version),
            assembly_name: report.assembly_name.clone(),
            source_file: report.source_file.clone(),
            made_with: report.made_with.clone(),
            batch_units: units,
            live_network_used: false,
            safety_notice: None,
            cots_verified_usd,
            cots_live_usd: 0.0,
            cots_observed_usd: cots_verified_usd,
            cots_non_usd,
            cots_line_count,
            cots_total_qty,
            cots_priced_lines,
            cots_unpriced_lines,
            cots_missing_vendor_or_sku: report.summary.cots_missing_vendor_or_sku,
            out_of_stock_lines: 0,
            purchase_holds,
            assumed_process_lines: report.summary.cnc_laser_assumed_process_line_items,
            unclassified_count: report.unclassified.len(),
            critical_path_days,
            critical_path_driver,
            warnings,
            batch_scaling: report.summary.batch_scaling.clone(),
            custom_fab_estimate: custom_fab,
            category_breakdown: report.summary.category_breakdown.clone(),
            bench_saved_usd: report.bench.as_ref().and_then(|b| b.saved_order_cost_usd),
            bench_lines,
            vendors,
            harness_cut_list: report.harness_cut_list.clone(),
            harness_summary,
            fab_schedule,
            unclassified: report.unclassified.clone(),
            readiness: SourcingReadiness::default(),
        };
        packet.readiness = compute_sourcing_readiness(&packet, compute_mass_coverage_from_bom(report));
        packet
    }
}

/// Build unified custom fabrication schedule rows from a [`BomReport`] and its [`CustomFabEstimate`].
pub fn build_fab_schedule_from_bom(report: &BomReport, est: Option<&CustomFabEstimate>) -> Vec<BuildPacketFabRow> {
    let by_id: BTreeMap<&str, &crate::custom_fab::CustomFabPartEstimate> = est.map(|e| e.parts.iter().map(|p| (p.id.as_str(), p)).collect()).unwrap_or_default();
    let units = report.effective_batch_units();
    let mut rows = Vec::with_capacity(report.print_3d.len() + report.cnc_laser.len() + report.pcb_fab.len());

    for p in &report.print_3d {
        let pe = by_id.get(p.id.as_str()).copied();
        let stock_spec = match (p.est_filament_mass_g, p.est_print_time_min) {
            (Some(g), Some(t)) => format!("Filament {g:.1} g/ea · {t:.1} min/ea"),
            (Some(g), None) => format!("Filament {g:.1} g/ea"),
            _ => "Envelope only (volume skipped)".to_owned(),
        };
        rows.push(BuildPacketFabRow {
            name: p.name.clone(),
            process: pe.map_or_else(|| "3D Print (FDM)".to_owned(), |e| e.process_label.clone()),
            process_assumed: p.material_inferred,
            material: p.material.clone(),
            qty_per_unit: pe.map_or_else(|| (p.quantity / units).max(1), |e| e.qty_per_unit),
            quantity: p.quantity,
            envelope_mm: p.envelope_mm,
            stock_spec,
            unit_mass_g: pe.and_then(|e| e.unit_mass_g).or(p.est_filament_mass_g),
            total_mass_g: pe.and_then(|e| e.total_mass_g).or(p.total_filament_mass_g),
            raw_stock_mass_g: pe.and_then(|e| e.raw_stock_mass_g),
            unit_cost_at_1_usd: pe.map(|e| e.unit_cost_at_1_usd),
            unit_cost_at_batch_usd: pe.map(|e| e.unit_cost_at_batch_usd),
            total_cost_usd: pe.map(|e| e.total_cost_usd),
            est_lead_time_days: pe.map_or(2, |e| e.est_lead_time_days),
            live_vendor_quote: None,
            basis: pe.map_or_else(String::new, |e| e.basis.clone()),
        });
    }

    for m in &report.cnc_laser {
        let pe = by_id.get(m.id.as_str()).copied();
        let mut stock_spec = format!("Stock {} mm", dimensions(m.raw_stock_mm));
        if let Some([fx, fy]) = m.flat_blank_mm {
            let _ = write!(stock_spec, " · flat blank {fx:.1}×{fy:.1} mm");
        }
        if let Some(b) = m.bend_count.filter(|&n| n > 0) {
            let _ = write!(stock_spec, " · {b} bend{}", if b == 1 { "" } else { "s" });
        }
        rows.push(BuildPacketFabRow {
            name: m.name.clone(),
            process: pe.map_or_else(|| m.process_label(), |e| e.process_label.clone()),
            process_assumed: m.process_inferred,
            material: m.material.clone(),
            qty_per_unit: pe.map_or_else(|| (m.quantity / units).max(1), |e| e.qty_per_unit),
            quantity: m.quantity,
            envelope_mm: m.envelope_mm,
            stock_spec,
            unit_mass_g: m.unit_mass_g,
            total_mass_g: m.total_mass_g,
            raw_stock_mass_g: pe.and_then(|e| e.raw_stock_mass_g).or(m.raw_stock_mass_g),
            unit_cost_at_1_usd: pe.map(|e| e.unit_cost_at_1_usd),
            unit_cost_at_batch_usd: pe.map(|e| e.unit_cost_at_batch_usd),
            total_cost_usd: pe.map(|e| e.total_cost_usd),
            est_lead_time_days: pe.map_or(7, |e| e.est_lead_time_days),
            live_vendor_quote: None,
            basis: pe.map_or_else(String::new, |e| e.basis.clone()),
        });
    }

    for b in &report.pcb_fab {
        let id = format!("pcb:{}", b.name);
        let pe = by_id.get(id.as_str()).copied();
        let stock_spec = format!("{}-layer · {} · min lot 5", b.layers, b.components_text());
        rows.push(BuildPacketFabRow {
            name: b.name.clone(),
            process: pe.map_or_else(|| format!("PCB Fabrication ({}-layer)", b.layers), |e| e.process_label.clone()),
            process_assumed: b.provisional,
            material: format!("FR4 ({:.1} mm)", if b.thickness_mm > 0.0 { b.thickness_mm } else { 1.6 }),
            qty_per_unit: pe.map_or_else(|| (b.quantity / units).max(1), |e| e.qty_per_unit),
            quantity: b.quantity,
            envelope_mm: [b.width_mm, b.height_mm, b.thickness_mm],
            stock_spec,
            unit_mass_g: None,
            total_mass_g: None,
            raw_stock_mass_g: None,
            unit_cost_at_1_usd: pe.map(|e| e.unit_cost_at_1_usd),
            unit_cost_at_batch_usd: pe.map(|e| e.unit_cost_at_batch_usd),
            total_cost_usd: pe.map(|e| e.total_cost_usd),
            est_lead_time_days: pe.map_or(7, |e| e.est_lead_time_days),
            live_vendor_quote: None,
            basis: pe.map_or_else(String::new, |e| e.basis.clone()),
        });
    }

    rows
}

/// Compute critical-path lead time (business days) and its driving bottleneck.
pub fn compute_critical_path(fab_schedule: &[BuildPacketFabRow], cots_line_count: usize, live_lead_override: Option<(u32, String)>) -> (u32, String) {
    let mut days = if cots_line_count > 0 { 3 } else { 0 };
    let mut driver = if cots_line_count > 0 { "Standard COTS ground shipping (est. 3 business days)".to_owned() } else { "No items".to_owned() };

    if let Some(slowest) = fab_schedule.iter().max_by_key(|r| r.est_lead_time_days)
        && slowest.est_lead_time_days >= days
    {
        days = slowest.est_lead_time_days;
        driver = format!("{} — {} (est. {} business days)", slowest.process, slowest.name, slowest.est_lead_time_days);
    }
    if let Some((live_days, live_driver)) = live_lead_override
        && live_days >= days
    {
        days = live_days;
        driver = live_driver;
    }
    (days, driver)
}

/// Render a [`BuildPacket`] as a crisp, self-contained Markdown Build Procurement Packet.
pub fn render_build_packet_markdown(packet: &BuildPacket) -> String {
    let mut md = String::with_capacity(8192);
    let units = packet.batch_units.max(1);
    let unit_badge = if units == 1 { "1 unit".to_owned() } else { format!("{units} units") };
    let title = context_eyebrow(&packet.assembly_name, &packet.source_file).unwrap_or(&packet.assembly_name);
    let _ = writeln!(md, "# Build Procurement Packet — {} ({unit_badge})\n", markdown::text(title));

    if let Some(safety) = &packet.safety_notice {
        let _ = writeln!(md, "> **Safety:** {}\n", markdown::text(safety));
    }

    // 1. Executive Summary
    md.push_str("## 1. Executive Summary\n\n");
    let _ = writeln!(md, "- **Source:** {}", markdown::code(&packet.source_file));
    if let Some(line) = markdown::made_with(packet.made_with.as_ref()) {
        let _ = writeln!(md, "{line}");
    }
    let _ = writeln!(md, "- **Build quantity:** {unit_badge}");
    let _ = writeln!(
        md,
        "- **Quote mode:** {}",
        if packet.live_network_used { "Live vendor pricing + offline custom-fab planning" } else { "Offline catalog snapshot + offline custom-fab planning" }
    );
    let cots_partial = if packet.cots_unpriced_lines > 0 { " *(partial — some COTS lines unpriced)*" } else { "" };
    let _ = writeln!(md, "- **Verified / Known COTS Total (USD):** **${:.2}**{cots_partial}", packet.cots_verified_usd);
    if !packet.cots_non_usd.is_empty() {
        let parts: Vec<String> = packet.cots_non_usd.iter().map(|(cur, amt)| format!("{amt:.2} {}", markdown::text(cur))).collect();
        let _ = writeln!(md, "- **Isolated Non-USD COTS Subtotals:** {} *(never mixed into USD)*", parts.join(", "));
    }
    if let Some(est) = &packet.custom_fab_estimate {
        let _ = writeln!(
            md,
            "- **Estimated Custom Fabrication (USD, offline planning — `estimated: true`):** **${:.2}** (${:.2}/assembly; 3D Print ${:.2} · Sheet/Laser ${:.2} · CNC ${:.2} · PCB ${:.2})",
            est.estimated_custom_fab_usd, est.per_assembly_custom_fab_usd, est.print_3d_usd, est.sheet_metal_usd, est.cnc_machined_usd, est.pcb_fab_usd
        );
        let non_usd_note = if packet.cots_non_usd.is_empty() { "" } else { " · excludes non-USD purchases" };
        let _ = writeln!(
            md,
            "- **Known COTS + Estimated Custom Fabrication (USD):** **${:.2}** *(Verified COTS ${:.2} + Estimated Custom Fab ${:.2}{non_usd_note})*{cots_partial}",
            est.estimated_total_build_usd, est.cots_total_usd, est.estimated_custom_fab_usd
        );
    } else {
        let _ = writeln!(md, "- **Estimated Custom Fabrication (USD):** $0.00 *(no custom fabricated parts)*");
    }
    if units > 1 {
        let mut savings_bits = Vec::new();
        if let Some(bs) = &packet.batch_scaling {
            let pct = bs.cots_savings_pct.map_or_else(String::new, |p| format!(" ({p:.1}%)"));
            savings_bits.push(format!(
                "COTS pack/tier/bar savings **${:.2}**{pct} vs {}× linear (${:.2} → ${:.2}, {} packs / {} bars avoided)",
                bs.total_cots_savings_usd, bs.units, bs.linear_cots_order_cost_usd, bs.batch_cots_order_cost_usd, bs.packs_saved, bs.bars_saved
            ));
        }
        if let Some(est) = &packet.custom_fab_estimate
            && est.batch_amortization_savings_usd > 0.0
        {
            let pct = BatchScalingSummary::compute_pct(est.linear_custom_fab_usd, est.batch_amortization_savings_usd).map_or_else(String::new, |p| format!(" ({p:.1}%)"));
            savings_bits.push(format!(
                "Custom-fab setup amortization savings **${:.2}**{pct} vs {}× linear (${:.2} → ${:.2})",
                est.batch_amortization_savings_usd, est.batch_units, est.linear_custom_fab_usd, est.estimated_custom_fab_usd
            ));
        }
        if !savings_bits.is_empty() {
            let _ = writeln!(md, "- **Batch Savings vs Linear {units}×:** {}", savings_bits.join("; "));
        }
    }
    let _ = writeln!(md, "- **Critical-Path Lead Time:** **{} business days** ({})", packet.critical_path_days, markdown::text(&packet.critical_path_driver));

    write_sourcing_readiness_md(&mut md, &packet.readiness);

    if !packet.warnings.is_empty() {
        md.push_str("\n### Warnings & Completeness Checks\n\n");
        for w in &packet.warnings {
            let _ = writeln!(md, "- ⚠ {}", markdown::text(w));
        }
    }

    if !packet.category_breakdown.is_empty() {
        md.push_str("\n### Verified COTS Cost Breakdown by Category\n\n");
        let has_non_usd = packet.category_breakdown.iter().any(|r| !r.non_usd_subtotals.is_empty());
        if has_non_usd {
            md.push_str("| Category | Lines | Priced / Unpriced | Known USD | USD Share | Non-USD |\n| --- | ---: | ---: | ---: | ---: | --- |\n");
        } else {
            md.push_str("| Category | Lines | Priced / Unpriced | Known USD | USD Share |\n| --- | ---: | ---: | ---: | ---: |\n");
        }
        for row in &packet.category_breakdown {
            let usd = if row.known_usd > 0.0 || (row.priced_lines > 0 && row.non_usd_subtotals.is_empty()) { format!("${:.2}", row.known_usd) } else { "—".to_owned() };
            let share = row.share_usd_pct.map_or_else(|| "—".to_owned(), |p| format!("{p:.1}%"));
            if has_non_usd {
                let other = if row.non_usd_subtotals.is_empty() {
                    "—".to_owned()
                } else {
                    row.non_usd_subtotals.iter().map(|(c, a)| format!("{a:.2} {}", markdown::text(c))).collect::<Vec<_>>().join(", ")
                };
                let _ = writeln!(md, "| {} | {} | {} / {} | {usd} | {share} | {other} |", row.category.label(), row.line_items, row.priced_lines, row.unpriced_lines);
            } else {
                let _ = writeln!(md, "| {} | {} | {} / {} | {usd} | {share} |", row.category.label(), row.line_items, row.priced_lines, row.unpriced_lines);
            }
        }
    }

    // 2. Per-Vendor Order Breakdown
    md.push_str("\n## 2. Per-Vendor Order Breakdown (COTS)\n");
    if packet.vendors.is_empty() {
        md.push_str("\nNo COTS parts to order.\n");
    } else {
        for v in &packet.vendors {
            let rung = v.rung_label.as_deref().map(|r| format!(" — {}", markdown::text(r))).unwrap_or_default();
            let mut subtotals = Vec::new();
            if let Some(usd) = v.usd_subtotal {
                subtotals.push(format!("${usd:.2} USD"));
            }
            for (cur, amt) in &v.non_usd_subtotals {
                subtotals.push(format!("{amt:.2} {}", markdown::text(cur)));
            }
            let sub_str = if subtotals.is_empty() { "unpriced".to_owned() } else { subtotals.join(" + ") };
            let line_word = if v.line_count == 1 { "line" } else { "lines" };
            let _ = writeln!(md, "\n### {}{rung} ({} {line_word} · {sub_str})\n", markdown::text(&v.vendor), v.line_count);
            md.push_str("| Part | SKU / MPN | Design Qty | Order Qty | Unit Price | Order Cost | Currency | Status |\n| --- | --- | ---: | ---: | ---: | ---: | --- | --- |\n");
            for item in &v.items {
                let code = match (item.sku.as_deref(), item.mpn.as_deref()) {
                    (Some(s), Some(m)) if s != m => format!("{s} / {m}"),
                    (Some(c), _) | (_, Some(c)) => c.to_owned(),
                    _ => "—".to_owned(),
                };
                let order_qty = match item.pack_qty {
                    Some(pq) if pq > 1 => pack_note(item.order_qty, Some(pq)),
                    _ => item.order_note.as_deref().map_or_else(|| item.order_qty.to_string(), markdown::text),
                };
                let unit_p = format_amount(item.unit_price);
                let ord_p = format_amount(item.order_cost);
                let cur = item.currency.as_deref().unwrap_or("—");
                let mut status_bits = vec![freshness_label(&item.freshness).1.to_owned()];
                match item.in_stock {
                    Some(true) => status_bits.push("in stock".to_owned()),
                    Some(false) => status_bits.push("OUT OF STOCK".to_owned()),
                    None => {}
                }
                if let Some(hold) = &item.purchase_hold {
                    status_bits.push(format!("HOLD: {hold}"));
                }
                if let Some(prep) = &item.shop_prep {
                    status_bits.push(format!("Shop prep: {prep}"));
                }
                if let Some(backup) = format_backup_suppliers_plain(&v.vendor, &item.alternate_suppliers) {
                    status_bits.push(backup);
                }
                let _ = writeln!(
                    md,
                    "| {} | {} | {} | {} | {unit_p} | {ord_p} | {} | {} |",
                    markdown::text(&item.name),
                    markdown::text(&code),
                    item.design_qty,
                    markdown::text(&order_qty),
                    markdown::text(cur),
                    markdown::text(&status_bits.join(" · "))
                );
            }
        }
    }

    if !packet.bench_lines.is_empty() {
        let saved = packet.bench_saved_usd.filter(|s| *s > 0.0).map(|s| format!(" (${s:.2} saved)")).unwrap_or_default();
        let _ = writeln!(md, "\n### Already on Your Bench{saved}\n");
        md.push_str("| Qty | Part | Vendor | Bench Stock |\n| ---: | --- | --- | --- |\n");
        for b in &packet.bench_lines {
            let _ = writeln!(md, "| {} | {} | {} | {} |", b.quantity, markdown::text(&b.name), markdown::text(&b.vendor), markdown::text(&b.bench_name));
        }
    }

    // 3. Wire & Ribbon Harness Cut-List
    md.push_str("\n## 3. Wire & Ribbon Harness Cut-List\n");
    if packet.harness_cut_list.is_empty() {
        md.push_str("\nNo routed wire or ribbon harnesses in this assembly.\n");
    } else {
        md.push_str("\n| Harness | Type | Qty | Conductors | Spec / Gauge | Cut Lengths (mm) | Spool Total (mm) | Spool Total (m / ft) |\n| --- | --- | ---: | ---: | --- | --- | ---: | ---: |\n");
        for h in &packet.harness_cut_list {
            let [mm, m_ft] = spool_cells(h);
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} | {mm} | {m_ft} |",
                markdown::text(&h.label()),
                h.kind.label(),
                h.quantity,
                h.conductor_count,
                markdown::text(&harness_spec(h)),
                markdown::text(&markdown::format_cut_lengths(h)),
            );
        }
        if let Some(hs) = &packet.harness_summary {
            let _ = writeln!(
                md,
                "\n**Total Spool Length:** {:.1} mm (**{:.2} m / {:.1} ft**)",
                hs.total_spool_length_mm,
                hs.total_spool_length_mm / 1000.0,
                hs.total_spool_length_mm / 304.8
            );
            if !hs.reels.is_empty() {
                md.push_str("\n### Consolidated Reel Requirements\n\n| Reel / Spec | Order as | Harnesses | Conductors | Total (m) | Total (ft) |\n| --- | --- | ---: | ---: | ---: | ---: |\n");
                for r in &hs.reels {
                    let _ = writeln!(
                        md,
                        "| {} | {} | {} | {} | {:.3} m | {:.2} ft |",
                        markdown::text(&r.spec()),
                        markdown::text(&r.order_as()),
                        r.harness_count,
                        r.total_conductors,
                        r.total_length_m,
                        r.total_length_ft
                    );
                }
            }
        }
    }

    // 4. Custom Fabrication Schedule
    md.push_str("\n## 4. Custom Fabrication Schedule (Offline Planning Estimate)\n");
    if packet.fab_schedule.is_empty() {
        md.push_str("\nNo custom fabricated parts in this assembly.\n");
    } else {
        if let Some(est) = &packet.custom_fab_estimate {
            let _ = writeln!(md, "\n> **Estimate Notice (`estimated: true`):** {}\n", markdown::text(&est.disclaimer));
        }
        let qty_hdr = if units > 1 { format!("Qty ({units}×)") } else { "Qty".to_owned() };
        if units > 1 {
            let _ = writeln!(
                md,
                "| Part | Process | Material | {qty_hdr} | Dimensions (mm) | Stock / Spec | Mass (g) | Est. Unit @ 1 | Est. Unit @ {units} | Est. Total (USD) | Lead Time |"
            );
            md.push_str("| --- | --- | --- | ---: | --- | --- | ---: | ---: | ---: | ---: | ---: |\n");
        } else {
            md.push_str("| Part | Process | Material | Qty | Dimensions (mm) | Stock / Spec | Mass (g) | Est. Unit (USD) | Est. Total (USD) | Lead Time |\n");
            md.push_str("| --- | --- | --- | ---: | --- | --- | ---: | ---: | ---: | ---: |\n");
        }
        for row in &packet.fab_schedule {
            let mass = match (row.unit_mass_g, row.total_mass_g) {
                (Some(u), Some(t)) if row.quantity > 1 => format!("{} ({}/ea)", format_mass_g(t), format_mass_g(u)),
                (Some(u), _) => format_mass_g(u),
                (None, Some(t)) => format_mass_g(t),
                _ => "—".to_owned(),
            };
            let u1 = row.unit_cost_at_1_usd.map_or_else(|| "—".to_owned(), |v| format!("${v:.2}"));
            let un = row.unit_cost_at_batch_usd.map_or_else(|| "—".to_owned(), |v| format!("${v:.2}"));
            let tot = row.total_cost_usd.map_or_else(|| "—".to_owned(), |v| format!("${v:.2} *(est.)*"));
            let mut proc = row.process.clone();
            if let Some(live) = &row.live_vendor_quote {
                let _ = write!(proc, " [{live}]");
            }
            if units > 1 {
                let _ = writeln!(
                    md,
                    "| {} | {} | {} | {} | {} | {} | {} | {u1} | {un} | {tot} | {} d |",
                    markdown::text(&row.name),
                    markdown::text(&proc),
                    markdown::text(&row.material),
                    row.quantity,
                    dimensions(row.envelope_mm),
                    markdown::text(&row.stock_spec),
                    mass,
                    row.est_lead_time_days,
                );
            } else {
                let _ = writeln!(
                    md,
                    "| {} | {} | {} | {} | {} | {} | {} | {u1} | {tot} | {} d |",
                    markdown::text(&row.name),
                    markdown::text(&proc),
                    markdown::text(&row.material),
                    row.quantity,
                    dimensions(row.envelope_mm),
                    markdown::text(&row.stock_spec),
                    mass,
                    row.est_lead_time_days,
                );
            }
        }
        if let Some(est) = &packet.custom_fab_estimate {
            let mass_note = match (est.total_custom_mass_g, est.total_raw_stock_mass_g) {
                (Some(f), Some(r)) => format!(" · Finished/filament mass: **{f:.1} g** · Raw stock input: **{r:.1} g**"),
                (Some(f), None) => format!(" · Finished/filament mass: **{f:.1} g**"),
                _ => String::new(),
            };
            let _ = writeln!(
                md,
                "\n**Estimated Custom Fabrication Subtotal:** **${:.2} USD** *(offline planning estimate; strictly separate from verified COTS ${:.2} USD)*{mass_note}",
                est.estimated_custom_fab_usd, est.cots_total_usd
            );
        }
    }

    if !packet.unclassified.is_empty() {
        md.push_str("\n## Unclassified Parts (Action Required)\n\n| Part | Qty | Material | Envelope (mm) | Reason | First Fix |\n| --- | ---: | --- | --- | --- | --- |\n");
        for u in &packet.unclassified {
            let mat = u.material_description().unwrap_or_else(|| "—".to_owned());
            let fix = u.fixes.first().map(|f| format!("{}: {}", f.route, f.add.join(" "))).unwrap_or_else(|| "—".to_owned());
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} |",
                markdown::text(&u.name),
                u.quantity,
                markdown::text(&mat),
                dimensions(u.envelope_mm),
                markdown::text(&u.reason),
                markdown::text(&fix)
            );
        }
    }

    md
}

/// Render a [`BuildPacket`] as one self-contained, printable, light/dark, strictly XSS-safe HTML document.
pub fn render_build_packet_html(packet: &BuildPacket) -> String {
    let mut h = String::with_capacity(24 * 1024);
    let units = packet.batch_units.max(1);
    let unit_badge = if units == 1 { "1 unit".to_owned() } else { format!("{units} units") };
    let eyebrow = context_eyebrow(&packet.assembly_name, &packet.source_file);

    let _ = writeln!(
        h,
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\"/>\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"/>\n<meta name=\"color-scheme\" content=\"light dark\"/>\n<meta name=\"generator\" content=\"{}\"/>\n<title>{} — Build Procurement Packet</title>\n<style>{PACKET_CSS}</style>\n</head>\n<body>\n<main class=\"packet\" data-units=\"{units}\">",
        html_escape(&packet.generator),
        html_escape(&packet.assembly_name),
    );

    // Header
    h.push_str("<header class=\"head\"><div class=\"head-title\">");
    if let Some(ctx) = eyebrow {
        let _ = write!(h, "<div class=\"eyebrow\">{}</div>", html_escape(ctx));
    }
    let _ = writeln!(
        h,
        "<h1>{}</h1><p class=\"sub\">Build Procurement Packet · <strong>{unit_badge}</strong> · <code class=\"src-path\">{}{}</code></p></div>\
         <div class=\"badges\"><span class=\"pill {}\">{}</span><span class=\"pill accent\">Critical path: {}d</span></div></header>",
        html_escape(&packet.assembly_name),
        html_escape(&packet.source_file),
        html_escape(&packet.made_with.as_ref().map(|m| m.options()).filter(|o| !o.is_empty()).map_or_else(String::new, |o| format!(" {o}"))),
        if packet.live_network_used { "pill-live" } else { "" },
        if packet.live_network_used { "Live quotes + offline fab estimate" } else { "Offline snapshot + offline fab estimate" },
        packet.critical_path_days,
    );

    // Quick section jump bar (hidden in print)
    let _ = write!(
        h,
        "<nav class=\"toc no-print\" aria-label=\"Packet sections\">\
         <a href=\"#executive-summary\">1. Summary</a>\
         <a href=\"#readiness\">Readiness</a>\
         <a href=\"#vendors\">2. Vendors ({})</a>\
         <a href=\"#harness\">3. Harnesses ({})</a>\
         <a href=\"#custom-fab\">4. Custom Fab ({})</a>",
        packet.vendors.len(),
        packet.harness_cut_list.len(),
        packet.fab_schedule.len(),
    );
    if !packet.unclassified.is_empty() {
        let _ = write!(h, "<a href=\"#unclassified\" class=\"toc-warn\">Unclassified ({})</a>", packet.unclassified.len());
    }
    h.push_str("</nav>\n");

    if let Some(safety) = &packet.safety_notice {
        let _ = writeln!(h, "<div class=\"banner info\"><strong>Safety:</strong> {}</div>", html_escape(safety));
    }

    // 1. Executive Summary KPI cards
    h.push_str("<section id=\"executive-summary\"><h2>1. Executive Summary</h2>\n<div class=\"kpis\">\n");

    let cots_sub = if packet.cots_live_usd > 0.0 && packet.cots_observed_usd > 0.0 {
        format!("Live ${:.2} · Observed ${:.2} · {}/{} priced", packet.cots_live_usd, packet.cots_observed_usd, packet.cots_priced_lines, packet.cots_line_count)
    } else if packet.cots_unpriced_lines > 0 {
        format!("{}/{} priced (partial)", packet.cots_priced_lines, packet.cots_line_count)
    } else {
        format!("{} line(s) · {} qty", packet.cots_line_count, packet.cots_total_qty)
    };
    let mut non_usd_html = String::new();
    if !packet.cots_non_usd.is_empty() {
        let parts: Vec<String> = packet.cots_non_usd.iter().map(|(c, a)| format!("{a:.2} {}", html_escape(c))).collect();
        let _ = write!(non_usd_html, "<div class=\"kpi-extra kpi-iso\">Isolated non-USD: {}</div>", parts.join(", "));
    }
    let _ = writeln!(
        h,
        "<article class=\"kpi verified\"><div class=\"kpi-label\">Verified / Known COTS (USD) <span class=\"tag tag-verified\">COTS</span></div><div class=\"kpi-val\">${:.2}</div><div class=\"kpi-sub\">{}</div>{non_usd_html}</article>",
        packet.cots_verified_usd,
        html_escape(&cots_sub),
    );

    if let Some(est) = &packet.custom_fab_estimate {
        let (total, total_basis) = if packet.cots_unpriced_lines > 0 {
            ("Known So Far (USD)", format!("{} line(s) have no price", packet.cots_unpriced_lines))
        } else {
            ("Est. Total Build (USD)", "COTS + est. fab".to_owned())
        };
        let _ = writeln!(
            h,
            "<article class=\"kpi estimate\"><div class=\"kpi-label\">Est. Custom Fab (USD) <span class=\"tag tag-est\">estimated: true</span></div><div class=\"kpi-val\">${:.2}</div><div class=\"kpi-sub\">${:.2}/unit · {} custom part(s) · not a vendor quote</div><div class=\"kpi-extra\">Print ${:.2} · Sheet ${:.2} · CNC ${:.2} · PCB ${:.2}</div></article>",
            est.estimated_custom_fab_usd, est.per_assembly_custom_fab_usd, est.estimated_part_count, est.print_3d_usd, est.sheet_metal_usd, est.cnc_machined_usd, est.pcb_fab_usd,
        );
        let _ = writeln!(
            h,
            "<article class=\"kpi total\"><div class=\"kpi-label\">{total} <span class=\"tag tag-est\">{total_basis}</span></div><div class=\"kpi-val\">${:.2}</div><div class=\"kpi-sub\">Verified COTS (${:.2}) + Offline Fab (${:.2})</div>{non_usd_html}</article>",
            est.estimated_total_build_usd, est.cots_total_usd, est.estimated_custom_fab_usd,
        );
    } else {
        h.push_str("<article class=\"kpi estimate\"><div class=\"kpi-label\">Est. Custom Fab (USD)</div><div class=\"kpi-val\">$0.00</div><div class=\"kpi-sub\">No custom parts</div></article>\n");
        let _ = writeln!(
            h,
            "<article class=\"kpi total\"><div class=\"kpi-label\">Known COTS Build (USD)</div><div class=\"kpi-val\">${:.2}</div><div class=\"kpi-sub\">COTS only (no custom fab)</div>{non_usd_html}</article>",
            packet.cots_verified_usd,
        );
    }

    let _ = writeln!(
        h,
        "<article class=\"kpi lead\"><div class=\"kpi-label\">Critical-Path Lead Time</div><div class=\"kpi-val\">{} bus. days</div><div class=\"kpi-sub\">{}</div></article>",
        packet.critical_path_days,
        html_escape(&packet.critical_path_driver),
    );
    h.push_str("</div>\n");

    // Explicit pricing provenance legend separating verified COTS vs offline custom-fab planning estimates
    h.push_str(
        "<div class=\"legend\">\
         <span><i class=\"dot dot-ver\"></i><strong>Verified / Observed COTS:</strong> live vendor price or static catalog snapshot; non-USD currencies kept strictly isolated.</span>\
         <span><i class=\"dot dot-est\"></i><strong>Offline Custom-Fab Estimate (<code>estimated: true</code>):</strong> deterministic geometry/mass planning model — never mixed into COTS totals.</span>\
         <span><i class=\"dot dot-q\"></i><strong>Quote Req. / Unpriced:</strong> shown as <code>—</code>; never fabricated.</span>\
         </div>\n",
    );

    write_sourcing_readiness_html(&mut h, &packet.readiness);

    // Batch savings summary block
    if units > 1 && (packet.batch_scaling.is_some() || packet.custom_fab_estimate.as_ref().is_some_and(|e| e.batch_amortization_savings_usd > 0.0)) {
        let _ = writeln!(
            h,
            "<h3>Batch Scaling vs Linear Projection (1 unit vs {units} units)</h3>\n\
             <div class=\"table-wrap\"><table class=\"resp-table\"><thead><tr>\
             <th>Cost Stream</th><th class=\"num\">1× Unit</th><th class=\"num\">{units}× Linear</th><th class=\"num\">{units}× Batch</th><th class=\"num\">Per Unit</th><th class=\"num\">Savings</th>\
             </tr></thead><tbody>"
        );
        if let Some(bs) = &packet.batch_scaling {
            let pct = bs.cots_savings_pct.map_or_else(String::new, |p| format!(" ({p:.1}%)"));
            let _ = writeln!(
                h,
                "<tr><td class=\"col-primary\" data-label=\"Cost Stream\"><strong>Verified COTS (USD)</strong></td>\
                 <td class=\"num\" data-label=\"1× Unit\">${:.2}</td>\
                 <td class=\"num\" data-label=\"{units}× Linear\">${:.2}</td>\
                 <td class=\"num\" data-label=\"{units}× Batch\">${:.2}</td>\
                 <td class=\"num\" data-label=\"Per Unit\">${:.2}</td>\
                 <td class=\"num good\" data-label=\"Savings\">${:.2}{pct}</td></tr>",
                bs.single_unit_cots_order_cost_usd, bs.linear_cots_order_cost_usd, bs.batch_cots_order_cost_usd, bs.per_unit_cots_order_cost_usd, bs.total_cots_savings_usd
            );
            for (cur, c) in &bs.non_usd {
                let cpct = c.savings_pct.map_or_else(String::new, |p| format!(" ({p:.1}%)"));
                let cur_e = html_escape(cur);
                let _ = writeln!(
                    h,
                    "<tr><td class=\"col-primary\" data-label=\"Cost Stream\"><strong>Verified COTS ({cur_e})</strong></td>\
                     <td class=\"num\" data-label=\"1× Unit\">{:.2} {cur_e}</td>\
                     <td class=\"num\" data-label=\"{units}× Linear\">{:.2} {cur_e}</td>\
                     <td class=\"num\" data-label=\"{units}× Batch\">{:.2} {cur_e}</td>\
                     <td class=\"num\" data-label=\"Per Unit\">{:.2} {cur_e}</td>\
                     <td class=\"num good\" data-label=\"Savings\">{:.2} {cur_e}{cpct}</td></tr>",
                    c.single_unit_order_cost, c.linear_order_cost, c.batch_order_cost, c.per_unit_order_cost, c.total_savings
                );
            }
        }
        if let Some(est) = &packet.custom_fab_estimate {
            let single = round_money(est.linear_custom_fab_usd / units as f64);
            let pct = BatchScalingSummary::compute_pct(est.linear_custom_fab_usd, est.batch_amortization_savings_usd).map_or_else(String::new, |p| format!(" ({p:.1}%)"));
            let _ = writeln!(
                h,
                "<tr class=\"row-est\"><td class=\"col-primary\" data-label=\"Cost Stream\"><strong>Est. Custom Fab (USD)</strong> <span class=\"tag tag-est\">offline</span></td>\
                 <td class=\"num\" data-label=\"1× Unit\">${single:.2}</td>\
                 <td class=\"num\" data-label=\"{units}× Linear\">${:.2}</td>\
                 <td class=\"num\" data-label=\"{units}× Batch\">${:.2}</td>\
                 <td class=\"num\" data-label=\"Per Unit\">${:.2}</td>\
                 <td class=\"num good\" data-label=\"Savings\">${:.2}{pct}</td></tr>",
                est.linear_custom_fab_usd, est.estimated_custom_fab_usd, est.per_assembly_custom_fab_usd, est.batch_amortization_savings_usd
            );
        }
        h.push_str("</tbody></table></div>\n");
        if let Some(bs) = &packet.batch_scaling {
            let mut bits = Vec::new();
            if bs.pack_and_moq_savings_usd > 0.0 || bs.packs_saved > 0 {
                bits.push(format!("pack/MOQ sharing ${:.2} ({} packs avoided)", bs.pack_and_moq_savings_usd, bs.packs_saved));
            }
            if bs.price_break_savings_usd > 0.0 {
                bits.push(format!("quantity-break tiers ${:.2}", bs.price_break_savings_usd));
            }
            if bs.stock_nesting_savings_usd > 0.0 || bs.bars_saved > 0 {
                bits.push(format!("bar-stock nesting ${:.2} ({} bars avoided)", bs.stock_nesting_savings_usd, bs.bars_saved));
            }
            if !bits.is_empty() {
                let _ = writeln!(h, "<p class=\"footnote\">COTS batch savings drivers: {}.</p>", html_escape(&bits.join(" · ")));
            }
        }
    }

    // Verified COTS Cost Breakdown by Category (mirrors the Markdown section)
    if !packet.category_breakdown.is_empty() {
        let has_non_usd = packet.category_breakdown.iter().any(|r| !r.non_usd_subtotals.is_empty());
        h.push_str("<h3>Verified COTS Cost Breakdown by Category</h3>\n<div class=\"table-wrap\"><table class=\"resp-table\"><thead><tr><th>Category</th><th class=\"num\">Lines</th><th class=\"num\">Priced / Unpriced</th><th class=\"num\">Known USD</th><th class=\"num\">USD Share</th>");
        if has_non_usd {
            h.push_str("<th>Non-USD</th>");
        }
        h.push_str("</tr></thead><tbody>\n");
        for row in &packet.category_breakdown {
            let usd = if row.known_usd > 0.0 || (row.priced_lines > 0 && row.non_usd_subtotals.is_empty()) { format!("${:.2}", row.known_usd) } else { "—".to_owned() };
            let share_html = match row.share_usd_pct {
                Some(p) if p > 0.0 => format!("<span class=\"share-bar\"><span style=\"width:{:.1}%\"></span></span> {:.1}%", p.min(100.0), p),
                Some(_) => "0.0%".to_owned(),
                None => "—".to_owned(),
            };
            let _ = write!(
                h,
                "<tr><td class=\"col-primary\" data-label=\"Category\"><strong>{}</strong></td>\
                 <td class=\"num\" data-label=\"Lines\">{}</td>\
                 <td class=\"num\" data-label=\"Priced / Unpriced\">{} / {}</td>\
                 <td class=\"num\" data-label=\"Known USD\">{usd}</td>\
                 <td class=\"num\" data-label=\"USD Share\">{share_html}</td>",
                row.category.label(),
                row.line_items,
                row.priced_lines,
                row.unpriced_lines,
            );
            if has_non_usd {
                let other = if row.non_usd_subtotals.is_empty() {
                    "—".to_owned()
                } else {
                    row.non_usd_subtotals.iter().map(|(c, a)| format!("{a:.2} {}", html_escape(c))).collect::<Vec<_>>().join(", ")
                };
                let _ = write!(h, "<td data-label=\"Non-USD\">{other}</td>");
            }
            h.push_str("</tr>\n");
        }
        h.push_str("</tbody></table></div>\n");
    }

    if !packet.warnings.is_empty() {
        h.push_str("<div class=\"banner warn\"><strong>Warnings &amp; Completeness Gaps</strong><ul>\n");
        for w in &packet.warnings {
            let _ = writeln!(h, "<li>{}</li>", html_escape(w));
        }
        h.push_str("</ul></div>\n");
    }
    h.push_str("</section>\n");

    // 2. Per-Vendor Order Breakdown
    h.push_str("<section id=\"vendors\"><h2>2. Per-Vendor Order Breakdown (COTS)</h2>\n");
    if packet.vendors.is_empty() {
        h.push_str("<p class=\"muted\">No COTS parts to order.</p>\n");
    } else {
        for v in &packet.vendors {
            let mut subtotals = Vec::new();
            if let Some(usd) = v.usd_subtotal {
                subtotals.push(format!("${usd:.2} USD"));
            }
            for (cur, amt) in &v.non_usd_subtotals {
                subtotals.push(format!("{amt:.2} {}", html_escape(cur)));
            }
            let sub = if subtotals.is_empty() { "Unpriced".to_owned() } else { subtotals.join(" + ") };
            let rung = v.rung_label.as_deref().map(|r| format!(" <span class=\"pill\">{}</span>", html_escape(r))).unwrap_or_default();
            let unsourced_cls = if v.matched_vendor { "" } else { " vendor-unsourced" };
            let _ = writeln!(
                h,
                "<div class=\"vendor-block{unsourced_cls}\"><div class=\"vendor-head\"><h3>{}{rung}</h3><span class=\"vendor-sub\">{} line(s) · <strong>{sub}</strong></span></div>\n\
                 <div class=\"table-wrap\"><table class=\"resp-table vendor-table\"><thead><tr>\
                 <th>Part</th><th>SKU / MPN</th><th class=\"num\">Design</th><th class=\"num\">Order</th><th class=\"num\">Unit</th><th class=\"num\">Order Cost</th><th>Status / Notes</th>\
                 </tr></thead><tbody>",
                html_escape(&v.vendor),
                v.line_count,
            );
            for item in &v.items {
                let code = match (item.sku.as_deref(), item.mpn.as_deref()) {
                    (Some(s), Some(m)) if s != m => format!("{s} / {m}"),
                    (Some(c), _) | (_, Some(c)) => c.to_owned(),
                    _ => "—".to_owned(),
                };
                let name_cell = match item.url.as_deref().and_then(safe_web_url) {
                    Some(url) => format!("<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{}</a>", html_escape(url), html_escape(&item.name)),
                    None => html_escape(&item.name),
                };
                let order_qty = match item.pack_qty {
                    Some(pq) if pq > 1 => pack_note(item.order_qty, Some(pq)),
                    _ => item.order_note.as_deref().map_or_else(|| item.order_qty.to_string(), html_escape),
                };
                let cur_suffix = item.currency.as_deref().filter(|c| !c.is_empty()).map(|c| format!(" {}", html_escape(c))).unwrap_or_default();
                let unit_disp = item.unit_price.filter(|x| x.is_finite()).map_or_else(|| "—".to_owned(), |v| format!("{}{cur_suffix}", format_amount(Some(v))));
                let cost_disp = item.order_cost.filter(|x| x.is_finite()).map_or_else(|| "—".to_owned(), |v| format!("{}{cur_suffix}", format_amount(Some(v))));

                let mut status_bits = vec![freshness_badge(&item.freshness)];
                match item.in_stock {
                    Some(true) => status_bits.push("<span class=\"badge b-good\">In stock</span>".to_owned()),
                    Some(false) => status_bits.push("<span class=\"badge b-bad\">OUT OF STOCK</span>".to_owned()),
                    None => {}
                }
                if let Some(hold) = &item.purchase_hold {
                    status_bits.push(format!("<span class=\"badge b-bad\">HOLD</span> {}", html_escape(hold)));
                }
                if let Some(prep) = &item.shop_prep {
                    status_bits.push(format!("<span class=\"note-txt\">Shop prep: {}</span>", html_escape(prep)));
                }
                for n in &item.notes {
                    status_bits.push(format!("<span class=\"note-txt\">{}</span>", html_escape(n)));
                }
                if let Some(backup_html) = format_backup_suppliers_html(&v.vendor, &item.alternate_suppliers) {
                    status_bits.push(backup_html);
                }
                let _ = writeln!(
                    h,
                    "<tr><td class=\"col-primary\" data-label=\"Part\">{name_cell}</td>\
                     <td class=\"code-cell\" data-label=\"SKU / MPN\"><code>{}</code></td>\
                     <td class=\"num\" data-label=\"Design Qty\">{}</td>\
                     <td class=\"num\" data-label=\"Order Qty\"><span class=\"cell-val\">{order_qty}</span></td>\
                     <td class=\"num\" data-label=\"Unit\">{unit_disp}</td>\
                     <td class=\"num\" data-label=\"Order Cost\"><strong>{cost_disp}</strong></td>\
                     <td class=\"status-cell\" data-label=\"Status / Notes\"><span class=\"cell-val\">{}</span></td></tr>",
                    html_escape(&code),
                    item.design_qty,
                    status_bits.join(" "),
                );
            }
            if v.items.len() >= 2 && (v.usd_subtotal.is_some() || !v.non_usd_subtotals.is_empty()) {
                let _ = writeln!(
                    h,
                    "</tbody><tfoot><tr class=\"tfoot-row\"><td colspan=\"5\" class=\"foot-label\">{} subtotal ({}/{} priced)</td><td class=\"num\" colspan=\"2\"><strong>{sub}</strong></td></tr></tfoot></table></div></div>",
                    html_escape(&v.vendor),
                    v.priced_lines,
                    v.line_count,
                );
            } else {
                h.push_str("</tbody></table></div></div>\n");
            }
        }
    }

    if !packet.bench_lines.is_empty() {
        let saved = packet.bench_saved_usd.filter(|s| *s > 0.0).map(|s| format!(" (${s:.2} saved)")).unwrap_or_default();
        let _ = writeln!(
            h,
            "<h3>Already on Your Bench{saved}</h3><div class=\"table-wrap\"><table class=\"resp-table\"><thead><tr><th class=\"num\">Qty</th><th>Part</th><th>Vendor</th><th>Bench Stock</th></tr></thead><tbody>"
        );
        for b in &packet.bench_lines {
            let _ = writeln!(
                h,
                "<tr><td class=\"num\" data-label=\"Qty\">{}</td><td class=\"col-primary\" data-label=\"Part\">{}</td><td data-label=\"Vendor\">{}</td><td data-label=\"Bench Stock\">{}</td></tr>",
                b.quantity,
                html_escape(&b.name),
                html_escape(&b.vendor),
                html_escape(&b.bench_name)
            );
        }
        h.push_str("</tbody></table></div>\n");
    }
    h.push_str("</section>\n");

    // 3. Wire & Ribbon Harness Cut-List
    h.push_str("<section id=\"harness\"><h2>3. Wire &amp; Ribbon Harness Cut-List</h2>\n");
    if packet.harness_cut_list.is_empty() {
        h.push_str("<p class=\"muted\">No routed wire or ribbon harnesses in this assembly.</p>\n");
    } else {
        h.push_str("<div class=\"table-wrap\"><table class=\"resp-table\"><thead><tr><th>Harness</th><th>Type</th><th class=\"num\">Qty</th><th class=\"num\">Cond.</th><th>Spec / Gauge</th><th>Cut Lengths (mm)</th><th class=\"num\">Spool (mm)</th><th class=\"num\">Spool (m / ft)</th></tr></thead><tbody>\n");
        for entry in &packet.harness_cut_list {
            let [mm, m_ft] = spool_cells(entry);
            let _ = writeln!(
                h,
                "<tr><td class=\"col-primary\" data-label=\"Harness\"><strong>{}</strong></td>\
                 <td data-label=\"Type\">{}</td>\
                 <td class=\"num\" data-label=\"Qty\">{}</td>\
                 <td class=\"num\" data-label=\"Conductors\">{}</td>\
                 <td data-label=\"Spec / Gauge\">{}</td>\
                 <td data-label=\"Cut Lengths (mm)\">{}</td>\
                 <td class=\"num\" data-label=\"Spool (mm)\">{mm}</td>\
                 <td class=\"num\" data-label=\"Spool (m / ft)\">{m_ft}</td></tr>",
                html_escape(&entry.label()),
                entry.kind.label(),
                entry.quantity,
                entry.conductor_count,
                html_escape(&harness_spec(entry)),
                html_escape(&markdown::format_cut_lengths(entry)),
            );
        }
        h.push_str("</tbody></table></div>\n");
        if let Some(hs) = &packet.harness_summary {
            let _ = writeln!(
                h,
                "<p class=\"summary-line\"><strong>Total Spool Length:</strong> {:.1} mm (<strong>{:.2} m / {:.1} ft</strong>)</p>",
                hs.total_spool_length_mm,
                hs.total_spool_length_mm / 1000.0,
                hs.total_spool_length_mm / 304.8,
            );
            if !hs.reels.is_empty() {
                h.push_str("<h3>Consolidated Reel Requirements</h3><div class=\"table-wrap\"><table class=\"resp-table\"><thead><tr><th>Reel / Spec</th><th>Order as</th><th class=\"num\">Harnesses</th><th class=\"num\">Conductors</th><th class=\"num\">Total (m)</th><th class=\"num\">Total (ft)</th></tr></thead><tbody>\n");
                for r in &hs.reels {
                    let _ = writeln!(
                        h,
                        "<tr><td class=\"col-primary\" data-label=\"Reel / Spec\"><strong>{}</strong></td>\
                         <td data-label=\"Order as\">{}</td>\
                         <td class=\"num\" data-label=\"Harnesses\">{}</td>\
                         <td class=\"num\" data-label=\"Conductors\">{}</td>\
                         <td class=\"num\" data-label=\"Total (m)\">{:.3} m</td>\
                         <td class=\"num\" data-label=\"Total (ft)\">{:.2} ft</td></tr>",
                        html_escape(&r.spec()),
                        html_escape(&r.order_as()),
                        r.harness_count,
                        r.total_conductors,
                        r.total_length_m,
                        r.total_length_ft
                    );
                }
                h.push_str("</tbody></table></div>\n");
            }
        }
    }
    h.push_str("</section>\n");

    // 4. Custom Fabrication Schedule (compact 8/9-column layout)
    h.push_str("<section id=\"custom-fab\"><h2>4. Custom Fabrication Schedule <span class=\"tag tag-est\">estimated: true</span></h2>\n");
    if packet.fab_schedule.is_empty() {
        h.push_str("<p class=\"muted\">No custom fabricated parts in this assembly.</p>\n");
    } else {
        if let Some(est) = &packet.custom_fab_estimate {
            let _ = writeln!(h, "<div class=\"banner est\"><strong>Offline Planning Estimate (<code>estimated: true</code>):</strong> {}</div>", html_escape(&est.disclaimer));
        }
        if units > 1 {
            let _ = writeln!(
                h,
                "<div class=\"table-wrap\"><table class=\"resp-table fab-table\"><thead><tr>\
                 <th>Part</th><th>Process &amp; Material</th><th class=\"num\">Qty</th><th>Dimensions &amp; Stock</th><th class=\"num\">Mass (g)</th><th class=\"num\">Est. @ 1</th><th class=\"num\">Est. @ {units}</th><th class=\"num\">Est. Total</th><th class=\"num\">Lead</th>\
                 </tr></thead><tbody>"
            );
        } else {
            h.push_str(
                "<div class=\"table-wrap\"><table class=\"resp-table fab-table\"><thead><tr>\
                 <th>Part</th><th>Process &amp; Material</th><th class=\"num\">Qty</th><th>Dimensions &amp; Stock</th><th class=\"num\">Mass (g)</th><th class=\"num\">Est. Unit</th><th class=\"num\">Est. Total</th><th class=\"num\">Lead</th>\
                 </tr></thead><tbody>\n",
            );
        }
        for row in &packet.fab_schedule {
            let mass = match (row.unit_mass_g, row.total_mass_g) {
                (Some(u), Some(t)) if row.quantity > 1 => format!("{} <span class=\"muted\">({}/ea)</span>", format_mass_g(t), format_mass_g(u)),
                (Some(u), _) => format_mass_g(u),
                (None, Some(t)) => format_mass_g(t),
                _ => "—".to_owned(),
            };
            let u1 = row.unit_cost_at_1_usd.map_or_else(|| "—".to_owned(), |v| format!("${v:.2}"));
            let un = row.unit_cost_at_batch_usd.map_or_else(|| "—".to_owned(), |v| format!("${v:.2}"));
            let tot = row.total_cost_usd.map_or_else(|| "—".to_owned(), |v| format!("${v:.2}"));
            let mut proc_html = if row.process_assumed {
                format!("<strong>{}</strong> <span class=\"badge b-bad\">confirm</span>", html_escape(&row.process))
            } else {
                format!("<strong>{}</strong>", html_escape(&row.process))
            };
            let _ = write!(proc_html, "<div class=\"cell-sub\">{}</div>", html_escape(&row.material));
            if let Some(live) = &row.live_vendor_quote {
                let _ = write!(proc_html, "<div class=\"cell-sub\"><span class=\"badge b-live\">{}</span></div>", html_escape(live));
            }
            let dims_stock_html = format!("<div>{} mm</div><div class=\"cell-sub\">{}</div>", dimensions(row.envelope_mm), html_escape(&row.stock_spec));
            let basis_html = if row.basis.is_empty() {
                String::new()
            } else {
                format!("<details class=\"basis-details no-print\"><summary>Formula basis</summary><p class=\"basis\">{}</p></details>", html_escape(&row.basis))
            };
            if units > 1 {
                let _ = writeln!(
                    h,
                    "<tr><td class=\"col-primary\" data-label=\"Part\"><strong>{}</strong>{basis_html}</td>\
                     <td data-label=\"Process &amp; Material\"><span class=\"cell-val\">{proc_html}</span></td>\
                     <td class=\"num\" data-label=\"Qty\">{}</td>\
                     <td data-label=\"Dimensions &amp; Stock\"><span class=\"cell-val\">{dims_stock_html}</span></td>\
                     <td class=\"num\" data-label=\"Mass (g)\"><span class=\"cell-val\">{mass}</span></td>\
                     <td class=\"num\" data-label=\"Est. @ 1\">{u1}</td>\
                     <td class=\"num\" data-label=\"Est. @ {units}\">{un}</td>\
                     <td class=\"num\" data-label=\"Est. Total\"><strong>{tot}</strong></td>\
                     <td class=\"num\" data-label=\"Lead\">{}d</td></tr>",
                    html_escape(&row.name),
                    row.quantity,
                    row.est_lead_time_days,
                );
            } else {
                let _ = writeln!(
                    h,
                    "<tr><td class=\"col-primary\" data-label=\"Part\"><strong>{}</strong>{basis_html}</td>\
                     <td data-label=\"Process &amp; Material\"><span class=\"cell-val\">{proc_html}</span></td>\
                     <td class=\"num\" data-label=\"Qty\">{}</td>\
                     <td data-label=\"Dimensions &amp; Stock\"><span class=\"cell-val\">{dims_stock_html}</span></td>\
                     <td class=\"num\" data-label=\"Mass (g)\"><span class=\"cell-val\">{mass}</span></td>\
                     <td class=\"num\" data-label=\"Est. Unit\">{u1}</td>\
                     <td class=\"num\" data-label=\"Est. Total\"><strong>{tot}</strong></td>\
                     <td class=\"num\" data-label=\"Lead\">{}d</td></tr>",
                    html_escape(&row.name),
                    row.quantity,
                    row.est_lead_time_days,
                );
            }
        }
        if let Some(est) = &packet.custom_fab_estimate {
            let mass_cell = est.total_custom_mass_g.map_or_else(|| "—".to_owned(), format_mass_g);
            let price_span = if units > 1 { 2 } else { 1 };
            let _ = writeln!(
                h,
                "</tbody><tfoot><tr class=\"tfoot-row row-est\">\
                 <td colspan=\"4\" class=\"foot-label col-primary\">Estimated Custom Fabrication Subtotal <span class=\"tag tag-est\">estimated: true</span> <span class=\"muted\">(separate from Verified COTS ${:.2})</span></td>\
                 <td class=\"num\" data-label=\"Total Mass (g)\"><strong>{mass_cell}</strong></td>\
                 <td colspan=\"{price_span}\" class=\"num muted\" data-label=\"Per Unit\">${:.2}/unit</td>\
                 <td class=\"num\" data-label=\"Est. Subtotal\"><strong>${:.2}</strong></td>\
                 <td class=\"num\" data-label=\"Critical Path\">{}d</td>\
                 </tr></tfoot></table></div>",
                est.cots_total_usd, est.per_assembly_custom_fab_usd, est.estimated_custom_fab_usd, est.critical_path_lead_time_days
            );
        } else {
            h.push_str("</tbody></table></div>\n");
        }
    }
    h.push_str("</section>\n");

    if !packet.unclassified.is_empty() {
        h.push_str("<section id=\"unclassified\"><h2>Unclassified Parts (Action Required)</h2>\n<div class=\"table-wrap\"><table class=\"resp-table\"><thead><tr><th>Part</th><th class=\"num\">Qty</th><th>Material</th><th>Envelope (mm)</th><th>Reason</th><th>First Fix</th></tr></thead><tbody>\n");
        for u in &packet.unclassified {
            let mat = u.material_description().unwrap_or_else(|| "—".to_owned());
            let fix = u.fixes.first().map(|f| format!("{}: {}", f.route, f.add.join(" "))).unwrap_or_else(|| "—".to_owned());
            let _ = writeln!(
                h,
                "<tr><td class=\"col-primary\" data-label=\"Part\"><strong>{}</strong></td>\
                 <td class=\"num\" data-label=\"Qty\">{}</td>\
                 <td data-label=\"Material\">{}</td>\
                 <td data-label=\"Envelope (mm)\">{}</td>\
                 <td data-label=\"Reason\">{}</td>\
                 <td class=\"code-cell\" data-label=\"First Fix\"><code>{}</code></td></tr>",
                html_escape(&u.name),
                u.quantity,
                html_escape(&mat),
                dimensions(u.envelope_mm),
                html_escape(&u.reason),
                html_escape(&fix),
            );
        }
        h.push_str("</tbody></table></div></section>\n");
    }

    let _ = writeln!(
        h,
        "<footer class=\"foot\">Generated by {} · Verified/observed COTS totals never mix currencies or offline custom-fab estimates.</footer>\n</main>\n</body>\n</html>",
        html_escape(&packet.generator),
    );
    h
}

fn write_sourcing_readiness_md(md: &mut String, r: &SourcingReadiness) {
    md.push_str("\n### Sourcing Readiness & Actionable Checklist\n\n");
    let ready = &r.ready_to_order;
    let fab = &r.custom_fab_quote;
    let attn = &r.needs_attention;
    let mc = &r.mass_coverage;
    let cb = &r.cost_breakdown;

    let mut ready_cost = format!("${:.2} USD", ready.verified_usd);
    if !ready.isolated_non_usd.is_empty() {
        let non_usd: Vec<String> = ready.isolated_non_usd.iter().map(|(c, a)| format!("{a:.2} {}", markdown::text(c))).collect();
        let _ = write!(ready_cost, " + {}", non_usd.join(", "));
    }
    if ready.unpriced_lines > 0 {
        let _ = write!(ready_cost, " ({}/{} priced)", ready.priced_lines, ready.line_count);
    }

    let fab_cost = fab.estimated_usd.map_or_else(|| "$0.00".to_owned(), |v| format!("${v:.2} *(est., `estimated: true`)*"));
    let mut fab_split = Vec::new();
    if fab.print_3d_lines > 0 {
        fab_split.push(format!("{} 3D print", fab.print_3d_lines));
    }
    if fab.sheet_laser_lines > 0 {
        fab_split.push(format!("{} sheet/laser", fab.sheet_laser_lines));
    }
    if fab.cnc_lines > 0 {
        fab_split.push(format!("{} CNC", fab.cnc_lines));
    }
    if fab.pcb_lines > 0 {
        fab_split.push(format!("{} PCB", fab.pcb_lines));
    }
    let fab_action = if fab.line_count == 0 {
        "No custom fab parts".to_owned()
    } else if fab.needs_live_quote_lines == 0 {
        format!("All {} live-quoted ({})", fab.line_count, fab_split.join(", "))
    } else {
        format!("Request live quote for {} part(s) ({}; {}d critical path)", fab.needs_live_quote_lines, fab_split.join(", "), fab.critical_path_days)
    };

    let mut attn_parts = Vec::new();
    if attn.unmatched_vendor_lines > 0 {
        attn_parts.push(format!("{} without a vendor", attn.unmatched_vendor_lines));
    }
    if attn.missing_sku_lines > 0 {
        attn_parts.push(format!("{} missing SKU", attn.missing_sku_lines));
    }
    if attn.purchase_hold_lines > 0 {
        attn_parts.push(format!("{} purchase hold", attn.purchase_hold_lines));
    }
    if attn.out_of_stock_lines > 0 {
        attn_parts.push(format!("{} out of stock", attn.out_of_stock_lines));
    }
    if attn.unclassified_lines > 0 {
        attn_parts.push(format!("{} unclassified", attn.unclassified_lines));
    }
    if attn.tier_overflow_lines > 0 {
        attn_parts.push(format!("{} beyond published quantity tiers", attn.tier_overflow_lines));
    }
    let attn_action = if !attn_parts.is_empty() {
        attn_parts.join(", ")
    } else if r.ready == Some(false) {
        "None of these lines; the order itself is on hold, as said above".to_owned()
    } else {
        "Clear — zero sourcing blockers".to_owned()
    };

    if let Some(ready) = r.ready {
        let _ = writeln!(md, "**Ready to order: {}** (whatever the prices)\n", if ready { "yes" } else { "no" });
    }
    md.push_str("| Readiness Lane | Lines | Qty | Cost / Estimate | Action |\n| --- | ---: | ---: | --- | --- |\n");
    let _ = writeln!(md, "| **Ready to buy: every line has a source** | {} | {} | {} | {} vendor(s) ready |", ready.line_count, ready.total_qty, ready_cost, ready.vendor_count);
    let _ = writeln!(
        md,
        "| **Needs Live Custom-Fab Quote (3D Print / Sheet / CNC / PCB)** | {} | {} | {} | {} |",
        fab.line_count,
        fab.total_qty,
        fab_cost,
        markdown::text(&fab_action)
    );
    let _ = writeln!(md, "| **Unmatched / Needs Substitution** | {} | {} | — | {} |", attn.line_count, attn.total_qty, markdown::text(&attn_action));

    let mass_detail = match (mc.known_total_mass_g, mc.known_cots_mass_g, mc.known_custom_mass_g) {
        (Some(tot), Some(c), Some(f)) => format!(" · Known mass: **{tot:.1} g** (COTS {c:.1} g + custom {f:.1} g)"),
        (Some(tot), _, _) => format!(" · Known mass: **{tot:.1} g**"),
        _ => String::new(),
    };
    let mass_suffix = if mc.complete { "" } else { " *(partial)*" };
    let _ = writeln!(md, "\n- **Mass Coverage:** **{}/{} lines ({:.1}%)**{mass_detail}{mass_suffix}", mc.known_mass_lines, mc.total_lines, mc.coverage_pct);
    let non_usd_cost = if cb.isolated_non_usd.is_empty() {
        String::new()
    } else {
        let list: Vec<String> = cb.isolated_non_usd.iter().map(|(c, a)| format!("{a:.2} {}", markdown::text(c))).collect();
        format!(" + {}", list.join(", "))
    };
    let _ = writeln!(
        md,
        "- **Verified vs Estimated Cost:** Verified COTS **${:.2}**{non_usd_cost} ({}/{} priced, {:.1}%) vs Offline Est. Custom Fab **${:.2}** *(`estimated: true`)* → Together (USD only) **${:.2}**",
        cb.verified_cots_usd, cb.cots_priced_lines, cb.cots_total_lines, cb.cots_price_coverage_pct, cb.estimated_custom_fab_usd, cb.estimated_total_build_usd
    );

    if !ready.vendors.is_empty() {
        md.push_str("\n**Ready-to-Order Vendor Carts / CSVs:**\n");
        for v in &ready.vendors {
            let mut sub = Vec::new();
            if let Some(usd) = v.usd_subtotal {
                sub.push(format!("${usd:.2}"));
            }
            for (cur, amt) in &v.non_usd_subtotals {
                sub.push(format!("{amt:.2} {}", markdown::text(cur)));
            }
            let price_note = if sub.is_empty() {
                "check live price".to_owned()
            } else if v.unpriced_lines > 0 {
                format!("{} + {} unpriced", sub.join(" + "), v.unpriced_lines)
            } else {
                sub.join(" + ")
            };
            let csv = if v.csv_filename.is_empty() { String::new() } else { format!(" · CSV {}", markdown::code(&v.csv_filename)) };
            let _ = writeln!(md, "- [ ] **{}** — {} line(s), {} qty ({price_note}){csv}", markdown::text(&v.vendor), v.line_count, v.total_qty);
        }
    }

    if !attn.items.is_empty() {
        md.push_str("\n**Action Required Before Full Order:**\n");
        for item in &attn.items {
            let tag = attention_issue_label(&item.issue);
            let _ = writeln!(md, "- [ ] `{tag}` **{}** (qty {}) — {}", markdown::text(&item.name), item.quantity, markdown::text(&item.action_hint));
        }
    }
}

/// The spool one line of the cut list takes, in mm and in m and ft.
fn spool_cells(entry: &HarnessCutEntry) -> [String; 2] {
    entry.spool_mm().map_or(["—", "—"].map(str::to_owned), |mm| [format!("{mm:.1}"), format!("{:.2} m / {:.1} ft", mm / 1000.0, mm / 304.8)])
}

fn attention_issue_label(issue: &str) -> &'static str {
    match issue {
        "unmatched_vendor" => "Unmatched vendor",
        "missing_sku" => "Missing SKU",
        "purchase_hold" => "Purchase hold",
        "left_open" => "Left open by the design",
        "out_of_stock" => "Out of stock",
        "unclassified" => "Unclassified",
        "tier_overflow" => "Tier ceiling",
        _ => "Action needed",
    }
}

fn write_sourcing_readiness_html(h: &mut String, r: &SourcingReadiness) {
    let ready = &r.ready_to_order;
    let fab = &r.custom_fab_quote;
    let attn = &r.needs_attention;
    let mc = &r.mass_coverage;
    let cb = &r.cost_breakdown;

    h.push_str("<div id=\"readiness\" class=\"readiness\">\n<h3 class=\"readiness-title\">Sourcing Readiness &amp; Actionable Checklist</h3>\n");
    if let Some(ready) = r.ready {
        let _ = writeln!(h, "<p><strong>Ready to order: {}</strong> (whatever the prices)</p>", if ready { "yes" } else { "no" });
    }
    h.push_str("<div class=\"readiness-grid\">\n");

    // Lane 1: Ready to buy
    let mut ready_cost = format!("${:.2} USD", ready.verified_usd);
    if !ready.isolated_non_usd.is_empty() {
        let non_usd: Vec<String> = ready.isolated_non_usd.iter().map(|(c, a)| format!("{a:.2} {}", html_escape(c))).collect();
        let _ = write!(ready_cost, " + {}", non_usd.join(", "));
    }
    let ready_price_sub = if ready.line_count == 0 {
        "No direct COTS lines".to_owned()
    } else if ready.unpriced_lines > 0 {
        format!("{} vendor(s) · {}/{} priced · {} check live price", ready.vendor_count, ready.priced_lines, ready.line_count, ready.unpriced_lines)
    } else {
        format!("{} vendor(s) · all {} line(s) priced", ready.vendor_count, ready.line_count)
    };
    let _ = write!(
        h,
        "<article class=\"lane-card lane-ready\">\
         <div class=\"lane-head\"><span class=\"lane-name\">Ready to buy: every line has a source</span><span class=\"badge b-good\">Direct Cart / CSV</span></div>\
         <div class=\"lane-stat\">{} <small>line(s) · {} qty</small></div>\
         <div class=\"lane-cost\"><strong>{}</strong></div>\
         <div class=\"lane-sub\">{}</div>",
        ready.line_count,
        ready.total_qty,
        ready_cost,
        html_escape(&ready_price_sub),
    );
    if !ready.vendors.is_empty() {
        h.push_str("<div class=\"lane-pills\">");
        for v in &ready.vendors {
            let _ = write!(h, "<span class=\"chip\" title=\"{}\">{} ({})</span>", html_escape(&v.csv_filename), html_escape(&v.vendor), v.line_count);
        }
        h.push_str("</div>");
    }
    h.push_str("</article>\n");

    // Lane 2: Needs Live Custom-Fab Quote
    let mut fab_pills = Vec::new();
    if fab.print_3d_lines > 0 {
        fab_pills.push(format!("3D Print: {}", fab.print_3d_lines));
    }
    if fab.sheet_laser_lines > 0 {
        fab_pills.push(format!("Sheet/Laser: {}", fab.sheet_laser_lines));
    }
    if fab.cnc_lines > 0 {
        fab_pills.push(format!("CNC: {}", fab.cnc_lines));
    }
    if fab.pcb_lines > 0 {
        fab_pills.push(format!("PCB: {}", fab.pcb_lines));
    }
    let fab_cost = fab.estimated_usd.map_or_else(|| "$0.00".to_owned(), |v| format!("${v:.2} USD est."));
    let fab_sub = if fab.line_count == 0 {
        "No custom fabricated parts".to_owned()
    } else {
        let mut s = format!("{} need live quote · {} live-quoted · {}d lead", fab.needs_live_quote_lines, fab.live_quoted_lines, fab.critical_path_days);
        if fab.assumed_process_lines > 0 {
            let _ = write!(s, " · {} assumed process", fab.assumed_process_lines);
        }
        s
    };
    let _ = write!(
        h,
        "<article class=\"lane-card lane-fab\">\
         <div class=\"lane-head\"><span class=\"lane-name\">Needs Live Custom-Fab Quote</span><span class=\"tag tag-est\">estimated: true</span></div>\
         <div class=\"lane-stat\">{} <small>part(s) · {} qty</small></div>\
         <div class=\"lane-cost\"><strong>{}</strong></div>\
         <div class=\"lane-sub\">{}</div>",
        fab.line_count,
        fab.total_qty,
        html_escape(&fab_cost),
        html_escape(&fab_sub),
    );
    if !fab_pills.is_empty() {
        h.push_str("<div class=\"lane-pills\">");
        for pill in &fab_pills {
            let _ = write!(h, "<span class=\"chip chip-est\">{}</span>", html_escape(pill));
        }
        h.push_str("</div>");
    }
    h.push_str("</article>\n");

    // Lane 3: Unmatched / Needs Substitution
    let has_blockers = attn.line_count > 0 || attn.tier_overflow_lines > 0;
    let attn_cls = if attn.line_count > 0 {
        "lane-attn"
    } else if attn.tier_overflow_lines > 0 {
        "lane-warn"
    } else {
        "lane-clear"
    };
    let attn_badge = if !has_blockers && r.ready == Some(false) {
        "<span class=\"badge b-quote\">None of these lines</span>"
    } else if !has_blockers {
        "<span class=\"badge b-good\">Clear</span>"
    } else if attn.line_count > 0 {
        "<span class=\"badge b-bad\">Action needed</span>"
    } else {
        "<span class=\"badge b-quote\">Batch quote</span>"
    };
    let mut attn_chips = Vec::new();
    if attn.unmatched_vendor_lines > 0 {
        attn_chips.push(format!("Unmatched: {}", attn.unmatched_vendor_lines));
    }
    if attn.missing_sku_lines > 0 {
        attn_chips.push(format!("Missing SKU: {}", attn.missing_sku_lines));
    }
    if attn.purchase_hold_lines > 0 {
        attn_chips.push(format!("Hold: {}", attn.purchase_hold_lines));
    }
    if attn.out_of_stock_lines > 0 {
        attn_chips.push(format!("OOS: {}", attn.out_of_stock_lines));
    }
    if attn.unclassified_lines > 0 {
        attn_chips.push(format!("Unclassified: {}", attn.unclassified_lines));
    }
    if attn.tier_overflow_lines > 0 {
        attn_chips.push(format!("Tier ceiling: {}", attn.tier_overflow_lines));
    }
    let attn_sub =
        if !has_blockers { "Every line has a matched vendor/SKU or custom-fab route".to_owned() } else { "Resolve items below before placing full production order".to_owned() };
    let _ = write!(
        h,
        "<article class=\"lane-card {attn_cls}\">\
         <div class=\"lane-head\"><span class=\"lane-name\">Unmatched / Needs Substitution</span>{attn_badge}</div>\
         <div class=\"lane-stat\">{} <small>line(s) · {} qty</small></div>\
         <div class=\"lane-cost\"><strong>{}</strong></div>\
         <div class=\"lane-sub\">{}</div>",
        attn.line_count,
        attn.total_qty,
        if has_blockers { "Unquoted / Action required" } else { "0 blockers" },
        html_escape(&attn_sub),
    );
    if !attn_chips.is_empty() {
        h.push_str("<div class=\"lane-pills\">");
        for chip in &attn_chips {
            let _ = write!(h, "<span class=\"chip chip-warn\">{}</span>", html_escape(chip));
        }
        h.push_str("</div>");
    }
    h.push_str("</article>\n</div>\n");

    // Metrics strip: Mass Coverage %, COTS Price Coverage %, Verified vs Offline Est. Cost
    let mass_str = mc.known_total_mass_g.map_or_else(|| "—".to_owned(), |g| format!("{g:.1} g{}", if mc.complete { "" } else { " partial" }));
    let non_usd_str = if cb.isolated_non_usd.is_empty() {
        String::new()
    } else {
        let list: Vec<String> = cb.isolated_non_usd.iter().map(|(c, a)| format!("{a:.2} {}", html_escape(c))).collect();
        format!(" + {}", list.join(", "))
    };
    let _ = writeln!(
        h,
        "<div class=\"readiness-metrics\">\
         <div class=\"rm-item\"><span class=\"rm-label\">Mass Coverage</span>\
         <span class=\"rm-val\"><span class=\"share-bar\"><span style=\"width:{:.1}%\"></span></span><strong>{:.1}%</strong> ({}/{} · {})</span></div>\
         <div class=\"rm-item\"><span class=\"rm-label\">COTS Price Coverage</span>\
         <span class=\"rm-val\"><span class=\"share-bar\"><span style=\"width:{:.1}%\"></span></span><strong>{:.1}%</strong> ({}/{} priced)</span></div>\
         <div class=\"rm-item\"><span class=\"rm-label\">Verified vs Est. Cost</span>\
         <span class=\"rm-val\"><strong>${:.2}</strong>{non_usd_str} verified COTS · <strong>${:.2}</strong> offline fab est.</span></div>\
         </div>",
        mc.coverage_pct.min(100.0),
        mc.coverage_pct,
        mc.known_mass_lines,
        mc.total_lines,
        html_escape(&mass_str),
        cb.cots_price_coverage_pct.min(100.0),
        cb.cots_price_coverage_pct,
        cb.cots_priced_lines,
        cb.cots_total_lines,
        cb.verified_cots_usd,
        cb.estimated_custom_fab_usd,
    );

    if !attn.items.is_empty() {
        h.push_str(
            "<div class=\"table-wrap\"><table class=\"resp-table checklist-table\"><thead><tr>\
             <th>Action Item</th><th class=\"num\">Qty</th><th>Issue</th><th>Recommended Next Step</th>\
             </tr></thead><tbody>\n",
        );
        for item in &attn.items {
            let badge_cls = if item.issue == "tier_overflow" { "b-quote" } else { "b-bad" };
            let _ = writeln!(
                h,
                "<tr><td class=\"col-primary\" data-label=\"Action Item\"><strong>{}</strong></td>\
                 <td class=\"num\" data-label=\"Qty\">{}</td>\
                 <td data-label=\"Issue\"><span class=\"badge {badge_cls}\">{}</span></td>\
                 <td data-label=\"Recommended Next Step\">{}</td></tr>",
                html_escape(&item.name),
                item.quantity,
                attention_issue_label(&item.issue),
                html_escape(&item.action_hint),
            );
        }
        h.push_str("</tbody></table></div>\n");
    }
    h.push_str("</div>\n");
}

fn context_eyebrow<'a>(assembly_name: &str, source_file: &'a str) -> Option<&'a str> {
    if !matches!(assembly_name.trim().to_ascii_lowercase().as_str(), "reference" | "main" | "index" | "assembly") {
        return None;
    }
    let norm = source_file.trim().trim_end_matches(['/', '\\']);
    let mut parts = norm.rsplit(['/', '\\']);
    let _file = parts.next()?;
    parts.next().filter(|p| !p.is_empty() && !matches!(*p, "." | ".." | "tasks" | "assemblies"))
}

fn freshness_label(freshness: &str) -> (&'static str, &str) {
    match freshness.trim() {
        "live_quote" => ("b-live", "Live quote"),
        "live_store_price" => ("b-live", "Live store"),
        "observed_catalog" => ("b-obs", "Observed"),
        "budgetary_estimate" => ("b-est", "Budgetary"),
        "quote_required" | "unpriced" => ("b-quote", "Quote required"),
        other => ("b-obs", other),
    }
}

fn freshness_badge(freshness: &str) -> String {
    let f = freshness.trim();
    let (cls, label) = freshness_label(f);
    format!("<span class=\"badge {cls}\" data-freshness=\"{}\">{}</span>", html_escape(f), html_escape(label))
}

fn format_mass_g(g: f64) -> String {
    if !g.is_finite() {
        return "—".to_owned();
    }
    if g > 0.0 && g < 1.0 { format!("{g:.2}") } else { format!("{g:.1}") }
}

/// Strictly escape all HTML special characters (`&`, `<`, `>`, `"`, `'`) to neutralize XSS payloads.
pub fn html_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            ch => out.push(ch),
        }
    }
    out
}

/// Permit only explicit `http://` or `https://` URLs without control characters or whitespace
/// (blocks `javascript:`, `data:`, `vbscript:`, etc.).
pub fn safe_web_url(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")).then_some(trimmed)
}

fn format_backup_price(alt: &AlternateSupplier) -> Option<String> {
    let price = alt.price.as_ref()?;
    let cur = normalize_currency(&price.currency);
    if cur.is_empty() {
        return None;
    }
    let cost = alt
        .order_cost
        .filter(|c| c.is_finite() && *c >= 0.0)
        .or_else(|| price.pack_price.filter(|c| c.is_finite() && *c >= 0.0))
        .or_else(|| price.unit_price.filter(|c| c.is_finite() && *c >= 0.0))?;
    if cur == "USD" { Some(format!("${}", format_amount(Some(cost)))) } else { Some(format!("{} {cur}", format_amount(Some(cost)))) }
}

fn cross_vendor_backups<'a>(primary_vendor: &str, alts: &'a [AlternateSupplier]) -> Vec<&'a AlternateSupplier> {
    let mut out: Vec<&'a AlternateSupplier> = Vec::new();
    for alt in alts {
        if !alt.interchangeable || crate::missing_identifier(&alt.vendor) || alt.vendor.eq_ignore_ascii_case(primary_vendor) {
            continue;
        }
        let dup = out.iter().any(|e| e.vendor.eq_ignore_ascii_case(&alt.vendor) && e.sku == alt.sku);
        if !dup {
            out.push(alt);
        }
    }
    out
}

fn format_backup_suppliers_plain(primary_vendor: &str, alts: &[AlternateSupplier]) -> Option<String> {
    let backups = cross_vendor_backups(primary_vendor, alts);
    if backups.is_empty() {
        return None;
    }
    let items: Vec<String> = backups
        .into_iter()
        .map(|alt| {
            let mut label = alt.vendor.clone();
            if let Some(sku) = alt.sku.as_deref().map(str::trim).filter(|s| !crate::missing_identifier(s)) {
                let _ = write!(label, " {sku}");
            }
            if let Some(p) = format_backup_price(alt) {
                let _ = write!(label, " ({p})");
            }
            label
        })
        .collect();
    Some(format!("Backup: {}", items.join("; ")))
}

fn format_backup_suppliers_html(primary_vendor: &str, alts: &[AlternateSupplier]) -> Option<String> {
    let backups = cross_vendor_backups(primary_vendor, alts);
    if backups.is_empty() {
        return None;
    }
    let items: Vec<String> = backups
        .into_iter()
        .map(|alt| {
            let mut label = html_escape(&alt.vendor);
            if let Some(sku) = alt.sku.as_deref().map(str::trim).filter(|s| !crate::missing_identifier(s)) {
                let _ = write!(label, " <code>{}</code>", html_escape(sku));
            }
            let linked = match alt.url.as_deref().and_then(safe_web_url) {
                Some(url) => format!("<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{label}</a>", html_escape(url)),
                None => label,
            };
            match format_backup_price(alt) {
                Some(p) => format!("{linked} ({})", html_escape(&p)),
                None => linked,
            }
        })
        .collect();
    Some(format!("<span class=\"note-txt\">Backup: {}</span>", items.join("; ")))
}

fn format_amount(value: Option<f64>) -> String {
    let Some(v) = value.filter(|v| v.is_finite()) else {
        return "—".to_owned();
    };
    let v = if v.abs() < 5e-7 { 0.0 } else { v };
    if v != 0.0 && v.abs() < 1.0 {
        let mut s = format!("{v:.4}");
        while s.contains('.') && s.ends_with('0') && s.split('.').nth(1).is_some_and(|f| f.len() > 2) {
            s.pop();
        }
        s
    } else {
        format!("{v:.2}")
    }
}

fn harness_spec(entry: &HarnessCutEntry) -> String {
    let mut parts = Vec::new();
    if let Some(g) = &entry.gauge {
        parts.push(g.clone());
    }
    if let Some(od) = entry.jacket_diameter_mm {
        parts.push(format!("OD {od:.2} mm"));
    }
    match (entry.width_mm, entry.thickness_mm) {
        (Some(w), Some(t)) => parts.push(format!("{w:.2}×{t:.2} mm")),
        (Some(w), None) => parts.push(format!("W {w:.2} mm")),
        _ => {}
    }
    if parts.is_empty() { "—".to_owned() } else { parts.join(", ") }
}

const PACKET_CSS: &str = "\
:root{\
--bg:#ffffff;--fg:#0f172a;--muted:#64748b;--border:#e2e8f0;--card:#f8fafc;--card-alt:#f1f5f9;\
--accent:#0f766e;--warn-bg:#fffbeb;--warn-bd:#f59e0b;--warn-fg:#92400e;\
--info-bg:#f0fdfa;--info-bd:#0d9488;\
--good:#15803d;--good-bg:#dcfce7;\
--bad:#b91c1c;--bad-bg:#fee2e2;\
--est-bg:#f5f3ff;--est-bd:#7c3aed;--est-fg:#5b21b6;\
--obs-bg:#f1f5f9;--obs-fg:#334155;\
--quote-bg:#fef3c7;--quote-fg:#92400e\
}\
@media(prefers-color-scheme:dark){:root{\
--bg:#0b0f14;--fg:#f1f5f9;--muted:#94a3b8;--border:#1e293b;--card:#111827;--card-alt:#1e293b;\
--accent:#2dd4bf;--warn-bg:#291f0a;--warn-bd:#d97706;--warn-fg:#fcd34d;\
--info-bg:#0a2624;--info-bd:#14b8a6;\
--good:#4ade80;--good-bg:#052e16;\
--bad:#f87171;--bad-bg:#450a0a;\
--est-bg:#1e1633;--est-bd:#a78bfa;--est-fg:#ddd6fe;\
--obs-bg:#1e293b;--obs-fg:#cbd5e1;\
--quote-bg:#422006;--quote-fg:#fde68a\
}}\
*{box-sizing:border-box}\
body{margin:0;background:var(--bg);color:var(--fg);font:14px/1.5 -apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;-webkit-font-smoothing:antialiased}\
.packet{max-width:1200px;margin:0 auto;padding:28px 24px 56px}\
.head{display:flex;justify-content:space-between;align-items:flex-start;gap:16px;border-bottom:2px solid var(--border);padding-bottom:16px;margin-bottom:14px;flex-wrap:wrap}\
.head-title{min-width:0;flex:1 1 320px}\
.eyebrow{font-size:11px;font-weight:700;letter-spacing:.08em;text-transform:uppercase;color:var(--accent);margin-bottom:3px}\
h1{margin:0 0 4px;font-size:24px;line-height:1.2;letter-spacing:-.015em}\
h2{margin:28px 0 12px;font-size:17px;letter-spacing:-.01em;border-bottom:1px solid var(--border);padding-bottom:6px;display:flex;align-items:center;gap:8px;flex-wrap:wrap}\
h3{margin:18px 0 8px;font-size:14.5px;letter-spacing:-.005em}\
.sub{margin:0;color:var(--muted);font-size:13px;overflow-wrap:anywhere}\
.src-path{font-size:11.5px;word-break:break-all}\
.badges{display:flex;gap:8px;flex-wrap:wrap;align-items:center}\
.pill{display:inline-flex;align-items:center;padding:4px 10px;border-radius:999px;border:1px solid var(--border);background:var(--card);font-size:12px;color:var(--muted);white-space:nowrap}\
.pill.accent{border-color:var(--accent);color:var(--accent);font-weight:600}\
.pill.pill-live{border-color:var(--good);color:var(--good);background:var(--good-bg);font-weight:600}\
.toc{display:flex;gap:8px;flex-wrap:wrap;margin:0 0 16px;padding:8px 10px;background:var(--card);border:1px solid var(--border);border-radius:8px;font-size:12.5px}\
.toc a{padding:3px 9px;border-radius:6px;color:var(--fg);text-decoration:none;font-weight:500}\
.toc a:hover{background:var(--card-alt);text-decoration:none}\
.toc a.toc-warn{color:var(--bad);background:var(--bad-bg)}\
.tag{display:inline-block;padding:1px 6px;border-radius:4px;font-size:10.5px;font-weight:600;vertical-align:middle;white-space:nowrap}\
.tag-est{background:var(--est-bg);border:1px dashed var(--est-bd);color:var(--est-fg)}\
.tag-verified{background:var(--good-bg);border:1px solid var(--good);color:var(--good)}\
.kpis{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:12px;margin:12px 0 14px}\
.kpi{background:var(--card);border:1px solid var(--border);border-radius:10px;padding:14px 15px;min-width:0}\
.kpi.verified{border-left:4px solid var(--good)}\
.kpi.estimate{background:var(--est-bg);border:1px dashed var(--est-bd);border-left:4px solid var(--est-bd)}\
.kpi.total{border-left:4px solid var(--accent)}\
.kpi.lead{border-left:4px solid var(--muted)}\
.kpi-label{font-size:11.5px;color:var(--muted);margin-bottom:5px;display:flex;align-items:center;justify-content:space-between;gap:6px;flex-wrap:wrap}\
.kpi-val{font-size:22px;font-weight:750;line-height:1.15;font-variant-numeric:tabular-nums}\
.kpi-sub{font-size:12px;color:var(--muted);margin-top:5px}\
.kpi-extra{font-size:11px;color:var(--muted);margin-top:6px;padding-top:6px;border-top:1px solid var(--border)}\
.kpi-iso{font-weight:600;color:var(--fg)}\
.legend{display:flex;flex-wrap:wrap;gap:6px 18px;padding:9px 12px;margin:0 0 14px;background:var(--card);border:1px solid var(--border);border-radius:8px;font-size:12px;color:var(--muted)}\
.legend span{display:block;line-height:1.45}\
.legend strong{color:var(--fg)}\
.dot{display:inline-block;width:8px;height:8px;border-radius:50%;margin-right:6px;vertical-align:middle;transform:translateY(-1px)}\
.dot-ver{background:var(--good)}.dot-est{background:var(--est-bd)}.dot-q{background:var(--warn-bd)}\
.readiness{margin:14px 0 18px}\
.readiness-title{margin:16px 0 8px}\
.readiness-grid{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:12px;margin:0 0 10px}\
.lane-card{background:var(--card);border:1px solid var(--border);border-radius:10px;padding:12px 14px;min-width:0;display:flex;flex-direction:column;gap:4px}\
.lane-ready{border-left:4px solid var(--good)}\
.lane-fab{background:var(--est-bg);border:1px dashed var(--est-bd);border-left:4px solid var(--est-bd)}\
.lane-attn{border-left:4px solid var(--bad)}\
.lane-warn{border-left:4px solid var(--warn-bd)}\
.lane-clear{border-left:4px solid var(--good)}\
.lane-head{display:flex;justify-content:space-between;align-items:center;gap:6px;flex-wrap:wrap}\
.lane-name{font-size:12px;font-weight:700;color:var(--fg)}\
.lane-stat{font-size:20px;font-weight:750;line-height:1.2;font-variant-numeric:tabular-nums}\
.lane-stat small{font-size:12px;font-weight:500;color:var(--muted)}\
.lane-cost{font-size:13px;font-variant-numeric:tabular-nums}\
.lane-sub{font-size:11.5px;color:var(--muted);line-height:1.4}\
.lane-pills{display:flex;flex-wrap:wrap;gap:5px;margin-top:4px;padding-top:6px;border-top:1px solid var(--border)}\
.chip{display:inline-block;padding:1px 7px;border-radius:999px;font-size:11px;background:var(--card-alt);color:var(--fg);border:1px solid var(--border);white-space:nowrap}\
.chip-est{background:var(--bg);border-color:var(--est-bd);color:var(--est-fg)}\
.chip-warn{background:var(--warn-bg);border-color:var(--warn-bd);color:var(--warn-fg)}\
.readiness-metrics{display:flex;flex-wrap:wrap;gap:8px 20px;padding:9px 13px;background:var(--card);border:1px solid var(--border);border-radius:8px;font-size:12.5px;margin:0 0 10px}\
.rm-item{display:flex;align-items:center;gap:8px;flex-wrap:wrap}\
.rm-label{font-size:11.5px;font-weight:600;color:var(--muted);text-transform:uppercase;letter-spacing:.04em}\
.rm-val{font-variant-numeric:tabular-nums}\
.banner{padding:11px 14px;border-radius:8px;margin:12px 0;font-size:13px}\
.banner.warn{background:var(--warn-bg);border:1px solid var(--warn-bd)}\
.banner.info{background:var(--info-bg);border:1px solid var(--info-bd)}\
.banner.est{background:var(--est-bg);border:1px dashed var(--est-bd)}\
.banner ul{margin:6px 0 0 18px;padding:0}\
.banner li{margin:2px 0}\
.footnote,.summary-line{font-size:12.5px;color:var(--muted);margin:6px 0 12px}\
.vendor-block{margin:16px 0 20px;border:1px solid var(--border);border-radius:10px;overflow:hidden;background:var(--bg)}\
.vendor-block.vendor-unsourced{border-color:var(--warn-bd)}\
.vendor-head{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap;padding:10px 14px;background:var(--card);border-bottom:1px solid var(--border)}\
.vendor-head h3{margin:0;display:flex;align-items:center;gap:8px;flex-wrap:wrap}\
.vendor-sub{font-size:13px;color:var(--muted);font-variant-numeric:tabular-nums}\
.vendor-sub strong{color:var(--fg)}\
.vendor-block .table-wrap{margin:0}\
.table-wrap{overflow-x:auto;margin:8px 0 14px}\
table{width:100%;border-collapse:collapse;font-size:13px}\
th,td{padding:8px 10px;border-bottom:1px solid var(--border);text-align:left;vertical-align:top}\
th{font-weight:600;font-size:12px;color:var(--muted);background:var(--card);white-space:nowrap}\
tbody tr:last-child td{border-bottom:0}\
.tfoot-row td{background:var(--card);border-top:1.5px solid var(--border);border-bottom:0;font-size:12.5px}\
.row-est td{background:color-mix(in srgb,var(--est-bg) 55%,transparent)}\
.foot-label{font-weight:600}\
.num{text-align:right;font-variant-numeric:tabular-nums;white-space:nowrap}\
.muted{color:var(--muted)}.good{color:var(--good);font-weight:600}.bad{color:var(--bad);font-weight:600}\
.code-cell code{overflow-wrap:anywhere;word-break:break-word}\
.vendor-table td.code-cell{min-width:118px}\
.cell-val{display:inline-block}\
.cell-sub{font-size:11.5px;color:var(--muted);margin-top:2px}\
.status-cell{font-size:12px}\
.note-txt{display:inline-block;color:var(--muted);font-size:11.5px;margin-left:4px}\
.badge{display:inline-block;padding:1px 7px;border-radius:999px;font-size:11px;font-weight:600;white-space:nowrap;vertical-align:baseline}\
.b-live{background:var(--good-bg);color:var(--good)}\
.b-obs{background:var(--obs-bg);color:var(--obs-fg)}\
.b-quote{background:var(--quote-bg);color:var(--quote-fg)}\
.b-est{background:var(--est-bg);color:var(--est-fg)}\
.b-good{background:var(--good-bg);color:var(--good)}\
.b-bad{background:var(--bad-bg);color:var(--bad)}\
.share-bar{display:inline-block;width:54px;height:6px;background:var(--card-alt);border-radius:999px;overflow:hidden;vertical-align:middle;margin-right:6px}\
.share-bar span{display:block;height:100%;background:var(--accent);border-radius:999px}\
.basis-details{margin-top:4px;font-size:11.5px;color:var(--muted)}\
.basis-details summary{cursor:pointer;color:var(--accent);font-weight:500;list-style:none}\
.basis-details summary::-webkit-details-marker{display:none}\
.basis-details summary::before{content:'▸ ';font-size:10px}\
.basis-details[open] summary::before{content:'▾ '}\
.basis{font-size:11px;color:var(--muted);margin:4px 0 0;max-width:440px;line-height:1.4}\
code{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:12px}\
a{color:var(--accent);text-decoration:none}a:hover{text-decoration:underline}\
.foot{margin-top:32px;padding-top:12px;border-top:1px solid var(--border);font-size:12px;color:var(--muted)}\
@media screen and (max-width:960px){\
.kpis{grid-template-columns:repeat(2,minmax(0,1fr))}\
.readiness-grid{grid-template-columns:1fr}\
}\
@media screen and (max-width:720px){\
.packet{padding:16px 12px 40px}\
.kpis{grid-template-columns:1fr}\
.head{gap:10px}\
h1{font-size:20px}\
.vendor-block{border:0;border-radius:0;background:transparent}\
.vendor-head{border:1px solid var(--border);border-radius:8px;margin-bottom:8px}\
.table-wrap{overflow-x:visible}\
.resp-table,.resp-table thead,.resp-table tbody,.resp-table tfoot,.resp-table th,.resp-table td,.resp-table tr{display:block;width:100%}\
.resp-table thead{display:none}\
.resp-table tbody tr{border:1px solid var(--border);border-radius:8px;padding:10px 12px;margin-bottom:10px;background:var(--card)}\
.resp-table tbody td{display:flex;justify-content:space-between;align-items:baseline;gap:12px;padding:4px 0;border:0;text-align:right;white-space:normal}\
.resp-table tbody td::before{content:attr(data-label);font-size:11.5px;font-weight:600;color:var(--muted);text-align:left;flex:0 0 auto;max-width:46%}\
.resp-table tbody td.col-primary{display:block;text-align:left;padding:0 0 8px;margin-bottom:6px;border-bottom:1px solid var(--border);font-size:13.5px}\
.resp-table tbody td.col-primary::before{display:none}\
.resp-table tbody td.num{white-space:normal}\
.vendor-table td.code-cell{min-width:0}\
.resp-table tbody td .cell-val{text-align:right;min-width:0}\
.resp-table tfoot tr{border:1px solid var(--border);border-radius:8px;padding:10px 12px;background:var(--card-alt)}\
.resp-table tfoot td{padding:3px 0;text-align:left;border:0}\
.resp-table tfoot td[data-label]{display:flex;justify-content:space-between;align-items:baseline;gap:12px;text-align:right;white-space:normal}\
.resp-table tfoot td[data-label]::before{content:attr(data-label);font-size:11.5px;font-weight:600;color:var(--muted);text-align:left}\
.resp-table tfoot td.col-primary{padding-bottom:6px;margin-bottom:4px;border-bottom:1px solid var(--border)}\
.share-bar{display:none}\
}\
@media print{\
@page{margin:0.45in}\
:root{--bg:#fff;--fg:#0f172a;--muted:#475569;--border:#cbd5e1;--card:#f8fafc;--card-alt:#f1f5f9;--accent:#0f766e;--est-bg:#f5f3ff;--est-bd:#7c3aed;--est-fg:#5b21b6;--good:#15803d;--good-bg:#dcfce7;--bad:#b91c1c;--bad-bg:#fee2e2;--obs-bg:#f1f5f9;--obs-fg:#334155;--quote-bg:#fef3c7;--quote-fg:#92400e}\
body{background:#fff;color:#0f172a;font-size:9pt;line-height:1.35;-webkit-print-color-adjust:exact;print-color-adjust:exact}\
.packet{max-width:none;padding:0}\
.no-print,.basis-details{display:none!important}\
.head{padding-bottom:8px;margin-bottom:10px}\
h1{font-size:16pt}h2{margin:14px 0 6px;font-size:11.5pt;break-after:avoid;page-break-after:avoid}h3{margin:10px 0 4px;font-size:10pt;break-after:avoid;page-break-after:avoid}\
.kpis{grid-template-columns:repeat(4,minmax(0,1fr));gap:8px;margin:8px 0 10px}\
.kpi{padding:8px 9px;border-radius:6px;break-inside:avoid;page-break-inside:avoid}\
.kpi-val{font-size:13.5pt}.kpi-label{font-size:7.5pt}.kpi-sub,.kpi-extra{font-size:7.5pt;margin-top:3px}\
.legend{padding:6px 8px;margin:0 0 8px;font-size:7.5pt;gap:4px 12px;break-inside:avoid}\
.readiness{margin:8px 0 10px}\
.readiness-grid{grid-template-columns:repeat(3,minmax(0,1fr));gap:8px;margin:0 0 8px}\
.lane-card{padding:7px 9px;border-radius:6px;break-inside:avoid;page-break-inside:avoid}\
.lane-name{font-size:8pt}.lane-stat{font-size:12pt}.lane-stat small,.lane-sub,.lane-cost{font-size:7.5pt}\
.chip{font-size:6.8pt;padding:1px 4px}\
.readiness-metrics{padding:6px 9px;font-size:7.5pt;gap:4px 14px;break-inside:avoid}\
.rm-label{font-size:7pt}\
.banner{padding:7px 10px;margin:8px 0;font-size:8.5pt;break-inside:avoid;page-break-inside:avoid}\
.vendor-block{margin:8px 0 10px;border-radius:6px}\
.vendor-head{padding:6px 9px;break-after:avoid;page-break-after:avoid}\
.table-wrap{overflow:visible;margin:4px 0 8px}\
table{font-size:8pt;width:100%;table-layout:auto}\
thead{display:table-header-group}tfoot{display:table-row-group}\
tr{break-inside:avoid;page-break-inside:avoid}\
th,td{padding:4px 5px}\
th{font-size:7.5pt;white-space:normal}\
.vendor-table td.code-cell{min-width:96px}\
.fab-table th,.fab-table td{padding:3.5px 4px;font-size:7.5pt}\
.cell-sub,.note-txt{font-size:7pt}\
.badge,.tag,.pill{font-size:7pt;padding:1px 4px}\
code{font-size:7.5pt}\
a{color:#0f172a;text-decoration:none}\
.share-bar{width:34px;height:5px}\
.foot{margin-top:14px;font-size:7.5pt}\
}\
";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BomSummary, BuyCategory, BuyItem, FabProcess, HarnessConductor, HarnessKind, MachinedPart, ObservedPrice, PriceBasis, PrintPart, UnclassifiedFix, VendorGroup,
        scale_bom_report,
    };

    fn multi_currency_xss_bom() -> BomReport {
        let mut r = BomReport {
            schema_version: "1.0.0".to_owned(),
            assembly_name: "Evil <script>alert('xss')</script> Box".to_owned(),
            source_file: "/tmp/\"quoted\"&<evil>.ink".to_owned(),
            batch_units: 1,
            buy_by_vendor: vec![
                VendorGroup {
                    vendor: "McMaster-Carr".to_owned(),
                    matched_vendor: true,
                    line_count: 1,
                    total_quantity: 4,
                    priced_subtotal_usd: Some(0.50),
                    order_subtotal_usd: Some(13.28),
                    non_usd_subtotals: BTreeMap::new(),
                    priced_lines: 1,
                    unpriced_lines: 0,
                    items: vec![BuyItem {
                        id: "mc:screw".to_owned(),
                        name: "M3x8 <img src=x onerror=alert(1)>".to_owned(),
                        category: BuyCategory::Fastener,
                        vendor: "McMaster-Carr".to_owned(),
                        has_vendor: true,
                        sku: Some("91290A113".to_owned()),
                        quantity: 4,
                        pack_qty: Some(100),
                        packs_to_order: Some(1),
                        price: Some(ObservedPrice {
                            currency: "USD".to_owned(),
                            basis: PriceBasis::Pack,
                            unit_price: Some(0.1328),
                            pack_price: Some(13.28),
                            pack_qty: Some(100),
                            observed_at: None,
                            note: None,
                        }),
                        extended_cost: Some(0.53),
                        order_cost: Some(13.28),
                        purchase_url: Some("https://www.mcmaster.com/91290A113/".to_owned()),
                        shop_prep: Some("Cut & deburr <b>now</b>".to_owned()),
                        ..Default::default()
                    }],
                },
                VendorGroup {
                    vendor: "Ruthex <svg onload=alert(2)>".to_owned(),
                    matched_vendor: true,
                    line_count: 1,
                    total_quantity: 4,
                    priced_subtotal_usd: None,
                    order_subtotal_usd: None,
                    non_usd_subtotals: BTreeMap::from([("EUR".to_owned(), 8.99)]),
                    priced_lines: 1,
                    unpriced_lines: 0,
                    items: vec![BuyItem {
                        id: "rx:m3".to_owned(),
                        name: "Ruthex RX-M3x5.7 insert".to_owned(),
                        category: BuyCategory::Fastener,
                        vendor: "Ruthex <svg onload=alert(2)>".to_owned(),
                        has_vendor: true,
                        sku: Some("GE-M3x57-001".to_owned()),
                        quantity: 4,
                        pack_qty: Some(100),
                        packs_to_order: Some(1),
                        price: Some(ObservedPrice {
                            currency: "eur".to_owned(),
                            basis: PriceBasis::Pack,
                            unit_price: Some(0.0899),
                            pack_price: Some(8.99),
                            pack_qty: Some(100),
                            observed_at: None,
                            note: None,
                        }),
                        extended_cost: Some(0.36),
                        order_cost: Some(8.99),
                        // Malicious javascript: URL MUST be stripped.
                        purchase_url: Some("javascript:alert('pwn')".to_owned()),
                        ..Default::default()
                    }],
                },
            ],
            print_3d: vec![PrintPart {
                technology: Some("fdm".to_owned()),
                id: "custom:housing".to_owned(),
                name: "housing\"><script>bad()</script>".to_owned(),
                quantity: 1,
                material: "petg".to_owned(),
                envelope_mm: [148.0, 96.0, 66.0],
                solid_volume_cm3: Some(194.94),
                est_filament_mass_g: Some(94.1),
                total_filament_mass_g: Some(94.1),
                est_print_time_min: Some(149.9),
                total_print_time_min: Some(149.9),
                ..Default::default()
            }],
            cnc_laser: vec![MachinedPart {
                id: "custom:dock".to_owned(),
                name: "bench-dock".to_owned(),
                process: FabProcess::CncMill,
                quantity: 1,
                material: "aluminum-6061".to_owned(),
                envelope_mm: [166.0, 104.0, 22.0],
                raw_stock_mm: [172.0, 110.0, 28.0],
                solid_volume_cm3: Some(144.7),
                unit_mass_g: Some(390.69),
                total_mass_g: Some(390.69),
                raw_stock_mass_g: Some(1430.4),
                ..Default::default()
            }],
            harness_cut_list: vec![HarnessCutEntry {
                manufacturer: None,
                name: "pwr-loom".to_owned(),
                kind: HarnessKind::WireBundle,
                quantity: 1,
                conductor_count: 2,
                gauge: Some("20 AWG".to_owned()),
                jacket_diameter_mm: Some(1.7),
                conductors: vec![
                    HarnessConductor { index: 1, cut_length_mm: 103.3, color: Some("#D92B2B".to_owned()), instance_paths: vec![], ..Default::default() },
                    HarnessConductor { index: 2, cut_length_mm: 103.4, color: Some("#181B20".to_owned()), instance_paths: vec![], ..Default::default() },
                ],
                min_cut_length_mm: 103.3,
                max_cut_length_mm: 103.4,
                total_spool_length_mm: 206.7,
                source: "wire_bundle".to_owned(),
                vendor: Some("DigiKey".to_owned()),
                sku: Some("3051-20-RD-ND".to_owned()),
                ..Default::default()
            }],
            unclassified: vec![UnclassifiedPart {
                id: "custom:mystery".to_owned(),
                name: "mystery <iframe src=evil>".to_owned(),
                quantity: 1,
                envelope_mm: [10.0, 10.0, 10.0],
                reason: "no metadata".to_owned(),
                fixes: vec![UnclassifiedFix { route: "buy".to_owned(), add: vec!["(attr sku \"X\")".to_owned()], effect: String::new() }],
                ..Default::default()
            }],
            summary: BomSummary {
                known_cots_order_cost_usd: 13.28,
                known_cots_non_usd: BTreeMap::from([("EUR".to_owned(), 8.99)]),
                unclassified_line_items: 1,
                unclassified_total_qty: 1,
                ..Default::default()
            },
            ..Default::default()
        };
        r.summary.custom_fab_estimate = estimate_custom_fab_for_bom(&r);
        r
    }

    #[test]
    fn an_incomplete_stretch_is_never_a_cut_even_beside_an_unnamed_lead() {
        let mut bom = multi_currency_xss_bom();
        let harness = &mut bom.harness_cut_list[0];
        let wire = &mut harness.conductors[0];
        wire.name = Some("s".into());
        wire.incomplete = Some("stretch 1 of 2 of wire <supply>; 2 is not placed".into());
        let item = &mut bom.buy_by_vendor[0].items[0];
        item.vendor.clone_from(harness.vendor.as_ref().unwrap());
        item.sku.clone_from(&harness.sku);
        item.shop_prep = Some("Cut 2 lead(s) from wire spool: 206.7 mm".into());

        item.alternate_suppliers.push(AlternateSupplier {
            vendor: "Other".into(),
            sku: Some("cheaper-reel".into()),
            interchangeable: true,
            price: Some(ObservedPrice { currency: "USD".into(), basis: PriceBasis::Each, unit_price: Some(0.01), pack_price: None, pack_qty: None, observed_at: None, note: None }),
            ..Default::default()
        });

        let scaled = scale_bom_report(&bom, 2).unwrap();
        let switched = scaled.buy_by_vendor.iter().flat_map(|g| &g.items).find(|i| i.vendor == "Other").unwrap();
        assert!(switched.shop_prep.as_deref().unwrap().starts_with("INCOMPLETE"));
        for report in [&bom, &scaled] {
            let packet = BuildPacket::from_bom(report);
            let mut bill = String::new();
            markdown::write_harness_cut_list(&mut bill, &report.harness_cut_list, None);
            for output in [bill, render_build_packet_markdown(&packet), render_build_packet_html(&packet)] {
                assert!(output.contains("s 103.300 (INCOMPLETE: stretch 1 of 2 of wire &lt;supply&gt;; 2 is not placed)"));
                assert!(output.contains("103.400"));
                assert!(!output.contains("lead(s) from wire spool"));
            }
        }
    }

    #[test]
    fn html_report_neutralizes_xss_and_blocks_unsafe_urls() {
        let bom = multi_currency_xss_bom();
        let pkt = BuildPacket::from_bom(&bom);
        let html = render_build_packet_html(&pkt);

        assert!(html.starts_with("<!DOCTYPE html>\n"));
        // Zero raw injected tags or javascript:/data: links anywhere in HTML.
        for forbidden in ["<script>", "<img ", "<svg ", "<iframe ", "href=\"javascript:", "href=\"data:"] {
            assert!(!html.contains(forbidden), "XSS payload leaked into HTML: {forbidden}\n{html}");
        }
        // Escaped text IS preserved cleanly for the reader.
        assert!(html.contains("&lt;script&gt;alert(&#39;xss&#39;)&lt;/script&gt;"));
        assert!(html.contains("&lt;img src=x onerror=alert(1)&gt;"));
        assert!(html.contains("&lt;svg onload=alert(2)&gt;"));
        // Safe https link IS rendered, while javascript: link is dropped to plain text.
        assert!(html.contains("href=\"https://www.mcmaster.com/91290A113/\""));
        assert!(!html.contains("href=\"javascript:"));
        assert!(safe_web_url("data:text/html,<script>alert(1)</script>").is_none());
        assert!(safe_web_url("javascript:void(0)").is_none());
        assert!(safe_web_url("https://example.com/part").is_some());
    }

    #[test]
    fn report_isolates_non_usd_currency_and_covers_all_four_sections() {
        let bom10 = scale_bom_report(&multi_currency_xss_bom(), 10).unwrap();
        let pkt = BuildPacket::from_bom(&bom10);

        // EUR 8.99 must NEVER be added into cots_verified_usd (13.28) or estimated_total_build_usd.
        assert_eq!(pkt.cots_verified_usd, 13.28);
        assert_eq!(pkt.cots_non_usd.get("EUR").copied(), Some(8.99));
        let est = pkt.custom_fab_estimate.as_ref().unwrap();
        assert_eq!(est.cots_total_usd, 13.28);
        assert_eq!(est.estimated_total_build_usd, round_money(13.28 + est.estimated_custom_fab_usd));

        let md = render_build_packet_markdown(&pkt);
        for needle in [
            "## 1. Executive Summary",
            "## 2. Per-Vendor Order Breakdown (COTS)",
            "## 3. Wire & Ribbon Harness Cut-List",
            "## 4. Custom Fabrication Schedule (Offline Planning Estimate)",
            "10 units",
            "$13.28",
            "8.99 EUR",
            "excludes non-USD purchases",
            "| Observed |",
            "estimated: true",
            "Consolidated Reel Requirements",
            "Critical-Path Lead Time",
        ] {
            assert!(md.contains(needle), "missing {needle:?} in markdown:\n{md}");
        }

        let html = render_build_packet_html(&pkt);
        for needle in [
            "1. Executive Summary",
            "2. Per-Vendor Order Breakdown (COTS)",
            "3. Wire &amp; Ribbon Harness Cut-List",
            "4. Custom Fabrication Schedule",
            "Isolated non-USD: 8.99 EUR",
            "estimated: true",
            "Batch Scaling vs Linear Projection",
            "Consolidated Reel Requirements",
        ] {
            assert!(html.contains(needle), "missing {needle:?} in HTML:\n{html}");
        }
    }

    #[test]
    fn html_packet_polish_includes_responsive_print_provenance_category_and_subgram_mass() {
        let mut bom = multi_currency_xss_bom();
        bom.assembly_name = "reference".to_owned();
        bom.source_file = "/repo/research/hardware-bench/tasks/11-noctua-cooled-electronics-bay/reference.ink".to_owned();
        bom.cnc_laser.push(MachinedPart {
            id: "custom:xt-spacer".to_owned(),
            name: "xt-spacer".to_owned(),
            process: FabProcess::CncTurn,
            quantity: 2,
            material: "aluminum-6061".to_owned(),
            envelope_mm: [4.6, 4.6, 2.0],
            raw_stock_mm: [6.6, 6.6, 7.0],
            unit_mass_g: Some(0.05),
            total_mass_g: Some(0.10),
            raw_stock_mass_g: Some(0.6),
            ..Default::default()
        });
        let bom10 = scale_bom_report(&bom, 10).unwrap();
        let mut pkt = BuildPacket::from_bom(&bom10);
        pkt.fab_schedule[0].live_vendor_quote = Some("OSH Cut live 42.00 USD <script>evil()</script>".to_owned());
        let html = render_build_packet_html(&pkt);

        // Context eyebrow extracts parent task directory without altering <title>/<h1>.
        assert!(html.contains("<div class=\"eyebrow\">11-noctua-cooled-electronics-bay</div>"));
        assert!(html.contains("<h1>reference</h1>"));
        // Responsive card attributes, print CSS, category breakdown, provenance legend, and tfoot subtotals.
        for needle in [
            "data-label=\"Part\"",
            "data-freshness=\"observed_catalog\"",
            "@media print",
            "@media screen and (max-width:720px)",
            "Verified COTS Cost Breakdown by Category",
            "Offline Custom-Fab Estimate",
            "Estimated Custom Fabrication Subtotal",
            "class=\"basis-details no-print\"",
            "0.05/ea",
            "&lt;script&gt;evil()&lt;/script&gt;",
        ] {
            assert!(html.contains(needle), "missing {needle:?} in polished HTML");
        }
        assert!(!html.contains("<script>evil()"), "live_vendor_quote XSS leaked");
        // Clean pack formatting in Markdown & HTML (no redundant `1 (1×pk 100)`).
        let md = render_build_packet_markdown(&pkt);
        assert!(md.starts_with("# Build Procurement Packet — 11-noctua-cooled-electronics-bay (10 units)"));
        assert!(md.contains("| 1 pack of 100 |"), "expected clean pack label in markdown:\n{md}");
        assert!(!md.contains("1 (1×pk 100)"), "redundant pack label leaked:\n{md}");
    }

    #[test]
    fn sourcing_readiness_groups_three_lanes_tracks_mass_coverage_and_scales_wire_spool_prep() {
        let mut bom = multi_currency_xss_bom();
        bom.buy_by_vendor[0].items[0].unit_mass_g = Some(1.2);
        bom.buy_by_vendor[0].items[0].total_mass_g = Some(4.8);
        bom.buy_by_vendor.push(VendorGroup {
            vendor: "DigiKey".to_owned(),
            matched_vendor: true,
            line_count: 1,
            total_quantity: 2,
            items: vec![BuyItem {
                id: "dk:wire".to_owned(),
                name: "20 AWG power wire".to_owned(),
                category: BuyCategory::Electronics,
                vendor: "DigiKey".to_owned(),
                has_vendor: true,
                sku: Some("3051-20-RD-ND".to_owned()),
                quantity: 2,
                unit_mass_g: Some(1.0),
                total_mass_g: Some(2.0),
                shop_prep: Some("Cut 2 lead(s) from wire spool: 206.7 mm (0.21 m / 0.7 ft) total".to_owned()),
                ..Default::default()
            }],
            ..Default::default()
        });
        let bom10 = scale_bom_report(&bom, 10).unwrap();
        // Wire-spool shop_prep scales cleanly with --units 10!
        let wire = bom10.buy_by_vendor.iter().flat_map(|g| &g.items).find(|i| i.id == "dk:wire").unwrap();
        assert_eq!(wire.shop_prep.as_deref(), Some("Cut 20 lead(s) from wire spool: 2067.0 mm (2.07 m / 6.8 ft) total"));

        let sr = bom10.summary.sourcing_readiness.as_ref().expect("sourcing_readiness on BomSummary");
        assert_eq!(sr.ready_to_order.line_count, 3);
        assert_eq!(sr.ready_to_order.vendor_count, 3);
        assert_eq!(sr.ready_to_order.priced_lines, 2);
        assert_eq!(sr.ready_to_order.unpriced_lines, 1);
        assert_eq!(sr.ready_to_order.verified_usd, 13.28);
        assert_eq!(sr.ready_to_order.isolated_non_usd.get("EUR").copied(), Some(8.99));
        assert_eq!(sr.custom_fab_quote.line_count, 2);
        assert_eq!(sr.custom_fab_quote.print_3d_lines, 1);
        assert_eq!(sr.custom_fab_quote.cnc_lines, 1);
        assert_eq!(sr.custom_fab_quote.needs_live_quote_lines, 2);
        assert_eq!(sr.needs_attention.unclassified_lines, 1);
        assert_eq!(sr.needs_attention.line_count, 1);
        // 4 of 6 active lines have known mass (McMaster screw, DigiKey wire, PETG housing, CNC dock; Ruthex insert + mystery lack mass).
        assert_eq!((sr.mass_coverage.known_mass_lines, sr.mass_coverage.total_lines), (4, 6));
        assert!((sr.mass_coverage.coverage_pct - 66.7).abs() < 0.1);

        let pkt = BuildPacket::from_bom(&bom10);
        let md = render_build_packet_markdown(&pkt);
        for needle in [
            "### Sourcing Readiness & Actionable Checklist",
            "**Ready to buy: every line has a source**",
            "**Needs Live Custom-Fab Quote (3D Print / Sheet / CNC / PCB)**",
            "**Unmatched / Needs Substitution**",
            "**Mass Coverage:** **4/6 lines (66.7%)**",
            "cart-mcmaster-carr.csv",
            "cart-digikey.csv",
        ] {
            assert!(md.contains(needle), "missing {needle:?} in readiness markdown:\n{md}");
        }
        let html = render_build_packet_html(&pkt);
        for needle in [
            "id=\"readiness\"",
            "Sourcing Readiness &amp; Actionable Checklist",
            "Ready to buy: every line has a source",
            "Needs Live Custom-Fab Quote",
            "Unmatched / Needs Substitution",
            "Mass Coverage",
            "66.7%",
        ] {
            assert!(html.contains(needle), "missing {needle:?} in readiness HTML");
        }
        assert!(!html.contains("<iframe "), "XSS leaked in readiness checklist");
    }

    #[test]
    fn readiness_tier_overflow_shows_exact_part_order_quantity_not_unit_count() {
        // 2 Motedis idlers per assembly at --units 10 => exact part/order quantity is 20 (NOT 10!).
        let idler_name = "Motedis IW-GT2-6-20T-5B-WB bearing idler";
        let mut bom = BomReport {
            schema_version: "1.0.0".to_owned(),
            assembly_name: "belt-idler-carriage".to_owned(),
            source_file: "reference.ink".to_owned(),
            batch_units: 10,
            buy_by_vendor: vec![VendorGroup {
                vendor: "Motedis".to_owned(),
                matched_vendor: true,
                line_count: 1,
                total_quantity: 20,
                unpriced_lines: 1,
                items: vec![BuyItem {
                    id: "motedis:iw-gt2-6-20t-5b-wb".to_owned(),
                    name: idler_name.to_owned(),
                    category: BuyCategory::Motion,
                    mpn: Some("IW-GT2-6-20T-5B-WB".to_owned()),
                    vendor: "Motedis".to_owned(),
                    has_vendor: true,
                    sku: Some("IW-GT2-6-20T-5B-WB".to_owned()),
                    quantity: 20,
                    price: None,
                    order_cost: None,
                    ..Default::default()
                }],
                ..Default::default()
            }],
            summary: BomSummary {
                cots_line_items: 1,
                cots_total_qty: 20,
                batch_scaling: Some(BatchScalingSummary {
                    units: 10,
                    excluded_tier_overflow_lines: 1,
                    excluded_tier_overflow_names: vec![idler_name.to_owned()],
                    excluded_tier_overflow_quantities: BTreeMap::from([(idler_name.to_owned(), 20)]),
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        };
        let pkt = BuildPacket::from_bom(&bom);
        let to_item = pkt.readiness.needs_attention.items.iter().find(|i| i.issue == "tier_overflow").expect("tier_overflow item");
        assert_eq!(to_item.quantity, 20, "must report exact part/order qty (20), not assembly units (10): {to_item:#?}");
        assert_eq!(to_item.vendor.as_deref(), Some("Motedis"));
        assert_eq!(to_item.mpn.as_deref(), Some("IW-GT2-6-20T-5B-WB"));
        assert!(to_item.action_hint.contains("Order qty 20 (10 units)"), "{to_item:#?}");

        let md = render_build_packet_markdown(&pkt);
        assert!(md.contains("(qty 20)"), "Markdown readiness must show exact qty 20:\n{md}");
        let html = render_build_packet_html(&pkt);
        assert!(html.contains("<td class=\"num\" data-label=\"Qty\">20</td>"), "HTML readiness table must show exact qty 20:\n{html}");

        // Even when the vendor line was bench-subtracted, `excluded_tier_overflow_quantities` still yields 20 (not 10).
        bom.buy_by_vendor.clear();
        let pkt_fallback = BuildPacket::from_bom(&bom);
        let to_fallback = pkt_fallback.readiness.needs_attention.items.iter().find(|i| i.issue == "tier_overflow").expect("fallback tier_overflow item");
        assert_eq!(to_fallback.quantity, 20, "{to_fallback:#?}");
    }

    #[test]
    fn backup_suppliers_render_in_packet_with_currency_isolation_and_xss_escaping() {
        let mut bom = multi_currency_xss_bom();
        bom.buy_by_vendor[0].items[0].alternate_suppliers = vec![
            AlternateSupplier {
                vendor: "FindTape <script>bad()</script>".to_owned(),
                sku: Some("17206-ES".to_owned()),
                url: Some("https://www.findtape.com/p2762/".to_owned()),
                price: Some(ObservedPrice {
                    currency: "USD".to_owned(),
                    basis: PriceBasis::Pack,
                    unit_price: Some(0.8175),
                    pack_price: Some(3.27),
                    pack_qty: Some(4),
                    observed_at: None,
                    note: None,
                }),
                min_order_qty: None,
                min_packs: None,
                order_cost: Some(3.27),
                price_tiers: Vec::new(),
                tier_metadata: None,
                interchangeable: true,
            },
            AlternateSupplier {
                vendor: "BerryBase".to_owned(),
                sku: Some("RPI5-8GB".to_owned()),
                url: Some("javascript:alert(1)".to_owned()),
                price: Some(ObservedPrice {
                    currency: "EUR".to_owned(),
                    basis: PriceBasis::Each,
                    unit_price: Some(189.0),
                    pack_price: None,
                    pack_qty: None,
                    observed_at: None,
                    note: None,
                }),
                min_order_qty: None,
                min_packs: None,
                order_cost: Some(189.0),
                price_tiers: Vec::new(),
                tier_metadata: None,
                interchangeable: true,
            },
            // Same-vendor finish variant stays in JSON but does not clutter cross-vendor Backup note.
            AlternateSupplier {
                vendor: "McMaster-Carr".to_owned(),
                sku: Some("91290A400".to_owned()),
                url: Some("https://www.mcmaster.com/91290A400/".to_owned()),
                ..Default::default()
            },
        ];
        let pkt = BuildPacket::from_bom(&bom);
        let md = render_build_packet_markdown(&pkt);
        assert!(md.contains("Backup:"), "{md}");
        assert!(md.contains("17206-ES ($3.27)"), "{md}");
        assert!(md.contains("BerryBase RPI5-8GB (189.00 EUR)"), "{md}");
        assert!(!md.contains("91290A400"), "same-vendor variant should not appear in cross-vendor Backup note:\n{md}");

        let html = render_build_packet_html(&pkt);
        assert!(html.contains("Backup:"), "{html}");
        assert!(html.contains("href=\"https://www.findtape.com/p2762/\""), "{html}");
        assert!(html.contains("FindTape &lt;script&gt;bad()&lt;/script&gt;"), "{html}");
        assert!(!html.contains("<script>bad()"), "{html}");
        assert!(!html.contains("href=\"javascript:alert(1)\""), "{html}");
        assert!(html.contains("BerryBase <code>RPI5-8GB</code> (189.00 EUR)"), "{html}");
    }

    #[test]
    fn backup_note_lists_only_interchangeable_suppliers() {
        // A cheaper zinc 8.8 screw from another vendor is a different part, not a backup source
        // for black-oxide 12.9; the packet must not offer it as one.
        let mut bom = multi_currency_xss_bom();
        bom.buy_by_vendor[0].items[0].alternate_suppliers = vec![AlternateSupplier {
            vendor: "Bolt Depot".to_owned(),
            sku: Some("BD-ZN-M5".to_owned()),
            url: Some("https://www.boltdepot.com/m5-zn".to_owned()),
            order_cost: Some(6.10),
            ..Default::default()
        }];
        let pkt = BuildPacket::from_bom(&bom);
        let md = render_build_packet_markdown(&pkt);
        assert!(!md.contains("BD-ZN-M5"), "non-interchangeable offer rendered as a backup:\n{md}");
        let html = render_build_packet_html(&pkt);
        assert!(!html.contains("BD-ZN-M5"), "non-interchangeable offer rendered as a backup:\n{html}");
    }
}
