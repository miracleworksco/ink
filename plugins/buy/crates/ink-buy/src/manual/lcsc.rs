//! LCSC BOM import. Only supplier codes identify parts, never free-form descriptions.
use crate::adapter::{AdapterContext, OrderFormat, QuoteRequest, QuoteResponse, VendorAuth, VendorCapabilities, VendorCategory, VendorDescriptor};
use crate::bom::{BuyCategory, VendorGroup};
use crate::catalog::{buy_item_to_observed_procurement_item, summarize_observed_pricing};
use crate::parts_ui::canonical_vendor;
use crate::schema::{HandoffAction, PreflightReport, ProcurementHandoff, Rung, SafetyInvariant};

pub struct Lcsc;
pub(crate) const FILENAME: &str = "lcsc-bom.csv";
const URL: &str = "https://www.lcsc.com/bom";

pub(super) fn valid(code: &str) -> bool {
    code.strip_prefix('C').is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

pub(crate) fn route(groups: &mut Vec<VendorGroup>, region: Option<&str>) {
    let mut parts = Vec::new();
    for group in groups.iter_mut() {
        let seller = canonical_vendor(&group.vendor);
        for mut item in group.items.extract_if(.., |item| {
            if seller == "LCSC" {
                return true;
            }
            if item.category != BuyCategory::Electronics {
                return false;
            }
            if region == Some("Asia / China")
                && let Some(offer) = item.alternate_suppliers.iter().find(|s| canonical_vendor(&s.vendor) == "LCSC" && s.sku.as_deref().is_some_and(valid))
            {
                item.sku = offer.sku.clone();
            } else if !item.sku.as_deref().is_some_and(valid) {
                return false;
            }
            // The previous supplier's pack sizes, links and prices do not transfer.
            item.price = None;
            item.order_cost = None;
            item.extended_cost = None;
            item.min_order_qty = None;
            item.pack_qty = None;
            item.packs_to_order = None;
            item.purchase_url = None;
            item.lookup_url = None;
            true
        }) {
            item.vendor = "LCSC".into();
            item.has_vendor = true;
            parts.push(item);
        }
        group.line_count = group.items.len();
        group.total_quantity = group.items.iter().map(|i| i.quantity).sum();
    }
    groups.retain(|g| !g.items.is_empty());
    if !parts.is_empty() {
        groups.push(VendorGroup {
            vendor: "LCSC".into(),
            matched_vendor: true,
            line_count: parts.len(),
            total_quantity: parts.iter().map(|i| i.quantity).sum(),
            items: parts,
            ..Default::default()
        });
    }
}

impl OrderFormat for Lcsc {
    fn descriptor(&self) -> VendorDescriptor {
        VendorDescriptor {
            categories: &[VendorCategory::ElectronicComponents],
            canonical_vendors: &["LCSC"],
            capabilities: VendorCapabilities { bulk_order_pad: true, ..Default::default() },
            endpoint: Some(URL),
            ..VendorDescriptor::new("lcsc", "LCSC", Rung::Rung2, "Bulk electronic components BOM import.", VendorAuth::keyless("Generates a local CSV."))
        }
    }

    fn quote(&self, req: &QuoteRequest<'_>, _: &AdapterContext<'_>) -> Result<QuoteResponse, String> {
        let QuoteRequest::Cots(group) = req else { return Err(req.unsupported(self.id())) };
        let mut csv = csv::Writer::from_writer(Vec::new());
        csv.write_record(["LCSC Part Number", "Quantity", "Customer Part Number"]).map_err(|e| e.to_string())?;
        let mut paste = Vec::new();
        let mut errors = Vec::new();
        for item in &group.items {
            if let Some(reason) = &item.purchase_hold {
                errors.push(format!("{} omitted from LCSC import (on hold: {reason}).", item.name));
                continue;
            }
            let Some(code) = item.sku.as_deref().map(str::trim).filter(|c| valid(c)).or_else(|| item.mpn.as_deref().map(str::trim).filter(|c| valid(c))) else {
                errors.push(format!("{} omitted from LCSC import. Supply a C-number such as C25804.", item.name));
                continue;
            };
            let qty = item.order_quantity().checked_mul(item.effective_pack_qty().unwrap_or(1)).ok_or("LCSC quantity overflow")?;
            let raw_customer = item.mpn.as_deref().map(str::trim).filter(|s| *s != code && !crate::bom::missing_identifier(s)).unwrap_or("");
            let customer = crate::bom::sanitize_csv_cell(raw_customer);
            csv.write_record([code, &qty.to_string(), customer.as_ref()]).map_err(|e| e.to_string())?;
            paste.push(format!("{code}\t{qty}"));
        }
        let csv_content = String::from_utf8(csv.into_inner().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        if paste.len() > 800 || csv_content.len() >= 4_000_000 {
            errors.push("Split the LCSC BOM into uploads of at most 800 lines and under 4 MB each.".into());
        }
        Ok(QuoteResponse::keyless(ProcurementHandoff {
            vendor: "LCSC".into(),
            adapter: self.id().into(),
            rung: self.rung(),
            preflight: PreflightReport::from_checks(vec![], vec![], vec![], errors),
            pricing: summarize_observed_pricing(&group.items),
            items: group.items.iter().map(buy_item_to_observed_procurement_item).collect(),
            handoff: HandoffAction::CopyOrderPad {
                format: "lcsc_bom".into(),
                paste_text: paste.join("\n"),
                csv_content,
                filename: FILENAME.into(),
                upload_url: URL.into(),
                instructions: "Import the CSV at LCSC and review matches, quantities, stock and prices. Exclude parts supplied by your assembler.".into(),
            },
            safety: SafetyInvariant::enforced(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bom::BuyItem;

    #[test]
    fn lcsc_csv_neutralizes_formula_injection_and_skips_held_items() {
        let group = VendorGroup {
            vendor: "LCSC".into(),
            matched_vendor: true,
            line_count: 2,
            total_quantity: 12,
            items: vec![
                BuyItem {
                    id: "r1".into(),
                    name: "10k resistor".into(),
                    vendor: "LCSC".into(),
                    has_vendor: true,
                    sku: Some("C25804".into()),
                    mpn: Some("=HYPERLINK(\"https://evil.test\",\"R10K\")".into()),
                    quantity: 10,
                    ..Default::default()
                },
                BuyItem {
                    id: "r2".into(),
                    name: "Held part".into(),
                    vendor: "LCSC".into(),
                    has_vendor: true,
                    sku: Some("C12345".into()),
                    quantity: 2,
                    purchase_hold: Some("unverified".into()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let resp = Lcsc.quote(&QuoteRequest::Cots(&group), &AdapterContext::offline()).unwrap();
        let HandoffAction::CopyOrderPad { csv_content, paste_text, .. } = resp.handoff.handoff else { panic!() };
        assert_eq!(paste_text, "C25804\t10");
        assert!(csv_content.contains("C25804,10,\"'=HYPERLINK(\"\"https://evil.test\"\",\"\"R10K\"\")\""), "{csv_content}");
        assert!(!csv_content.contains("C12345"), "{csv_content}");
        assert!(resp.handoff.preflight.errors.iter().any(|e| e.contains("on hold")), "{:?}", resp.handoff.preflight.errors);
    }
}
