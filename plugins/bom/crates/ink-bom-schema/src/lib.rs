//! The BOM's JSON wire types: what `ink bom` writes and `ink buy` reads.
//!
//! Fields missing from older reports use Serde defaults only when reading.
//! A mass estimate written in part reads as none (`whole`): its ranges are measured, never defaulted.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;

pub mod batch;
pub mod build_packet;
pub mod command;
pub mod custom_fab;
pub mod holds;
pub mod markdown;
pub mod parts_ui;
pub mod pricing;
pub mod print_time;
pub mod readiness;
pub mod stock;
pub mod vendor_csv;

pub use batch::BatchScalingAcc;
pub use build_packet::{
    BuildPacket, BuildPacketBenchLine, BuildPacketFabRow, BuildPacketVendor, BuildPacketVendorLine, BuildReportFormat, build_fab_schedule_from_bom, compute_critical_path,
    html_escape, render_build_packet_html, render_build_packet_markdown, safe_web_url,
};
pub use pricing::{Costs, PriceTier, each_total, order_costs, order_costs_with_min_packs};

pub use custom_fab::{
    CNC_SHOP_RATE_USD_HR, CUSTOM_FAB_DISCLAIMER, CustomFabEstimate, CustomFabPartEstimate, FDM_WASTE_FACTOR, SHEET_NEST_SCRAP_FACTOR, estimate_custom_fab_for_bom,
    estimate_custom_fab_parts,
};
pub use readiness::{
    AttentionChecklistItem, CustomFabQuoteBucket, MassCoverageSummary, NeedsAttentionBucket, ReadinessCostBreakdown, ReadyToOrderBucket, ReadyVendorAction, SourcingReadiness,
    compute_mass_coverage_from_bom, compute_sourcing_readiness, compute_sourcing_readiness_for_bom,
};
pub use vendor_csv::{
    VendorCartLine, check_previous_carts, clean_part_code, render_bom_vendor_carts, render_vendor_cart_csvs, vendor_cart_filename, vendor_cart_spec, vendor_slug,
};

/// Schema version for structured JSON output.
pub const BOM_SCHEMA_VERSION: &str = "1.0.0";

/// Neutralize spreadsheet formula-injection payloads (OWASP CSV Injection).
///
/// Any cell beginning with `=`, `+`, `-`, `@`, `\t`, or `\r` — or ASCII whitespace followed by
/// `=`, `+`, `-`, or `@` — is prefixed with a leading single quote (`'`) so Excel, LibreOffice
/// Calc, and Google Sheets treat it strictly as literal text rather than an executable formula.
pub fn sanitize_csv_cell(cell: &str) -> Cow<'_, str> {
    let trimmed = cell.trim_start_matches([' ', '\t', '\r', '\n']);
    if cell.starts_with(['=', '+', '-', '@', '\t', '\r']) || trimmed.starts_with(['=', '+', '-', '@']) {
        let mut safe = String::with_capacity(cell.len() + 1);
        safe.push('\'');
        safe.push_str(cell);
        Cow::Owned(safe)
    } else {
        Cow::Borrowed(cell)
    }
}

/// Escape one CSV cell per RFC-4180 with spreadsheet formula-injection protection.
pub fn csv_escape_cell(cell: &str) -> Cow<'_, str> {
    let safe = sanitize_csv_cell(cell);
    if safe.contains([',', '"', '\r', '\n']) {
        let mut quoted = String::with_capacity(safe.len() + 2);
        quoted.push('"');
        quoted.push_str(&safe.replace('"', "\"\""));
        quoted.push('"');
        Cow::Owned(quoted)
    } else {
        safe
    }
}

/// Append one RFC-4180 CSV record with formula-injection neutralization and CRLF (`\r\n`) or LF (`\n`) terminator.
pub fn write_csv_row<'a>(out: &mut String, cells: impl IntoIterator<Item = &'a str>, crlf: bool) {
    for (index, cell) in cells.into_iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str(&csv_escape_cell(cell));
    }
    out.push_str(if crlf { "\r\n" } else { "\n" });
}

/// Vendors' pages that take a pasted or uploaded part list, one list for the BOM's
/// parts page and buy's order-pad handoffs (goBILDA's and ServoCity's quick-order
/// paths answer 404; their bulk-order pages take the list).
pub mod order_pad {
    pub const MCMASTER: &str = "https://www.mcmaster.com/order/";
    pub const GOBILDA: &str = "https://www.gobilda.com/bulk-order";
    pub const SERVOCITY: &str = "https://www.servocity.com/bulk-order";
    pub const THORLABS: &str = "https://www.thorlabs.com/quickorder.cfm";
}

/// A currency amount rounded to the cent: BOM and buy totals, unit prices and line costs.
pub fn round_money(value: f64) -> f64 {
    let r = (value * 100.0).round() / 100.0;
    if r == 0.0 { 0.0 } else { r }
}

/// Normalize an ISO currency code (`"usd "` -> `"USD"`). Returns empty string when blank.
pub fn normalize_currency(raw: &str) -> String {
    raw.trim().to_ascii_uppercase()
}

/// Placeholder values from explicit buys or older saved BOMs are not order codes.
pub fn missing_identifier(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "" | "unknown" | "tbd" | "none" | "n/a" | "na" | "null" | "unspecified" | "unmatched" | "unmatched vendor" | "not available" | "not applicable" | "?" | "-"
    )
}

// A zero demand must never be rounded up to a vendor minimum or a whole pack.
fn positive_quantity<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<usize, D::Error> {
    std::num::NonZeroUsize::deserialize(deserializer).map(std::num::NonZeroUsize::get)
}

fn opt_positive_quantity<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<usize>, D::Error> {
    Option::<std::num::NonZeroUsize>::deserialize(deserializer).map(|n| n.map(std::num::NonZeroUsize::get))
}

pub fn is_zero(n: &usize) -> bool {
    *n == 0
}

pub fn is_one(n: &usize) -> bool {
    *n <= 1
}

/// The wire format is three decimal components. Minor and patch releases can add fields.
fn deserialize_schema_version<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    use serde::de::Error;

    let version = String::deserialize(deserializer).map_err(|_| D::Error::custom("BOM schema_version must be a string like `1.0.0`"))?;
    let decimal = |s: &str| s == "0" || (!s.is_empty() && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit()));
    if version.split('.').count() != 3 || !version.split('.').all(decimal) {
        return Err(D::Error::custom(format!("invalid BOM schema_version {version:?}, expected major.minor.patch")));
    }
    if !version.starts_with("1.") {
        return Err(D::Error::custom(format!("unsupported BOM schema_version {version:?}, ink buy supports 1.x")));
    }
    Ok(version)
}

/// A nested value, or none where a thin or older `bom.json` holds only part of it.
/// The machined lines of a saved bill. One that names no process reads as a mill, and that is then an assumption.
fn machined_lines<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<MachinedPart>, D::Error> {
    let mut lines = Vec::<serde_json::Value>::deserialize(deserializer)?;
    for line in lines.iter_mut().filter_map(serde_json::Value::as_object_mut).filter(|line| !line.contains_key("process")) {
        line.insert("process_inferred".into(), true.into());
    }
    lines.into_iter().map(|line| serde_json::from_value(line).map_err(serde::de::Error::custom)).collect()
}

fn whole<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(deserializer: D) -> Result<Option<T>, D::Error> {
    Ok(Option::<serde_json::Value>::deserialize(deserializer)?.and_then(|v| serde_json::from_value(v).ok()))
}

/// Estimated mass from integrated geometry, conditional on the model and densities used.
/// The ranges propagate integration uncertainty only. The requested accuracy is a target,
/// including when sampling converged while the integration range was still wide.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct MassEstimate {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit_range_g: Option<[f64; 2]>,
    pub total_range_g: [f64; 2],
    pub volume_accuracy_target: f64,
    pub sampled: bool,
    pub unsettled: bool,
}

/// What the note of a finished cable says of it: its length was picked by the run it covers.
pub const WHOLE_CABLE: &str = "cable assembly, bought whole and never cut";

/// A wire that is to be bought and has no length to cut, and why.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireNotCut {
    /// Where it is placed, `root/loom/axis-lead`.
    pub wire: String,
    pub why: String,
}

/// Said of wires that have a length which is proven too short, each with why.
pub fn do_not_cut_note(wires: &[WireNotCut]) -> Option<String> {
    let each = wires.iter().map(|w| format!("{}: {}", w.wire, w.why)).collect::<Vec<_>>().join("; ");
    (!wires.is_empty()).then(|| {
        format!(
            "Do not cut {}. No cut list, reel total or order here has a length for {}. Change the design, then make this list again.",
            each,
            if wires.len() == 1 { "it" } else { "them" }
        )
    })
}

impl BomReport {
    /// Older source references could read a namesake in the caller's file. The bill has
    /// no record of which definition was read, even when the design is still on disk.
    pub fn hold_unchecked_sources(&mut self) {
        let unchecked = |i: &BuyItem| !i.source_ref_in_definition && uses_source_ref(&i.source);
        let mut moved = false;
        for item in self.buy_by_vendor.iter_mut().flat_map(|g| &mut g.items) {
            if unchecked(item) || item.on_bench.as_ref().and_then(|m| m.remaining.as_deref()).is_some_and(unchecked) {
                // The same mistaken part number could have matched stock on the bench.
                item.on_bench = None;
                // The build packet must not count a namesake's weight as known.
                (item.unit_mass_g, item.total_mass_g, item.mass_estimate) = (None, None, None);
                // The suspect offer also supplied pack instructions, quantity breaks in
                // prose and sometimes directions for cutting the purchased stock.
                item.pack_qty = None;
                item.stock_requirement = None;
                item.min_order_qty = None;
                item.notes = None;
                item.shop_prep = None;
                item.cuts_mm.clear();
                item.or_equal = None;
                item.hold_for(
                    "Ink may have taken this part number from a different body with the same name. Make the list again from the design in the latest version of Ink.".into(),
                );
                moved = true;
            }
        }
        if moved {
            self.regroup_by_vendor();
            self.summary.batch_scaling = None;
            self.summary.sourcing_readiness = None;
        }
    }

    // A shop's group is sent to that shop, whatever a line in it says.
    fn regroup_by_vendor(&mut self) {
        self.buy_by_vendor = by_vendor(self.buy_by_vendor.drain(..).flat_map(|g| g.items));
        self.summary.vendor_count = self.buy_by_vendor.iter().filter(|g| g.matched_vendor).count();
    }

    /// A list saved before `wires_not_cut` was in it may have a length on it that is proven too short, and does not say so. Its
    /// wires are held, every one, for nothing in it tells them apart; what it buys besides is as it was.
    pub fn hold_unchecked_cuts(&mut self) {
        let items = || self.buy_by_vendor.iter().flat_map(|g| &g.items);
        if self.wires_not_cut.is_some() || self.harness_cut_list.is_empty() && !items().any(BuyItem::is_by_the_run) {
            return;
        }
        let why = "its length was not checked for reach when this list was saved: make the list again";
        let harnesses = std::mem::take(&mut self.harness_cut_list);
        let mut moved = false;
        let mut held: Vec<WireNotCut> = Vec::new();
        for h in &harnesses {
            for c in &h.conductors {
                let named = c.name.clone().unwrap_or_else(|| format!("{}, wire {}", h.name, c.index));
                let on = if c.instance_paths.is_empty() { vec![named] } else { c.instance_paths.clone() };
                held.extend(on.into_iter().map(|wire| WireNotCut { wire, why: why.into() }));
            }
            if h.conductors.is_empty() {
                held.push(WireNotCut { wire: h.name.clone(), why: why.into() });
            }
            let unnumbered = format!("{:.1} m of {}", h.total_spool_length_mm / 1000.0, h.name);
            self.summary.cannot_be_ordered.retain(|line| *line != unnumbered);
        }
        for item in self.buy_by_vendor.iter_mut().flat_map(|g| &mut g.items) {
            let net = item.on_bench.as_mut().and_then(|m| m.remaining.as_deref_mut());
            let net_held = net.is_some_and(|net| net.hold_spool(&harnesses, why));
            if item.is_by_the_run() {
                // A finished cable was picked by the length of its wire.
                moved = true;
                item.hold_for(format!("which length it is to be is not known: {why}"));
                let on = if item.instance_paths.is_empty() { vec![item.name.clone()] } else { item.instance_paths.clone() };
                held.extend(on.into_iter().map(|wire| WireNotCut { wire, why: why.into() }));
            } else if item.hold_spool(&harnesses, why) || net_held {
                item.shop_prep = Some(format!("Do not cut: {why}."));
                moved = true;
            }
        }
        if moved {
            self.regroup_by_vendor();
        }
        self.summary.harness_summary = None;
        self.not_laid.extend(held.iter().map(|w| w.wire.clone()));
        let note = format!("Do not cut wire from this list: it was saved before Ink checked that each length reaches. Make the list again with `ink bom {}`.", self.source_file);
        self.not_laid_note = Some(self.not_laid_note.take().map_or(note.clone(), |first| format!("{first} {note}")));
        self.wires_not_cut = Some(held);
    }
}

#[derive(Serialize)]
struct WithCad<'a, T> {
    #[serde(flatten)]
    part: &'a T,
    cad: Option<Cad<'a>>,
}

#[derive(Serialize)]
struct Cad<'a> {
    target: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    dxf_axis: Option<&'a str>,
}

fn serialize_print_parts<S: serde::Serializer>(parts: &[PrintPart], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(parts.iter().map(|part| WithCad { part, cad: part.body_target_name().map(|target| Cad { target, dxf_axis: None }) }))
}

fn serialize_machined_parts<S: serde::Serializer>(parts: &[MachinedPart], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(parts.iter().map(|part| WithCad { part, cad: part.body_target_name().map(|target| Cad { target, dxf_axis: part.dxf_axis() }) }))
}

/// Top-level consolidated BOM report for an assembly.
///
/// In JSON each print and machining line includes `cad` with the fabrication command's
/// target and, for a proven through-cut, `dxf_axis`. No target means `cad: null`.
/// This choice is recomputed on write and ignored on read.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BomReport {
    /// Digest of the evaluated source tree, target, time and parameter values.
    #[serde(default)]
    pub source_fingerprint: String,
    #[serde(deserialize_with = "deserialize_schema_version")]
    pub schema_version: String,
    #[serde(default)]
    pub assembly_name: String,
    #[serde(default)]
    pub source_file: String,
    /// None in a list saved before lists said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_with: Option<command::MadeWith>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Number of complete assembly builds this BOM is scaled for (`--units N`, default 1).
    #[serde(default = "default_one", deserialize_with = "positive_quantity", skip_serializing_if = "is_one")]
    pub batch_units: usize,
    #[serde(default)]
    pub load_ms: f64,
    #[serde(default)]
    pub extract_ms: f64,
    #[serde(default)]
    pub total_placed_instances: usize,
    /// Number of placed reference/context instances excluded from buy/make BOM lists
    /// (e.g. bodies tagged `(attr role "reference")` or `(attr bom "false")`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub excluded_reference_instances: usize,
    /// Solder joints, `(attr process "solder")`: they are made as the wires are fitted, and are no line to buy.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub solder_joints: usize,
    #[serde(default)]
    pub total_line_items: usize,

    /// COTS mechanical and electronic items grouped by normalized vendor name.
    #[serde(default)]
    pub buy_by_vendor: Vec<VendorGroup>,
    /// Custom 3D-printed parts with envelope, volume, estimated filament mass, and print time.
    #[serde(default, serialize_with = "serialize_print_parts")]
    pub print_3d: Vec<PrintPart>,
    /// Custom CNC machined, turned, laser-cut, or sheet-metal parts with raw stock envelopes.
    #[serde(default, deserialize_with = "machined_lines", serialize_with = "serialize_machined_parts")]
    pub cnc_laser: Vec<MachinedPart>,
    /// Custom PCB fabrication line items from linked boards.
    #[serde(default)]
    pub pcb_fab: Vec<PcbFabItem>,
    /// Automatic wire & ribbon harness cut list extracted from `wire-bundle`, `ribbon-cable`,
    /// and explicit wire/ribbon `(attr cut-length-mm ...)` bodies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harness_cut_list: Vec<HarnessCutEntry>,
    /// The wires with no length to cut: those the model could not lay, and those proven too short for their motion. Each is to be
    /// bought, and no cut list or total has a length for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_laid: Vec<String>,
    /// The same wires, each with why. None in a list saved before wires were asked whether they reach: `hold_unchecked_cuts`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wires_not_cut: Option<Vec<WireNotCut>>,
    /// That of them which every view of the bill says first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_laid_note: Option<String>,
    /// Why a weight here is in doubt or refused, once each: a stated mass contradicts the part's own, or `ink mass` refuses it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mass_doubts: Vec<String>,
    /// Parts that could not be classified as COTS, 3D print, or CNC/laser (honest reporting).
    #[serde(default)]
    pub unclassified: Vec<UnclassifiedPart>,

    /// Honest cost, mass, print-time, and data-completeness totals.
    #[serde(default)]
    pub summary: BomSummary,
    /// Shop Profile cross-check summary (present only when the active profile has a body).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bench: Option<BomBenchSummary>,
}

/// Summary of BOM items matched against the user's Shop Profile (`~/.ink/profiles/<id>.md`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BomBenchSummary {
    pub profile_path: String,
    pub profile_item_count: usize,
    pub matched_lines: usize,
    pub matched_qty: usize,
    pub need_to_order_lines: usize,
    pub need_to_order_qty: usize,
    /// Gross minus net USD order cost. Negative when losing a price break costs more.
    pub saved_order_cost_usd: Option<f64>,
    pub need_to_order_cost_usd: Option<f64>,
    #[serde(default)]
    pub known_order_subtotal_usd: Option<f64>,
    #[serde(default)]
    pub unpriced_lines: usize,
    #[serde(default)]
    pub non_usd_lines: usize,
    #[serde(default)]
    pub stock_warnings: Vec<String>,
    #[serde(default)]
    pub short_offcut: bool,
}

/// Consolidated group of buyable COTS items from one vendor (or "Unmatched Vendor").
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct VendorGroup {
    pub vendor: String,
    #[serde(default)]
    pub matched_vendor: bool,
    #[serde(default)]
    pub line_count: usize,
    #[serde(default)]
    pub total_quantity: usize,
    /// Sum of `extended_unit_cost_usd` across priced USD lines in this vendor group.
    pub priced_subtotal_usd: Option<f64>,
    /// Sum of `order_cost_usd` (respecting pack minimums) across priced USD lines.
    pub order_subtotal_usd: Option<f64>,
    /// Non-USD subtotals keyed by ISO currency code (e.g. "INR", "EUR").
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub non_usd_subtotals: BTreeMap<String, f64>,
    #[serde(default)]
    pub priced_lines: usize,
    #[serde(default)]
    pub unpriced_lines: usize,
    #[serde(default)]
    pub items: Vec<BuyItem>,
}

/// Domain category for a buyable COTS item.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuyCategory {
    #[default]
    Mechanical,
    Electronics,
    Fastener,
    Motion,
    Sensor,
    Hardware,
}

/// Pricing basis extracted directly from observed catalog/BOM records (never guessed).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriceBasis {
    Each,
    Pack,
    PerLink,
    PerLb,
}

/// Observed price metadata for one supplier offer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ObservedPrice {
    pub currency: String,
    pub basis: PriceBasis,
    /// Observed unit price (or derived `pack_price / pack_qty` for pack offers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit_price: Option<f64>,
    /// Observed pack price when `basis == Pack`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pack_price: Option<f64>,
    /// Pack size when sold in packs (`> 1`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pack_qty: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Alternate vendor offer preserved from catalog metadata.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AlternateSupplier {
    pub vendor: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<ObservedPrice>,
    /// Minimum order quantity in units for each-basis offers, when stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_order_qty: Option<usize>,
    /// Minimum order quantity in packs for pack-basis offers, when stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_packs: Option<usize>,
    /// Pack-, tier-, and MOQ-rounded parts cost at this BOM's quantity (in `price.currency`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_cost: Option<f64>,
    /// The offer's published each-basis quantity breaks, lowest first, so a rescaled BOM prices
    /// this offer at the new quantity (or finds it past the supplier's ceiling) instead of
    /// extrapolating `price`. Empty when none are stated, and in BOMs written before tiers were saved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub price_tiers: Vec<PriceTier>,
    /// Currency and provenance of the tiers when none covers this quantity. Never a quoted rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier_metadata: Option<ObservedPrice>,
    /// The supplier states the same material, finish, property class and grade as the line's own
    /// offer (or sells its exact part number), so it is a drop-in second source. Only these are
    /// shown as backups or may replace the line when re-scaling; others are different parts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interchangeable: bool,
}

/// The checked catalog member and, for an exact match, its maker’s cited material.
/// Keep its identity with the evidence so a changed or regrouped saved line cannot borrow it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CatalogMatch {
    pub manufacturer: Option<String>,
    pub mpn: Option<String>,
    pub catalog_path: String,
    pub vendor: String,
    pub sku: Option<String>,
    pub material: Option<String>,
}

/// One consolidated buyable COTS mechanical or electronic line item.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BuyItem {
    /// Importable model behind this line, including generated family members.
    pub catalog_path: Option<String>,
    /// Evidence for the catalog model, independent of quantity or local modifications.
    pub trust: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "whole", skip_serializing_if = "Option::is_none")]
    pub catalog_match: Option<CatalogMatch>,
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub category: BuyCategory,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mpn: Option<String>,
    /// Of a generic part, one that fits it by its maker's sheet: `Harwin M20-1060300 or equal`. Any other as good will do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub or_equal: Option<String>,
    pub vendor: String,
    #[serde(default)]
    pub has_vendor: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
    #[serde(deserialize_with = "positive_quantity")]
    pub quantity: usize,
    /// Number of packs to order when sold in packs (`ceil(quantity / pack_qty)`).
    #[serde(default, deserialize_with = "opt_positive_quantity", skip_serializing_if = "Option::is_none")]
    pub packs_to_order: Option<usize>,
    /// Minimum purchase quantity when sold each with a vendor MOQ (`min_qty > quantity`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_order_qty: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pack_qty: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<ObservedPrice>,
    /// Original position among the catalog offers, for record-order tie breaks after scaling.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub offer_index: usize,
    /// The chosen offer's published each-basis quantity breaks, lowest first (see
    /// [`AlternateSupplier::price_tiers`]). `price.unit_price` is the break at `quantity`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub price_tiers: Vec<PriceTier>,
    /// Currency and provenance of the tiers when none covers this quantity. Never a quoted rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier_metadata: Option<ObservedPrice>,
    /// `quantity * unit_price` (in `price.currency`) when unit price is observed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extended_cost: Option<f64>,
    /// Minimum purchase cost respecting pack size (`packs_to_order * pack_price` or `extended_cost`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_cost: Option<f64>,
    /// Direct vendor product URL when present in catalog metadata.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_url: Option<String>,
    /// Deterministic search/lookup URL when direct product URL is absent (never a guessed SKU).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lookup_url: Option<String>,
    /// Electronics package/footprint (e.g. `0603`, `sot23`, `LQFP-48`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub footprint: Option<String>,
    /// PCB reference designators (e.g. `["R1", "R2", "R3"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub designators: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit_mass_g: Option<f64>,
    #[serde(default, deserialize_with = "whole", skip_serializing_if = "Option::is_none")]
    pub mass_estimate: Option<MassEstimate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_mass_g: Option<f64>,
    /// Instance paths in the `.ink` assembly (truncated/capped or full list for traceability).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instance_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternate_suppliers: Vec<AlternateSupplier>,
    /// Where the catalog match came from (`catalog_scope`, `attr_spec`, `shape_node_match`, `source_ref`, `pcb_circuit_json`, `pcb_bom_csv`, `pcb_tsx`).
    #[serde(default)]
    pub source: String,
    /// Every source reference on this line was read in the file defining the body.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub source_ref_in_definition: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// What the design itself writes on this part that no field here carries, as `key: words`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub design_notes: Vec<String>,
    /// In-house shop prep for cut-to-length or lightly modified COTS stock (e.g. cut lengths, end tapping, drilling).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shop_prep: Option<String>,
    /// The lengths this line is cut to in one build, of stock that says no length or pack it is sold in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cuts_mm: Vec<f64>,
    /// All offers are unverified substitutions for a rated part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchase_hold: Option<String>,
    /// No seller has any more of it: who says so, and what to look for. Stock on hand is used first, and only what that
    /// leaves to order is held ([`BuyItem::hold_discontinued`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discontinued: Option<String>,
    /// Numbers it was sold by. Stock on hand may still be known by them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ended_numbers: Vec<String>,
    /// Before matching a Shop Profile. Absent in older reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock_requirement: Option<stock::StockRequirement>,
    /// The Shop Profile line that covers this item, when one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_bench: Option<BenchMatch>,
    /// A product photo or part render to show for this line: an `https://` URL or a `data:image/` URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    /// Fidelity or lifecycle status from `(attr status ...)` (e.g. `"concept"` for illustrative stand-ins).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// Why a BOM line is already on the user's bench: the profile and the body line that covers it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BenchMatch {
    pub bench_id: String,
    pub bench_name: String,
    /// `sku` | `mpn` | `fastener_kit` | `on_hand` (older BOMs named it `match_reason`).
    #[serde(default, alias = "match_reason")]
    pub match_kind: String,
    /// For partial coverage, the remainder priced at its own tiers, minimum and pack size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining: Option<Box<BuyItem>>,
}

/// A single purchase can combine parts matched in different ways.
pub fn uses_source_ref(source: &str) -> bool {
    source.split('+').any(|tag| tag == "source_ref")
}

impl BuyItem {
    /// A saved source reference cannot tell us whether it merely borrowed mass.
    /// A closed belt may also have been drawn from an explicit record.
    pub fn needs_catalog_match(&self) -> bool {
        matches!(self.family.as_deref(), Some("htd5-belt" | "htd5-pulley"))
            || self.catalog_path.is_some()
                && (uses_source_ref(&self.source)
                    || self.family.as_deref().is_some_and(|f| f.contains("belt")) && self.source.split('+').any(|tag| matches!(tag, "attr_spec" | "attr_sku")))
    }

    pub fn to_order(&self) -> Option<&Self> {
        match &self.on_bench {
            Some(m) => m.remaining.as_deref(),
            None => Some(self),
        }
    }

    /// A spool can serve several harnesses. A stretch's own stock length is never a cut instruction.
    pub fn wire_spool_prep(&self, harnesses: &[HarnessCutEntry]) -> Option<String> {
        let spool = self.shop_prep.as_deref().is_none_or(|p| p.starts_with("Cut ") && p.contains("from wire spool:"));
        let sku = self.sku.as_deref().filter(|s| !missing_identifier(s));
        let mut total_mm = 0.0;
        let mut cuts = 0;
        let mut stretch = false;
        for h in harnesses.iter().filter(|h| h.supplied_with.is_none()) {
            let same_sku = sku.zip(h.sku.as_deref()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b));
            let same_spool = same_sku && h.vendor.as_deref().is_none_or(|v| v.eq_ignore_ascii_case(&self.vendor));
            for c in &h.conductors {
                // Joined stretches keep their instance paths even if the first stretch supplies the SKU.
                let stated = h.source == "attr_cut_length_mm" && c.name.is_some();
                if !stated && c.incomplete.is_none() {
                    continue;
                }
                if !same_spool && !c.instance_paths.iter().any(|p| self.instance_paths.contains(p)) {
                    continue;
                }
                if let Some(why) = &c.incomplete {
                    return Some(format!("INCOMPLETE: {why}. Check the harness cut list before cutting."));
                }
                stretch |= stated;
            }
            if same_spool {
                total_mm += h.total_spool_length_mm;
                cuts += h.conductor_count * h.quantity;
            }
        }
        if stretch {
            return Some("Cut each whole wire as listed in the harness cut list.".into());
        }
        (spool && cuts > 0).then(|| format!("Cut {cuts} lead(s) from wire spool: {total_mm:.1} mm ({:.2} m / {:.1} ft) total", total_mm / 1000.0, total_mm / 304.8))
    }

    /// Takes back a generated instruction to cut this spool, or the cuts it was counted from. Whether it had one.
    fn hold_spool(&mut self, harnesses: &[HarnessCutEntry], why: &str) -> bool {
        let cut = self.shop_prep.is_some() && self.wire_spool_prep(harnesses).is_some();
        // (Two shops may give one number to different things.)
        let same = |h: &HarnessCutEntry| {
            h.sku.as_deref().zip(self.sku.as_deref()).is_some_and(|(a, b)| !missing_identifier(a) && a.eq_ignore_ascii_case(b))
                && h.vendor.as_deref().is_none_or(|v| v.eq_ignore_ascii_case(&self.vendor))
        };
        let drawn = |h: &HarnessCutEntry| h.conductors.iter().any(|c| c.instance_paths.iter().any(|p| self.instance_paths.contains(p)));
        if !cut && !harnesses.iter().any(|h| same(h) || drawn(h)) {
            return false;
        }
        self.shop_prep = Some(format!("Do not cut: {why}."));
        self.hold_for(format!("how much wire it takes is not known: {why}"));
        true
    }

    /// Holds it as `ink bom` holds a line it can name no shop for: its number is evidence, and nothing that could order it, or price
    /// how much of it, is left.
    fn hold_for(&mut self, why: String) {
        self.purchase_hold.get_or_insert(why.clone());
        (self.vendor, self.has_vendor) = ("Unmatched Vendor".into(), false);
        (self.purchase_url, self.lookup_url, self.offer_index) = (None, None, 0);
        (self.price, self.tier_metadata, self.extended_cost, self.order_cost, self.packs_to_order) = (None, None, None, None, None);
        self.price_tiers.clear();
        self.alternate_suppliers.clear();
        if let Some(net) = self.on_bench.as_mut().and_then(|m| m.remaining.as_deref_mut()) {
            net.hold_for(why);
        }
    }

    /// Whether this is a finished cable whose length was picked by the wire it is, as [`WHOLE_CABLE`] in its note says.
    fn is_by_the_run(&self) -> bool {
        self.notes.as_deref().is_some_and(|n| n.contains(WHOLE_CABLE))
    }

    /// Recheck generated spool instructions and stock cuts from saved bills without turning other prep into a spool cut.
    pub fn updated_spool_prep(&self, harnesses: &[HarnessCutEntry]) -> Option<String> {
        self.shop_prep.as_ref()?;
        self.wire_spool_prep(harnesses)
    }

    /// The part says who makes it, or one that fits, and under what number: enough to order it anywhere.
    pub fn states_maker_number(&self) -> bool {
        states_maker_number(self.manufacturer.as_deref(), self.mpn.as_deref(), self.or_equal.as_deref())
    }

    /// What an order quantity of this line is, where the number alone would mislead: `2 cuts: 2100 + 400 mm, 2.5 m in all; check
    /// how the shop sells it`, or `4 pieces; check the pack size`.
    pub fn order_note(&self) -> Option<String> {
        if self.effective_pack_qty().is_some() {
            return None;
        }
        if !self.cuts_mm.is_empty() {
            let (builds, over) = (self.quantity / self.cuts_mm.len(), self.quantity % self.cuts_mm.len());
            let list = self.cuts_mm.iter().map(|mm| mm.to_string()).collect::<Vec<_>>().join(" + ");
            // (Some of one build's cuts may be on the bench, and which is not said.)
            let (list, all) = match (builds, over) {
                (1, 0) => (list, Some(1)),
                (n, 0) => (format!("{n} × ({list})"), Some(n)),
                _ => (format!("of {list}"), None),
            };
            let all = all.map_or(String::new(), |n| format!(", {} m in all", (self.cuts_mm.iter().sum::<f64>() * n as f64).round() / 1000.0));
            return Some(format!("{} cut{}: {list} mm{all}; check how the shop sells it", self.quantity, if self.quantity == 1 { "" } else { "s" }));
        }
        let by_pack = match &self.price {
            Some(p) => p.basis == PriceBasis::Pack,
            None => self.category == BuyCategory::Fastener,
        };
        by_pack.then(|| format!("{} piece{}; check the pack size", self.quantity, if self.quantity == 1 { "" } else { "s" }))
    }

    /// Nothing on the line says what to order: no shop's number, no maker's, and none that fits.
    pub fn unnumbered(&self) -> bool {
        self.sku.is_none() && self.mpn.is_none() && self.or_equal.is_none()
    }

    pub fn stocked_qty(&self) -> usize {
        self.quantity.saturating_sub(self.to_order().map_or(0, |i| i.quantity))
    }

    /// A saved line can retain the cost of a different number of packs, even when its count is right.
    /// Use the same price for the order and for both sides of the bench savings calculation.
    pub fn reconciled_order_cost(&self) -> Option<f64> {
        if self.pack_size_problem().is_some() {
            return None;
        }
        let cost = if self.effective_pack_qty().is_some() {
            match self.price.as_ref().filter(|p| p.basis == PriceBasis::Pack).and_then(|p| p.pack_price) {
                Some(rate) if rate >= 0.0 => round_money(rate * self.order_quantity() as f64),
                Some(_) => return None,
                _ if self.packs_to_order != Some(self.order_quantity()) => return None,
                _ => self.order_cost?,
            }
        } else {
            self.order_cost?
        };
        (cost >= 0.0 && round_money(cost).is_finite()).then_some(cost)
    }

    pub fn usd_order_cost(&self) -> Option<f64> {
        self.price.as_ref().filter(|p| p.currency.eq_ignore_ascii_case("USD"))?;
        self.reconciled_order_cost()
    }

    /// Pack size (`> 1`) stated on this line or its observed price.
    pub fn effective_pack_qty(&self) -> Option<usize> {
        self.pack_qty.filter(|&n| n > 1).or_else(|| self.price.as_ref().and_then(|p| p.pack_qty).filter(|&n| n > 1))
    }

    /// The two pack sizes, where the line and its price name different ones: how many packs to order is then not known.
    pub fn two_pack_sizes(&self) -> Option<(usize, usize)> {
        self.pack_qty.zip(self.price.as_ref()?.pack_qty).filter(|(line, price)| line != price)
    }

    /// A price per pack alone cannot turn the design's piece count into an order.
    pub fn pack_size_problem(&self) -> Option<String> {
        if let Some((a, b)) = self.two_pack_sizes() {
            return Some(format!("it is said to come in packs of {a} and of {b}: say which"));
        }
        // One figure is of lengths and the other of pieces.
        if let Some(n) = self.effective_pack_qty().filter(|_| !self.cuts_mm.is_empty()) {
            return Some(format!("it is said to be {} cut to length and to come in packs of {n}: say which", self.cuts_mm.len()));
        }
        let price = self.price.as_ref()?;
        (price.basis == PriceBasis::Pack && self.pack_qty.or(price.pack_qty).unwrap_or(0) == 0).then(|| "priced per pack without a pack size: confirm the pieces per pack".into())
    }

    /// Holds what stock on hand leaves to order of a part that is discontinued. A line that stock covers is as it was.
    pub fn hold_discontinued(&mut self) {
        if let Some(why) = self.discontinued.clone().filter(|_| self.to_order().is_some()) {
            if let Some(net) = self.on_bench.as_mut().and_then(|m| m.remaining.as_deref_mut()) {
                net.purchase_hold = both_reasons(net.purchase_hold.take(), Some(why.clone()));
            }
            self.purchase_hold = both_reasons(self.purchase_hold.take(), Some(why));
        }
    }

    /// Every reason not to order this line. A line with one gives no batch saving and changes no seller.
    pub fn order_hold(&self) -> Option<String> {
        both_reasons(self.purchase_hold.clone(), self.pack_size_problem())
    }

    /// Stock on hand splits a line in two, the whole and what is left to buy. What is in question of either is of both, or a new
    /// quantity, which makes the one from the other, would lose it.
    pub fn share_questions(&mut self) {
        let mut bench = self.on_bench.take();
        if let Some(net) = bench.as_mut().and_then(|b| b.remaining.as_deref_mut()) {
            let mut hold = both_reasons(self.purchase_hold.take(), net.purchase_hold.take());
            match (self.pack_size_problem(), net.pack_size_problem()) {
                (Some(_), None) => net.take_pack_terms(self),
                (None, Some(_)) => self.take_pack_terms(net),
                (Some(whole), Some(left)) if whole != left => hold = both_reasons(hold, both_reasons(Some(whole), Some(left))),
                _ => {}
            }
            (self.purchase_hold, net.purchase_hold) = (hold.clone(), hold);
            for note in &net.design_notes {
                if !self.design_notes.contains(note) {
                    self.design_notes.push(note.clone());
                }
            }
            net.design_notes.clone_from(&self.design_notes);
        }
        self.on_bench = bench;
    }

    fn take_pack_terms(&mut self, from: &Self) {
        self.pack_qty = from.pack_qty;
        self.price.clone_from(&from.price);
        self.cuts_mm.clone_from(&from.cuts_mm);
        (self.packs_to_order, self.extended_cost, self.order_cost) = (None, None, None);
    }

    /// A line of cuts, of which nothing says in what lengths the shop sells it: no count of it goes in a cart.
    pub fn is_cuts(&self) -> bool {
        !self.cuts_mm.is_empty() && self.effective_pack_qty().is_none()
    }

    /// Effective vendor order quantity (number of packs when sold in packs, else `max(quantity, moq)`).
    pub fn order_quantity(&self) -> usize {
        // (A saved bill may say too few packs for the pieces it lists.)
        let pieces = self.quantity.max(self.min_order_qty.unwrap_or(1));
        let needed = self.effective_pack_qty().map(|size| pieces.div_ceil(size).max(1));
        if let Some(packs) = self.packs_to_order.max(needed) {
            return packs.max(1);
        }
        pieces.max(1)
    }

    pub fn best_url(&self) -> Option<(&str, bool)> {
        [(self.purchase_url.as_deref(), true), (self.lookup_url.as_deref(), false)].into_iter().find_map(|(url, direct)| url.filter(|u| !u.trim().is_empty()).map(|u| (u, direct)))
    }

    pub fn price_note(&self) -> Option<&str> {
        self.price.as_ref()?.note.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }
}

impl BomReport {
    /// Effective build unit multiplier (always `>= 1`).
    pub fn effective_batch_units(&self) -> usize {
        self.batch_units.max(1)
    }

    /// The solder joints, in words.
    pub fn solder_note(&self) -> Option<String> {
        (self.solder_joints > 0).then(|| format!("{} solder joint{}", self.solder_joints, if self.solder_joints == 1 { "" } else { "s" }))
    }

    pub fn savings_usd(&self) -> Option<f64> {
        let stocked = self.buy_by_vendor.iter().flat_map(|g| &g.items).filter(|i| i.on_bench.is_some());
        let savings = stocked
            .map(|item| {
                let net = match item.to_order() {
                    Some(net) => net.usd_order_cost()?,
                    None => 0.0,
                };
                Some(item.usd_order_cost()? - net)
            })
            .sum::<Option<f64>>()?;
        Some((savings * 100.).round() / 100.)
    }
}

/// Custom 3D-printed part line item.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PrintPart {
    /// Explicit technology only. A material or file name does not approve a process.
    #[serde(default)]
    pub technology: Option<String>,
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(deserialize_with = "positive_quantity")]
    pub quantity: usize,
    #[serde(default)]
    pub material: String,
    #[serde(default)]
    pub material_inferred: bool,
    /// What the design writes on this part that no field here carries, as `key: words`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub design_notes: Vec<String>,
    /// Bounding box dimensions `[x, y, z]` in mm (sorted or axis-aligned local envelope).
    #[serde(default)]
    pub envelope_mm: [f64; 3],
    /// Estimated solid volume per part in cm³ (when integrated).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub solid_volume_cm3: Option<f64>,
    /// Estimated filament mass per part in grams (walls + infill model).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub est_filament_mass_g: Option<f64>,
    /// Total estimated filament mass for `quantity` parts in grams.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_filament_mass_g: Option<f64>,
    /// Estimated print time per part in minutes on a Prusa MINI, see [`print_time`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub est_print_time_min: Option<f64>,
    /// Total estimated print time for `quantity` parts in minutes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_print_time_min: Option<f64>,
    #[serde(default)]
    pub estimation_assumptions: String,
    #[serde(default)]
    pub classification_reason: String,
    /// The line (its `id`) this one is the mirror image of: these instances are placed through a
    /// mirror, so they are that part's other hand, a different part to make unless it has a mirror
    /// plane of its own. Its `id` is `mirror:<body>`: no body of the model is this shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror_image_of: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instance_paths: Vec<String>,
    /// A product photo or part render to show for this line: an `https://` URL or a `data:image/` URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    /// Fidelity or lifecycle status from `(attr status ...)` (e.g. `"concept"` for illustrative stand-ins).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// Fabrication subtype for custom machined / cut parts. A line that does not name one reads as a mill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FabProcess {
    #[default]
    CncMill,
    CncTurn,
    LaserCut,
    SheetMetal,
}

impl MachinedPart {
    /// What a reader must know about a line whose process the model does not name.
    pub const ASSUMED_PROCESS_NOTE: &str = "process assumed. Confirm it with (attr process \"...\"), or tag a bought part with (attr supplier \"...\") and (attr sku \"...\")";

    /// The process label, marked when it is an assumption.
    pub fn process_label(&self) -> String {
        if self.process_inferred { format!("{} (assumed)", self.process.label()) } else { self.process.label().to_owned() }
    }

    /// The Ink target for this part. A generated body may only have an instance path.
    pub fn body_target_name(&self) -> Option<&str> {
        custom_target(&self.id, &self.instance_paths)
    }

    /// A flat cut profile (no bends): sheet or laser process, not marked formed, and either thin
    /// and wide (`t <= 12.7 mm`, `width / t >= 3`) or explicitly laser-cut.
    pub fn is_flat_sheet_part(&self) -> bool {
        if !self.process.is_sheet_or_laser() || self.unresolved_fold || self.bend_count.is_some_and(|b| b > 0) || self.stock_form.to_ascii_lowercase().contains("formed") {
            return false;
        }
        flat_sheet_thickness_mm(self.envelope_mm).is_some() || (self.process == FabProcess::LaserCut && self.envelope_mm.iter().all(|d| d.is_finite() && *d > 0.0))
    }

    /// A formed sheet-metal part whose gauge and bend count `ink bom` measured (`sheet-folded`), so
    /// a sheet shop can be held to exactly those bends.
    fn is_bent_sheet_part(&self) -> bool {
        self.process == FabProcess::SheetMetal && self.bend_count.is_some_and(|b| b > 0) && self.effective_sheet_thickness_mm().is_some()
    }

    /// The through-cut axis in the coordinates `ink slice` uses for this target.
    pub fn dxf_axis(&self) -> Option<&str> {
        let target = self.body_target_name()?;
        let local = self.cutting_axis.as_deref()?;
        let axis = if target.contains('/') { self.placed_cutting_axis.as_deref()? } else { local };
        (matches!(axis, "x" | "y" | "z") && self.is_flat_sheet_part()).then_some(axis)
    }

    /// A 1:1 profile when the slice is proven, otherwise a verified solid for a flat
    /// or measured bent sheet.
    pub fn sheet_cart_format(&self) -> Option<&'static str> {
        if self.dxf_axis().is_some() {
            Some("dxf")
        } else if self.is_flat_sheet_part() || self.is_bent_sheet_part() {
            Some("step")
        } else {
            None
        }
    }

    /// The sheet thickness to quote this part at: the declared gauge, else (for a flat cut part)
    /// the envelope's thin axis.
    pub fn quote_sheet_thickness_mm(&self) -> Option<f64> {
        self.effective_sheet_thickness_mm().or_else(|| if self.is_flat_sheet_part() { self.envelope_mm.into_iter().min_by(f64::total_cmp) } else { None })
    }

    /// The sheet gauge thickness in mm: explicit `sheet_thickness_mm` from `(sheet-folded ...)`
    /// or declared formed sheet stock first, else a declared flat stock thickness.
    pub fn effective_sheet_thickness_mm(&self) -> Option<f64> {
        self.sheet_thickness_mm.filter(|v| v.is_finite() && *v > 0.0).or_else(|| self.declared_sheet_thickness_mm())
    }

    /// The sheet thickness `ink bom` declared as stock (`raw_stock_mm`'s thinnest axis), when it
    /// did; otherwise `None`, so the exact measured envelope decides.
    pub fn declared_sheet_thickness_mm(&self) -> Option<f64> {
        if !self.stock_form.contains("declared stock") {
            return None;
        }
        self.raw_stock_mm.iter().copied().filter(|v| v.is_finite() && *v > 0.0).min_by(f64::total_cmp)
    }
}

impl FabProcess {
    pub fn label(self) -> &'static str {
        match self {
            Self::CncMill => "CNC Mill",
            Self::CncTurn => "CNC Turn",
            Self::LaserCut => "Laser / Waterjet Cut",
            Self::SheetMetal => "Sheet Metal",
        }
    }

    pub fn assumption_note(self) -> String {
        format!("{} was assumed. Confirm the process in the model before ordering, or specify the supplier and SKU for a bought part.", self.label())
    }

    pub fn is_sheet_or_laser(self) -> bool {
        matches!(self, Self::LaserCut | Self::SheetMetal)
    }
}

/// Custom CNC machined, turned, laser-cut, or sheet-metal part line item.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MachinedPart {
    /// Local axis of a proven constant through-profile, if established.
    #[serde(default)]
    pub cutting_axis: Option<String>,
    /// For a generated body, the same axis at `instance_paths[0]` if axis-aligned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placed_cutting_axis: Option<String>,
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub process: FabProcess,
    /// True when the model leaves the fabrication process unspecified or only says CNC. `process`, and the raw stock sized for it, are
    /// then assumed from the material, density, name, or shape. `fixes` says how to settle it.
    #[serde(default)]
    pub process_inferred: bool,
    #[serde(deserialize_with = "positive_quantity")]
    pub quantity: usize,
    #[serde(default)]
    pub material: String,
    /// Stock class resolved by the extracting design. Older reports have no such evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_class: Option<String>,
    #[serde(default)]
    pub material_inferred: bool,
    /// The designer's stock requirements, which can differ from the material used for density.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_note: Option<String>,
    /// What else the design writes on this part that no field here carries, as `key: words`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub design_notes: Vec<String>,
    /// Finished dimensions in local axes, in mm to the nearest micron. If a size is
    /// only an upper bound it rounds up and `classification_reason` gives its slack.
    /// An unproven extent is explicitly flagged as limited to the search window.
    #[serde(default)]
    pub envelope_mm: [f64; 3],
    /// Recommended raw stock bounding envelope `[x, y, z]` in mm (with machining/kerf allowance).
    #[serde(default)]
    pub raw_stock_mm: [f64; 3],
    #[serde(default)]
    pub stock_form: String,
    /// Estimated solid volume per part in cm³ (when integrated).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub solid_volume_cm3: Option<f64>,
    /// Finished part mass per unit in grams.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit_mass_g: Option<f64>,
    #[serde(default, deserialize_with = "whole", skip_serializing_if = "Option::is_none")]
    pub mass_estimate: Option<MassEstimate>,
    /// Total finished mass for `quantity` parts in grams.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_mass_g: Option<f64>,
    /// Estimated raw stock mass per unit in grams.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_stock_mass_g: Option<f64>,
    /// Sheet gauge thickness in mm (for native `(sheet-folded ...)` or declared formed sheet parts).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet_thickness_mm: Option<f64>,
    /// Flat-pattern blank dimensions in mm before margin. Bounds round up and are
    /// named in `classification_reason`. Absent when the full extent could not be proved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flat_blank_mm: Option<[f64; 2]>,
    /// Number of bends derived from a native `(sheet-folded ...)` definition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bend_count: Option<usize>,
    /// Of each of those bends, how far it turns in degrees and its inside radius in mm.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bends: Vec<[f64; 2]>,
    /// A native fold was found but the bend count could not be measured.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unresolved_fold: bool,
    #[serde(default)]
    pub classification_reason: String,
    /// When `process_inferred`: how to confirm the process or say the part is bought instead.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixes: Vec<UnclassifiedFix>,
    /// The line (its `id`) this one is the mirror image of: these instances are placed through a
    /// mirror, so they are that part's other hand, a different part to make unless it has a mirror
    /// plane of its own. Its `id` is `mirror:<body>`: no body of the model is this shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror_image_of: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instance_paths: Vec<String>,
    /// A product photo or part render to show for this line: an `https://` URL or a `data:image/` URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    /// Fidelity or lifecycle status from `(attr status ...)` (e.g. `"concept"` for illustrative stand-ins).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// Custom PCB fabrication order line item (board fab separate from SMT/THT BOM components).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PcbFabItem {
    /// Literal JSX only. Build the board before relying on its dimensions or quantities.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub provisional: bool,
    pub name: String,
    #[serde(default)]
    pub source_file: String,
    #[serde(deserialize_with = "positive_quantity")]
    pub quantity: usize,
    #[serde(default)]
    pub width_mm: f64,
    #[serde(default)]
    pub height_mm: f64,
    #[serde(default)]
    pub thickness_mm: f64,
    #[serde(default)]
    pub layers: u32,
    #[serde(default)]
    pub component_count: usize,
    #[serde(default)]
    pub unique_components: usize,
    #[serde(default)]
    pub suggested_fab: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_trace_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_space_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_drill_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copper_oz: Option<f64>,
    /// Inner-layer copper the design declares, on a board with inner layers (`copper_oz` is the outer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inner_copper_oz: Option<f64>,

    #[serde(default)]
    pub fab_url: String,
    /// A product photo or part render to show for this line: an `https://` URL or a `data:image/` URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
}

impl PcbFabItem {
    /// `24 components (12 unique), bought separately`: the board is made and priced bare.
    pub fn components_text(&self) -> String {
        let separately = if self.component_count > 0 { ", bought separately" } else { "" };
        format!("{} components ({} unique){separately}", self.component_count, self.unique_components)
    }
}

/// Custom part that lacks enough material/process metadata to classify cleanly.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UnclassifiedPart {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(deserialize_with = "positive_quantity")]
    pub quantity: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    /// The complete material specification, including details a short material label omits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_note: Option<String>,
    /// Stated length per piece, independent of the routed shape's envelope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_length_mm: Option<f64>,
    #[serde(default)]
    pub envelope_mm: [f64; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub solid_volume_cm3: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit_mass_g: Option<f64>,
    #[serde(default, deserialize_with = "whole", skip_serializing_if = "Option::is_none")]
    pub mass_estimate: Option<MassEstimate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_mass_g: Option<f64>,
    #[serde(default)]
    pub reason: String,
    /// The line (its `id`) this one is the mirror image of: these instances are placed through a
    /// mirror, so they are that part's other hand, a different part to make unless it has a mirror
    /// plane of its own. Its `id` is `mirror:<body>`: no body of the model is this shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror_image_of: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instance_paths: Vec<String>,
    /// A product photo or part render to show for this line: an `https://` URL or a `data:image/` URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    /// Fidelity or lifecycle status from `(attr status ...)` (e.g. `"concept"` for illustrative stand-ins).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// Concrete ways to make this part orderable, most likely first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixes: Vec<UnclassifiedFix>,
}

/// One concrete way to make an unclassified part orderable (or to settle a machined part's assumed
/// process): exactly what to add, and what the part becomes once it is there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UnclassifiedFix {
    /// `pcb_fab` (link the board's circuit), `buy` (a vendor line), `make` (a fabricated part), or
    /// `exclude` (not ordered on its own).
    pub route: String,
    /// Exactly what to add: Ink attributes for the body or instance (`<…>` marks a value to fill
    /// in), or a file to place.
    #[serde(default)]
    pub add: Vec<String>,
    /// What `ink bom` / `ink buy` do with the part once it is added.
    #[serde(default)]
    pub effect: String,
}

/// Honest roll-up metrics and completeness gaps (zero invented numbers).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BomSummary {
    pub cots_line_items: usize,
    pub cots_total_qty: usize,
    pub cots_with_vendor_and_sku: usize,
    pub cots_missing_vendor_or_sku: usize,
    /// What has no number to order it by, each with how many: `13 × cable tie, 2.5 mm, nylon`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cannot_be_ordered: Vec<String>,
    pub cots_with_observed_price: usize,
    pub cots_missing_price: usize,
    /// Sum of extended unit costs across priced USD COTS lines (partial if `cots_missing_price > 0`).
    pub known_cots_unit_cost_usd: f64,
    /// Sum of minimum order costs (respecting pack minimums) across priced USD COTS lines.
    pub known_cots_order_cost_usd: f64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub known_cots_non_usd: BTreeMap<String, f64>,
    pub vendor_count: usize,

    pub print_3d_line_items: usize,
    pub print_3d_total_qty: usize,
    /// Mass totals and print time are `null` whenever any line's value is unknown (e.g. under
    /// `--skip-volume`), never a partial sum passed off as the total; `0.0` only when it truly is.
    pub total_print_filament_g: Option<f64>,
    pub total_print_time_min: Option<f64>,

    pub cnc_laser_line_items: usize,
    pub cnc_laser_total_qty: usize,
    pub total_machined_mass_g: Option<f64>,
    /// Integration range when the complete total includes geometry estimates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_machined_mass_range_g: Option<[f64; 2]>,
    pub total_raw_stock_mass_g: Option<f64>,
    /// CNC / laser lines whose process the model does not name (`process_inferred`): their process
    /// and raw stock are an assumption to confirm before ordering.
    #[serde(default)]
    pub cnc_laser_assumed_process_line_items: usize,

    pub pcb_fab_count: usize,
    pub unclassified_line_items: usize,
    pub unclassified_total_qty: usize,
    pub missing_mass_line_items: usize,
    /// Roll-up across all extracted wire & ribbon harnesses (omitted when none are present).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_summary: Option<HarnessCutSummary>,
    /// Cost & completeness breakdown by procurement/fabrication category (`Hardware`, `Motion`,
    /// `Electronics`, `Fabrication`, `Wiring`, `Other`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub category_breakdown: Vec<CategoryCostRow>,
    /// Batch build scaling comparison (`units > 1`): 1-unit linear projection vs exact N-unit
    /// batch cost respecting pack sharing, MOQ amortization, quantity breaks, and bar-stock nesting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_scaling: Option<BatchScalingSummary>,
    /// Transparent offline custom-fabrication cost & mass planning estimate (`estimated: true`),
    /// strictly separate from verified COTS totals and live vendor quotes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_fab_estimate: Option<CustomFabEstimate>,
    /// Actionable sourcing readiness checklist (Ready to buy, Needs Live Custom-Fab Quote,
    /// Unmatched / Needs Substitution), mass coverage %, and verified vs estimated cost breakdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sourcing_readiness: Option<SourcingReadiness>,
}

/// Non-USD batch scaling comparison for one ISO currency code (e.g. `"EUR"`, `"GBP"`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CurrencyBatchSavings {
    pub single_unit_order_cost: f64,
    pub linear_order_cost: f64,
    pub batch_order_cost: f64,
    pub per_unit_order_cost: f64,
    pub total_savings: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub savings_pct: Option<f64>,
}

/// Batch build scaling summary comparing 1-unit ordering vs an N-unit batch (`--units N`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BatchScalingSummary {
    /// Number of complete assembly builds (`N >= 2`).
    pub units: usize,
    /// Known USD COTS order cost for 1 unit (before batch scaling).
    pub single_unit_cots_order_cost_usd: f64,
    /// Naive linear projection (`N * single_unit_cots_order_cost_usd`).
    pub linear_cots_order_cost_usd: f64,
    /// Actual N-unit batch known USD COTS order cost.
    pub batch_cots_order_cost_usd: f64,
    /// Amortized known USD COTS order cost per assembly build (`batch / N`).
    pub per_unit_cots_order_cost_usd: f64,
    /// Exact known USD COTS savings (`linear - batch`) from pack sharing, tiers, MOQ, and bar nesting.
    pub total_cots_savings_usd: f64,
    /// Percentage reduction vs naive linear ordering (`0.0..=100.0`, rounded to 0.1%).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cots_savings_pct: Option<f64>,
    /// USD savings attributable to sharing fixed pack quantities and MOQs across N units.
    #[serde(default)]
    pub pack_and_moq_savings_usd: f64,
    /// USD savings attributable to reaching higher quantity-break pricing tiers.
    #[serde(default)]
    pub price_break_savings_usd: f64,
    /// USD savings attributable to batch cut-to-length stock bar / chain nesting.
    #[serde(default)]
    pub stock_nesting_savings_usd: f64,
    /// Whole packs avoided compared to ordering N separate 1-unit builds.
    #[serde(default)]
    pub packs_saved: usize,
    /// Whole linear stock bars / chain boxes avoided by batch nesting cuts across N units.
    #[serde(default)]
    pub bars_saved: usize,
    /// Lines that had a published price at `N = 1` but exceeded their published quantity-break
    /// ceiling at `N = units` (excluded from apples-to-apples batch totals rather than guessed).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub excluded_tier_overflow_lines: usize,
    /// Names of lines excluded from apples-to-apples batch comparison due to tier ceiling overflow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded_tier_overflow_names: Vec<String>,
    /// Exact batch order quantities for each line in `excluded_tier_overflow_names`,
    /// so readiness checklists display the part's real order quantity rather than `units`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub excluded_tier_overflow_quantities: BTreeMap<String, usize>,
    /// Per-currency batch scaling comparison for non-USD lines (kept separate from USD).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub non_usd: BTreeMap<String, CurrencyBatchSavings>,
    /// Lines whose only price at `N = units` is in a different currency than at `N = 1` (e.g. a USD
    /// tier ceiling leaves only a EUR offer): priced, but not comparable without an exchange rate.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded_currency_change_names: Vec<String>,
}

impl BatchScalingSummary {
    /// Plain-text warning naming lines left out of the batch comparison because their price
    /// changed currency between 1 and `units` builds.
    pub fn currency_change_warning(&self) -> Option<String> {
        (!self.excluded_currency_change_names.is_empty()).then(|| {
            format!(
                "{} line(s) priced at 1 unit are priced only in a different currency at {} units and are excluded from apples-to-apples batch totals: {}.",
                self.excluded_currency_change_names.len(),
                self.units,
                self.excluded_currency_change_names.join(", ")
            )
        })
    }

    /// Compute percentage savings safely (`None` when `linear <= 0.0`).
    pub fn compute_pct(linear: f64, savings: f64) -> Option<f64> {
        (linear > 0.0).then(|| {
            let pct = ((savings / linear) * 1000.0).round() / 10.0;
            if pct == 0.0 { 0.0 } else { pct }
        })
    }
}

pub fn default_one() -> usize {
    1
}

/// Kind of routed electrical harness entry in [`BomReport::harness_cut_list`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HarnessKind {
    #[default]
    WireBundle,
    RibbonCable,
    Wire,
}

impl HarnessKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::WireBundle => "Wire bundle",
            Self::RibbonCable => "Ribbon cable",
            Self::Wire => "Wire",
        }
    }
}

/// A stretch of a wire drawn in several, on parts that move apart: which of how many, where that is said.
#[derive(Clone, Debug, PartialEq)]
pub struct Stretch {
    pub of: String,
    pub which: Option<[usize; 2]>,
    /// The wiring that wire is of, where another may have one of its name.
    pub within: Option<String>,
    /// As it was laid: rounded once, when the wire is whole.
    pub length_mm: f64,
}

/// One conductor (or flat ribbon strip) cut length inside a [`HarnessCutEntry`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HarnessConductor {
    /// 1-based conductor index within the bundle/ribbon.
    pub index: usize,
    /// What the model calls it (a wiring's `(wire NAME ...)`, `settle-wires`' `(called NAME)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The terminals it runs between (a wiring's pins, `(terminal NAME FRAME LEAD)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// What of its length is not drawn as wire (`(also MM WHERE)`): "412.0 mm through the x chain".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub also: Option<String>,
    /// The wire this is a stretch of, till the stretches are added up.
    #[serde(skip)]
    pub stretch_of: Option<Stretch>,
    /// Why this is no whole wire: it is a stretch of one whose others are not all here, or are not cut from the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incomplete: Option<String>,
    /// Exact routed centreline cut length in mm (rounded to microns), with what `also` says.
    pub cut_length_mm: f64,
    /// Jacket color (e.g. `"#EF2521"`) if declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Placed instance path(s) referencing this conductor in the assembly.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instance_paths: Vec<String>,
}

/// A partial stretch contributes its known length to the totals, even though it cannot be cut.
pub fn incomplete_cut_note(harnesses: &[HarnessCutEntry]) -> Option<String> {
    harnesses
        .iter()
        .any(|h| h.conductors.iter().any(|c| c.incomplete.is_some()))
        .then(|| "Spool and reel totals include partial lengths. Do not cut wires marked INCOMPLETE.".into())
}

/// A maker and its number, both said, or those of one that fits: what any shop that has the part finds it by.
pub fn states_maker_number(manufacturer: Option<&str>, mpn: Option<&str>, or_equal: Option<&str>) -> bool {
    // (`TBD OR EQUAL` names none: a maker and a number are two words at the least, and neither stands for a missing one.)
    let named = |one: &str| {
        let one = one.trim().to_ascii_lowercase();
        let one = one.strip_suffix("or equal").unwrap_or(&one);
        !missing_identifier(one) && one.split_whitespace().count() > 1 && !one.split_whitespace().any(missing_identifier)
    };
    or_equal.is_some_and(named) || [manufacturer, mpn].iter().all(|said| said.is_some_and(|s| !missing_identifier(s)))
}

/// Is the first way to settle a part to say that it is solder?
pub fn may_be_solder(fixes: &[UnclassifiedFix]) -> bool {
    fixes.first().is_some_and(|f| f.route == "solder")
}

/// The parts that may be solder joints, by their first fix: all of them, said once. `parts` are the name and number of each.
pub fn solder_gap_note<'a>(parts: impl Iterator<Item = (&'a str, usize, &'a [UnclassifiedFix])>) -> Option<String> {
    let joints: Vec<_> = parts.filter(|(_, _, fixes)| may_be_solder(fixes)).collect();
    let many: usize = joints.iter().map(|(_, n, _)| n).sum();
    let names = joints.iter().map(|(name, ..)| *name).collect::<Vec<_>>().join(", ");
    (many > 0).then(|| {
        format!(
            "{many} solder joint{}, by the name ({names}): say {} in {}",
            if many == 1 { "" } else { "s" },
            joints[0].2[0].add.join(" "),
            if joints.len() == 1 { "that body" } else { "each of those bodies" }
        )
    })
}

/// Said of the masses of [`BomReport::mass_doubts`], if there are any.
pub fn mass_doubt_note(doubts: &[String]) -> Option<String> {
    (!doubts.is_empty()).then(|| format!("Masses in doubt: {}", doubts.join("; ")))
}

/// One consolidated wire bundle, ribbon cable, or discrete cut-to-length wire in the Harness Cut List.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HarnessCutEntry {
    /// Binding or body name (e.g. `"loom-a"`, `"flex"`, `"motor-loom"`).
    pub name: String,
    pub kind: HarnessKind,
    /// Number of harness runs instantiated in the assembly (typically 1).
    #[serde(default = "default_one", deserialize_with = "positive_quantity")]
    pub quantity: usize,
    /// Number of conductors per harness run (e.g. 4 for a 4-wire stepper loom, 1 for an unmarked flat ribbon).
    pub conductor_count: usize,
    /// Declared wire gauge (e.g. `"22 AWG"`, `"28 AWG"`) when stated via attribute or description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gauge: Option<String>,
    /// Wire jacket outer diameter in mm (`2 * radius` from `wire-bundle`), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jacket_diameter_mm: Option<f64>,
    /// Ribbon width in mm (from `ribbon-cable` or attribute), when applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_mm: Option<f64>,
    /// Ribbon thickness in mm (from `ribbon-cable` or attribute), when applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness_mm: Option<f64>,
    /// Insulation / wire standard every conductor is cut from (e.g. `"UL1007"`), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insulation: Option<String>,
    /// Jacket colour shared by every conductor (one stock spool), when they share one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Per-conductor exact cut lengths (one per conductor in pin order).
    #[serde(default)]
    pub conductors: Vec<HarnessConductor>,
    /// Minimum conductor cut length in mm across this harness.
    pub min_cut_length_mm: f64,
    /// Maximum conductor cut length in mm across this harness.
    pub max_cut_length_mm: f64,
    /// Total spool length in mm (`quantity * sum(conductors.cut_length_mm)`); 0 of supplied leads.
    pub total_spool_length_mm: f64,
    /// Provenance of the lengths (`"wire_bundle"`, `"ribbon_cable"`, or `"attr_cut_length_mm"`).
    #[serde(default)]
    pub source: String,
    /// Matched supplier/SKU/MPN if declared on the placed wire/ribbon body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mpn: Option<String>,
    /// Of wire that names no maker, one of its kind, gauge and colour: `Multicomp Pro PP002499 or equal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub or_equal: Option<String>,
    /// These are the leads a bought part comes with, and which: cut to length, and never bought or counted as spool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplied_with: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

impl HarnessCutEntry {
    /// What a cut list calls it, with the number it is bought by or the part it comes with.
    pub fn label(&self) -> String {
        match (&self.supplied_with, &self.vendor, &self.sku) {
            (Some(part), ..) => format!("{} (comes with {part})", self.name),
            (None, Some(vendor), Some(sku)) => format!("{} ({vendor} {sku})", self.name),
            _ => self.name.clone(),
        }
    }

    /// How much spool it takes, mm: none, of what comes with a part.
    pub fn spool_mm(&self) -> Option<f64> {
        self.supplied_with.is_none().then_some(self.total_spool_length_mm)
    }
}

/// Consolidated reel / spool length requirement grouped by conductor spec & vendor/SKU.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WireReelRollup {
    pub kind: HarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gauge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insulation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mpn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub or_equal: Option<String>,
    /// Nothing says whose wire this is: [`NO_MAKER`], once for each kind of wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<String>,
    pub harness_count: usize,
    pub total_conductors: usize,
    pub total_length_mm: f64,
    pub total_length_m: f64,
    pub total_length_ft: f64,
}

/// What the bill says of a kind of thing that has to be bought and names no maker's or supplier's number.
pub const NO_MAKER: &str = "no maker given";

impl WireReelRollup {
    /// What it is: its gauge or stock, what it is jacketed in, and its colour.
    pub fn spec(&self) -> String {
        let of = self.gauge.as_deref().unwrap_or(self.kind.label());
        [Some(of), self.insulation.as_deref(), self.color.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ")
    }

    /// What to order it as: a supplier's number, a maker's, or both.
    pub fn order_as(&self) -> String {
        let of = |who: &Option<String>, number: &Option<String>| number.as_ref().map(|n| [who.as_deref(), Some(n)].into_iter().flatten().collect::<Vec<_>>().join(" "));
        let known: Vec<String> = [of(&self.vendor, &self.sku), of(&self.manufacturer, &self.mpn), self.or_equal.clone()].into_iter().flatten().collect();
        if known.is_empty() { NO_MAKER.to_owned() } else { known.join("; ") }
    }
}

/// Spool length rollup across all extracted wire and ribbon harnesses.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HarnessCutSummary {
    pub harness_count: usize,
    pub total_conductors: usize,
    /// Total wire spool length (`WireBundle` + `Wire`) in mm.
    pub total_wire_spool_mm: f64,
    /// Total ribbon cable length (`RibbonCable`) in mm.
    pub total_ribbon_length_mm: f64,
    /// Combined total cut length (wire + ribbon) in mm.
    pub total_spool_length_mm: f64,
    /// Exact grouped reel/spool length requirements by `(kind, spec, colour, supplier, maker)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reels: Vec<WireReelRollup>,
}

/// Compute a [`HarnessCutSummary`] (including exact grouped reel lengths) from harness entries.
///
/// Of wire that is bought: the leads a part comes with are on no reel.
pub fn summarize_harness_entries(entries: &[HarnessCutEntry]) -> Option<HarnessCutSummary> {
    let entries: Vec<&HarnessCutEntry> = entries.iter().filter(|e| e.supplied_with.is_none()).collect();
    if entries.is_empty() {
        return None;
    }
    let round3 = |x: f64| {
        let r = (x * 1000.0).round() / 1000.0;
        if r == 0.0 { 0.0 } else { r }
    };
    let mut total_conductors = 0usize;
    let mut total_wire_spool_mm = 0.0;
    let mut total_ribbon_length_mm = 0.0;
    type ReelKey = (HarnessKind, [Option<String>; 8]);
    let mut by_reel: BTreeMap<ReelKey, (usize, usize, f64)> = BTreeMap::new();
    for entry in &entries {
        let conds = entry.conductor_count * entry.quantity;
        total_conductors += conds;
        match entry.kind {
            HarnessKind::RibbonCable => total_ribbon_length_mm += entry.total_spool_length_mm,
            HarnessKind::WireBundle | HarnessKind::Wire => total_wire_spool_mm += entry.total_spool_length_mm,
        }
        let key = (entry.kind, [&entry.gauge, &entry.insulation, &entry.color, &entry.vendor, &entry.sku, &entry.manufacturer, &entry.mpn, &entry.or_equal].map(Clone::clone));
        let slot = by_reel.entry(key).or_insert((0, 0, 0.0));
        slot.0 += 1;
        slot.1 += conds;
        slot.2 += entry.total_spool_length_mm;
    }
    let reels = by_reel
        .into_iter()
        .map(|((kind, [gauge, insulation, color, vendor, sku, manufacturer, mpn, or_equal]), (harness_count, conductors, mm))| {
            let total_length_mm = round3(mm);
            let total_length_m = round3(total_length_mm / 1000.0);
            let total_length_ft = round3(total_length_mm / 304.8);
            let hold = (sku.is_none() && mpn.is_none() && or_equal.is_none()).then(|| NO_MAKER.to_owned());
            WireReelRollup {
                kind,
                gauge,
                insulation,
                color,
                vendor,
                sku,
                manufacturer,
                mpn,
                or_equal,
                hold,
                harness_count,
                total_conductors: conductors,
                total_length_mm,
                total_length_m,
                total_length_ft,
            }
        })
        .collect();
    let total_wire_spool_mm = round3(total_wire_spool_mm);
    let total_ribbon_length_mm = round3(total_ribbon_length_mm);
    let total_spool_length_mm = round3(total_wire_spool_mm + total_ribbon_length_mm);
    Some(HarnessCutSummary { harness_count: entries.len(), total_conductors, total_wire_spool_mm, total_ribbon_length_mm, total_spool_length_mm, reels })
}

/// High-level procurement and fabrication cost rollup bucket.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostCategory {
    Hardware,
    Motion,
    Electronics,
    Fabrication,
    Wiring,
    #[default]
    Other,
}

impl CostCategory {
    pub const ALL: [Self; 6] = [Self::Hardware, Self::Motion, Self::Electronics, Self::Fabrication, Self::Wiring, Self::Other];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hardware => "Hardware",
            Self::Motion => "Motion",
            Self::Electronics => "Electronics",
            Self::Fabrication => "Fabrication",
            Self::Wiring => "Wiring",
            Self::Other => "Other",
        }
    }

    /// Classify a [`BuyItem`] into one of the six top-level cost buckets.
    pub fn for_buy_item(item: &BuyItem) -> Self {
        let mut hay = String::with_capacity(item.name.len() + 64);
        hay.push_str(&item.name);
        if let Some(f) = &item.family {
            hay.push(' ');
            hay.push_str(f);
        }
        // Only consult `catalog_path` when the item name/family itself doesn't identify mechanical
        // cable hardware, such as DIN rails or locknuts.
        let name_or_family_excluded = is_non_wiring_hardware_text(&hay);
        // The power-wiring directory also contains relays and terminals. Only the part's
        // own description can tell us whether it is conductor stock in that directory.
        if !name_or_family_excluded
            && let Some(p) = &item.catalog_path
            && !p.split(['/', '\\']).any(|s| s == "power-wiring")
        {
            hay.push(' ');
            hay.push_str(p);
        }
        if !name_or_family_excluded && is_wiring_text(&hay) {
            return Self::Wiring;
        }
        match item.category {
            BuyCategory::Fastener | BuyCategory::Hardware => Self::Hardware,
            BuyCategory::Motion => Self::Motion,
            BuyCategory::Electronics | BuyCategory::Sensor => Self::Electronics,
            BuyCategory::Mechanical => Self::Other,
        }
    }

    /// Fallback text classification when only an item name is available (e.g., standalone procurement items).
    pub fn from_name(name: &str) -> Self {
        if is_wiring_text(name) {
            return Self::Wiring;
        }
        let lower = name.to_ascii_lowercase();
        let any = |ws: &[&str]| ws.iter().any(|w| lower.contains(w));
        if any(&[
            "screw",
            "bolt",
            "nut",
            "washer",
            "rivet",
            "standoff",
            "insert",
            "circlip",
            "retaining ring",
            "dowel",
            "bracket",
            "extrusion",
            "plate",
            "spacer",
            "hinge",
            "mount",
            "clamp",
            "tape",
            "foot",
            "feet",
            "bumper",
        ]) {
            Self::Hardware
        } else if any(&["bearing", "motor", "gear", "pulley", "belt", "sprocket", "chain", "coupling", "bushing", "servo", "leadscrew", "rail", "carriage", "wheel", "actuator"]) {
            Self::Motion
        } else if any(&[
            "sensor",
            "encoder",
            "lidar",
            "camera",
            "connector",
            "header",
            "resistor",
            "capacitor",
            "led",
            "pcb",
            "switch",
            "pushbutton",
            "regulator",
            "driver",
            "battery",
            "raspberry pi",
            "mcu",
            "board",
            "fan",
            "heatsink",
            "hdmi",
            "usb",
            "power supply",
        ]) {
            Self::Electronics
        } else {
            Self::Other
        }
    }
}

/// True when `text` explicitly names an electrical conductor/harness specification (wire gauge,
/// hookup/jumper wire, harness/loom, ribbon/FFC/FPC), even if the routing description mentions an
/// endpoint accessory such as a DIN rail or cordgrip ("16 AWG load harness, WAGO rail to cordgrip").
fn has_explicit_conductor_spec(lower: &str) -> bool {
    const CONDUCTOR_PHRASES: &[&str] =
        &["hookup wire", "hook-up wire", "jumper wire", "wire harness", "load harness", "power harness", "signal harness", "wire loom", "ribbon cable"];
    if CONDUCTOR_PHRASES.iter().any(|p| lower.contains(p)) {
        return true;
    }
    lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| matches!(w, "awg" | "ffc" | "fpc"))
}

/// Mechanical cable-management, cord-entry, or DIN-rail mounting hardware that mentions
/// "cable"/"cord"/"wiring" in its description or catalog folder but is not electrical conductor stock.
pub fn is_non_wiring_hardware_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if has_explicit_conductor_spec(&lower) {
        return false;
    }
    const EXCLUDE_PHRASES: &[&str] = &[
        "cable clamp",
        "cable tie",
        "cable carrier",
        "cable chain",
        "cable gland",
        "cordgrip",
        "cord grip",
        "locknut",
        "lock nut",
        "din rail",
        "din-35",
        "ts35",
        "mounting carrier",
        "drag chain",
        "strain relief",
        "wire duct",
        "wire clip",
        "wire management",
        "wiring-hardware",
        "cable-clamp",
        "cable-tie",
        "cable-carrier",
        "cable-gland",
        "drag-chain",
        "wire rope",
        "wire-rope",
        "aircraft cable",
        "steel cable",
        "bowden",
        "tendon",
        "music wire",
        "piano wire",
        "spring wire",
        "safety wire",
        "lock wire",
        "wire mesh",
        "wire spring",
        "wire guard",
        "finger guard",
        "fan guard",
        "wire grille",
        "wire grill",
        "wire form",
        "wireform",
    ];
    EXCLUDE_PHRASES.iter().any(|p| lower.contains(p))
}

/// Whether a part description/path describes conductors (wire, ribbon, harness, cable assembly)
/// rather than mechanical cable management accessories (clamps, drag chains, cable glands, DIN rails).
pub fn is_wiring_text(text: &str) -> bool {
    if is_non_wiring_hardware_text(text) {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    if has_explicit_conductor_spec(&lower) {
        return true;
    }
    const WIRING_WORDS: &[&str] = &["wire", "wires", "wiring", "hookup", "harness", "loom", "ribbon", "ffc", "fpc", "jumper", "pigtail", "cord", "cable", "cables"];
    lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).any(|w| WIRING_WORDS.contains(&w))
}

/// Cost and completeness rollup for one [`CostCategory`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CategoryCostRow {
    pub category: CostCategory,
    pub line_items: usize,
    pub total_quantity: usize,
    /// Lines with a known (live or observed-catalog) price in any currency.
    pub priced_lines: usize,
    /// Lines lacking a known price (unpriced COTS or quote-required/budgetary fabrication).
    pub unpriced_lines: usize,
    /// Known USD order cost subtotal for this category.
    pub known_usd: f64,
    /// Percentage share of total known USD cost (`0.0..=100.0`, rounded to 0.1%), or `None` when total known USD is 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_usd_pct: Option<f64>,
    /// Non-USD known order cost subtotals keyed by ISO currency code (e.g. `"EUR"`, `"CHF"`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub non_usd_subtotals: BTreeMap<String, f64>,
}

/// Finalize accumulated category buckets: round currencies, compute USD % shares, and drop empty categories.
pub fn finalize_category_breakdown(mut buckets: BTreeMap<CostCategory, CategoryCostRow>) -> Vec<CategoryCostRow> {
    let mut rows: Vec<CategoryCostRow> = CostCategory::ALL.into_iter().filter_map(|cat| buckets.remove(&cat)).filter(|r| r.line_items > 0).collect();
    for row in &mut rows {
        row.known_usd = normalize_money(row.known_usd);
        for amt in row.non_usd_subtotals.values_mut() {
            *amt = normalize_money(*amt);
        }
    }
    let total_usd = normalize_money(rows.iter().map(|r| r.known_usd).sum());
    for row in &mut rows {
        row.share_usd_pct = (total_usd > 0.0).then(|| {
            let pct = ((row.known_usd / total_usd) * 1000.0).round() / 10.0;
            if pct == 0.0 { 0.0 } else { pct }
        });
    }
    rows
}

fn normalize_money(value: f64) -> f64 {
    let r = round_money(value);
    if r == 0.0 { 0.0 } else { r }
}

/// A generated body takes its name from its first placement, which can belong
/// to the opposite hand. Export an actual placement of this line instead.
fn custom_target<'a>(id: &'a str, paths: &'a [String]) -> Option<&'a str> {
    let name = id.strip_prefix("custom:").filter(|s| !s.is_empty())?;
    if name.contains('/') { paths.first().map(String::as_str).filter(|s| s.contains('/')) } else { Some(name) }
}

impl PrintPart {
    /// The Ink target for this part, as for a machined part.
    pub fn body_target_name(&self) -> Option<&str> {
        custom_target(&self.id, &self.instance_paths)
    }
}

/// Thickest stock this BOM calls a flat cut sheet (1/2"), and the least width-to-thickness ratio.
const MAX_FLAT_SHEET_MM: f64 = 12.7;
const MIN_FLAT_ASPECT: f64 = 3.0;

/// The thickness of a flat sheet with axis-aligned envelope `[dx, dy, dz]`: its thin axis, when
/// that is at most 1/2" and the next axis at least 3x it; `None` for anything that is not a flat sheet.
pub fn flat_sheet_thickness_mm(envelope_mm: [f64; 3]) -> Option<f64> {
    let mut dims = envelope_mm;
    if !dims.iter().all(|d| d.is_finite() && *d > 0.0) {
        return None;
    }
    dims.sort_by(f64::total_cmp);
    let [t, mid, _] = dims;
    (t <= MAX_FLAT_SHEET_MM && mid / t >= MIN_FLAT_ASPECT).then_some(t)
}

/// The thin axis (`"x"`, `"y"`, `"z"`) of a local axis-aligned envelope `[dx, dy, dz]`: the one to
/// slice a flat part across.
pub fn thin_axis_for_envelope(envelope_mm: [f64; 3]) -> Option<&'static str> {
    envelope_mm.iter().zip(["x", "y", "z"]).filter(|(d, _)| d.is_finite() && **d > 0.0).min_by(|a, b| a.0.total_cmp(b.0)).map(|(_, axis)| axis)
}

impl UnclassifiedPart {
    pub fn material_description(&self) -> Option<String> {
        match (&self.material, &self.material_note) {
            (Some(m), Some(note)) if !note.starts_with(m) => Some(format!("{m} ({note})")),
            _ => self.material_note.clone().or_else(|| self.material.clone()),
        }
    }

    pub fn cut_label(&self) -> Option<String> {
        self.cut_length_mm.map(|mm| format!("Cut {mm} mm each"))
    }
}

fn both_reasons(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) if a.contains(&b) => Some(a),
        (Some(a), Some(b)) if b.contains(&a) => Some(b),
        (Some(a), Some(b)) => Some(format!("{a}; {b}")),
        (a, b) => a.or(b),
    }
}

fn minimum_packs(item: &BuyItem) -> Option<usize> {
    let size = item.effective_pack_qty()?;
    item.packs_to_order.filter(|&n| n > item.quantity.div_ceil(size).max(1)).max(item.stock_requirement.as_ref().and_then(|r| r.min_packs))
}

/// Only a tier table can make an otherwise unquoted observation usable.
fn pricing_source<'a>(price: &'a Option<ObservedPrice>, metadata: &'a Option<ObservedPrice>, tiers: &[PriceTier]) -> Option<&'a ObservedPrice> {
    price.as_ref().or_else(|| metadata.as_ref().filter(|p| !tiers.is_empty() && p.basis == PriceBasis::Each))
}

/// Order costs after pack rounding, minimums and any applicable quantity break.
fn line_costs(item: &BuyItem, quantity: usize) -> Costs {
    let pack_qty = item.effective_pack_qty();
    let min_packs = minimum_packs(item);
    let min_qty = item.min_order_qty.max(item.stock_requirement.as_ref().and_then(|r| r.min_qty));
    let Some(price) = pricing_source(&item.price, &item.tier_metadata, &item.price_tiers) else {
        let packs_to_order = pack_qty.map(|pq| quantity.max(min_qty.unwrap_or(0)).div_ceil(pq).max(min_packs.unwrap_or(1)));
        return Costs { packs_to_order, ..Costs::none() };
    };
    // Older reports sometimes carried the pack size only on the line.
    let corrected;
    let price = if price.basis == PriceBasis::Pack && price.pack_qty != pack_qty {
        corrected = ObservedPrice { pack_qty, ..price.clone() };
        &corrected
    } else {
        price
    };
    order_costs_with_min_packs(price, &item.price_tiers, min_qty, min_packs, quantity)
}

/// Exact `(order_qty, pack_qty, extended_cost, order_cost, currency)` for an [`AlternateSupplier`]
/// at `design_qty` pieces, respecting pack rounding, `min_order_qty`, `min_packs` and its published
/// quantity breaks.
pub fn recompute_alternate_costs(alt: &AlternateSupplier, design_qty: usize) -> (usize, Option<usize>, Option<f64>, Option<f64>, Option<String>) {
    let qty = design_qty.max(1);
    let Some(price) = pricing_source(&alt.price, &alt.tier_metadata, &alt.price_tiers) else {
        return (qty, None, None, None, None);
    };
    let cur = normalize_currency(&price.currency);
    let cur_opt = (!cur.is_empty()).then_some(cur);
    let c = alternate_costs(alt, qty);
    match price.basis {
        PriceBasis::Pack => match price.pack_qty.filter(|&n| n > 1) {
            Some(pq) => (c.packs_to_order.unwrap_or(1), Some(pq), c.extended, c.order, cur_opt),
            None => (qty, None, None, None, cur_opt),
        },
        PriceBasis::Each => (qty.max(alt.min_order_qty.unwrap_or(0)), None, c.extended, c.order, cur_opt),
        PriceBasis::PerLink | PriceBasis::PerLb => (qty, None, None, None, cur_opt),
    }
}

/// [`recompute_alternate_costs`] with the applied quantity break, or why none applies.
fn alternate_costs(alt: &AlternateSupplier, qty: usize) -> Costs {
    match pricing_source(&alt.price, &alt.tier_metadata, &alt.price_tiers) {
        Some(price) => order_costs_with_min_packs(price, &alt.price_tiers, alt.min_order_qty, alt.min_packs, qty.max(1)),
        None => Costs::none(),
    }
}

/// Move the observation out of the quoted price when no tier applies. Never
/// let a stale scalar be used as the fallback rate by the order planner.
fn apply_tier(price: &mut Option<ObservedPrice>, metadata: &mut Option<ObservedPrice>, tiers: &[PriceTier], costs: &Costs) {
    if !tiers.is_empty()
        && price.as_ref().or(metadata.as_ref()).is_some_and(|p| p.basis == PriceBasis::Each)
        && let Some(mut observation) = price.take().or_else(|| metadata.take())
    {
        observation.unit_price = costs.tier_unit_price;
        if costs.tier_unit_price.is_some() {
            *price = Some(observation);
        } else {
            *metadata = Some(observation);
        }
    }
}

/// Reprice from the original quantities so a rounded pack count never becomes a new minimum.
fn reprice(item: &mut BuyItem, qty: usize) -> Costs {
    // Keep the pack sizes that disagree: they are why it is held.
    let disputed = item.pack_size_problem().is_some();
    let unknown = disputed || pricing::has_unrecorded_tiers(item.price.as_ref(), &item.price_tiers, item.notes.as_deref());
    let costs = if unknown { Costs::none() } else { line_costs(item, qty) };
    if !disputed {
        apply_tier(&mut item.price, &mut item.tier_metadata, &item.price_tiers, &costs);
        if costs.order.is_none() && item.price.as_ref().is_some_and(|p| p.basis == PriceBasis::Each) {
            item.price = None;
        }
    }
    item.quantity = qty;
    item.packs_to_order = costs.packs_to_order;
    let minimum = item.stock_requirement.as_ref().filter(|_| item.effective_pack_qty().is_none()).and_then(|r| r.min_qty);
    item.min_order_qty = item.min_order_qty.max(minimum).filter(|&m| m > qty);
    item.extended_cost = costs.extended;
    item.order_cost = costs.order;
    item.notes = pricing::replace_tier_note(item.notes.as_deref(), costs.tier_note.as_deref());
    for alt in &mut item.alternate_suppliers {
        let c = alternate_costs(alt, qty);
        alt.order_cost = c.order;
        apply_tier(&mut alt.price, &mut alt.tier_metadata, &alt.price_tiers, &c);
    }
    costs
}

/// Which drop-in alternate `ink bom` would buy instead of the line's own offer at the costs given,
/// or `None` to keep the line's offer. Mirrors the catalog's offer choice: one offer per vendor
/// (the best ranked, earliest on ties), then the lowest parts cost excluding shipping in one currency (USD when any
/// USD offer prices, never mixing currencies). When no offer prices, the line keeps its own.
/// Alternates that are not stated interchangeable are different parts and never compete.
fn pick_offer_at_qty(item: &BuyItem) -> Option<usize> {
    struct Candidate<'a> {
        alt: Option<usize>,
        vendor: &'a str,
        landed: Option<(String, u64)>,
        rank: u8,
        url_and_sku: bool,
        has_sku: bool,
    }
    fn candidate<'a>(alt: Option<usize>, vendor: &'a str, price: Option<&ObservedPrice>, order: Option<f64>, url: bool, sku: bool) -> Candidate<'a> {
        let cur = price.map(|p| normalize_currency(&p.currency)).filter(|c| !c.is_empty());
        let landed = cur.zip(order.filter(|c| c.is_finite() && *c >= 0.0)).map(|(c, o)| (c, money_cents(o)));
        let rank = match &landed {
            Some((c, _)) if c == "USD" => 8,
            Some(_) => 4,
            None if price.is_some() => 2,
            None => 0,
        } + u8::from(url && sku);
        Candidate { alt, vendor, landed, rank, url_and_sku: url && sku, has_sku: sku }
    }
    let own = candidate(None, item.vendor.as_str(), item.price.as_ref(), item.order_cost, item.purchase_url.is_some(), item.sku.is_some());
    let mut candidates: Vec<_> =
        item.alternate_suppliers.iter().enumerate().map(|(idx, a)| candidate(Some(idx), &a.vendor, a.price.as_ref(), a.order_cost, a.url.is_some(), a.sku.is_some())).collect();
    candidates.insert(item.offer_index.min(candidates.len()), own);
    let mut per_vendor: Vec<Candidate> = Vec::new();
    for c in candidates {
        if let Some(idx) = c.alt
            && (!item.alternate_suppliers[idx].interchangeable || missing_identifier(c.vendor))
        {
            continue;
        }
        match per_vendor.iter_mut().find(|e| e.vendor.eq_ignore_ascii_case(c.vendor)) {
            Some(slot) if c.rank > slot.rank => *slot = c,
            Some(_) => {}
            None => per_vendor.push(c),
        }
    }
    let costed: Vec<(usize, &Candidate, &str, u64)> =
        per_vendor.iter().enumerate().filter_map(|(order, c)| c.landed.as_ref().map(|(cur, cents)| (order, c, cur.as_str(), *cents))).collect();
    let target = if costed.iter().any(|&(_, _, cur, _)| cur == "USD") { "USD" } else { costed.first()?.2 };
    costed.iter().filter(|&&(_, _, cur, _)| cur == target).min_by_key(|&&(order, c, _, cents)| (cents, !c.url_and_sku, !c.has_sku, order)).and_then(|(_, c, _, _)| c.alt)
}

/// Convert a finite non-negative dollar/currency amount to exact integer cents for deterministic comparison.
fn money_cents(amount: f64) -> u64 {
    (round_money(amount.max(0.0)) * 100.0).round() as u64
}

/// Assign line IDs in input order before using them as procurement lookup keys.
#[derive(Default)]
pub struct LineIds(std::collections::BTreeSet<String>);

impl LineIds {
    pub fn assign(&mut self, id: &mut String) {
        if !id.is_empty() && self.0.insert(id.clone()) {
            return;
        }
        let base = if id.is_empty() { "line" } else { id.as_str() };
        let mut n = self.0.len() + 1;
        loop {
            let unique = format!("{base}:{n}");
            if self.0.insert(unique.clone()) {
                *id = unique;
                return;
            }
            n += 1;
        }
    }
}

fn switched_id(item: &BuyItem) -> String {
    let (prefix, old) = item.id.strip_prefix("mirror:").map_or(("", item.id.as_str()), |old| ("mirror:", old));
    let suffix = old.split_once(':').and_then(|(_, rest)| rest.find(':').map(|i| &rest[i..])).unwrap_or_default();
    let ident = item.sku.as_deref().or(item.mpn.as_deref()).unwrap_or(&item.name);
    format!("{prefix}{}:{}{suffix}", vendor_slug(&item.vendor), vendor_slug(ident))
}

/// The largest batch `--units` accepts: far past any real build, and small enough that scaled
/// quantities and their sums stay exact.
pub const MAX_BATCH_UNITS: usize = 1_000_000;

/// Whether `prep` is a nested cut plan from `ink bom`: `Cut to length: …` / `Break to length: …`,
/// or a part's own stock wording followed by the bars it packs into (`cut 31.5 mm (from 1 × 914.4 mm bar)`).
fn is_stock_cut_plan(prep: &str) -> bool {
    prep.starts_with("Cut to length:")
        || prep.starts_with("Break to length:")
        || prep.rsplit_once(" (from ").is_some_and(|(_, bars)| bars.contains(" × ") && [" mm bar)", " mm bars)", " mm length)", " mm lengths)"].iter().any(|u| bars.ends_with(u)))
}

impl VendorGroup {
    /// Sum in display order, after any offer changes and sorting.
    fn refresh_totals(&mut self) {
        self.total_quantity = 0;
        self.priced_lines = 0;
        self.non_usd_subtotals.clear();
        let mut usd = None;
        for item in &self.items {
            self.total_quantity += item.quantity;
            let Some(cost) = item.order_cost.or(item.extended_cost) else { continue };
            self.priced_lines += 1;
            let Some(price) = &item.price else { continue };
            let currency = normalize_currency(&price.currency);
            if currency == "USD" {
                // Older reports can have only one cost. Either makes both USD subtotals present.
                let (extended, order) = usd.get_or_insert((0.0, 0.0));
                *extended += item.extended_cost.unwrap_or_default();
                *order += item.order_cost.unwrap_or_default();
            } else if !currency.is_empty() {
                *self.non_usd_subtotals.entry(currency).or_default() += cost;
            }
        }
        self.unpriced_lines = self.items.len() - self.priced_lines;
        self.priced_subtotal_usd = usd.map(|(extended, _)| round_money(extended));
        self.order_subtotal_usd = usd.map(|(_, order)| round_money(order));
        self.non_usd_subtotals.values_mut().for_each(|v| *v = round_money(*v));
    }
}

/// Group buy lines by shop, matched shops first, then by order cost.
fn by_vendor(items: impl IntoIterator<Item = BuyItem>) -> Vec<VendorGroup> {
    let mut shops: BTreeMap<String, Vec<BuyItem>> = BTreeMap::new();
    for item in items {
        shops.entry(item.vendor.clone()).or_default().push(item);
    }
    let mut groups: Vec<VendorGroup> = shops
        .into_iter()
        .map(|(vendor, mut items)| {
            items.sort_by(|a, b| (a.category, &a.name, &a.sku).cmp(&(b.category, &b.name, &b.sku)));
            let matched_vendor = !missing_identifier(&vendor) && items.iter().any(|i| i.has_vendor);
            let mut group = VendorGroup { vendor, matched_vendor, line_count: items.len(), items, ..Default::default() };
            group.refresh_totals();
            group
        })
        .collect();
    groups.sort_by(|a, b| {
        let cost = |g: &VendorGroup| g.order_subtotal_usd.unwrap_or(0.0);
        b.matched_vendor.cmp(&a.matched_vendor).then_with(|| cost(b).total_cmp(&cost(a))).then_with(|| a.vendor.cmp(&b.vendor))
    });
    groups
}

/// Scale a 1-unit [`BomReport`] JSON to `units` builds without linearly multiplying pack counts or
/// MOQ floors, recomputing vendor subtotals, harness spool totals, fabrication quantities, category
/// rollups, and [`BatchScalingSummary`].
///
/// Each line and alternate is re-priced from its saved quantity-break table, so a rate past the
/// supplier's published ceiling becomes a quote (a tier overflow), never an extrapolated price. The
/// offer is then chosen as `ink bom --units N` chooses it among the line's own offer and its
/// interchangeable `alternate_suppliers` (lowest parts cost excluding shipping, one currency, USD first), moving the
/// previous offer into `alternate_suppliers` and re-grouping `buy_by_vendor`. A held line keeps its offer:
/// its alternates were matched to the same open question.
///
/// For `.ink` inputs, prefer running `ink-bom --units N` directly so multi-unit linear bar-stock
/// nesting is also applied.
pub fn scale_bom_report(report: &BomReport, units: usize) -> Result<BomReport, String> {
    if units == 0 {
        return Err("--units must be >= 1".to_owned());
    }
    if units > MAX_BATCH_UNITS {
        return Err(format!("--units must be at most {MAX_BATCH_UNITS}, got {units}"));
    }
    let current = report.effective_batch_units();
    if units == current {
        return Ok(report.clone());
    }
    if current != 1 {
        return Err(format!("BOM is already scaled for {current} units; pass a 1-unit BOM (or run {}) instead of re-scaling", report.list_command(units)));
    }

    let round1 = |x: f64| {
        let r = (x * 10.0).round() / 10.0;
        if r == 0.0 { 0.0 } else { r }
    };
    let round3 = |x: f64| {
        let r = (x * 1000.0).round() / 1000.0;
        if r == 0.0 { 0.0 } else { r }
    };

    // A saved BOM can contain arbitrary counts. Check the combined demand before
    // multiplying so regrouping by vendor or category cannot overflow either.
    let overflow = "BOM quantity overflow while scaling --units";
    let scale = |qty: usize| qty.checked_mul(units).ok_or(overflow);
    let demand = report
        .buy_by_vendor
        .iter()
        .flat_map(|g| g.items.iter().map(|i| i.quantity))
        .chain(report.print_3d.iter().map(|p| p.quantity))
        .chain(report.cnc_laser.iter().map(|p| p.quantity))
        .chain(report.pcb_fab.iter().map(|p| p.quantity))
        .chain(report.unclassified.iter().map(|p| p.quantity))
        .try_fold(0usize, usize::checked_add)
        .ok_or(overflow)?;
    scale(demand)?;
    let conductors = report.harness_cut_list.iter().try_fold(0usize, |total, h| total.checked_add(h.quantity.checked_mul(h.conductor_count)?)).ok_or(overflow)?;
    scale(conductors)?;

    let mut out = report.clone();
    out.batch_units = units;
    out.total_placed_instances = scale(report.total_placed_instances)?;
    out.excluded_reference_instances = scale(report.excluded_reference_instances)?;
    out.solder_joints = scale(report.solder_joints)?;

    for harness in &mut out.harness_cut_list {
        harness.quantity = scale(harness.quantity)?;
        if harness.supplied_with.is_some() {
            continue;
        }
        let per_run: f64 = harness.conductors.iter().map(|c| c.cut_length_mm).sum();
        harness.total_spool_length_mm = if per_run > 0.0 { round3(per_run * harness.quantity as f64) } else { round3(harness.total_spool_length_mm * units as f64) };
    }

    // Same 1-unit vs N-unit rule as `ink bom --units`: held lines and tier overflows stay out.
    let mut batch = BatchScalingAcc::new(units);
    let mut offer_changed = false;
    let mut ids = LineIds::default();

    for group in &mut out.buy_by_vendor {
        for item in &mut group.items {
            // The harness identifies the original offer, even if repricing selects a different supplier.
            if let Some(prep) = item.updated_spool_prep(&out.harness_cut_list) {
                item.shop_prep = Some(prep);
            }
            item.share_questions();
            let mut single = item.clone();
            // A saved line may price fewer packs than its pieces take. What a batch saves is against what one build really costs.
            let real_cost = single.reconciled_order_cost();
            if single.effective_pack_qty().is_some() {
                single.packs_to_order = Some(single.order_quantity());
                single.order_cost = real_cost.or(single.order_cost);
            }
            let single_qty = item.quantity;
            let new_qty = scale(single_qty)?;
            let costs = reprice(item, new_qty);
            let held = single.order_hold().is_some();
            if !held
                && item.on_bench.is_none()
                && let Some(idx) = pick_offer_at_qty(item)
            {
                // The alternate list omits the selected offer. Restore its original
                // slot and account for the newly selected offer leaving the list.
                let old_index = item.offer_index.min(item.alternate_suppliers.len());
                let chosen = item.alternate_suppliers.remove(idx);
                let chosen_costs = alternate_costs(&chosen, new_qty);
                let previous = AlternateSupplier {
                    vendor: std::mem::replace(&mut item.vendor, chosen.vendor),
                    sku: std::mem::replace(&mut item.sku, chosen.sku),
                    url: std::mem::replace(&mut item.purchase_url, chosen.url),
                    price: std::mem::replace(&mut item.price, chosen.price),
                    tier_metadata: std::mem::replace(&mut item.tier_metadata, chosen.tier_metadata),
                    price_tiers: std::mem::replace(&mut item.price_tiers, chosen.price_tiers),
                    min_order_qty: single.min_order_qty.max(single.stock_requirement.as_ref().and_then(|r| r.min_qty)),
                    min_packs: minimum_packs(&single),
                    order_cost: costs.order,
                    interchangeable: true,
                };
                if let Some(need) = &mut item.stock_requirement {
                    (need.min_qty, need.min_packs) = (chosen.min_order_qty, chosen.min_packs);
                }
                item.has_vendor = true;
                item.lookup_url = None;
                item.pack_qty = item.price.as_ref().and_then(|p| p.pack_qty).filter(|&n| n > 1);
                item.packs_to_order = chosen_costs.packs_to_order;
                item.min_order_qty = chosen.min_order_qty.filter(|&m| item.pack_qty.is_none() && m > new_qty);
                item.extended_cost = chosen_costs.extended;
                item.order_cost = chosen_costs.order;
                item.notes = pricing::replace_tier_note(item.notes.as_deref(), chosen_costs.tier_note.as_deref());
                item.id = switched_id(item);
                item.offer_index = idx + usize::from(idx >= old_index);
                item.alternate_suppliers.insert(old_index - usize::from(idx < old_index), previous);
                offer_changed = true;
            }
            ids.assign(&mut item.id);
            item.total_mass_g = item.total_mass_g.map(|m| round_money(m * units as f64));
            if let Some(est) = &mut item.mass_estimate {
                est.total_range_g = [round_money(est.total_range_g[0] * units as f64), round_money(est.total_range_g[1] * units as f64)];
            }

            if !held && single.order_cost.is_some() && item.order_cost.is_none() {
                if costs.tier_overflow {
                    // Past the supplier's published ceiling: a quote, exactly as `ink bom --units` reports it.
                    batch.record_pair(&single, item, None);
                } else {
                    // A saved cost with nothing to recompute from (no price, a pack price without
                    // its size, or tiers this BOM did not record) is unpriced, not a tier ceiling.
                    let note = format!("saved 1-unit cost does not recompute for {units} units: re-run {} or re-quote", report.list_command(units));
                    item.notes = Some(match item.notes.take() {
                        Some(n) => format!("{n}; {note}"),
                        None => note,
                    });
                    single.order_cost = None;
                    batch.record_pair(&single, item, None);
                }
            } else {
                if single.effective_pack_qty().is_some() {
                    single.order_cost = real_cost;
                }
                batch.record_pair(&single, item, None);
            }
            // Bench stock is fixed on hand; recompute the remainder when re-scaling JSON.
            if let Some(stocked) = item.on_bench.as_ref().map(|b| single_qty.saturating_sub(b.remaining.as_ref().map_or(0, |r| r.quantity))) {
                let remaining = if stocked >= new_qty {
                    None
                } else {
                    let rem_qty = new_qty - stocked;
                    let mut rem = single;
                    rem.on_bench = None;
                    rem.id.clone_from(&item.id);
                    reprice(&mut rem, rem_qty);
                    rem.total_mass_g = rem.unit_mass_g.map(|m| round_money(m * rem_qty as f64));
                    Some(Box::new(rem))
                };
                if let Some(bench) = &mut item.on_bench {
                    bench.remaining = remaining;
                }
            }
            item.hold_discontinued();

            // Saved cuts describe a single assembly. Without the geometry we repeat that
            // plan per build, unlike direct extraction which can nest cuts across builds.
            let label_cuts = |line: &mut BuyItem| {
                if let Some(prep) = &mut line.shop_prep
                    && is_stock_cut_plan(prep)
                {
                    prep.insert_str(0, &format!("For each of {units} builds: "));
                    if let Some(notes) = &mut line.notes {
                        *notes = notes.replacen(" cut piece(s)", " cut piece(s) per build", 1).replacen(" cut piece (", " cut piece per build (", 1);
                    }
                }
            };
            label_cuts(item);
            if let Some(rem) = item.on_bench.as_mut().and_then(|b| b.remaining.as_mut()) {
                label_cuts(rem);
            }
        }
    }

    if offer_changed {
        out.regroup_by_vendor();
    } else {
        // Keep the saved group and line order, vendor matches and line counts, even on older reports.
        out.buy_by_vendor.iter_mut().for_each(VendorGroup::refresh_totals);
    }

    for part in &mut out.print_3d {
        part.quantity = scale(part.quantity)?;
        part.total_filament_mass_g = part.est_filament_mass_g.map(|g| round1(g * part.quantity as f64)).or_else(|| part.total_filament_mass_g.map(|g| round1(g * units as f64)));
        part.total_print_time_min = part.est_print_time_min.map(|m| round1(m * part.quantity as f64)).or_else(|| part.total_print_time_min.map(|m| round1(m * units as f64)));
    }
    for part in &mut out.cnc_laser {
        part.quantity = scale(part.quantity)?;
        part.total_mass_g = part.total_mass_g.map(|m| round1(m * units as f64));
        if let Some(est) = &mut part.mass_estimate {
            est.total_range_g = [round1(est.total_range_g[0] * units as f64), round1(est.total_range_g[1] * units as f64)];
        }
    }
    for board in &mut out.pcb_fab {
        board.quantity = scale(board.quantity)?;
    }
    for part in &mut out.unclassified {
        part.quantity = scale(part.quantity)?;
        part.total_mass_g = part.total_mass_g.map(|m| round1(m * units as f64));
        if let Some(est) = &mut part.mass_estimate {
            est.total_range_g = [round1(est.total_range_g[0] * units as f64), round1(est.total_range_g[1] * units as f64)];
        }
    }

    // Recompute summary totals & category breakdown cleanly.
    let mut sum_non_usd: BTreeMap<String, f64> = BTreeMap::new();
    let mut cots_total_qty = 0usize;
    let mut known_unit = 0.0;
    let mut known_order = 0.0;
    let mut cat_buckets: BTreeMap<CostCategory, CategoryCostRow> = BTreeMap::new();
    for item in out.buy_by_vendor.iter().flat_map(|g| &g.items) {
        cots_total_qty += item.quantity;
        let cat = CostCategory::for_buy_item(item);
        let row = cat_buckets.entry(cat).or_insert_with(|| CategoryCostRow { category: cat, ..Default::default() });
        row.line_items += 1;
        row.total_quantity += item.quantity;
        if let (Some(p), Some(cost)) = (&item.price, item.order_cost.filter(|c| c.is_finite() && *c >= 0.0)) {
            row.priced_lines += 1;
            let cur = normalize_currency(&p.currency);
            if cur == "USD" {
                known_order += cost;
                if let Some(ext) = item.extended_cost {
                    known_unit += ext;
                }
                row.known_usd += cost;
            } else if !cur.is_empty() {
                *sum_non_usd.entry(cur.clone()).or_default() += cost;
                *row.non_usd_subtotals.entry(cur).or_default() += cost;
            }
        } else {
            row.unpriced_lines += 1;
        }
    }
    for qty in out.print_3d.iter().map(|p| p.quantity).chain(out.cnc_laser.iter().map(|m| m.quantity)).chain(out.pcb_fab.iter().map(|b| b.quantity)) {
        let row = cat_buckets.entry(CostCategory::Fabrication).or_insert_with(|| CategoryCostRow { category: CostCategory::Fabrication, ..Default::default() });
        row.line_items += 1;
        row.total_quantity += qty;
        row.unpriced_lines += 1;
    }
    sum_non_usd.values_mut().for_each(|v| *v = round_money(*v));

    out.summary.cots_total_qty = cots_total_qty;
    out.summary.known_cots_unit_cost_usd = round_money(known_unit);
    out.summary.known_cots_order_cost_usd = round_money(known_order);
    out.summary.known_cots_non_usd = sum_non_usd;
    out.summary.print_3d_total_qty = out.print_3d.iter().map(|p| p.quantity).sum();
    out.summary.total_print_filament_g = out.print_3d.iter().map(|p| p.total_filament_mass_g).sum::<Option<f64>>().map(round_money);
    out.summary.total_print_time_min = out.print_3d.iter().map(|p| p.total_print_time_min).sum::<Option<f64>>().map(round_money);
    out.summary.cnc_laser_total_qty = out.cnc_laser.iter().map(|m| m.quantity).sum();
    out.summary.total_machined_mass_g = out.cnc_laser.iter().map(|m| m.total_mass_g).sum::<Option<f64>>().map(round1);
    out.summary.total_machined_mass_range_g = out.summary.total_machined_mass_range_g.map(|[lo, hi]| [round1(lo * units as f64), round1(hi * units as f64)]);
    out.summary.total_raw_stock_mass_g = out.cnc_laser.iter().map(|m| m.raw_stock_mass_g.map(|g| g * m.quantity as f64)).sum::<Option<f64>>().map(round_money);
    out.summary.unclassified_total_qty = out.unclassified.iter().map(|u| u.quantity).sum();
    out.summary.harness_summary = summarize_harness_entries(&out.harness_cut_list);
    out.summary.category_breakdown = finalize_category_breakdown(cat_buckets);

    out.summary.batch_scaling = Some(batch.finish());
    let bench_saved_usd = out.bench.as_ref().and_then(|_| out.savings_usd());
    if let Some(bench) = &mut out.bench {
        let items: Vec<&BuyItem> = out.buy_by_vendor.iter().flat_map(|g| &g.items).collect();
        bench.matched_lines = items.iter().filter(|i| i.on_bench.is_some()).count();
        bench.matched_qty = items.iter().map(|i| i.stocked_qty()).sum();
        let to_order: Vec<&BuyItem> = items.iter().filter_map(|i| i.to_order()).collect();
        bench.need_to_order_lines = to_order.len();
        bench.need_to_order_qty = to_order.iter().map(|i| i.quantity).sum();
        bench.saved_order_cost_usd = bench_saved_usd;
        // A held line is still needed, but what it costs is not settled.
        let settled = |i: &&&BuyItem| i.order_hold().is_none();
        let usd_net: f64 = to_order.iter().filter(settled).filter_map(|i| i.usd_order_cost()).sum();
        bench.known_order_subtotal_usd = Some(round_money(usd_net));
        let unpriced = to_order.iter().filter(|i| i.order_cost.is_none() || !settled(i)).count();
        let non_usd = to_order.iter().filter(settled).filter(|i| i.order_cost.is_some() && i.usd_order_cost().is_none()).count();
        bench.unpriced_lines = unpriced;
        bench.non_usd_lines = non_usd;
        bench.need_to_order_cost_usd = (unpriced == 0 && non_usd == 0).then(|| round_money(usd_net));
    }
    out.summary.custom_fab_estimate = estimate_custom_fab_for_bom(&out);
    out.summary.sourcing_readiness = Some(compute_sourcing_readiness_for_bom(&out));
    Ok(out)
}

#[test]
fn report_cad_uses_the_placed_hand_and_ignores_saved_choices() {
    use serde_json::{Value, json};

    let report: BomReport = serde_json::from_value(json!({
        "schema_version": BOM_SCHEMA_VERSION,
        "cnc_laser": [
            {"id": "custom:root/back", "name": "Panel", "quantity": 1, "instance_paths": ["root/side"],
             "process": "laser_cut", "envelope_mm": [110, 48, 2], "cutting_axis": "z", "placed_cutting_axis": "x"},
            {"id": "custom:root/tilted", "name": "Tilted", "quantity": 1, "instance_paths": ["root/tilted"],
             "process": "laser_cut", "envelope_mm": [80, 48, 2], "cutting_axis": "z"},
            {"id": "mirror:root/back", "name": "Back", "quantity": 1, "instance_paths": ["root/back"], "mirror_image_of": "custom:root/back",
             "process": "laser_cut", "envelope_mm": [110, 48, 2], "cutting_axis": "z", "placed_cutting_axis": "y"}
        ],
        "print_3d": [
            {"id": "custom:root/reflected", "name": "Bracket", "quantity": 1, "instance_paths": ["root/normal"]},
            {"id": "custom:root/old", "name": "Old", "quantity": 1}
        ]
    }))
    .unwrap();
    let expected = serde_json::to_value(report).unwrap();
    assert_eq!(expected["cnc_laser"][0]["cad"], json!({"target": "root/side", "dxf_axis": "x"}));
    assert_eq!(expected["cnc_laser"][1]["cad"], json!({"target": "root/tilted"}));
    assert_eq!(expected["cnc_laser"][2].get("cad"), Some(&Value::Null));
    assert_eq!(expected["print_3d"][0]["cad"], json!({"target": "root/normal"}));
    assert_eq!(expected["print_3d"][1].get("cad"), Some(&Value::Null));

    let mut saved = expected.clone();
    for kind in ["cnc_laser", "print_3d"] {
        for row in saved[kind].as_array_mut().unwrap() {
            row["cad"] = json!({"target": "root/wrong", "dxf_axis": "z"});
        }
    }
    let read: BomReport = serde_json::from_value(saved).unwrap();
    assert_eq!(serde_json::to_value(read).unwrap(), expected);
}

#[test]
fn scaling_only_regroups_when_an_offer_changes() {
    use serde_json::json;

    let part = |name: &str, vendor: &str, each: f64, other: &str, pack: f64| {
        json!({
            "name": name, "vendor": vendor, "has_vendor": true, "quantity": 1,
            "price": {"currency": "USD", "basis": "each", "unit_price": each},
            "alternate_suppliers": [{"vendor": other, "interchangeable": true,
                "price": {"currency": "USD", "basis": "pack", "pack_qty": 10, "pack_price": pack}}]
        })
    };
    let saved: BomReport = serde_json::from_value(json!({"schema_version": "1.0.0", "buy_by_vendor": [
        {"vendor": "A", "items": [
            part("Pin", "A", 1.0, "B", 8.0),
            {"name": "Cap", "vendor": "A", "quantity": 1, "price": {"currency": "eur", "basis": "each", "unit_price": 0.25}}
        ]},
        {"vendor": "B", "items": [part("Bolt", "B", 2.0, "A", 6.0)]}
    ]}))
    .unwrap();

    let small = scale_bom_report(&saved, 2).unwrap();
    let a = &small.buy_by_vendor[0];
    assert_eq!((a.vendor.as_str(), a.items[0].name.as_str(), a.matched_vendor, a.line_count), ("A", "Pin", false, 0));
    assert_eq!((a.order_subtotal_usd, a.non_usd_subtotals["EUR"]), (Some(2.0), 0.5));

    // Both packs win. The set of shops is unchanged, but the lines and subtotals must move.
    let bulk = scale_bom_report(&saved, 10).unwrap();
    let [b, a] = bulk.buy_by_vendor.as_slice() else { panic!("expected the same two shops") };
    assert_eq!((b.vendor.as_str(), b.items[0].name.as_str(), b.order_subtotal_usd), ("B", "Pin", Some(8.0)));
    assert_eq!((a.vendor.as_str(), a.items[0].name.as_str(), a.order_subtotal_usd, a.non_usd_subtotals["EUR"]), ("A", "Bolt", Some(6.0), 2.5));
}

#[test]
fn cable_management_and_din_rail_classify_as_hardware_not_wiring() {
    for (name, path) in [
        ("TS35-15-SLOTTED DIN rail, 35x15 mm, slotted, 100 mm long", "catalog/parts/cable/TS35-15-SLOTTED.ink"),
        ("Heyco M12x1.5 black nylon locknut", "catalog/parts/cable/HEYCO-LOCKNUT-M9130.ink"),
        ("Heyco-Tite M12x1.5 nickel-plated brass cordgrip, 3.5-5 mm cable", "catalog/parts/cable/HEYCO-BRASS-4507.ink"),
        ("WAGO 221-500 mounting carrier for 221 Series 4 mm2 connectors, DIN-35 / screw mount", "catalog/parts/power-wiring/WAGO-221-500.ink"),
    ] {
        assert!(!is_wiring_text(name), "hardware should not match is_wiring_text: {name}");
        let item = BuyItem { name: name.into(), category: BuyCategory::Hardware, catalog_path: Some(path.into()), ..Default::default() };
        assert_eq!(CostCategory::for_buy_item(&item), CostCategory::Hardware, "{name}");
    }
    let terminal = BuyItem {
        name: "WAGO 2002-1201 TOPJOB S 2002 feedthrough terminal block".into(),
        category: BuyCategory::Electronics,
        catalog_path: Some("catalog/parts/power-wiring/WAGO-2002-1201.ink".into()),
        ..Default::default()
    };
    assert_eq!(CostCategory::for_buy_item(&terminal), CostCategory::Electronics);
    let real_wire = BuyItem { name: "14 AWG AC mains Line hookup wire (brown)".into(), ..terminal };
    assert_eq!(CostCategory::for_buy_item(&real_wire), CostCategory::Wiring);
    let routed_harness =
        BuyItem { name: "16 AWG outgoing AC load harness, WAGO 221 rail to Heyco M12 brass cordgrip".into(), category: BuyCategory::Electronics, ..Default::default() };
    assert!(is_wiring_text(&routed_harness.name));
    assert_eq!(CostCategory::for_buy_item(&routed_harness), CostCategory::Wiring);
}
