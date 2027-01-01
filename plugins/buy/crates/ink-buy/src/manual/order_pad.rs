//! Rung 2 structured bulk/order-pad handoffs for vendors with fast paste/CSV upload flows:
//! - **McMaster-Carr**: Order Pad paste buffer (`SKU\tQTY`) + CSV (`Part Number,Quantity,Description`)
//! - **goBILDA**: Bulk/Quick Order SKU/qty rows + CSV
//! - **ServoCity**: Bulk/Quick Order SKU/qty rows + CSV
//! - **Thorlabs**: Rapid Order CSV (`ItemNumber,Quantity`)

use std::fmt::Write;

use crate::adapter::{AdapterContext, OrderFormat, QuoteRequest, QuoteResponse, VendorAuth, VendorCapabilities, VendorCategory, VendorDescriptor};
use crate::bom::{VendorGroup, csv_escape_cell, missing_identifier, order_pad};
use crate::catalog::{buy_item_to_observed_procurement_item, summarize_observed_pricing};
use crate::schema::{HandoffAction, MeasuredFact, PreflightReport, ProcurementHandoff, Rung, SafetyInvariant};

#[derive(Clone, Copy, Debug)]
pub enum OrderPadKind {
    McMasterCarr,
    GoBilda,
    ServoCity,
    Thorlabs,
}

pub struct OrderPad {
    kind: OrderPadKind,
}

impl OrderPad {
    pub fn mcmaster_carr() -> Self {
        Self { kind: OrderPadKind::McMasterCarr }
    }

    pub fn gobilda() -> Self {
        Self { kind: OrderPadKind::GoBilda }
    }

    pub fn servocity() -> Self {
        Self { kind: OrderPadKind::ServoCity }
    }

    pub fn thorlabs() -> Self {
        Self { kind: OrderPadKind::Thorlabs }
    }

    fn upload_url(&self) -> &'static str {
        match self.kind {
            OrderPadKind::McMasterCarr => order_pad::MCMASTER,
            OrderPadKind::GoBilda => order_pad::GOBILDA,
            OrderPadKind::ServoCity => order_pad::SERVOCITY,
            OrderPadKind::Thorlabs => order_pad::THORLABS,
        }
    }

    pub(crate) fn filename(&self) -> &'static str {
        match self.kind {
            OrderPadKind::McMasterCarr => "order-pad-mcmaster-carr.csv",
            OrderPadKind::GoBilda => "bulk-order-gobilda.csv",
            OrderPadKind::ServoCity => "bulk-order-servocity.csv",
            OrderPadKind::Thorlabs => "rapid-order-thorlabs.csv",
        }
    }

    fn format_label(&self) -> &'static str {
        match self.kind {
            OrderPadKind::McMasterCarr => "mcmaster_order_pad_tsv",
            OrderPadKind::GoBilda => "gobilda_bulk_order",
            OrderPadKind::ServoCity => "servocity_bulk_order",
            OrderPadKind::Thorlabs => "thorlabs_rapid_order_csv",
        }
    }
}

impl OrderFormat for OrderPad {
    fn descriptor(&self) -> VendorDescriptor {
        let (id, display_name, vendors, description): (_, _, &'static [&'static str], _) = match self.kind {
            OrderPadKind::McMasterCarr => ("order_pad_mcmaster", "McMaster-Carr (Order Pad)", &["McMaster-Carr"], "McMaster-Carr Order Pad paste buffer (SKU<TAB>QTY) + CSV."),
            OrderPadKind::GoBilda => ("order_pad_gobilda", "goBILDA (Bulk Order)", &["goBILDA"], "goBILDA Bulk Order list for individual SKU and quantity fields."),
            OrderPadKind::ServoCity => ("order_pad_servocity", "ServoCity (Bulk Order)", &["ServoCity"], "ServoCity Bulk Order list for individual SKU and quantity fields."),
            OrderPadKind::Thorlabs => ("order_pad_thorlabs", "Thorlabs (Rapid Order)", &["Thorlabs"], "Thorlabs Rapid Order CSV (ItemNumber,Quantity)."),
        };
        VendorDescriptor {
            categories: &[VendorCategory::MechanicalCots],
            canonical_vendors: vendors,
            capabilities: VendorCapabilities { bulk_order_pad: true, ..VendorCapabilities::default() },
            endpoint: Some(self.upload_url()),
            ..VendorDescriptor::new(id, display_name, Rung::Rung2, description, VendorAuth::keyless("No API key required; generates local bulk order-pad buffer and CSV."))
        }
    }

    fn quote(&self, req: &QuoteRequest<'_>, ctx: &AdapterContext<'_>) -> Result<QuoteResponse, String> {
        match req {
            QuoteRequest::Cots(group) => self.run_cots(group, ctx).map(QuoteResponse::keyless),
            other => Err(other.unsupported(self.id())),
        }
    }
}

impl OrderPad {
    fn run_cots(&self, group: &VendorGroup, _ctx: &AdapterContext<'_>) -> Result<ProcurementHandoff, String> {
        let items = group.items.iter().map(buy_item_to_observed_procurement_item).collect();
        let pricing = summarize_observed_pricing(&group.items);

        let (header, separator) = match self.kind {
            OrderPadKind::McMasterCarr => ("Part Number,Quantity,Description\n", '\t'),
            OrderPadKind::GoBilda | OrderPadKind::ServoCity => ("SKU,Quantity,Description\n", ','),
            OrderPadKind::Thorlabs => ("ItemNumber,Quantity\n", ','),
        };
        let mut paste_text = String::new();
        let mut csv_content = header.to_owned();
        let mut warnings = Vec::new();
        let mut ready_count = 0usize;

        for item in &group.items {
            if let Some(reason) = &item.purchase_hold {
                warnings.push(format!("Skipped '{}' from order pad (on hold: {reason}).", item.name));
                continue;
            }
            let order_qty = item.order_quantity();
            let raw_sku = item.sku.as_deref().map(str::trim).filter(|s| !missing_identifier(s)).or_else(|| item.mpn.as_deref().map(str::trim).filter(|s| !missing_identifier(s)));
            let Some(raw_sku) = raw_sku else {
                warnings.push(format!("Skipped '{}' from order pad: missing vendor SKU/MPN.", item.name));
                continue;
            };
            let clean_sku: String = raw_sku.chars().filter(|c| !c.is_control() && *c != ',').collect();
            if clean_sku.is_empty() {
                warnings.push(format!("Skipped '{}' from order pad: SKU contains only control/delimiter characters.", item.name));
                continue;
            }
            if ready_count > 0 {
                paste_text.push('\n');
            }
            ready_count += 1;
            write!(paste_text, "{clean_sku}{separator}{order_qty}").unwrap();
            write!(csv_content, "{},{order_qty}", csv_escape_cell(&clean_sku)).unwrap();
            if !matches!(self.kind, OrderPadKind::Thorlabs) {
                csv_content.push(',');
                csv_content.push_str(&csv_escape_cell(&item.name));
            }
            csv_content.push('\n');
        }

        let facts = vec![
            MeasuredFact {
                name: "order_pad_ready_lines".to_owned(),
                value: format!("{ready_count}/{}", group.items.len()),
                unit: Some("lines".to_owned()),
                source: "ink-bom".to_owned(),
            },
            MeasuredFact { name: "order_pad_format".to_owned(), value: self.format_label().to_owned(), unit: None, source: self.id().to_owned() },
        ];
        let preflight = PreflightReport::from_checks(facts, Vec::new(), warnings, Vec::new());

        let instructions = match self.kind {
            OrderPadKind::McMasterCarr => {
                "Open https://www.mcmaster.com/order/, paste the copied part list into Order Pad (or upload the CSV), verify pack pricing, and check out.".to_owned()
            }
            OrderPadKind::GoBilda => {
                "Open https://www.gobilda.com/bulk-order, enter each SKU and quantity in separate fields using the local list, review stock and pricing, and check out.".to_owned()
            }
            OrderPadKind::ServoCity => {
                "Open https://www.servocity.com/bulk-order, enter each SKU and quantity in separate fields using the local list, review stock and pricing, and check out."
                    .to_owned()
            }
            OrderPadKind::Thorlabs => "Open https://www.thorlabs.com/quickorder.cfm, paste or upload the Rapid Order CSV, verify pricing, and check out.".to_owned(),
        };

        Ok(ProcurementHandoff {
            rung: Rung::Rung2,
            vendor: group.vendor.clone(),
            adapter: self.id().to_owned(),
            preflight,
            pricing,
            handoff: HandoffAction::CopyOrderPad {
                format: self.format_label().to_owned(),
                paste_text: if matches!(self.kind, OrderPadKind::GoBilda | OrderPadKind::ServoCity) { String::new() } else { paste_text },
                csv_content,
                filename: self.filename().to_owned(),
                upload_url: self.upload_url().to_owned(),
                instructions,
            },
            items,
            safety: SafetyInvariant::enforced(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bom::{BuyItem, ObservedPrice, PriceBasis, VendorGroup};

    fn sample_group(vendor: &str, sku: Option<&str>, qty: usize, pack_qty: Option<usize>) -> VendorGroup {
        VendorGroup {
            vendor: vendor.to_owned(),
            matched_vendor: true,
            line_count: 1,
            total_quantity: qty,
            items: vec![BuyItem {
                id: "item-1".to_owned(),
                name: "M3x10 SHCS, Black-Oxide".to_owned(),
                vendor: vendor.to_owned(),
                has_vendor: true,
                sku: sku.map(str::to_owned),
                quantity: qty,
                pack_qty,
                packs_to_order: pack_qty.map(|p| qty.div_ceil(p)),
                price: Some(ObservedPrice {
                    currency: "USD".to_owned(),
                    basis: PriceBasis::Pack,
                    unit_price: Some(0.09),
                    pack_price: Some(9.00),
                    pack_qty,
                    observed_at: Some("2026-04-01".to_owned()),
                    note: None,
                }),
                extended_cost: Some(qty as f64 * 0.09),
                order_cost: Some(9.00),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn bulk_order_forms_require_individual_fields() {
        for (adapter, domain) in [(OrderPad::gobilda(), "gobilda"), (OrderPad::servocity(), "servocity")] {
            let h = adapter.handoff_cots(&sample_group(domain, Some("sku"), 2, None), &AdapterContext::offline()).unwrap();
            let HandoffAction::CopyOrderPad { upload_url, instructions, paste_text, .. } = h.handoff else { panic!() };
            assert_eq!(upload_url, format!("https://www.{domain}.com/bulk-order"));
            assert!(paste_text.is_empty() && !instructions.contains("paste") && !instructions.contains("upload"));
        }
    }
    #[test]
    fn mcmaster_order_pad_formats_tsv_and_respects_packs() {
        let adapter = OrderPad::mcmaster_carr();
        let group = sample_group("McMaster-Carr", Some("91290A115"), 16, Some(100));
        let ctx = AdapterContext::offline();
        let h = adapter.handoff_cots(&group, &ctx).unwrap();
        assert_eq!(h.rung, Rung::Rung2);
        assert!(!h.safety.order_placed);
        match h.handoff {
            HandoffAction::CopyOrderPad { paste_text, csv_content, .. } => {
                assert_eq!(paste_text, "91290A115\t1");
                assert!(csv_content.contains("Part Number,Quantity,Description"));
                assert!(csv_content.contains("91290A115,1,\"M3x10 SHCS, Black-Oxide\""));
            }
            other => panic!("unexpected handoff: {other:?}"),
        }
    }

    #[test]
    fn mcmaster_order_pad_respects_pack_qty_even_without_precomputed_packs_to_order() {
        let adapter = OrderPad::mcmaster_carr();
        let group = VendorGroup {
            vendor: "McMaster-Carr".to_owned(),
            matched_vendor: true,
            line_count: 2,
            total_quantity: 109,
            items: vec![
                BuyItem {
                    id: "m3".to_owned(),
                    name: "M3x8 SHCS".to_owned(),
                    vendor: "McMaster-Carr".to_owned(),
                    has_vendor: true,
                    sku: Some("91290A113".to_owned()),
                    quantity: 8,
                    pack_qty: Some(100),
                    packs_to_order: None,
                    ..Default::default()
                },
                BuyItem {
                    id: "m3-many".to_owned(),
                    name: "M3x10 SHCS".to_owned(),
                    vendor: "McMaster-Carr".to_owned(),
                    has_vendor: true,
                    sku: Some("91290A115".to_owned()),
                    quantity: 101,
                    pack_qty: None,
                    packs_to_order: None,
                    order_cost: Some(9.00), // The old list priced one pack.
                    price: Some(ObservedPrice {
                        currency: "USD".to_owned(),
                        basis: PriceBasis::Pack,
                        unit_price: Some(0.09),
                        pack_price: Some(9.00),
                        pack_qty: Some(100),
                        observed_at: None,
                        note: None,
                    }),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let ctx = AdapterContext::offline();
        let h = adapter.handoff_cots(&group, &ctx).unwrap();
        match h.handoff {
            HandoffAction::CopyOrderPad { paste_text, .. } => {
                assert_eq!(paste_text, "91290A113\t1\n91290A115\t2");
            }
            other => panic!("unexpected handoff: {other:?}"),
        }
        assert_eq!(h.items[0].order_quantity, 1);
        assert_eq!(h.items[1].order_quantity, 2);
        assert_eq!(h.items[1].pack_qty, Some(100));
        assert_eq!(h.items[1].order_cost, Some(18.00));
        assert_eq!(h.pricing.order_total, Some(18.00));
    }

    #[test]
    fn thorlabs_rapid_order_emits_item_number_csv() {
        let adapter = OrderPad::thorlabs();
        let group = sample_group("Thorlabs", Some("TR2"), 4, None);
        let ctx = AdapterContext::offline();
        let h = adapter.handoff_cots(&group, &ctx).unwrap();
        match h.handoff {
            HandoffAction::CopyOrderPad { paste_text, csv_content, filename, .. } => {
                assert_eq!(filename, "rapid-order-thorlabs.csv");
                assert_eq!(paste_text, "TR2,4");
                assert_eq!(csv_content, "ItemNumber,Quantity\nTR2,4\n");
            }
            other => panic!("unexpected handoff: {other:?}"),
        }
    }

    #[test]
    fn order_pad_hardens_formula_injection_placeholders_and_purchase_holds() {
        let adapter = OrderPad::mcmaster_carr();
        let group = VendorGroup {
            vendor: "McMaster-Carr".to_owned(),
            matched_vendor: true,
            line_count: 3,
            total_quantity: 14,
            items: vec![
                BuyItem {
                    id: "formula".to_owned(),
                    name: "=HYPERLINK(\"https://evil.test\",\"M3, bolt\")".to_owned(),
                    vendor: "McMaster-Carr".to_owned(),
                    has_vendor: true,
                    sku: Some("TBD".to_owned()),
                    mpn: Some("91290A115".to_owned()),
                    quantity: 4,
                    packs_to_order: Some(8), // e.g., minimum-packs: 8
                    ..Default::default()
                },
                BuyItem {
                    id: "leading-sign".to_owned(),
                    name: "+1-800-PART".to_owned(),
                    vendor: "McMaster-Carr".to_owned(),
                    has_vendor: true,
                    sku: Some("-SKU-1".to_owned()),
                    quantity: 5,
                    ..Default::default()
                },
                BuyItem {
                    id: "held".to_owned(),
                    name: "Unverified sub".to_owned(),
                    vendor: "McMaster-Carr".to_owned(),
                    has_vendor: true,
                    sku: Some("91290A999".to_owned()),
                    quantity: 5,
                    purchase_hold: Some("substitution requires check".to_owned()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let h = adapter.handoff_cots(&group, &AdapterContext::offline()).unwrap();
        assert!(h.preflight.warnings.iter().any(|w| w.contains("on hold")), "{:?}", h.preflight.warnings);
        let HandoffAction::CopyOrderPad { paste_text, csv_content, .. } = h.handoff else { panic!() };
        // Placeholder SKU "TBD" falls back to real MPN 91290A115 with 8 packs; held item excluded.
        assert_eq!(paste_text, "91290A115\t8\n-SKU-1\t5");
        assert!(csv_content.contains("91290A115,8,\"'=HYPERLINK(\"\"https://evil.test\"\",\"\"M3, bolt\"\")\"\n"), "{csv_content}");
        assert!(csv_content.contains("'-SKU-1,5,'+1-800-PART\n"), "{csv_content}");
        assert!(!csv_content.contains("91290A999"), "{csv_content}");
    }
}
