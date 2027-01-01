use crate::bom::{BenchMatch, BomBenchSummary, BomReport, BuyItem, FabProcess, MachinedPart, ObservedPrice, PriceBasis, VendorGroup};

pub fn sample_multi_vendor_bom() -> BomReport {
    BomReport {
        schema_version: "1.0.0".to_owned(),
        assembly_name: "demo-robot".to_owned(),
        source_file: "demo-robot.ink".to_owned(),
        buy_by_vendor: vec![
            VendorGroup {
                vendor: "WestCoast Products".to_owned(),
                matched_vendor: true,
                items: vec![BuyItem {
                    id: "wcp-bushing".to_owned(),
                    name: "Bronze Bushing (6-Pack)".to_owned(),
                    vendor: "WestCoast Products".to_owned(),
                    sku: Some("WCP-0995".to_owned()),
                    quantity: 6,
                    pack_qty: Some(6),
                    packs_to_order: Some(1),
                    ..Default::default()
                }],
                ..Default::default()
            },
            VendorGroup {
                vendor: "McMaster-Carr".to_owned(),
                matched_vendor: true,
                items: vec![
                    BuyItem {
                        id: "bolt-buy".to_owned(),
                        name: "M4x12 SHCS".to_owned(),
                        vendor: "McMaster-Carr".to_owned(),
                        sku: Some("91290A154".to_owned()),
                        quantity: 10,
                        order_cost: Some(8.50),
                        price: Some(ObservedPrice {
                            currency: "USD".to_owned(),
                            basis: PriceBasis::Pack,
                            unit_price: Some(0.085),
                            pack_price: Some(8.50),
                            pack_qty: Some(100),
                            observed_at: None,
                            note: None,
                        }),
                        ..Default::default()
                    },
                    BuyItem {
                        id: "bolt-owned".to_owned(),
                        name: "M3x10 SHCS (already on bench)".to_owned(),
                        vendor: "McMaster-Carr".to_owned(),
                        sku: Some("91290A115".to_owned()),
                        quantity: 20,
                        order_cost: Some(9.00),
                        price: Some(ObservedPrice {
                            currency: "USD".to_owned(),
                            basis: PriceBasis::Pack,
                            unit_price: Some(0.09),
                            pack_price: Some(9.00),
                            pack_qty: Some(100),
                            observed_at: None,
                            note: None,
                        }),
                        on_bench: Some(BenchMatch {
                            remaining: None,
                            bench_id: "m3-kit".to_owned(),
                            bench_name: "M3 Metric Assortment".to_owned(),
                            match_kind: "M3 fastener match".to_owned(),
                        }),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            VendorGroup {
                vendor: "KHK".to_owned(),
                matched_vendor: true,
                items: vec![BuyItem {
                    id: "khk-gear".to_owned(),
                    name: "SS1-20 Spur Gear".to_owned(),
                    vendor: "KHK".to_owned(),
                    sku: Some("SS1-20".to_owned()),
                    quantity: 2,
                    purchase_url: Some("https://khkgears.net/new/ss1-20".to_owned()),
                    order_cost: Some(18.00),
                    price: Some(ObservedPrice {
                        currency: "USD".to_owned(),
                        basis: PriceBasis::Each,
                        unit_price: Some(9.00),
                        pack_price: None,
                        pack_qty: None,
                        observed_at: Some("2026-04-01".to_owned()),
                        note: None,
                    }),
                    ..Default::default()
                }],
                ..Default::default()
            },
        ],
        cnc_laser: vec![MachinedPart {
            id: "gusset".to_owned(),
            name: "Corner Gusset".to_owned(),
            process: FabProcess::LaserCut,
            quantity: 4,
            material_class: Some("metal".into()),
            material: "6061-T6 aluminum".to_owned(),
            envelope_mm: [80.0, 60.0, 3.175],
            ..Default::default()
        }],
        bench: Some(BomBenchSummary {
            profile_path: "~/.ink/bench.json".to_owned(),
            profile_item_count: 1,
            matched_lines: 1,
            matched_qty: 20,
            need_to_order_lines: 3,
            need_to_order_qty: 18,
            saved_order_cost_usd: Some(9.00),
            need_to_order_cost_usd: Some(26.50),
            ..Default::default()
        }),
        ..Default::default()
    }
}
