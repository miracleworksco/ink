//! Unified 4-rung procurement & quoting schema (`ProcurementHandoff` and `OrderPacket`).
//!
//! Every vendor adapter — from Rung 4 live API quoting down to Rung 1 catalog fallback — returns
//! the exact same [`ProcurementHandoff`] structure with explicit pricing freshness, honest
//! preflight facts, and a hardcoded human-in-the-loop safety invariant (`order_placed = false`,
//! `payment_submitted = false`).

use ink_bom_schema::{default_one, is_one, is_zero};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Schema version for structured `ink buy` JSON outputs.
pub const PROCUREMENT_SCHEMA_VERSION: &str = "1.0.0";

/// Capability ladder rung (`1..=4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rung {
    /// Automatic catalog fallback: product links + observed catalog snapshot pricing.
    Rung1 = 1,
    /// Live spec preflight + ready-to-upload CAD bundle or structured bulk/order-pad paste buffer.
    Rung2 = 2,
    /// Open storefront (e.g. Shopify): live variant/price/stock check + 1-click pre-filled cart URL.
    Rung3 = 3,
    /// Live API / MCP quoting & draft cart creation: DFM checks, lead-time quotes, checkout/cart URL.
    Rung4 = 4,
}

impl Rung {
    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Rung1 => "Rung 1 — Catalog Fallback",
            Self::Rung2 => "Rung 2 — Spec Preflight & Order Packet",
            Self::Rung3 => "Rung 3 — Open Storefront Cart",
            Self::Rung4 => "Rung 4 — Live API / MCP Quoting",
        }
    }
}

impl Serialize for Rung {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.as_u8())
    }
}

impl<'de> Deserialize<'de> for Rung {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = u8::deserialize(deserializer)?;
        match value {
            1 => Ok(Self::Rung1),
            2 => Ok(Self::Rung2),
            3 => Ok(Self::Rung3),
            4 => Ok(Self::Rung4),
            other => Err(serde::de::Error::custom(format!("expected rung 1..=4, got {other}"))),
        }
    }
}

/// Hardcoded human-in-the-loop safety invariant emitted on every handoff and order packet.
///
/// Agents inspect, preflight, quote, check stock, and generate buyer handoff links or packets,
/// and NEVER place a paid order or submit payment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafetyInvariant {
    pub order_placed: bool,
    pub payment_submitted: bool,
    pub human_approval_required: bool,
}

impl SafetyInvariant {
    pub const fn enforced() -> Self {
        Self { order_placed: false, payment_submitted: false, human_approval_required: true }
    }
}

impl Default for SafetyInvariant {
    fn default() -> Self {
        Self::enforced()
    }
}

/// Explicit provenance and freshness of every price figure (never guess or fabricate prices).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriceFreshness {
    /// Live API quote from the manufacturer/vendor for the exact geometry/cart (may expire).
    LiveQuote,
    /// Live unit/pack price fetched directly from the storefront right now.
    LiveStorePrice,
    /// Historical catalog snapshot from `ink bom` — verify on vendor site before checkout.
    ObservedCatalog,
    /// Budgetary estimate from a vendor estimator (e.g. SSG MFG) — a range, not a firm quote.
    /// Never counted as live-priced.
    BudgetaryEstimate,
    /// No verified price available; human must upload/request quote on vendor site.
    QuoteRequired,
}

impl PriceFreshness {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LiveQuote => "live_quote",
            Self::LiveStorePrice => "live_store_price",
            Self::ObservedCatalog => "observed_catalog",
            Self::BudgetaryEstimate => "budgetary_estimate",
            Self::QuoteRequired => "quote_required",
        }
    }
}

/// Multi-quantity price break returned by live quoting APIs (e.g. Slant 3D 1 / 100 / 1000).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuantityBreak {
    pub quantity: usize,
    pub unit_price: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setup_fee: Option<f64>,
    pub subtotal: f64,
    pub currency: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lead_time: Option<String>,
}

/// Lead-time pricing option returned by live quoting APIs (e.g. OSH Cut cart quote).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LeadTimeOption {
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_days: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ship_date: Option<String>,
    pub total: f64,
    pub currency: String,
}

/// Honest pricing block on a [`ProcurementHandoff`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PricingInfo {
    pub freshness: PriceFreshness,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// Extended cost across priced items (None when unpriced or quote_required).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtotal: Option<f64>,
    /// Minimum order total respecting pack quantities / setup fees.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_total: Option<f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub non_usd_subtotals: BTreeMap<String, f64>,
    pub priced_items: usize,
    pub unpriced_items: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quantity_breaks: Vec<QuantityBreak>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lead_times: Vec<LeadTimeOption>,
    /// Shared date only when all priced catalog lines were observed together.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl PricingInfo {
    pub fn quote_required(item_count: usize, note: impl Into<String>) -> Self {
        Self {
            freshness: PriceFreshness::QuoteRequired,
            currency: None,
            subtotal: None,
            order_total: None,
            non_usd_subtotals: BTreeMap::new(),
            priced_items: 0,
            unpriced_items: item_count,
            quantity_breaks: Vec::new(),
            lead_times: Vec::new(),
            observed_at: None,
            expires_at: None,
            note: Some(note.into()),
        }
    }

    /// Priced summary for a single-currency handoff (no non-USD breakdown or breaks/lead times yet).
    pub fn priced(freshness: PriceFreshness, currency: impl Into<String>, total: f64, priced_items: usize, note: Option<String>) -> Self {
        Self { freshness, currency: Some(currency.into()), subtotal: Some(total), order_total: Some(total), priced_items, unpriced_items: 0, note, ..Self::quote_required(0, "") }
    }
}

/// Overall preflight check status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightStatus {
    Pass,
    Warn,
    Fail,
    NotApplicable,
}

/// One measured geometric or BOM fact evaluated during preflight.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MeasuredFact {
    pub name: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub source: String,
}

impl MeasuredFact {
    pub fn new(name: &str, value: impl Into<String>, unit: Option<&str>, source: impl Into<String>) -> Self {
        Self { name: name.to_owned(), value: value.into(), unit: unit.map(str::to_owned), source: source.into() }
    }
}

/// One cited vendor rule checked against measured facts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CitedRule {
    pub rule: String,
    pub limit: String,
    pub passed: bool,
    pub source_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Preflight evidence block (measured facts + cited rules + warnings + blocking errors).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PreflightReport {
    #[serde(default)]
    pub credentials_required: bool,
    #[serde(default)]
    pub missing_export: bool,
    pub status: PreflightStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measured_facts: Vec<MeasuredFact>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cited_rules: Vec<CitedRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
}

impl PreflightReport {
    pub fn not_applicable() -> Self {
        Self::unchecked(Vec::new())
    }

    /// Local inputs alone are neither a passed vendor check nor a warning.
    pub fn unchecked(measured_facts: Vec<MeasuredFact>) -> Self {
        Self {
            credentials_required: false,
            missing_export: false,
            status: PreflightStatus::NotApplicable,
            measured_facts,
            cited_rules: Vec::new(),
            warnings: Vec::new(),
            errors: Vec::new(),
        }
    }

    pub fn from_checks(measured_facts: Vec<MeasuredFact>, cited_rules: Vec<CitedRule>, warnings: Vec<String>, errors: Vec<String>) -> Self {
        let status = if !errors.is_empty() || cited_rules.iter().any(|r| !r.passed) {
            PreflightStatus::Fail
        } else if !warnings.is_empty() {
            PreflightStatus::Warn
        } else {
            PreflightStatus::Pass
        };
        Self { credentials_required: false, missing_export: false, status, measured_facts, cited_rules, warnings, errors }
    }

    /// Upgrade `Pass` / `NotApplicable` to `Warn` without downgrading `Fail`.
    pub fn escalate_to_warn(&mut self) {
        if matches!(self.status, PreflightStatus::Pass | PreflightStatus::NotApplicable) {
            self.status = PreflightStatus::Warn;
        }
    }

    /// Prepend a warning and escalate `Pass` / `NotApplicable` to `Warn`.
    pub fn prepend_warning(&mut self, warning: String) {
        self.warnings.insert(0, warning);
        self.escalate_to_warn();
    }
}

/// One clickable link in an `open_links` handoff.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemLink {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
    pub quantity: usize,
    pub url: String,
    pub is_direct_product_url: bool,
}

/// One file included in an `upload_bundle` handoff.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleFile {
    /// Generated upload data, available even for a plan without an output directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub csv_content: Option<String>,
    pub path: String,
    pub format: String,
    pub purpose: String,
    pub exists: bool,
}

/// Actionable buyer handoff — one of five uniform handoff kinds across all 4 rungs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HandoffAction {
    /// Rung 4 hosted checkout URL (e.g. Slant 3D quote/Stripe checkout link — unpaid until human approves).
    OpenCheckoutUrl {
        url: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        quote_id: Option<String>,
        is_private_link: bool,
        instructions: String,
    },
    /// Rung 3/4 pre-filled cart URL (e.g. Shopify `/cart/v1:q1,v2:q2` or OSH Cut draft `cart_url`).
    OpenCartUrl {
        url: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        order_guid: Option<String>,
        is_private_link: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        unresolved_skus: Vec<String>,
        instructions: String,
    },
    /// Rung 2 structured bulk-order paste buffer & CSV (McMaster-Carr, goBILDA, ServoCity, Thorlabs).
    CopyOrderPad { format: String, paste_text: String, csv_content: String, filename: String, upload_url: String, instructions: String },
    /// Rung 2 ready-to-upload CAD bundle with verified material/service steps (SendCutSend).
    UploadBundle {
        upload_url: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        material_sku: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<BundleFile>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        configurator_steps: Vec<String>,
        instructions: String,
    },
    /// Rung 1 automatic catalog fallback: direct product/search links.
    OpenLinks { links: Vec<ItemLink>, instructions: String },
}

/// One line item inside a [`ProcurementHandoff`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProcurementItem {
    #[serde(default)]
    pub sheet_ops_review: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print_technology: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchase_hold: Option<String>,
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mpn: Option<String>,
    /// Of a generic part, one that fits it by its maker's sheet, as [`crate::bom::BuyItem::or_equal`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub or_equal: Option<String>,
    /// What the order quantity is, where the number alone would mislead, as [`crate::bom::BuyItem::order_note`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_note: Option<String>,
    /// Required design quantity (pieces).
    pub quantity: usize,
    /// Quantity to order from the vendor (packs when sold in packs, else `max(quantity, moq)`). Zero on a disputed pack-size hold.
    pub order_quantity: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pack_qty: Option<usize>,
    /// Storefront variant ID (Shopify Rung 3) or vendor part ID (Rung 4).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant_id: Option<String>,
    /// Live availability when verified against a storefront (`None` when not checked).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_stock: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit_price: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_cost: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    pub price_freshness: PriceFreshness,
    /// Observation date of this line's catalog price, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    /// Terms attached to this observed price, including excluded fees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_note: Option<String>,
    /// Fabrication process assumed by the BOM for this line, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assumed_process: Option<crate::bom::FabProcess>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// What the design writes on this part in words. One that is not all read holds the line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub design_notes: Vec<String>,
    /// Work on the purchased stock after delivery, with the BOM's per-operation counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shop_prep: Option<String>,
    /// A product photo or part render to show for this line: an `https://` URL or a `data:image/` URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    /// Where the part sits in the assembly (instance paths carried over from `ink bom`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instance_paths: Vec<String>,
    /// Verified backup / alternate supplier offers preserved from catalog metadata and live runner-ups.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternate_suppliers: Vec<crate::bom::AlternateSupplier>,
    /// How it is had, whatever it costs. (`None` in a packet from before this was said.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<LineSource>,
}

/// How one line is had, and that in words. It never turns on the price: `price_freshness` and `order_cost` say what is known of that.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineSource {
    pub how: Had,
    pub say: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Had {
    /// Ordered at a shop by its own number.
    Order,
    /// To be found by its maker and the maker's number: no shop is named, or the one that is has none.
    Find,
    /// Made, in the way that the design says.
    Make,
    /// Not as it stands: held, out of stock, or nothing says where it comes from or how it is made.
    Open,
}

impl LineSource {
    /// Of a line to buy at `vendor`; `on` is the day its stock was asked for.
    pub fn bought(vendor: &str, item: &ProcurementItem, on: &str) -> Self {
        let of = |how, say| Self { how, say };
        if let Some(why) = &item.purchase_hold {
            return of(Had::Open, format!("can't be ordered as checked: {why}"));
        }
        let maker = item.by_maker().then(|| item.or_equal.clone().unwrap_or_else(|| [&item.manufacturer, &item.mpn].map(|s| s.as_deref().unwrap_or_default().trim()).join(" ")));
        let shop = (!crate::bom::holds::is_unsourced(vendor)).then_some(vendor);
        if item.in_stock == Some(false) {
            let gone = format!("out of stock as of {on}");
            return of(Had::Open, maker.map_or(gone.clone(), |maker| format!("{gone}: find another seller for {maker}")));
        }
        match (shop, item.sku.as_deref().filter(|sku| !crate::bom::missing_identifier(sku)), maker) {
            (Some(shop), Some(sku), _) => of(Had::Order, format!("order at {shop}, {sku}")),
            (_, _, Some(maker)) => of(Had::Find, format!("find a seller for {maker}")),
            (Some(shop), None, None) => of(Had::Open, format!("{shop} has it, by a number that is not said")),
            (None, ..) => of(Had::Open, "nothing says who sells it, or its maker and number".into()),
        }
    }

    /// Of a part made to the design; `open` is what of it the design leaves open.
    pub fn made(open: Option<&str>) -> Self {
        match open {
            None => Self { how: Had::Make, say: "make this".into() },
            Some(what) => Self { how: Had::Open, say: format!("can't be made as it stands: {what}") },
        }
    }
}

impl ProcurementItem {
    /// No shop's number, and not both its maker and the maker's: nobody could order it as it stands. One on hold is not
    /// settled by the number it has.
    pub fn unnumbered(&self) -> bool {
        self.sku.as_deref().is_none_or(crate::bom::missing_identifier) && !self.by_maker()
    }

    /// Any seller can be asked for it by its maker and number.
    pub fn by_maker(&self) -> bool {
        self.purchase_hold.is_none() && crate::bom::states_maker_number(self.manufacturer.as_deref(), self.mpn.as_deref(), self.or_equal.as_deref())
    }

    /// Base item with `id`, `name`, `quantity` (clamped to `>= 1`), and `price_freshness`; all optional fields empty.
    pub fn base(id: impl Into<String>, name: impl Into<String>, quantity: usize, price_freshness: PriceFreshness) -> Self {
        let qty = quantity.max(1);
        Self {
            id: id.into(),
            name: name.into(),
            sku: None,
            manufacturer: None,
            mpn: None,
            or_equal: None,
            order_note: None,
            quantity: qty,
            order_quantity: qty,
            pack_qty: None,
            variant_id: None,
            in_stock: None,
            unit_price: None,
            order_cost: None,
            currency: None,
            price_freshness,
            observed_at: None,
            price_note: None,
            print_technology: None,
            sheet_ops_review: false,
            purchase_hold: None,
            assumed_process: None,
            url: None,
            notes: Vec::new(),
            design_notes: Vec::new(),
            shop_prep: None,
            image_url: None,
            instance_paths: Vec::new(),
            alternate_suppliers: Vec::new(),
            source: None,
        }
    }
}

/// Unified procurement handoff returned by every vendor adapter across Rungs 1–4.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ProcurementHandoff {
    pub rung: Rung,
    pub vendor: String,
    pub adapter: String,
    pub preflight: PreflightReport,
    pub pricing: PricingInfo,
    pub handoff: HandoffAction,
    pub items: Vec<ProcurementItem>,
    pub safety: SafetyInvariant,
}

/// Summary of items automatically subtracted because they are already on `~/.ink/bench.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BenchSubtraction {
    pub profile_path: String,
    pub subtracted_lines: usize,
    pub subtracted_qty: usize,
    /// Gross minus net USD order cost. Negative when losing a price break costs more.
    pub saved_order_cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtracted_items: Vec<BenchSubtractedItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BenchSubtractedItem {
    pub name: String,
    pub vendor: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
    pub quantity: usize,
    pub bench_id: String,
    pub bench_name: String,
}

/// Roll-up summary for an entire assembly's [`OrderPacket`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OrderPacketSummary {
    #[serde(default)]
    pub in_house_line_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub vendor_split_note: String,
    pub vendor_handoffs: usize,
    pub custom_fab_handoffs: usize,
    pub total_items_to_buy: usize,
    pub total_qty_to_buy: usize,
    pub rung_counts: BTreeMap<u8, usize>,
    pub quote_required_handoffs: usize,
    pub preflight_failures: usize,
    pub preflight_warnings: usize,
    /// Design lines `ink bom` could not classify; they are in no handoff and no total.
    pub unclassified_parts: usize,
    /// Units across those lines.
    #[serde(default)]
    pub unclassified_units: usize,
    /// The wires with no length to cut, as they do not lie or are proven too short: how much of each to buy is not known, and none of it is in a handoff or a total.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_laid: Vec<String>,
    /// The same wires, each with why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wires_not_cut: Option<Vec<crate::bom::WireNotCut>>,
    /// Every design line has a destination, including a vendor SKU, or a maker and its number, for each catalog purchase.
    #[serde(default)]
    pub order_complete: bool,
    /// Firm or observed prices cover every line, independent of order destinations.
    #[serde(default)]
    pub pricing_complete: bool,
    #[serde(default)]
    pub missing_sku_lines: usize,
    /// Every line can be ordered, found by its maker's number or made, with none held, out of stock, failing a check or left
    /// to review: all of `ready_to_procure` but the prices.
    #[serde(default)]
    pub ready_to_order: bool,
    /// `ready_to_order`, and every price known.
    #[serde(default)]
    pub ready_to_procure: bool,
    #[serde(default)]
    pub unpriced_lines: usize,
    #[serde(default)]
    pub unmatched_vendor_lines: usize,
    /// Of those, the lines to make whose process or stock the design leaves open.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unsaid_make_lines: usize,
    #[serde(default)]
    pub purchase_holds: usize,
    #[serde(default)]
    pub sheet_lines_to_review: usize,
    #[serde(default)]
    pub out_of_stock_lines: usize,
    /// Solder joints of the design: made as the wires are fitted, and in no line.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub solder_joints: usize,
    #[serde(default)]
    pub budgetary_handoffs: usize,
    #[serde(default)]
    pub stock_warnings: Vec<String>,
    pub live_priced_usd: f64,
    pub observed_catalog_usd: f64,
    /// Non-USD subtotals (e.g. EUR, GBP, CHF) across live and observed-catalog lines, kept
    /// separate from USD so currencies are never mixed without an exchange rate.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub non_usd_subtotals: BTreeMap<String, f64>,
    /// Budgetary vendor estimates (not firm quotes), kept apart from live and catalog totals.
    #[serde(default)]
    pub budgetary_estimate_usd: f64,
    /// Cost & completeness breakdown by procurement/fabrication category (`Hardware`, `Motion`,
    /// `Electronics`, `Fabrication`, `Wiring`, `Other`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub category_breakdown: Vec<crate::bom::CategoryCostRow>,
    /// Number of complete assembly builds this packet is scaled for (`--units N`, default 1).
    #[serde(default = "default_one", skip_serializing_if = "is_one")]
    pub batch_units: usize,
    /// Batch build scaling comparison (1-unit vs N-unit COTS pack/tier/bar savings).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_scaling: Option<crate::bom::BatchScalingSummary>,
    /// Fabrication setup-amortization & quantity-break discounts observed at `quantity > 1`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fab_batch_discounts: Vec<FabBatchDiscount>,
    /// Roll-up across all extracted wire & ribbon harnesses (omitted when none are present).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_summary: Option<crate::bom::HarnessCutSummary>,
    /// Offline custom-fabrication planning estimate (`estimated: true`), strictly separate from
    /// verified COTS (`live_priced_usd` / `observed_catalog_usd`) and live vendor quotes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_fab_estimate: Option<crate::bom::CustomFabEstimate>,
    /// Actionable sourcing readiness checklist (Ready to buy, Needs Live Custom-Fab Quote,
    /// Unmatched / Needs Substitution), mass coverage %, and verified vs estimated cost breakdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sourcing_readiness: Option<crate::bom::SourcingReadiness>,
}

/// Fabrication batch discount observed when a vendor quote provides both qty=1 and qty=N breaks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FabBatchDiscount {
    pub vendor: String,
    pub part_name: String,
    pub quantity: usize,
    pub single_unit_price: f64,
    pub batch_unit_price: f64,
    pub linear_total: f64,
    pub batch_total: f64,
    pub savings: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub savings_pct: Option<f64>,
    pub currency: String,
    pub freshness: PriceFreshness,
}

/// Actionable price-break optimization (either automatically applied when strictly cheaper and
/// in stock, or surfaced as a nearby bulk-break opportunity).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PriceBreakSuggestion {
    pub item_id: String,
    pub item_name: String,
    pub vendor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
    pub design_qty: usize,
    pub order_qty: usize,
    pub suggested_qty: usize,
    pub current_total: f64,
    pub suggested_total: f64,
    pub savings: f64,
    pub currency: String,
    pub applied: bool,
    pub note: String,
}

/// Alternate vendor or SKU option discovered from catalog `alternate_suppliers` or live multi-distributor quotes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AlternateSuggestion {
    pub item_id: String,
    pub item_name: String,
    pub current_vendor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_sku: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_order_cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_currency: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_in_stock: Option<bool>,
    pub alt_vendor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_sku: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_url: Option<String>,
    pub alt_order_qty: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_pack_qty: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_order_cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_currency: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_in_stock: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub savings: Option<f64>,
    /// True when the alternate is a different SKU at the same vendor (e.g. finish/material variant).
    #[serde(default)]
    pub same_vendor_variant: bool,
    pub reason: String,
}

/// Split-shipping vs single-vendor consolidation analysis for eliminating a small vendor order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VendorConsolidation {
    pub from_vendor: String,
    pub to_vendor: String,
    pub line_count: usize,
    pub items: Vec<String>,
    pub split_parts_usd: f64,
    pub consolidated_parts_usd: f64,
    /// `consolidated_parts_usd - split_parts_usd` (negative means consolidating is cheaper even before shipping).
    pub parts_delta_usd: f64,
    /// Minimum shipping cost at `from_vendor` above which consolidating saves net money (`parts_delta_usd.max(0.0)`).
    pub breakeven_shipping_usd: f64,
    /// Explicit small-parcel reference shipping threshold used for `estimated_net_savings_usd` (never added to subtotals).
    pub reference_shipping_usd: f64,
    pub estimated_net_savings_usd: f64,
    pub recommendation: String,
}

/// Explicit out-of-stock line surfaced for buyer action.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutOfStockLine {
    pub vendor: String,
    pub item_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mpn: Option<String>,
    pub quantity: usize,
    pub order_quantity: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggested_alternates: Vec<String>,
}

/// Explicit unquoted / unpriced line surfaced for buyer action.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnquotedLine {
    pub vendor: String,
    pub item_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mpn: Option<String>,
    pub quantity: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub reason: String,
}

/// Deterministic procurement optimization & diagnostics block attached to [`OrderPacket`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProcurementOptimization {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub price_break_opportunities: Vec<PriceBreakSuggestion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternate_suggestions: Vec<AlternateSuggestion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consolidation_opportunities: Vec<VendorConsolidation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub out_of_stock_items: Vec<OutOfStockLine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unquoted_items: Vec<UnquotedLine>,
}

impl ProcurementOptimization {
    pub fn is_empty(&self) -> bool {
        self.price_break_opportunities.is_empty()
            && self.alternate_suggestions.is_empty()
            && self.consolidation_opportunities.is_empty()
            && self.out_of_stock_items.is_empty()
            && self.unquoted_items.is_empty()
    }
}

/// What an order packet is no answer to.
pub const NOT_CHECKED: &str = "Strength, wiring and motion are not checked here: ink check FILE --stage proof does.";

impl OrderPacketSummary {
    /// What is known of the cost, and of how many lines nothing is: never the machine's cost while one is missing.
    pub fn cost_note(&self) -> Option<String> {
        let (known, all) = self.category_breakdown.iter().fold((0, 0), |(known, all), row| (known + row.priced_lines, all + row.priced_lines + row.unpriced_lines));
        let usd = round_money(self.live_priced_usd + self.observed_catalog_usd);
        let sums = (usd > 0.0 || self.non_usd_subtotals.is_empty()).then(|| format!("${usd:.2}"));
        let sums = sums.into_iter().chain(self.non_usd_subtotals.iter().map(|(cur, amt)| format!("{amt:.2} {cur}"))).collect::<Vec<_>>().join(" + ");
        match (all, all - known) {
            (0, _) => None,
            (_, 0) if self.unclassified_parts == 0 && self.not_laid.is_empty() => Some(format!("{sums} for all {all} lines, before shipping and tax")),
            (_, 0) => Some(format!("{sums} for the {all} lines in this order, and more for what is not in it")),
            (_, left) if known == 0 => Some(format!("not known: none of the {left} lines has a price")),
            (_, left) => Some(format!("{sums} for {known} of {all} lines; {left} {} no price, so this is not what the machine costs", if left == 1 { "has" } else { "have" })),
        }
    }

    pub fn procurement_hold(&self) -> Option<String> {
        if self.ready_to_procure {
            return None;
        }
        let hold = if self.ready_to_order { "Ready to order · prices not all known" } else { "Procurement on hold" };
        // (count, reason for one, reason for several)
        let reasons = [
            (self.unpriced_lines, "unpriced", "unpriced"),
            (self.unmatched_vendor_lines.saturating_sub(self.purchase_holds + self.unsaid_make_lines), "without a vendor", "without a vendor"),
            (self.unsaid_make_lines, "to make, with something the design leaves open", "to make, with something the design leaves open"),
            (self.missing_sku_lines, "without a vendor SKU", "without a vendor SKU"),
            (self.quote_required_handoffs, "handoff needs a quote", "handoffs need quotes"),
            (self.out_of_stock_lines, "out of stock", "out of stock"),
            (self.budgetary_handoffs, "budget estimate only", "budget estimates only"),
            (
                self.sheet_lines_to_review,
                "sheet line to review (countersinks and tapping were neither inferred nor requested)",
                "sheet lines to review (countersinks and tapping were neither inferred nor requested)",
            ),
            (self.purchase_holds, "substitution to verify", "substitutions to verify"),
            (self.preflight_failures, "failed check", "failed checks"),
            (self.unclassified_parts, "unclassified", "unclassified"),
            (self.not_laid.len(), "wire with no length to cut", "wires with no length to cut"),
        ];
        let details = reasons.into_iter().filter(|(n, ..)| *n > 0).map(|(n, one, many)| format!("{n} {}", if n == 1 { one } else { many })).collect::<Vec<_>>();
        if details.is_empty() && !self.order_complete && self.total_items_to_buy == 0 {
            return Some(format!("{hold} · no inventory to order or draw from stock"));
        }
        if details.is_empty() {
            return Some(format!("{hold} · verify availability and firm prices"));
        }
        Some(format!("{hold} · {}", details.join(", ")))
    }

    /// The warning every view of the packet leads with when design lines are missing from the
    /// order; `None` when nothing is.
    pub fn incomplete_headline(&self) -> Option<String> {
        let s = |n: usize| if n == 1 { "" } else { "s" };
        let units = match self.unclassified_units {
            0 => String::new(),
            u => format!(" ({u} unit{})", s(u)),
        };
        let (lines, wires) = (self.unclassified_parts, self.not_laid.len());
        let mut out = Vec::new();
        if lines > 0 {
            out.push(format!("{lines} unclassified design line{}{units}", s(lines)));
        }
        if wires > 0 {
            out.push(format!("{wires} wire{} with no length to cut ({}),", s(wires), self.not_laid.join(", ")));
        }
        (!out.is_empty()).then(|| format!("INCOMPLETE ORDER: {} excluded — NOT in this order", out.join(" and ")))
    }
}

/// A part `ink bom` could not classify. It is in no handoff, so the order stays incomplete until
/// one of its `fixes` is applied and the plan is rerun.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnclassifiedNeed {
    pub id: String,
    pub name: String,
    pub quantity: usize,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instance_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixes: Vec<crate::bom::UnclassifiedFix>,
}

impl From<&crate::bom::UnclassifiedPart> for UnclassifiedNeed {
    fn from(p: &crate::bom::UnclassifiedPart) -> Self {
        Self { id: p.id.clone(), name: p.name.clone(), quantity: p.quantity, reason: p.reason.clone(), instance_paths: p.instance_paths.clone(), fixes: p.fixes.clone() }
    }
}

/// Top-level Order Packet produced by `ink buy plan <file.ink>`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OrderPacket {
    pub summary: OrderPacketSummary,
    pub schema_version: String,
    pub assembly_name: String,
    pub source_file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_with: Option<crate::bom::command::MadeWith>,
    pub live_network_used: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bench_subtracted: Option<BenchSubtraction>,
    pub handoffs: Vec<ProcurementHandoff>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_fabrication: Vec<ProcurementHandoff>,
    /// Parts in no handoff (see [`UnclassifiedNeed`]), with how to fix each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unclassified: Vec<UnclassifiedNeed>,
    /// Wire & ribbon harness cut list carried from `ink bom` (scaled by `batch_units`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harness_cut_list: Vec<crate::bom::HarnessCutEntry>,
    /// Deterministic price-break, alternate-part, consolidation, and out-of-stock/unquoted diagnostics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optimization: Option<ProcurementOptimization>,
    pub safety: SafetyInvariant,
}

pub use ink_bom_schema::round_money;

impl ProcurementHandoff {
    pub fn partial_coverage(&self) -> bool {
        self.preflight.missing_export
            || matches!(&self.handoff,HandoffAction::OpenCartUrl{unresolved_skus,..} if !unresolved_skus.is_empty() || self.preflight.status==PreflightStatus::Fail)
    }

    fn capabilities(&self) -> crate::adapter::VendorCapabilities {
        static BUILTINS: std::sync::LazyLock<Vec<crate::adapter::VendorDescriptor>> = std::sync::LazyLock::new(|| crate::default_registry().descriptors());
        BUILTINS.iter().find(|d| d.id == self.adapter).map(|d| d.capabilities).unwrap_or_default()
    }

    pub(crate) fn workflow(&self) -> &'static str {
        if self.preflight.credentials_required {
            return "credentials_required";
        }
        match &self.handoff {
            HandoffAction::OpenCartUrl { .. } | HandoffAction::OpenCheckoutUrl { .. } => "cart_link",
            HandoffAction::CopyOrderPad { .. } => "bulk_order_list",
            _ if self.capabilities().budget_estimate => "budget_estimate",
            _ if self.capabilities().live_quote && !self.capabilities().catalog_price && self.adapter != "craftcloud_api" => "automated_quote",
            HandoffAction::UploadBundle { .. } => "manual_upload",
            _ if self.adapter == "manual_fabrication" => "manual_upload",
            _ => "catalog_links",
        }
    }

    fn sheet_ops_review(&self) -> bool {
        self.items.iter().any(|i| i.sheet_ops_review)
    }
}

// Compute the wire contract from the final handoff, after fallback, stock and batch processing.
impl Serialize for ProcurementHandoff {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = s.serialize_map(None)?;
        macro_rules! field {
            ($($name:ident),*) => { $(map.serialize_entry(stringify!($name), &self.$name)?;)* }
        }
        field!(rung, vendor, adapter, preflight, pricing, handoff, items, safety);
        let workflow = self.workflow();
        let missing =
            if matches!(workflow, "bulk_order_list" | "catalog_links") || self.capabilities().catalog_price { self.items.iter().filter(|i| i.unnumbered()).count() } else { 0 };
        let mut holds: Vec<&str> = self.items.iter().filter_map(|i| i.purchase_hold.as_deref()).collect();
        for (blocked, reason) in [
            (self.preflight.credentials_required, "credentials_required"),
            (self.partial_coverage(), "partial_coverage"),
            (self.preflight.missing_export, "missing_export"),
            (self.sheet_ops_review(), "sheet_ops_review"),
            (self.preflight.status == PreflightStatus::Fail, "preflight_failed"),
            (missing > 0, "missing_sku"),
            (self.items.iter().any(|i| i.in_stock == Some(false)), "out_of_stock"),
            (self.pricing.unpriced_items > 0 || self.pricing.freshness == PriceFreshness::QuoteRequired, "quote_required"),
            (self.pricing.freshness == PriceFreshness::BudgetaryEstimate, "budget_estimate"),
        ] {
            if blocked {
                holds.push(reason)
            }
        }
        let price_kind = match self.pricing.freshness {
            PriceFreshness::BudgetaryEstimate => "budget_estimate",
            PriceFreshness::ObservedCatalog => "catalog_estimate",
            PriceFreshness::LiveQuote => "live_quote",
            PriceFreshness::LiveStorePrice => "live_store_price",
            PriceFreshness::QuoteRequired => "quote_required",
        };
        map.serialize_entry("capabilities", &self.capabilities())?;
        map.serialize_entry("workflow", workflow)?;
        map.serialize_entry("credentials_required", &self.preflight.credentials_required)?;
        map.serialize_entry("partial_coverage", &self.partial_coverage())?;
        map.serialize_entry("readiness", if holds.is_empty() { "ready" } else { "on_hold" })?;
        map.serialize_entry("holds", &holds)?;
        map.serialize_entry("missing_sku_count", &missing)?;
        map.serialize_entry("sheet_ops_review", &self.sheet_ops_review())?;
        map.serialize_entry("price_kind", price_kind)?;
        map.serialize_entry("quote_expires_at", &self.pricing.expires_at)?;
        map.end()
    }
}
