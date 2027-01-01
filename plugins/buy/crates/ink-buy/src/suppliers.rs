//! Wire types shared with the supplier service. Build requests from an allowlist: the
//! project, source paths, inventory, design notes, images and user names stay here.
use crate::adapter::{AdapterContext, CustomFabRequest, QuoteRequest, QuoteResponse, VendorDescriptor, VendorRegistry};
use crate::bom::{BuyItem, VendorGroup};
use crate::catalog::{buy_item_to_observed_procurement_item, observed_order_cost};
use crate::schema::{HandoffAction, PriceFreshness, ProcurementHandoff, SafetyInvariant};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Read;

pub const MAX_REQUEST_BYTES: usize = 24 << 20;
pub const MAX_CAD_BYTES: usize = 17 << 20;
pub const MAX_STOCK_LINES: usize = 512;
pub const MAX_PARTS: usize = 100;

/// An authenticated channel scoped to one explicit supplier action.
pub trait Suppliers: Sync {
    fn send(&self, request: &Request) -> Result<serde_json::Value, String>;
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Vendors {},
    Catalog {
        vendors: Vec<String>,
        groups: Vec<StockGroup>,
    },
    Quote {
        vendor: String,
        preflight: bool,
        /// Independent prices in order, with no combined cart or shared minimum.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        separate: bool,
        items: Vec<Part>,
    },
}

/// Supplies the client with routable services, without revealing any credentials.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Availability {
    pub configured: Vec<String>,
    pub keyless: Vec<String>,
    pub live_quotable: Vec<String>,
    pub read_only: bool,
}

impl Default for Availability {
    fn default() -> Self {
        // Local preparation can select a process and file format without calling Ink.
        Self { configured: Vec::new(), keyless: Vec::new(), live_quotable: Vec::new(), read_only: true }
    }
}

impl Availability {
    pub fn enables(&self, id: &str) -> bool {
        match id {
            "craftcloud_api" | "fabworks_mcp" | "digikey_api" | "mouser_api" => self.configured.iter().any(|v| v == id),
            _ => true,
        }
    }

    pub fn supports(&self, id: &str) -> bool {
        self.configured.iter().chain(&self.keyless).any(|name| name == id)
    }

    pub fn discover(service: &dyn Suppliers) -> Result<Self, String> {
        let result: Self = serde_json::from_value(service.send(&Request::Vendors {})?).map_err(|_| "Unexpected Ink supplier directory.")?;
        if !result.read_only {
            return Err("This supplier service does not guarantee human approval for checkout.".into());
        }
        Ok(result)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StockGroup {
    pub vendor: String,
    pub matched: bool,
    pub items: Vec<Stock>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stock {
    pub line: usize,
    pub sku: Option<String>,
    pub mpn: Option<String>,
    pub manufacturer: Option<String>,
    pub quantity: usize,
    pub pack: Option<usize>,
    pub packs_to_order: Option<usize>,
    pub minimum: Option<usize>,
    pub alternates: Vec<(String, String)>,
}

#[derive(Serialize, Deserialize)]
pub struct CatalogReply {
    /// A failed check can still carry useful prices from other suppliers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unavailable: bool,
    pub handoffs: Vec<ProcurementHandoff>,
    pub alternates: Vec<LiveAlternate>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub spec: CustomFabRequest,
    pub cad: Option<Cad>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cad {
    pub format: String,
    pub data: String,
}

pub fn accepts_file(vendor: &str, format: &str) -> bool {
    match vendor {
        "oshcut_mcp" => matches!(format, "step" | "stp" | "dxf"),
        "fabworks_mcp" => matches!(format, "step" | "stp"),
        "slant3d_mcp" => format == "stl",
        _ => false,
    }
}

impl Part {
    fn prepare(vendor: &str, part: &CustomFabRequest, remaining: &mut usize) -> Result<Self, String> {
        let cad = if let Some(path) = &part.cad_file
            && matches!(vendor, "oshcut_mcp" | "fabworks_mcp" | "slant3d_mcp")
        {
            let format = path.extension().and_then(|x| x.to_str()).unwrap_or_default().to_ascii_lowercase();
            if !accepts_file(vendor, &format) {
                return Err(format!("Unsupported CAD format for {vendor}."));
            }
            let file = std::fs::File::open(path).map_err(|e| format!("Cannot read selected CAD file: {e}"))?;
            if !file.metadata().is_ok_and(|m| m.is_file()) {
                return Err("Select a regular CAD file.".into());
            }
            let mut bytes = Vec::new();
            file.take(*remaining as u64 + 1).read_to_end(&mut bytes).map_err(|e| format!("Cannot read selected CAD file: {e}"))?;
            *remaining = remaining.checked_sub(bytes.len()).ok_or("The selected files exceed 17 MiB. Split the quote into smaller batches.")?;
            if bytes.is_empty() {
                return Err("The selected CAD file is empty.".into());
            }
            Some(Cad { format, data: STANDARD.encode(bytes) })
        } else {
            None
        };
        // These fields are also excluded from serde. Never pass a filesystem path to a service.
        let spec = CustomFabRequest { cad_file: None, make_file: None, part_name: String::new(), line_id: String::new(), ..part.clone() };
        Ok(Self { spec, cad })
    }
}

fn check_hand_off(h: &ProcurementHandoff) -> Result<(), String> {
    if h.safety != SafetyInvariant::enforced() || matches!(h.handoff, HandoffAction::CopyOrderPad { .. }) {
        return Err("The quote did not preserve manual checkout.".into());
    }
    Ok(())
}

pub(crate) fn quote(service: &dyn Suppliers, d: &VendorDescriptor, request: &QuoteRequest<'_>, preflight: bool) -> Result<QuoteResponse, String> {
    let parts: &[CustomFabRequest] = match request {
        QuoteRequest::Cots(group) if d.capabilities.catalog_price => {
            // A direct SKU request uses the same stock-only channel as a price refresh.
            let registry = crate::default_registry();
            let ctx = AdapterContext::live(service, Availability { configured: vec![d.id.into()], ..Default::default() }).with_live_vendors(vec![d.id]);
            let mut warnings = HashMap::new();
            let (mut results, _) = catalog(service, std::slice::from_ref(*group), &registry, &ctx, &mut warnings)?;
            return results
                .pop()
                .map(|handoff| QuoteResponse { handoff, auth_status: crate::adapter::AuthStatus::Configured { source: "ink".into() } })
                .ok_or_else(|| warnings.into_values().flatten().next().unwrap_or_else(|| "The supplier did not return a quote.".into()));
        }
        QuoteRequest::Custom(part) => std::slice::from_ref(*part),
        QuoteRequest::CustomBatch(parts) => parts,
        _ => return Err(request.unsupported(d.id)),
    };
    if parts.is_empty() || parts.len() > MAX_PARTS {
        return Err(format!("Select 1 to {MAX_PARTS} fabrication parts."));
    }
    let mut remaining = MAX_CAD_BYTES;
    let items = parts.iter().map(|p| Part::prepare(d.id, p, &mut remaining)).collect::<Result<_, _>>()?;
    let reply = service.send(&Request::Quote { vendor: d.id.to_owned(), preflight, separate: false, items })?;
    restore_quote(reply, d.id, parts, 0)
}

/// A shop may need an exchange shared by every part (for example its available
/// materials). Ask for independent prices together, keeping each result separate.
pub(crate) fn quote_each(service: &dyn Suppliers, vendor: &str, parts: &[CustomFabRequest]) -> Vec<Result<ProcurementHandoff, String>> {
    let mut answers = Vec::with_capacity(parts.len());
    while answers.len() < parts.len() {
        let start = answers.len();
        let mut items = Vec::new();
        let mut remaining = MAX_CAD_BYTES;
        for part in parts[start..].iter().take(MAX_PARTS) {
            match Part::prepare(vendor, part, &mut remaining) {
                Ok(item) => items.push(item),
                Err(error) => {
                    // Close this batch, then handle a missing or oversize file on its own.
                    if items.is_empty() {
                        answers.push(Err(error));
                    }
                    break;
                }
            }
        }
        if items.is_empty() {
            continue;
        }
        let n = items.len();
        let request = Request::Quote { vendor: vendor.into(), preflight: false, separate: n > 1, items };
        let quotes = service.send(&request).and_then(|reply| {
            if n == 1 {
                return Ok(vec![reply]);
            }
            reply.get("quotes").and_then(|q| q.as_array()).filter(|q| q.len() == n).cloned().ok_or_else(|| "Incomplete fabrication quotes from Ink.".into())
        });
        match quotes {
            Ok(values) => {
                answers.extend(values.into_iter().enumerate().map(|(i, value)| restore_quote(value, vendor, std::slice::from_ref(&parts[start + i]), i).map(|r| r.handoff)))
            }
            Err(e) => answers.extend(std::iter::repeat_n(Err(e), n)),
        }
    }
    answers
}

fn restore_quote(reply: serde_json::Value, vendor: &str, parts: &[CustomFabRequest], offset: usize) -> Result<QuoteResponse, String> {
    if reply["unavailable"] == true {
        return Err(match reply["reason"].as_str() {
            Some("timeout") => "Operation timed out at the supplier.",
            Some("service") => "Supplier unavailable (HTTP 503).",
            Some("rate_limit") => "The supplier rate-limited this quote (HTTP 429). Try again later.",
            _ => "The supplier could not quote these parts.",
        }
        .into());
    }
    let mut response: QuoteResponse = serde_json::from_value(reply).map_err(|_| "Invalid fabrication quote from Ink.")?;
    let h = &mut response.handoff;
    check_hand_off(h)?;
    if h.adapter != vendor || h.items.len() != parts.len() {
        return Err("The quote covers a different supplier or number of parts.".into());
    }
    let mut labels = HashMap::new();
    for (index, (item, part)) in h.items.iter_mut().zip(parts).enumerate() {
        let id = part_id(index + offset);
        if item.id != id || item.quantity != part.quantity {
            return Err("The quote does not match the requested parts and quantities.".into());
        }
        if let Some(path) = &part.cad_file
            && let (Some(name), Some(ext)) = (path.file_name(), path.extension().and_then(|s| s.to_str()))
        {
            labels.insert(format!("{id}.{}", ext.to_ascii_lowercase()), name.to_string_lossy().into_owned());
        }
        labels.insert(id, part.part_name.clone());
        item.id = part.identity().to_owned();
        item.name = part.part_name.clone();
    }
    restore_labels(h, &labels);
    // Only local files can appear in a manual packet. Never interpret server-provided paths.
    if let HandoffAction::UploadBundle { files, configurator_steps, .. } = &mut h.handoff {
        files.clear();
        if h.pricing.freshness == PriceFreshness::QuoteRequired {
            *files = parts.iter().flat_map(|part| crate::adapter::handoff::bundle_files(part, "Review before manual upload")).collect();
            configurator_steps.extend(crate::adapter::handoff::export_steps(parts));
        }
    }
    Ok(response)
}

/// Substitute complete, opaque labels once, in human-readable text only. A local
/// name may itself look like a label. Neither URLs nor supplier IDs are rewritten.
fn restore_labels(h: &mut ProcurementHandoff, labels: &HashMap<String, String>) {
    let restore = |text: &mut String| {
        let mut out = String::new();
        let mut copied = 0;
        let mut start = 0;
        for token in text.split_inclusive(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '.')) {
            let word = token.trim_end_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_');
            if let Some(name) = labels.get(word) {
                out.push_str(&text[copied..start]);
                out.push_str(name);
                copied = start + word.len();
            }
            start += token.len();
        }
        if copied > 0 {
            out.push_str(&text[copied..]);
            *text = out;
        }
    };
    let p = &mut h.preflight;
    for text in p
        .errors
        .iter_mut()
        .chain(&mut p.warnings)
        .chain(p.cited_rules.iter_mut().filter_map(|r| r.detail.as_mut()))
        .chain(p.measured_facts.iter_mut().map(|f| &mut f.value))
        .chain(h.items.iter_mut().flat_map(|i| &mut i.notes))
        .chain(&mut h.pricing.note)
    {
        restore(text);
    }
    match &mut h.handoff {
        HandoffAction::OpenLinks { links, instructions } => {
            for link in links {
                if let Some(name) = labels.get(&link.name) {
                    link.name.clone_from(name);
                }
            }
            restore(instructions);
        }
        HandoffAction::UploadBundle { configurator_steps, instructions, .. } => {
            for step in configurator_steps {
                restore(step);
            }
            restore(instructions);
        }
        HandoffAction::OpenCheckoutUrl { instructions, .. } | HandoffAction::OpenCartUrl { instructions, .. } => restore(instructions),
        HandoffAction::CopyOrderPad { .. } => {}
    }
}

pub fn part_id(index: usize) -> String {
    format!("part-{}", index + 1)
}

pub fn stock_id(index: usize) -> String {
    format!("ink-stock-{}", index + 1)
}

/// A quote covers only purchasable stock. Assign numbers after subtracting inventory
/// so neither line names nor part identifiers used inside the design have to travel.
pub(crate) fn catalog(
    service: &dyn Suppliers,
    groups: &[VendorGroup],
    registry: &VendorRegistry,
    ctx: &AdapterContext<'_>,
    warnings: &mut HashMap<String, Vec<String>>,
) -> Result<(Vec<ProcurementHandoff>, Vec<LiveAlternate>), String> {
    let mut sources = Vec::new();
    let mut selected = Vec::new();
    for g in groups {
        let adapter = registry.resolve_cots(&g.vendor);
        let direct = adapter.capabilities().catalog_price && ctx.live_for(adapter.id());
        let distributor = |id: &str| ctx.live_for(id) && ctx.available.enables(id);
        // A shop-specific check covers only the lines assigned to that shop.
        let fallback = ctx.live_vendors.is_none() && adapter.id() == registry.fallback().id() && (distributor("digikey_api") || distributor("mouser_api"));
        if !direct && !fallback {
            continue;
        }
        let mut items = Vec::new();
        for i in &g.items {
            if i.purchase_hold.is_some() || i.is_cuts() || (fallback && g.matched_vendor && observed_order_cost(i).is_some()) {
                continue;
            }
            let alternates: Vec<_> = i
                .alternate_suppliers
                .iter()
                .filter_map(|a| {
                    let id = registry.resolve_cots(&a.vendor).id();
                    if ctx.live_vendors.is_some() || !matches!(id, "digikey_api" | "mouser_api") || !distributor(id) {
                        return None;
                    }
                    Some((id.to_owned(), a.sku.clone()?))
                })
                .collect();
            if i.sku.is_none() && i.mpn.is_none() && alternates.is_empty() {
                continue;
            }
            let line = sources.len();
            items.push(Stock {
                line,
                sku: i.sku.clone(),
                mpn: i.mpn.clone(),
                manufacturer: i.manufacturer.clone(),
                quantity: i.quantity,
                pack: i.effective_pack_qty(),
                packs_to_order: i.packs_to_order.filter(|n| *n > 0),
                minimum: i.min_order_qty,
                alternates,
            });
            sources.push((i, g.vendor.as_str(), adapter.id()));
        }
        if !items.is_empty() {
            selected.push(StockGroup { vendor: adapter.id().into(), matched: g.matched_vendor, items });
        }
    }
    if sources.is_empty() {
        return Ok((vec![], vec![]));
    }
    if sources.len() > MAX_STOCK_LINES {
        return Err(format!("Check at most {MAX_STOCK_LINES} stock lines at once."));
    }
    let vendors =
        ctx.live_vendors.iter().flatten().filter(|id| registry.find_by_name(id).is_some_and(|shop| shop.capabilities().catalog_price)).map(|id| (*id).to_owned()).collect();
    let mut reply: CatalogReply = serde_json::from_value(service.send(&Request::Catalog { vendors, groups: selected })?).map_err(|_| "Invalid stock report from Ink.")?;
    let labels = sources.iter().enumerate().map(|(line, (item, _, _))| (stock_id(line), item.name.clone())).collect();
    let source = |id: &str| -> Result<(&BuyItem, &str, &str), String> {
        id.parse::<usize>().ok().and_then(|index| sources.get(index)).copied().ok_or_else(|| "Stock report returned an unknown line.".into())
    };
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for mut h in reply.handoffs {
        check_hand_off(&h)?;
        let fallback = h.adapter == registry.fallback().id();
        if !fallback && (!ctx.live_for(&h.adapter) || !registry.find_by_name(&h.adapter).is_some_and(|v| v.capabilities().catalog_price)) {
            return Err("A different supplier returned a stock report.".into());
        }
        restore_labels(&mut h, &labels);
        if fallback && let Some(first) = h.items.first() {
            warnings.insert(source(&first.id)?.0.id.clone(), std::mem::take(&mut h.preflight.warnings));
        }
        for item in &mut h.items {
            let (i, vendor, original) = source(&item.id)?;
            if !seen.insert(item.id.clone()) || i.quantity != item.quantity {
                return Err("Stock report does not match the requested quantities.".into());
            }
            if fallback {
                continue;
            }
            if h.adapter == original
                && matches!(original, "shopify_wcp" | "shopify_andymark")
                && ((i.effective_pack_qty().is_some() && item.order_quantity < i.order_quantity()) || item.order_quantity < i.packs_to_order.unwrap_or(0))
            {
                return Err("The store cart does not cover the required pack quantity.".into());
            }
            if h.adapter != original {
                if !matches!(h.adapter.as_str(), "digikey_api" | "mouser_api") || item.in_stock != Some(true) || item.price_freshness != PriceFreshness::LiveStorePrice {
                    return Err("The supplier did not confirm an in-stock replacement.".into());
                }
                item.notes.push(format!("Matched live at {} by exact part number (BOM vendor: {vendor}).", h.vendor));
            }
            item.id.clone_from(&i.id);
            item.name.clone_from(&i.name);
            item.instance_paths.clone_from(&i.instance_paths);
            item.design_notes.clone_from(&i.design_notes);
            item.shop_prep.clone_from(&i.shop_prep);
            item.or_equal.clone_from(&i.or_equal);
            if item.image_url.is_none() {
                item.image_url.clone_from(&i.image_url);
            }
            if item.url.is_none()
                && let Some((url, direct)) = i.best_url()
            {
                item.url = Some(url.to_owned());
                if let HandoffAction::OpenLinks { links, .. } = &mut h.handoff {
                    links.push(crate::schema::ItemLink {
                        name: i.name.clone(),
                        sku: i.sku.clone(),
                        quantity: item.order_quantity,
                        url: url.to_owned(),
                        is_direct_product_url: direct,
                    });
                }
            }
            // A distributor can confirm stock without quoting a price. Keep its
            // stock and product link and restore only the original price evidence.
            if item.price_freshness == PriceFreshness::QuoteRequired && item.order_quantity == i.order_quantity() && observed_order_cost(i).is_some() {
                let snapshot = buy_item_to_observed_procurement_item(i);
                item.price_freshness = snapshot.price_freshness;
                item.order_cost = snapshot.order_cost;
                item.unit_price = snapshot.unit_price;
                item.observed_at = snapshot.observed_at;
                item.price_note = snapshot.price_note;
                item.currency = snapshot.currency;
                item.order_note = snapshot.order_note;
            }
        }
        if !fallback {
            if matches!(h.adapter.as_str(), "digikey_api" | "mouser_api") {
                h.pricing = crate::catalog::summarize_live_items(&h.items, &h.vendor);
            }
            result.push(h);
        }
    }
    if seen.len() != sources.len() {
        return Err("Stock report is incomplete.".into());
    }
    for alt in &mut reply.alternates {
        alt.item_id = source(&alt.item_id)?.0.id.clone();
    }
    Ok((result, reply.alternates))
}
/// A live distributor quote that lost to a cheaper or in-stock winning distributor for the same line.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct LiveAlternate {
    pub item_id: String,
    pub alt_vendor: String,
    pub alt_sku: Option<String>,
    pub alt_url: Option<String>,
    pub alt_order_qty: usize,
    pub alt_order_cost: Option<f64>,
    pub alt_currency: Option<String>,
    pub alt_in_stock: Option<bool>,
}
