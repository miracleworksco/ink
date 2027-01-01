//! Sourcing Readiness & Actionable Checklist shared by `ink bom` and `ink buy`.
//!
//! Groups every active build line into three buyer lanes — **Ready to buy (a vendor's cart or CSV, or a maker's number)**,
//! **Needs Live Custom-Fab Quote (3D print / sheet metal / CNC / PCB)**, and **Unmatched / Needs
//! Substitution** — paired with honest mass coverage % and verified vs offline-estimated cost totals.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::build_packet::{BuildPacket, BuildPacketVendor, BuildPacketVendorLine};
use crate::vendor_csv::{clean_part_code, vendor_cart_filename};
use crate::{BomReport, round_money};

fn round1(x: f64) -> f64 {
    let r = (x * 10.0).round() / 10.0;
    if r == 0.0 { 0.0 } else { r }
}

fn pct(part: usize, whole: usize) -> f64 {
    if whole == 0 { 100.0 } else { round1((part as f64 / whole as f64) * 100.0) }
}

/// One vendor's quick-order checklist entry inside [`ReadyToOrderBucket`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReadyVendorAction {
    pub vendor: String,
    pub line_count: usize,
    pub total_qty: usize,
    pub priced_lines: usize,
    pub unpriced_lines: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd_subtotal: Option<f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub non_usd_subtotals: BTreeMap<String, f64>,
    /// `"cart_url"` | `"order_pad"` | `"vendor_csv"` | `"direct_links"` | `"maker_number"` (no shop is said, and no cart or CSV made)
    pub action_kind: String,
    pub csv_filename: String,
}

/// Whom to order a line from that names no shop, only its maker and number.
pub const ANY_SELLER: &str = "Any seller, by maker's number";

/// Lane 1: COTS lines with a matched vendor and orderable SKU/MPN, or a maker and its number (excluding holds & OOS).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReadyToOrderBucket {
    pub line_count: usize,
    pub total_qty: usize,
    pub vendor_count: usize,
    pub priced_lines: usize,
    pub unpriced_lines: usize,
    pub verified_usd: f64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub isolated_non_usd: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vendors: Vec<ReadyVendorAction>,
}

/// Lane 2: Custom fabricated parts (3D print, sheet/laser, CNC, PCB) requiring a live vendor quote.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CustomFabQuoteBucket {
    pub line_count: usize,
    pub total_qty: usize,
    pub print_3d_lines: usize,
    pub sheet_laser_lines: usize,
    pub cnc_lines: usize,
    pub pcb_lines: usize,
    pub live_quoted_lines: usize,
    pub needs_live_quote_lines: usize,
    pub assumed_process_lines: usize,
    /// Offline planning estimate (`estimated: true`), kept strictly separate from verified COTS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_usd: Option<f64>,
    pub critical_path_days: u32,
}

/// One concrete blocker item inside [`NeedsAttentionBucket`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionChecklistItem {
    pub name: String,
    pub quantity: usize,
    /// `"unmatched_vendor"` | `"missing_sku"` | `"purchase_hold"` | `"out_of_stock"` | `"unclassified"` | `"tier_overflow"` | `"left_open"`
    pub issue: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mpn: Option<String>,
    pub action_hint: String,
}

/// Lane 3: Unmatched, missing-SKU, held, out-of-stock, or unclassified lines needing buyer/designer action.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeedsAttentionBucket {
    pub line_count: usize,
    pub total_qty: usize,
    pub unmatched_vendor_lines: usize,
    pub missing_sku_lines: usize,
    pub purchase_hold_lines: usize,
    pub out_of_stock_lines: usize,
    pub unclassified_lines: usize,
    pub tier_overflow_lines: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<AttentionChecklistItem>,
}

/// Honest mass coverage across active mechanical, printed, COTS, and unclassified lines.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MassCoverageSummary {
    pub known_mass_lines: usize,
    pub total_lines: usize,
    pub coverage_pct: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_cots_mass_g: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_custom_mass_g: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_total_mass_g: Option<f64>,
    pub complete: bool,
}

/// Side-by-side verified COTS vs offline estimated custom-fab cost summary (never mixed).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReadinessCostBreakdown {
    pub verified_cots_usd: f64,
    pub live_cots_usd: f64,
    pub observed_cots_usd: f64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub isolated_non_usd: BTreeMap<String, f64>,
    /// Offline custom-fab planning estimate (`estimated: true`).
    pub estimated_custom_fab_usd: f64,
    /// `verified_cots_usd + estimated_custom_fab_usd` (offline planning reference only).
    pub estimated_total_build_usd: f64,
    pub cots_priced_lines: usize,
    pub cots_total_lines: usize,
    pub cots_price_coverage_pct: f64,
}

/// Complete Sourcing Readiness & Actionable Checklist for a build packet or summary JSON.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SourcingReadiness {
    pub total_lines: usize,
    /// The order's own `ready_to_order`, which looks at more than these lines. Of a bill with no order planned, `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<bool>,
    pub ready_to_order: ReadyToOrderBucket,
    pub custom_fab_quote: CustomFabQuoteBucket,
    pub needs_attention: NeedsAttentionBucket,
    pub mass_coverage: MassCoverageSummary,
    pub cost_breakdown: ReadinessCostBreakdown,
}

/// Compute honest mass coverage directly from a [`BomReport`] (counting active COTS, 3D print,
/// CNC/laser, and unclassified lines; bare PCB fab items are excluded from mass coverage).
pub fn compute_mass_coverage_from_bom(report: &BomReport) -> MassCoverageSummary {
    let mut total_lines = 0usize;
    let mut known_mass_lines = 0usize;
    let mut cots_mass = 0.0;
    let mut has_cots_mass = false;
    let mut custom_mass = 0.0;
    let mut has_custom_mass = false;

    for item in report.buy_by_vendor.iter().flat_map(|g| &g.items) {
        total_lines += 1;
        let line_mass = item.total_mass_g.or_else(|| item.unit_mass_g.map(|u| u * item.quantity as f64));
        if let Some(m) = line_mass.filter(|m| m.is_finite() && *m >= 0.0) {
            known_mass_lines += 1;
            cots_mass += m;
            has_cots_mass = true;
        }
    }
    for p in &report.print_3d {
        total_lines += 1;
        let line_mass = p.total_filament_mass_g.or_else(|| p.est_filament_mass_g.map(|u| u * p.quantity as f64));
        if let Some(m) = line_mass.filter(|m| m.is_finite() && *m >= 0.0) {
            known_mass_lines += 1;
            custom_mass += m;
            has_custom_mass = true;
        }
    }
    for m in &report.cnc_laser {
        total_lines += 1;
        let line_mass = m.total_mass_g.or_else(|| m.unit_mass_g.map(|u| u * m.quantity as f64));
        if let Some(g) = line_mass.filter(|g| g.is_finite() && *g >= 0.0) {
            known_mass_lines += 1;
            custom_mass += g;
            has_custom_mass = true;
        }
    }
    for u in &report.unclassified {
        total_lines += 1;
        let line_mass = u.total_mass_g.or_else(|| u.unit_mass_g.map(|g| g * u.quantity as f64));
        if let Some(g) = line_mass.filter(|g| g.is_finite() && *g >= 0.0) {
            known_mass_lines += 1;
            custom_mass += g;
            has_custom_mass = true;
        }
    }

    let known_cots_mass_g = has_cots_mass.then(|| round1(cots_mass));
    let known_custom_mass_g = has_custom_mass.then(|| round1(custom_mass));
    let known_total_mass_g = (has_cots_mass || has_custom_mass).then(|| round1(cots_mass + custom_mass));

    MassCoverageSummary {
        known_mass_lines,
        total_lines,
        coverage_pct: pct(known_mass_lines, total_lines),
        known_cots_mass_g,
        known_custom_mass_g,
        known_total_mass_g,
        complete: known_mass_lines == total_lines,
    }
}

/// Compute [`SourcingReadiness`] directly from a [`BomReport`].
pub fn compute_sourcing_readiness_for_bom(report: &BomReport) -> SourcingReadiness {
    let packet = BuildPacket::from_bom(report);
    packet.readiness
}

/// Classify a vendor's checkout/cart action kind from its rung/vendor name when explicit action metadata is absent.
fn default_vendor_action_kind(vendor: &BuildPacketVendor) -> String {
    if let Some(kind) = &vendor.action_kind {
        return kind.clone();
    }
    let slug = crate::vendor_csv::vendor_slug(&vendor.vendor);
    match slug.as_str() {
        "mcmaster-carr" | "mcmaster" | "gobilda" | "servocity" | "thorlabs" | "lcsc" | "jlcpcb" => "order_pad".to_owned(),
        "westcoast-products" | "andymark" => "cart_url".to_owned(),
        "digikey" | "digi-key" | "mouser" => "vendor_csv".to_owned(),
        _ => "vendor_csv".to_owned(),
    }
}

fn line_has_order_code(line: &BuildPacketVendorLine) -> bool {
    !clean_part_code(line.sku.as_deref()).is_empty() || !clean_part_code(line.mpn.as_deref()).is_empty()
}

/// Compute [`SourcingReadiness`] from an assembled [`BuildPacket`] and its [`MassCoverageSummary`].
pub fn compute_sourcing_readiness(packet: &BuildPacket, mass_coverage: MassCoverageSummary) -> SourcingReadiness {
    let mut ready = ReadyToOrderBucket::default();
    let mut attention = NeedsAttentionBucket::default();

    for v in &packet.vendors {
        let mut rv_lines = 0usize;
        let mut rv_qty = 0usize;
        let mut rv_priced = 0usize;
        let mut rv_unpriced = 0usize;
        let mut rv_usd = 0.0;
        let mut rv_has_usd = false;
        let mut rv_non_usd: BTreeMap<String, f64> = BTreeMap::new();

        for item in &v.items {
            let has_code = line_has_order_code(item);
            let by_maker = crate::states_maker_number(item.manufacturer.as_deref(), item.mpn.as_deref(), item.or_equal.as_deref());
            if let Some(hold) = &item.purchase_hold {
                attention.line_count += 1;
                attention.total_qty += item.design_qty;
                attention.purchase_hold_lines += 1;
                attention.items.push(AttentionChecklistItem {
                    name: item.name.clone(),
                    quantity: item.design_qty,
                    issue: "purchase_hold".to_owned(),
                    vendor: v.matched_vendor.then(|| v.vendor.clone()),
                    mpn: item.mpn.clone().or_else(|| item.sku.clone()),
                    action_hint: format!("Verify substitution / hold: {hold}"),
                });
                continue;
            }
            if !v.matched_vendor && !by_maker {
                attention.line_count += 1;
                attention.total_qty += item.design_qty;
                attention.unmatched_vendor_lines += 1;
                let hint = match item.mpn.as_deref().filter(|s| !s.trim().is_empty()) {
                    Some(mpn) => format!("Source MPN {mpn} at DigiKey / Mouser / McMaster or add supplier SKU"),
                    None => "Assign a verified vendor & SKU or substitute a stocked equivalent".to_owned(),
                };
                attention.items.push(AttentionChecklistItem {
                    name: item.name.clone(),
                    quantity: item.design_qty,
                    issue: "unmatched_vendor".to_owned(),
                    vendor: None,
                    mpn: item.mpn.clone(),
                    action_hint: hint,
                });
                continue;
            }
            if !has_code && !by_maker {
                attention.line_count += 1;
                attention.total_qty += item.design_qty;
                attention.missing_sku_lines += 1;
                attention.items.push(AttentionChecklistItem {
                    name: item.name.clone(),
                    quantity: item.design_qty,
                    issue: "missing_sku".to_owned(),
                    vendor: Some(v.vendor.clone()),
                    mpn: item.mpn.clone(),
                    action_hint: format!("Confirm exact vendor SKU on {} before ordering", v.vendor),
                });
                continue;
            }
            if item.in_stock == Some(false) {
                attention.line_count += 1;
                attention.total_qty += item.design_qty;
                attention.out_of_stock_lines += 1;
                attention.items.push(AttentionChecklistItem {
                    name: item.name.clone(),
                    quantity: item.design_qty,
                    issue: "out_of_stock".to_owned(),
                    vendor: Some(v.vendor.clone()),
                    mpn: item.mpn.clone().or_else(|| item.sku.clone()),
                    action_hint: format!("Out of stock at {} — select alternate supplier or substitute", v.vendor),
                });
                continue;
            }

            // Line is ready: for its vendor's cart / CSV, or for any seller by its maker and number.
            rv_lines += 1;
            rv_qty += item.design_qty;
            let verified = matches!(item.freshness.as_str(), "live_quote" | "live_store_price" | "observed_catalog");
            if verified
                && let Some(cost) = item.order_cost.filter(|c| c.is_finite() && *c >= 0.0)
                && let Some(cur) = item.currency.as_deref().filter(|c| !c.is_empty())
            {
                rv_priced += 1;
                if cur == "USD" {
                    rv_usd += cost;
                    rv_has_usd = true;
                } else {
                    *rv_non_usd.entry(cur.to_owned()).or_default() += cost;
                    *ready.isolated_non_usd.entry(cur.to_owned()).or_default() += cost;
                }
            } else {
                rv_unpriced += 1;
            }
        }

        if rv_lines > 0 {
            rv_non_usd.values_mut().for_each(|x| *x = round_money(*x));
            ready.line_count += rv_lines;
            ready.total_qty += rv_qty;
            ready.vendor_count += usize::from(v.matched_vendor);
            ready.priced_lines += rv_priced;
            ready.unpriced_lines += rv_unpriced;
            ready.verified_usd += rv_usd;
            ready.vendors.push(ReadyVendorAction {
                vendor: if v.matched_vendor { v.vendor.clone() } else { ANY_SELLER.to_owned() },
                line_count: rv_lines,
                total_qty: rv_qty,
                priced_lines: rv_priced,
                unpriced_lines: rv_unpriced,
                usd_subtotal: rv_has_usd.then(|| round_money(rv_usd)),
                non_usd_subtotals: rv_non_usd,
                action_kind: if v.matched_vendor { default_vendor_action_kind(v) } else { "maker_number".to_owned() },
                csv_filename: if v.matched_vendor { vendor_cart_filename(&v.vendor) } else { String::new() },
            });
        }
    }
    ready.verified_usd = round_money(ready.verified_usd);
    ready.isolated_non_usd.values_mut().for_each(|x| *x = round_money(*x));

    // Unclassified parts always block full procurement until resolved.
    for u in &packet.unclassified {
        attention.line_count += 1;
        attention.total_qty += u.quantity;
        attention.unclassified_lines += 1;
        if crate::may_be_solder(&u.fixes) {
            continue;
        }
        let hint = u.fixes.first().map(|f| format!("{}: {}", f.route, f.add.join(" "))).unwrap_or_else(|| u.reason.clone());
        attention.items.push(AttentionChecklistItem { name: u.name.clone(), quantity: u.quantity, issue: "unclassified".to_owned(), vendor: None, mpn: None, action_hint: hint });
    }

    if let Some(note) = crate::solder_gap_note(packet.unclassified.iter().map(|u| (u.name.as_str(), u.quantity, &u.fixes[..]))) {
        let quantity = packet.unclassified.iter().filter(|u| crate::may_be_solder(&u.fixes)).map(|u| u.quantity).sum();
        attention.items.push(AttentionChecklistItem { name: "solder joints".into(), quantity, issue: "unclassified".into(), vendor: None, mpn: None, action_hint: note });
    }

    // Batch tier-overflow lines (e.g. Motedis idler with max published tier qty 9 at N=10/25).
    if let Some(bs) = &packet.batch_scaling
        && bs.excluded_tier_overflow_lines > 0
    {
        attention.tier_overflow_lines = bs.excluded_tier_overflow_lines;
        for name in &bs.excluded_tier_overflow_names {
            let matched = packet
                .vendors
                .iter()
                .flat_map(|v| v.items.iter().map(move |line| (v, line)))
                .find(|(_, line)| line.name == *name && line.order_cost.is_none())
                .or_else(|| packet.vendors.iter().flat_map(|v| v.items.iter().map(move |line| (v, line))).find(|(_, line)| line.name == *name));
            let (quantity, vendor, mpn, action_hint) = if let Some((v, line)) = matched {
                let exact_qty = if line.pack_qty.is_some_and(|p| p > 1) { line.design_qty } else { line.order_qty.max(line.design_qty) };
                let hint = if line.pack_qty.is_none() && line.order_qty > line.design_qty {
                    format!(
                        "Order qty {} (design qty {}, {} units) exceeded published catalog quantity-break ceiling — request bulk quote or alternate",
                        line.order_qty, line.design_qty, bs.units
                    )
                } else {
                    format!("Order qty {} ({} units) exceeded published catalog quantity-break ceiling — request bulk quote or alternate", exact_qty, bs.units)
                };
                (exact_qty, v.matched_vendor.then(|| v.vendor.clone()), line.mpn.clone().or_else(|| line.sku.clone()), hint)
            } else if let Some(&exact_qty) = bs.excluded_tier_overflow_quantities.get(name) {
                (exact_qty, None, None, format!("Order qty {} ({} units) exceeded published catalog quantity-break ceiling — request bulk quote or alternate", exact_qty, bs.units))
            } else {
                (bs.units, None, None, format!("Exceeded published catalog quantity-break ceiling at {} units — request bulk quote or alternate", bs.units))
            };
            attention.items.push(AttentionChecklistItem { name: name.clone(), quantity, issue: "tier_overflow".to_owned(), vendor, mpn, action_hint });
        }
    }

    // Lane 2: Custom Fabrication Quote bucket.
    let mut custom_fab = CustomFabQuoteBucket {
        estimated_usd: packet.custom_fab_estimate.as_ref().map(|e| e.estimated_custom_fab_usd),
        critical_path_days: packet.fab_schedule.iter().map(|r| r.est_lead_time_days).max().unwrap_or(0),
        ..Default::default()
    };
    for row in &packet.fab_schedule {
        custom_fab.line_count += 1;
        custom_fab.total_qty += row.quantity;
        let pl = row.process.to_ascii_lowercase();
        if pl.contains("3d print") || pl.contains("fdm") || pl.contains("sla") || pl.contains("sls") || pl.contains("mjf") {
            custom_fab.print_3d_lines += 1;
        } else if pl.contains("pcb") {
            custom_fab.pcb_lines += 1;
        } else if pl.contains("sheet") || pl.contains("laser") || pl.contains("waterjet") {
            custom_fab.sheet_laser_lines += 1;
        } else {
            custom_fab.cnc_lines += 1;
        }
        if row.live_vendor_quote.is_some() {
            custom_fab.live_quoted_lines += 1;
        } else {
            custom_fab.needs_live_quote_lines += 1;
        }
        if row.process_assumed {
            custom_fab.assumed_process_lines += 1;
        }
    }

    let est_fab_usd = packet.custom_fab_estimate.as_ref().map_or(0.0, |e| e.estimated_custom_fab_usd);
    let cost_breakdown = ReadinessCostBreakdown {
        verified_cots_usd: packet.cots_verified_usd,
        live_cots_usd: packet.cots_live_usd,
        observed_cots_usd: packet.cots_observed_usd,
        isolated_non_usd: packet.cots_non_usd.clone(),
        estimated_custom_fab_usd: est_fab_usd,
        estimated_total_build_usd: round_money(packet.cots_verified_usd + est_fab_usd),
        cots_priced_lines: packet.cots_priced_lines,
        cots_total_lines: packet.cots_line_count,
        cots_price_coverage_pct: pct(packet.cots_priced_lines, packet.cots_line_count),
    };

    let total_lines = ready.line_count + custom_fab.line_count + attention.line_count;
    SourcingReadiness { total_lines, ready: None, ready_to_order: ready, custom_fab_quote: custom_fab, needs_attention: attention, mass_coverage, cost_breakdown }
}
