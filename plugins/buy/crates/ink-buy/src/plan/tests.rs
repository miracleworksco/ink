use super::*;
use crate::bom::{BenchMatch, BomBenchSummary, BuyItem, FabProcess, MachinedPart, ObservedPrice, PriceBasis, PrintPart};
use crate::default_registry;
use crate::schema::MeasuredFact;
#[path = "fixture.rs"]
mod fixture;
use fixture::sample_multi_vendor_bom;

#[test]
fn offline_sheet_handoff_keeps_the_temper_and_stops_on_a_conflict() {
    let mut bom = sample_multi_vendor_bom();
    let ctx = AdapterContext::offline();
    bom.cnc_laser[0].material_note = Some("OSH Cut AL5052-H32 aluminum, 0.063 in".into());
    for label in ["AL-5052", "aluminum", "5052"] {
        bom.cnc_laser[0].material = label.into();
        let packet = plan_from_bom(&bom, &default_registry(), &ctx);
        assert!(packet.custom_fabrication[0].items[0].notes.iter().any(|n| n.contains("5052 H32")), "{label}");
    }
    for label in ["aluminum-5052-H34", "5052-H34"] {
        bom.cnc_laser[0].material = label.into();
        let packet = plan_from_bom(&bom, &default_registry(), &ctx);
        assert!(packet.custom_fabrication[0].preflight.warnings.iter().any(|w| w.contains("temper conflict") && w.contains("tempers H34 and H32")), "{label}");
        assert_eq!(packet.summary.unmatched_vendor_lines, 1);
        assert!(!packet.summary.order_complete && !packet.summary.ready_to_procure);
    }
    // The team number reads as a grade. The hold names
    // it, so the designer can see which word of the note to change.
    bom.cnc_laser[0].material = "aluminum-6061".into();
    bom.cnc_laser[0].material_note = Some("aluminium plate by FRC convention, 6061; 1678 names no material".into());
    let packet = plan_from_bom(&bom, &default_registry(), &ctx);
    let warnings = &packet.custom_fabrication[0].preflight.warnings;
    assert!(warnings.iter().any(|w| w.contains("names grade 1678, which is not aluminum-6061")), "{warnings:?}");
}

#[test]
fn offline_plan_never_calls_network_and_stays_honest() {
    let bom = sample_multi_vendor_bom();
    let registry = default_registry();
    let ctx = AdapterContext::offline();
    let packet = plan_from_bom_with_cad_exporter(&bom, &registry, &ctx, &ctx, Some(&|_| panic!("offline CAD export")));
    assert!(ctx.suppliers.is_none());
    assert!(!packet.live_network_used);
    assert_eq!(packet.summary.live_priced_usd, 0.0);
    assert_eq!(packet.handoffs.len(), 3);
    assert_eq!(packet.custom_fabrication.len(), 1);
    let h = &packet.custom_fabrication[0];
    assert_eq!((h.vendor.as_str(), h.adapter.as_str()), ("OSH Cut", "oshcut_mcp"));
    assert_eq!((h.pricing.freshness, h.pricing.unpriced_items, h.pricing.order_total), (PriceFreshness::QuoteRequired, 1, None));
    assert_eq!(h.preflight.status, PreflightStatus::NotApplicable);
    assert!(h.preflight.warnings.is_empty() && h.preflight.cited_rules.is_empty());
    assert!(!h.safety.order_placed && !h.safety.payment_submitted && h.safety.human_approval_required);
    assert!(!packet.summary.pricing_complete && !packet.summary.ready_to_procure);
    assert!(matches!(&h.handoff, HandoffAction::UploadBundle { upload_url, instructions, files, .. }
        if upload_url == "https://app.oshcut.com" && instructions.contains("--live") && files.is_empty()));
    assert_eq!(packet.handoffs[0].preflight.status, PreflightStatus::NotApplicable);
}

#[test]
fn offline_sheet_preflight_uses_the_flat_blank_and_gauge() {
    let mut bom = sample_multi_vendor_bom();
    let sheet = &mut bom.cnc_laser[0];
    sheet.process = FabProcess::SheetMetal;
    sheet.envelope_mm = [234.966, 172.538, 73.801];
    sheet.sheet_thickness_mm = Some(2.0);
    sheet.flat_blank_mm = Some([242.0, 374.0]);
    sheet.bend_count = Some(3);
    let mut registry = default_registry();
    registry.prefer_custom_vendor("sendcutsend").unwrap();
    let packet = plan_from_bom(&bom, &registry, &AdapterContext::offline());
    let handoff = &packet.custom_fabrication[0];
    assert_eq!(handoff.preflight.status, PreflightStatus::NotApplicable);
    let facts = &handoff.preflight.measured_facts;
    for (name, value, unit) in [
        ("part_name", "Corner Gusset", None),
        ("requested_material", "6061-T6 aluminum", None),
        ("flat_envelope", r#"374.00 x 242.00 mm (14.724" x 9.528")"#, Some("mm")),
        ("thickness", r#"2.00 mm (0.079")"#, Some("mm")),
        ("bend_count", "3", Some("bends")),
    ] {
        assert!(facts.contains(&MeasuredFact::new(name, value, unit, "ink-geometry")), "{name}: {facts:?}");
    }
    assert!(facts.contains(&MeasuredFact::new("quantity", "4", None, "request")));
    assert_eq!((handoff.items[0].quantity, handoff.items[0].order_quantity), (4, 4));

    // A formed body alone says nothing about the cut size or the gauge.
    bom.cnc_laser[0].flat_blank_mm = None;
    bom.cnc_laser[0].sheet_thickness_mm = None;
    let packet = plan_from_bom(&bom, &registry, &AdapterContext::offline());
    let facts = &packet.custom_fabrication[0].preflight.measured_facts;
    assert!(facts.iter().any(|f| f.name == "envelope_mm"));
    assert!(!facts.iter().any(|f| f.name == "flat_envelope" || f.name == "thickness"));
}

#[test]
fn unclassified_parts_reach_the_packet_with_their_fixes() {
    // `ink bom --json` as it reports a board keep-out (R4 Build E's `stepper-ic`).
    let raw = r#"{"schema_version": "1.0.0", "assembly_name": "build-e", "buy_by_vendor": [], "unclassified": [{"id": "custom:board.stepper-ic", "name": "stepper-ic", "quantity": 1,
        "envelope_mm": [10.0, 11.0, 6.0], "reason": "no catalog record and no material/process attribute", "instance_paths": ["root/stepper-driver"],
        "fixes": [{"route": "pcb_fab", "add": ["/w/controller-board.circuit.json"], "effect": "links the board"},
                  {"route": "buy", "add": ["(attr supplier \"<vendor>\")", "(attr sku \"<vendor part number>\")"], "effect": "a vendor line"}]}]}"#;
    let bom = crate::bom::parse_bom_json(raw).unwrap();
    let packet = plan_from_bom(&bom, &default_registry(), &AdapterContext::offline());
    assert_eq!(packet.summary.unclassified_parts, 1);
    let need = &packet.unclassified[0];
    assert_eq!((need.name.as_str(), need.instance_paths.as_slice()), ("stepper-ic", &["root/stepper-driver".to_owned()][..]));
    assert_eq!(need.fixes.iter().map(|f| f.route.as_str()).collect::<Vec<_>>(), ["pcb_fab", "buy"]);
    let json = serde_json::to_value(&packet).unwrap();
    assert_eq!(json["unclassified"][0]["fixes"][0]["add"][0], "/w/controller-board.circuit.json");
    let md = crate::render::render_order_packet_markdown(&packet);
    assert!(md.contains("## Unclassified Parts (Not In This Order)") && md.contains("pcb_fab: add `/w/controller-board.circuit.json`"), "{md}");

    // A legacy packet (count only, no details) never promises a section that is not there.
    let mut legacy = packet.clone();
    legacy.unclassified.clear();
    let md = crate::render::render_order_packet_markdown(&legacy);
    assert!(md.contains("**Unclassified parts:** 1 (review in `ink bom`)") && !md.contains("fixes below"), "{md}");
    // Nor does one whose parts carry no fixes (an older `ink bom`).
    let mut bare = packet.clone();
    bare.unclassified[0].fixes.clear();
    assert!(!crate::render::render_order_packet_markdown(&bare).contains("fixes below"));

    // Nothing unclassified: the field stays out of the JSON entirely (no schema churn).
    let clean = plan_from_bom(&sample_multi_vendor_bom(), &default_registry(), &AdapterContext::offline());
    assert!(serde_json::to_value(&clean).unwrap().get("unclassified").is_none());
}

#[test]
fn an_incomplete_order_says_so_first_in_every_view() {
    // R7: classified lines plus one unclassified belt (2 units) that is in no handoff.
    let complete = plan_from_bom(&sample_multi_vendor_bom(), &default_registry(), &AdapterContext::offline());
    let mut bom = sample_multi_vendor_bom();
    bom.unclassified.push(crate::bom::UnclassifiedPart { name: "gt2-belt".to_owned(), quantity: 2, reason: "no catalog record".to_owned(), ..Default::default() });
    let packet = plan_from_bom(&bom, &default_registry(), &AdapterContext::offline());
    let headline = "INCOMPLETE ORDER: 1 unclassified design line (2 units) excluded — NOT in this order";

    // JSON: lines, units and a completeness flag, next to totals that leave the belt out.
    let json = serde_json::to_value(&packet).unwrap();
    assert_eq!(
        (&json["summary"]["unclassified_parts"], &json["summary"]["unclassified_units"], &json["summary"]["order_complete"]),
        (&serde_json::json!(1), &serde_json::json!(2), &serde_json::json!(false))
    );
    assert_eq!(packet.summary.total_qty_to_buy, complete.summary.total_qty_to_buy, "the belt is in no total");
    assert_eq!(packet.summary.incomplete_headline().as_deref(), Some(headline));

    // Markdown: the banner is the first thing under the title, before Safety and every total.
    let md = crate::render::render_order_packet_markdown(&packet);
    let banner = format!("> **{headline}.** Every count and total below leaves them out; see Unclassified Parts below.");
    assert!(md.contains(&banner), "{md}");
    assert!(md.find(&banner) < md.find("**Safety:**") && md.find("**Safety:**") < md.find("**Totals to order:**"), "{md}");
    // HTML: the warning is the page subtitle, not only a footnote.
    let html = crate::render::render_order_packet_html(&packet);
    assert!(html.contains(&format!("<p class=\"sub\">Order parts · {headline}</p>")), "{html}");

    // Several lines: plural, and units only when known.
    let mut legacy = packet.summary.clone();
    (legacy.unclassified_parts, legacy.unclassified_units) = (3, 0);
    assert_eq!(legacy.incomplete_headline().as_deref(), Some("INCOMPLETE ORDER: 3 unclassified design lines excluded — NOT in this order"));

    // A wire that does not lie is as much left out, and is named.
    let mut bom = sample_multi_vendor_bom();
    bom.not_laid.push("root/loom/one".into());
    let packet = plan_from_bom(&bom, &default_registry(), &AdapterContext::offline());
    let s = &packet.summary;
    assert!(!(s.order_complete || s.pricing_complete || s.ready_to_procure) && s.procurement_hold().unwrap().contains("1 wire with no length to cut"), "{s:?}");
    let headline = "INCOMPLETE ORDER: 1 wire with no length to cut (root/loom/one), excluded — NOT in this order";
    for view in [crate::render::render_order_packet_markdown(&packet), crate::render::render_order_packet_html(&packet), serde_json::to_string(&packet).unwrap() + headline] {
        assert!(view.contains(headline) && view.contains("root/loom/one"), "{view}");
    }

    // Fully classified: complete, and no trace of the warning anywhere.
    assert_eq!((complete.summary.unclassified_units, complete.summary.order_complete, complete.summary.incomplete_headline()), (0, true, None));
    let md = crate::render::render_order_packet_markdown(&complete);
    let html = crate::render::render_order_packet_html(&complete);
    for view in [&md, &html] {
        assert!(!view.contains("INCOMPLETE") && !view.contains("nclassified"), "{view}");
    }
    assert!(html.contains("<p class=\"sub\">Order parts</p>"));
    // A packet written before the flag existed is never read back as complete.
    let mut old = serde_json::to_value(&complete).unwrap();
    old["summary"].as_object_mut().unwrap().remove("order_complete");
    assert!(!serde_json::from_value::<OrderPacket>(old).unwrap().summary.order_complete);
}

#[test]
fn saved_source_references_need_a_definition_before_ordering() {
    let part = |sku: &str, source: &str| BuyItem {
        id: sku.into(),
        name: sku.into(),
        vendor: "McMaster-Carr".into(),
        has_vendor: true,
        sku: Some(sku.into()),
        quantity: 3,
        unit_mass_g: Some(2.0),
        total_mass_g: Some(6.0),
        source: source.into(),
        purchase_url: Some(format!("https://www.mcmaster.com/{sku}")),
        ..Default::default()
    };
    let mut old = BuyItem {
        notes: Some("quantity break 1–49 at 6.27 USD each".into()),
        pack_qty: Some(12),
        min_order_qty: Some(24),
        shop_prep: Some("Cut from the old stock".into()),
        ..part("OLD", "source_ref")
    };
    old.alternate_suppliers.push(crate::bom::AlternateSupplier { vendor: "Other".into(), sku: Some("OTHER".into()), ..Default::default() });
    let stock = |remaining| BenchMatch { bench_id: "shop".into(), bench_name: "shop".into(), match_kind: "sku".into(), remaining };
    let stocked = BuyItem { on_bench: Some(stock(None)), ..part("STOCK", "catalog_scope+source_ref") };
    let net = BuyItem { quantity: 1, ..part("NET", "source_ref") };
    let partial = BuyItem { on_bench: Some(stock(Some(Box::new(net)))), ..part("PARTIAL", "") };
    let fresh = BuyItem { source_ref_in_definition: true, ..part("NEW", "catalog_scope+source_ref") };
    let items = vec![old, stocked, partial, fresh, part("SAFE", "catalog_scope")];
    let saved = BomReport {
        schema_version: "1.0.0".into(),
        assembly_name: "machine".into(),
        buy_by_vendor: vec![VendorGroup { vendor: "McMaster-Carr".into(), matched_vendor: true, items, ..Default::default() }],
        wires_not_cut: Some(vec![]),
        ..Default::default()
    };
    let bill = crate::bom::parse_bom_json(&serde_json::to_string(&saved).unwrap()).unwrap();
    for units in [1, 2] {
        let scaled = crate::bom::scale_bom_report(&bill, units).unwrap();
        let packet = plan_from_bom(&scaled, &default_registry(), &AdapterContext::offline());
        assert!(!packet.summary.ready_to_order && !packet.summary.order_complete);
        assert_eq!(packet.summary.purchase_holds, 3);
        let mass = &packet.summary.sourcing_readiness.as_ref().unwrap().mass_coverage;
        assert_eq!((mass.known_mass_lines, mass.total_lines, mass.known_total_mass_g), (2, 5, Some(12.0 * units as f64)));
        let carts = crate::bom::render_bom_vendor_carts(&scaled);
        let cart = &carts["cart-mcmaster-carr.csv"];
        assert!(cart.contains(&format!("SAFE,{}", 3 * units)) && cart.contains(&format!("NEW,{}", 3 * units)));
        for sku in ["OLD", "STOCK", "PARTIAL"] {
            let line = packet.handoffs.iter().flat_map(|h| &h.items).find(|i| i.sku.as_deref() == Some(sku)).unwrap();
            assert_eq!(line.quantity, 3 * units);
            assert!(line.pack_qty.is_none() && line.shop_prep.is_none() && line.notes.is_empty());
            assert_eq!(line.order_quantity, line.quantity);
            assert!(line.purchase_hold.as_deref().unwrap().contains("Make the list again"));
            assert!(!cart.contains(sku));
            assert!(packet.handoffs.iter().all(|h| !serde_json::to_string(&h.handoff).unwrap().contains(sku)));
        }
        assert!(!serde_json::to_string(&packet).unwrap().contains("OTHER"));
    }
}

/// Neither a new quantity nor another seller answers why a line is held, whoever asks and whatever is on the bench.
#[test]
fn a_held_line_stays_held_at_any_quantity_and_goes_to_no_other_seller() {
    use crate::bom::{AlternateSupplier, ObservedPrice, scale_bom_report};
    let packs_of = |n: usize, cost: f64| -> Option<ObservedPrice> {
        Some(serde_json::from_value(serde_json::json!({"currency": "USD", "basis": "pack", "pack_qty": n, "pack_price": cost})).unwrap())
    };
    let ok = BuyItem {
        id: "screw".into(),
        name: "screw".into(),
        vendor: "McMaster-Carr".into(),
        has_vendor: true,
        sku: Some("91290A111".into()),
        quantity: 101,
        pack_qty: Some(100),
        packs_to_order: Some(2),
        price: packs_of(100, 4.2),
        order_cost: Some(8.4),
        purchase_url: Some("https://example.org/screw".into()),
        alternate_suppliers: vec![AlternateSupplier {
            vendor: "Other Shop".into(),
            sku: Some("OTHER".into()),
            url: Some("https://example.org/other".into()),
            price: packs_of(100, 2.1),
            interchangeable: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    let bill = |items: Vec<BuyItem>| BomReport {
        buy_by_vendor: vec![VendorGroup { vendor: "McMaster-Carr".into(), matched_vendor: true, items, ..Default::default() }],
        ..Default::default()
    };
    let plan = |bom: &BomReport| plan_from_bom(bom, &default_registry(), &AdapterContext::offline());

    // A bill saved with the price of one pack for 101 screws is compared at the two that they take.
    let stale = BuyItem { packs_to_order: None, order_cost: Some(4.2), alternate_suppliers: vec![], ..ok.clone() };
    let saved = scale_bom_report(&bill(vec![stale]), 2).unwrap().summary.batch_scaling.unwrap();
    assert_eq!((saved.single_unit_cots_order_cost_usd, saved.linear_cots_order_cost_usd, saved.batch_cots_order_cost_usd, saved.packs_saved), (8.4, 16.8, 12.6, 1));

    // Where the saved price says no more than that, one build has no known cost to compare with, and still its packs.
    let mut unpriced = BuyItem { packs_to_order: Some(1), order_cost: Some(4.2), ..ok.clone() };
    unpriced.price.as_mut().unwrap().pack_price = None;
    let saved = scale_bom_report(&bill(vec![unpriced]), 2).unwrap();
    assert_eq!(saved.buy_by_vendor[0].items[0].order_cost, Some(6.3));
    let saved = saved.summary.batch_scaling.unwrap();
    assert_eq!((saved.linear_cots_order_cost_usd, saved.batch_cots_order_cost_usd, saved.packs_saved), (0.0, 0.0, 1));

    // With nothing in question the cheaper seller is taken, and the first kept as the other.
    let packet = plan(&scale_bom_report(&bill(vec![ok.clone()]), 2).unwrap());
    let line = &packet.handoffs[0].items[0];
    assert_eq!((packet.handoffs[0].vendor.as_str(), line.order_quantity, line.order_cost, line.alternate_suppliers.len()), ("Other Shop", 3, Some(6.3), 1));

    let packs = BuyItem { pack_qty: Some(200), ..ok.clone() };
    let left = |remaining: BuyItem| Some(BenchMatch { bench_name: "shop".into(), bench_id: "shop".into(), match_kind: "sku".into(), remaining: Some(Box::new(remaining)) });
    let held = [
        (vec![packs.clone()], "of 200 and of 100"),
        (vec![BuyItem { purchase_hold: Some("unverified grade".into()), ..packs.clone() }], "unverified grade; it is said to come in packs of 200 and of 100"),
        (vec![BuyItem { purchase_hold: Some("unverified grade".into()), ..ok.clone() }], "unverified grade"),
        (vec![BuyItem { cuts_mm: vec![2100.0, 400.0], ..ok.clone() }], "2 cut to length and to come in packs of 100"),
        (vec![BuyItem { quantity: 150, on_bench: left(packs.clone()), ..ok.clone() }], "of 200 and of 100"),
        (vec![BuyItem { quantity: 150, on_bench: left(ok.clone()), ..packs.clone() }], "of 200 and of 100"),
        (
            vec![BuyItem {
                quantity: 150,
                purchase_hold: Some("unverified grade".into()),
                on_bench: left(BuyItem { purchase_hold: Some("wrong finish".into()), ..ok.clone() }),
                ..packs.clone()
            }],
            "unverified grade; wrong finish; it is said to come in packs of 200",
        ),
        (vec![BuyItem { quantity: 150, design_notes: vec!["note: the black one".into()], on_bench: left(ok.clone()), ..ok.clone() }], "the black one"),
        (vec![BuyItem { design_notes: vec!["note: the black one".into()], ..ok.clone() }], "the black one"),
        (vec![BuyItem { quantity: 150, on_bench: left(BuyItem { pack_qty: Some(300), ..ok.clone() }), ..packs.clone() }], "of 300 and of 100"),
        (vec![BuyItem { quantity: 150, on_bench: left(BuyItem { pack_qty: Some(300), ..ok.clone() }), ..packs.clone() }], "of 200 and of 100"),
        // The note answers to the whole line's maker number, and not to that of what is bought.
        (
            vec![BuyItem {
                quantity: 150,
                mpn: Some("MTR-12".into()),
                on_bench: left(BuyItem { mpn: Some("MTR-24".into()), design_notes: vec!["note: MTR-12".into()], ..ok.clone() }),
                ..ok.clone()
            }],
            "MTR-12",
        ),
        (
            vec![BuyItem { quantity: 150, mpn: Some("MTR-12".into()), on_bench: left(BuyItem { mpn: Some("MTR-24".into()), ..ok.clone() }), ..ok.clone() }],
            "is one product: say which",
        ),
        (["MTR-12", "MTR-24"].map(|mpn| BuyItem { mpn: Some(mpn.into()), ..ok.clone() }).to_vec(), "is one product: say which"),
    ];
    for (items, why) in held {
        let lines = items.len();
        for units in [1, 2, 10] {
            let bom = scale_bom_report(&bill(items.clone()), units).unwrap();
            let packet = plan(&bom);
            assert_eq!(packet.summary.purchase_holds, lines, "{units}: {why}");
            // Nobody is sent to look for it, by a link or in words, or to have it quoted.
            assert!(packet.optimization.is_none(), "{units}: {why}");
            for h in &packet.handoffs {
                assert!(matches!(&h.handoff, HandoffAction::OpenLinks { links, instructions } if links.is_empty() && !instructions.contains("Find")), "{units}: {why}");
                assert!(!why.contains("packs of") || h.items.iter().all(|i| (i.order_quantity, i.order_cost, i.url.as_ref()) == (0, None, None)), "{units}: {why}");
            }
            for item in packet.handoffs.iter().flat_map(|h| &h.items) {
                assert!(item.sku.as_deref() == Some("91290A111") && item.purchase_hold.as_deref().unwrap().contains(why), "{units}: {:?}", item.purchase_hold);
            }
            if let Some(batch) = &bom.summary.batch_scaling {
                assert_eq!((batch.packs_saved, batch.batch_cots_order_cost_usd), (0, 0.0), "{units}: {why}");
            }
            let all = [
                serde_json::to_string(&packet).unwrap(),
                crate::render::render_order_build_packet_html(&packet, &bom),
                crate::bom::render_build_packet_html(&crate::bom::BuildPacket::from_bom(&bom)),
            ];
            assert!(all.iter().all(|text| !text.contains("example.org/other")), "{units}: {why}");
            assert!(crate::render::render_order_packet_vendor_carts(&packet).is_empty());
        }
    }

    // A bill saved for a batch counted the line, not knowing that what is left of it is held.
    let mut batch = scale_bom_report(&bill(vec![BuyItem { quantity: 150, alternate_suppliers: vec![], ..ok.clone() }]), 2).unwrap();
    assert!(plan(&batch).summary.batch_scaling.is_some_and(|b| b.packs_saved == 1));
    batch.buy_by_vendor[0].items[0].on_bench = left(BuyItem { quantity: 251, purchase_hold: Some("unverified grade".into()), ..ok.clone() });
    assert!(plan(&batch).summary.batch_scaling.is_none());
}

/// A held line leaves what is said of the others as it was: what they cost, and whom to ask for them.
#[test]
fn a_held_line_is_apart_from_what_only_wants_a_seller() {
    let line = |id: &str, hold: Option<&str>| BuyItem {
        id: id.into(),
        name: id.into(),
        sku: Some(id.into()),
        manufacturer: Some("Maker".into()),
        mpn: Some(id.into()),
        quantity: 1,
        lookup_url: Some(format!("https://example.org/{id}")),
        purchase_hold: hold.map(Into::into),
        ..Default::default()
    };
    let group = |vendor: &str, items| VendorGroup { vendor: vendor.into(), matched_vendor: vendor != "Unmatched Vendor", items, ..Default::default() };
    let mut motor = line("motor", None);
    motor.price = Some(serde_json::from_str(r#"{"currency":"USD","basis":"each","unit_price":8.4}"#).unwrap());
    motor.order_cost = Some(8.4);
    let bom = BomReport {
        buy_by_vendor: vec![group("McMaster-Carr", vec![line("screw", Some("unverified grade"))]), group("Unmatched Vendor", vec![motor, line("fan", None)])],
        ..Default::default()
    };
    let p = plan_from_bom(&bom, &default_registry(), &AdapterContext::offline());
    let [open, held] = &p.handoffs[..] else { panic!("{:#?}", p.handoffs) };
    let said = |h: &ProcurementHandoff| match &h.handoff {
        HandoffAction::OpenLinks { links, instructions } => (links.len(), instructions.contains("Find a supplier")),
        _ => panic!(),
    };
    assert_eq!((open.items[0].name.as_str(), open.items[0].order_cost, said(open)), ("motor", Some(8.4), (2, true)));
    assert_eq!((held.items[0].name.as_str(), said(held)), ("screw", (0, false)));
    assert!(held.items[0].notes.iter().any(|n| n.contains("lists it at McMaster-Carr")));
    let unquoted: Vec<&str> = p.optimization.iter().flat_map(|o| &o.unquoted_items).map(|u| u.name.as_str()).collect();
    assert_eq!(unquoted, ["fan"]);
}

/// No order reads as an approval of the design.
#[test]
fn every_view_of_an_order_says_what_it_does_not_check() {
    let bom = sample_multi_vendor_bom();
    let packet = plan_from_bom(&bom, &default_registry(), &AdapterContext::offline());
    for view in [
        crate::render::render_order_packet_markdown(&packet),
        crate::render::render_order_packet_html(&packet),
        crate::render::render_order_build_packet_markdown(&packet, &bom),
        crate::render::render_order_build_packet_html(&packet, &bom),
    ] {
        assert!(view.contains(crate::schema::NOT_CHECKED) && !view.contains("Ready to Order"), "{view}");
    }
}

#[test]
fn missing_prices_vendors_and_sheet_operations_precede_totals() {
    let mut bom = sample_multi_vendor_bom();
    let plan = |b: &BomReport| plan_from_bom(b, &default_registry(), &AdapterContext::offline());
    bom.buy_by_vendor[0].vendor = "Unmatched Vendor".into();
    bom.buy_by_vendor[0].matched_vendor = false;
    let packet = plan(&bom);
    let s = &packet.summary;
    assert!(!s.order_complete && !s.ready_to_procure);
    assert_eq!((s.unmatched_vendor_lines, s.sheet_lines_to_review), (1, 1));
    assert!(s.unpriced_lines > 0);
    assert_eq!(s.observed_catalog_usd, 26.5);
    for (view, total) in [(crate::render::render_order_packet_markdown(&packet), "Totals to order"), (crate::render::render_order_packet_html(&packet), "<section class=\"group\"")]
    {
        for gap in ["unpriced", "without a vendor", "countersinks"] {
            assert!(view.find(gap).unwrap() < view.find(total).unwrap());
        }
    }
    // Its maker and number are enough to order it by; one of the two is not, nor both on a line that is held.
    let line = &mut bom.buy_by_vendor[0].items[0];
    let kept = line.clone();
    (line.manufacturer, line.mpn) = (Some("Espressif Systems".into()), Some("ESP32-S3-DevKitC-1-N8R8".into()));
    let counts = |p: &OrderPacket| (p.summary.unmatched_vendor_lines, p.summary.order_complete);
    assert_eq!(counts(&plan(&bom)), (0, true));
    let packet = crate::render::render_order_packet_markdown(&plan(&bom));
    assert!(!packet.contains("without a vendor"), "{packet}");
    bom.buy_by_vendor[0].items[0].purchase_hold = Some("not that one".into());
    assert_eq!(counts(&plan(&bom)), (1, false));
    (bom.buy_by_vendor[0].items[0].purchase_hold, bom.buy_by_vendor[0].items[0].manufacturer) = (None, None);
    assert_eq!(counts(&plan(&bom)), (1, false));
    bom.buy_by_vendor[0].items[0] = kept;
    bom.cnc_laser.clear();
    bom.buy_by_vendor[0].vendor = "WestCoast Products".into();
    bom.buy_by_vendor[0].matched_vendor = true;
    let unpriced = plan(&bom);
    assert!(unpriced.summary.order_complete && unpriced.summary.ready_to_order);
    assert!(!unpriced.summary.pricing_complete && !unpriced.summary.ready_to_procure);
    let md = crate::render::render_order_packet_markdown(&unpriced);
    assert!(md.find("1 unpriced").unwrap() < md.find("Totals to order").unwrap());
    assert!(!md.contains("INCOMPLETE"));
    bom.buy_by_vendor[0].items[0].sku = None;
    let missing = plan(&bom);
    assert_eq!(missing.summary.missing_sku_lines, 1);
    assert!(!missing.summary.order_complete);
    bom.buy_by_vendor.remove(0);
    assert!(plan(&bom).summary.pricing_complete);
    assert!(plan(&bom).summary.order_complete);
    bom.buy_by_vendor[0].vendor = "Unmatched Vendor".into();
    bom.buy_by_vendor[0].matched_vendor = false;
    assert!(!plan(&bom).summary.order_complete);
}

#[test]
fn a_reference_only_design_has_no_order_to_approve() {
    let bom = BomReport { total_placed_instances: 1, excluded_reference_instances: 1, ..Default::default() };
    let packet = plan_from_bom(&bom, &default_registry(), &AdapterContext::offline());
    let summary = &packet.summary;
    assert!(!summary.order_complete && !summary.pricing_complete && !summary.ready_to_procure, "{summary:?}");
    assert!(summary.procurement_hold().unwrap().contains("no inventory"));
}

/// How a line is had, whether the order is ready and what is known of its cost are three answers: none is read off another.
#[test]
fn a_line_says_how_it_is_had_apart_from_its_price() {
    let bought = |vendor: &str, sku: &str, maker: &str, mpn: &str| {
        let said = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        let line = BuyItem { id: format!("{sku}{mpn}"), name: "part".into(), sku: said(sku), manufacturer: said(maker), mpn: said(mpn), quantity: 1, ..Default::default() };
        VendorGroup { vendor: vendor.into(), matched_vendor: vendor != "Unmatched Vendor", items: vec![line], ..Default::default() }
    };
    let print = |name: &str, technology: Option<&str>| PrintPart {
        id: name.into(),
        name: name.into(),
        quantity: 1,
        material: "petg".into(),
        technology: technology.map(str::to_owned),
        envelope_mm: [20.0; 3],
        ..Default::default()
    };
    let plan = |bom: &BomReport| plan_from_bom(bom, &default_registry(), &AdapterContext::offline());
    let sources = |p: &OrderPacket| p.handoffs.iter().chain(&p.custom_fabrication).flat_map(|h| &h.items).map(|i| i.source.clone().unwrap()).collect::<Vec<_>>();
    let mut bom = BomReport {
        buy_by_vendor: vec![bought("Pololu", "2133", "", ""), bought("Unmatched Vendor", "", "JST", "B2B-PH-K-S")],
        print_3d: vec![print("tray", Some("fdm")), print("cap", Some("sla"))],
        solder_joints: 22,
        ..Default::default()
    };
    let ready = plan(&bom);
    let mut said: Vec<_> = sources(&ready).into_iter().map(|s| s.say).collect();
    said.sort();
    assert_eq!(said, ["find a seller for JST B2B-PH-K-S", "make this", "make this", "order at Pololu, 2133"]);
    assert!(ready.summary.ready_to_order && !ready.summary.ready_to_procure, "{:?}", ready.summary);
    assert!(ready.summary.sourcing_readiness.as_ref().unwrap().ready == Some(true));
    let md = crate::render::render_order_packet_markdown(&ready);
    for said in [
        "**Ready to order · prices not all known",
        "**Cost known:** not known: none of the 4 lines has a price",
        "**Make this:** 2 parts, 22 solder joints",
        "| order at Pololu, 2133 |",
    ] {
        assert!(md.contains(said), "{said}: {md}");
    }

    // Each of these, alone, is a line that nobody can get as it stands.
    let open = |bom: &BomReport, why: &str| {
        let p = plan(bom);
        let of = sources(&p).into_iter().filter(|s| s.how == Had::Open).map(|s| s.say).collect::<Vec<_>>();
        assert!(of.len() == 1 && of[0].contains(why), "{why}: {of:?}");
        assert!(!p.summary.order_complete && !p.summary.ready_to_order && p.summary.sourcing_readiness.unwrap().ready == Some(false), "{why}");
    };
    bom.print_3d[1].technology = None;
    open(&bom, "does not say how it is made");
    bom.print_3d.pop();
    bom.buy_by_vendor[1].items[0].purchase_hold = Some("a near match".into());
    open(&bom, "can't be ordered as checked: a near match");
    (bom.buy_by_vendor[1].items[0].purchase_hold, bom.buy_by_vendor[1].items[0].manufacturer) = (None, None);
    open(&bom, "nothing says who sells it");
    bom.buy_by_vendor[1] = bought("Mouser", "", "", "");
    open(&bom, "by a number that is not said");

    // What may be solder is said once, with what to write.
    let fixes = vec![crate::bom::UnclassifiedFix { route: "solder".into(), add: vec!["(attr process \"solder\")".into()], effect: String::new() }];
    let gap =
        |name: &str, quantity| crate::bom::UnclassifiedPart { id: name.into(), name: name.into(), quantity, reason: "no word".into(), fixes: fixes.clone(), ..Default::default() };
    bom.unclassified = vec![gap("solder", 22), gap("tail-joints", 1)];
    let md = crate::render::render_order_packet_markdown(&plan(&bom));
    assert!(md.contains("- 23 solder joints, by the name (solder, tail-joints): say (attr process \"solder\") in each of those bodies") && !md.contains("no word"), "{md}");
    let checklist = crate::bom::compute_sourcing_readiness_for_bom(&bom).needs_attention;
    let joints: Vec<_> = checklist.items.iter().filter(|i| i.issue == "unclassified").map(|i| (i.name.as_str(), i.quantity)).collect();
    assert_eq!((checklist.unclassified_lines, joints), (2, vec![("solder joints", 23)]));

    // A part to make names its process and its stock, and does not name two.
    let mill = |more: &str| -> BomReport {
        let bill = format!(r#"{{"schema_version": "1.0.0", "assembly_name": "mill", "cnc_laser": [{{"name": "plate", "quantity": 1, "envelope_mm": [30, 30, 3]{more}}}]}}"#);
        serde_json::from_str(&bill).unwrap()
    };
    let named = r#", "process": "cnc_mill", "process_inferred": false, "material": "6061-T6""#;
    assert!(plan(&mill(named)).summary.ready_to_order);
    for (more, why) in [
        (r#", "material": "6061-T6""#.to_owned(), "is assumed"),
        (named.replace("6061-T6", "unspecified"), "its material is not said"),
        (format!(r#"{named}, "material_inferred": true"#), "its material is not said"),
        (format!(r#"{named}, "material_note": "6061-T4""#), "tempers T6 and T4 disagree"),
        (named.replace("6061-T6", "aluminum-6061") + r#", "material_note": "6061-T4""#, "is not the T6 that aluminum-6061 is checked as"),
        (named.replace("6061-T6", "aluminum-6061") + r#", "material_note": "T4 only""#, "“T4 only” is not read here"),
        (format!(r#"{named}, "material_note": "plate, T4""#), "“T4” is not read here"),
        (format!(r#"{named}, "material_note": "cut from 7075-T6 bar""#), "“cut from 7075-T6 bar” is not read here"),
        (format!(r#"{named}, "material_note": "aluminum 7075""#), "“aluminum 7075” is not read here"),
        (format!(r#"{named}, "material_note": "6061-O""#), "tempers T6 and O disagree"),
        (named.replace("6061-T6", "aluminum-6061") + r#", "material_note": "6061-O""#, "temper O of the material note"),
        // What a word would mean is not guessed: whatever is not known holds the line, a harmless word too.
        (format!(r#"{named}, "material_note": "6061-T6, left-hand version""#), "“left-hand version” is not read here"),
        (format!(r#"{named}, "material_note": "6061-T6, not black anodized""#), "“not black anodized” is not read here"),
        (format!(r#"{named}, "material_note": "an edit of WCP-0560, a 6061-T6 part""#), "“an edit of WCP-0560” is not read here"),
        (format!(r#"{named}, "material_note": "2 mm plate""#), "“2 mm plate” is not read here"),
        (format!(r#"{named}, "material_note": "3 mm holes""#), "“3 mm holes” is not read here"),
        (format!(r#"{named}, "design_notes": ["finish: brushed to grain 240"]"#), "the design says “finish: brushed to grain 240”"),
        // A sign or another script is no less a word, and a note of none says nothing that is known.
        (format!(r#"{named}, "material_note": "禁止阳极氧化""#), "“禁止阳极氧化” is not read here"),
        (format!(r#"{named}, "material_note": "≠ 6061-T6""#), "“≠ 6061-T6” is not read here"),
        (format!(r#"{named}, "material_note": "?""#), "“?” is not read here"),
        (format!(r#"{named}, "design_notes": ["do not use: 6061-T6"]"#), "“do not use: 6061-T6” is not read here"),
        (format!(r#"{named}, "material_note": "T6555""#), "tempers T6 and T6555 disagree"),
        (format!(r#"{named}, "design_notes": ["finish: black anodized", "coating: clear anodized"]"#), "both “black anodized” and “clear anodized”"),
        (named.replace("6061-T6", "steel"), "its material is only “steel”: say which"),
        (named.replace("6061-T6", "unknown alloy"), "“unknown” is not read here"),
        (named.replace("6061-T6", "TBD 4140 steel"), "“tbd” is not read here"),
        (named.replace("6061-T6", "6061-T6 or 7075-T6"), "“or” is not read here"),
        (named.replace("6061-T6", "6061-T6?"), "“?” is not read here"),
        (named.replace("6061-T6", "6061-T6555"), "“t6555” is not read here"),
        (named.replace("6061-T6", "6061-T6 7075-T6"), "of two grades, 6061 and 7075"),
        (named.replace("6061-T6", "6061-T6 T4"), "of two tempers, T6 and T4"),
        (named.replace("6061-T6", "6061 plate"), "the temper of its 6061 is not said"),
        (named.replace("6061-T6", "aluminum 6061"), "the temper of its 6061 is not said"),
    ] {
        open(&mill(&more), why);
    }
    for note in ["6061-T6, black anodized", "6061-T651 plate", "6061-T6, from 28 mm plate", "Aluminum 6061-T6; machined from 110 x 80 x 68 block", "1/4 in plate"] {
        assert!(plan(&mill(&(named.replace("6061-T6", "aluminum-6061") + &format!(r#", "material_note": "{note}""#)))).summary.ready_to_order, "{note}");
    }
    for grade in [
        "4140 steel",
        "stainless-17-4ph",
        "SUS303",
        "S45C",
        "18-8 stainless steel",
        "titanium grade 5",
        "brass C360",
        "aluminum-6005a-t5",
        "Delrin",
        "nylon-pa6-mc901",
        "AL6061-T6511",
    ] {
        assert_eq!(sources(&plan(&mill(&named.replace("6061-T6", grade))))[0].say, "make this", "{grade}");
    }
    let todo = plan(&mill(r#", "material": "6061-T6""#)).summary.sourcing_readiness.unwrap().needs_attention;
    assert!(todo.line_count == 1 && todo.items[0].action_hint.contains("CNC Mill is assumed"), "{todo:?}");
    // What the design says is on the line, read or not, and the temper that Ink's own name stands for.
    let md = crate::render::render_order_packet_markdown(&plan(&mill(&(named.replace("6061-T6", "aluminum-6061") + r#", "material_note": "black anodized""#))));
    assert!(md.contains("The design says: black anodized; aluminum-6061 is checked as T6 | make this"), "{md}");
    // The shop is asked for the temper that the part is checked as, or that its note gives.
    for (material, note, asked) in [("aluminum-6061", "", "aluminum-6061-t6"), ("aluminum 6061", "6061-T651", "'aluminum 6061-t651'"), ("6061-T6", "", "6061-T6")] {
        let md = crate::render::render_order_packet_markdown(&plan(&mill(&(named.replace("6061-T6", material) + &format!(r#", "material_note": "{note}""#)))));
        assert!(md.contains(&format!("--material {asked} ")), "{md}");
    }
    // A sheet's note is held against its model: its gauge, and each bend.
    let fold = |note: &str| {
        let sheet = r#", "process": "sheet_metal", "process_inferred": false, "material": "aluminum-5052", "sheet_thickness_mm": 1.6002, "stock_form": "formed sheet", "bend_count": 2, "bends": [[90, 0.9906], [90, 0.9906]]"#;
        mill(&format!(r#"{sheet}, "material_note": "OSH Cut 5052-H32 aluminum, 0.063 in; {note}""#))
    };
    for note in ["two 90 degree bends, inside radius 0.039 in", "R0.039 in", "0.039 in inside radius"] {
        assert_eq!(sources(&plan(&fold(note)))[0].say, "make this", "{note}");
    }
    for note in ["three 90 degree bends", "two 60 degree bends", "inside radius 0.125 in", "R0.125 in", "0.090 in", "flat", "black anodized"] {
        open(&fold(note), &format!("“{note}” is not read here"));
    }
    // So are a print's words and a bought part's.
    let said = |line: &str| BomReport { print_3d: vec![PrintPart { design_notes: vec![line.into()], ..print("cap", Some("fdm")) }], ..Default::default() };
    assert!(plan(&said("material-note: PETG filament")).summary.ready_to_order);
    open(&said("material-note: PETG, printed solid"), "“printed solid” is not read here");
    let mut words = bought("Pololu", "2133", "Pololu", "2133");
    words.items[0].design_notes = vec!["material-note: Pololu 2133".into()];
    assert!(plan(&BomReport { buy_by_vendor: vec![words.clone()], ..Default::default() }).summary.ready_to_order);
    words.items[0].design_notes = vec!["stock-note: the 24 V one".into()];
    open(&BomReport { buy_by_vendor: vec![words], ..Default::default() }, "the design says “stock-note: the 24 V one”");
    open(&said("material-note: 仅限尼龙"), "“仅限尼龙” is not read here");
    // `ABC-123` is said again, and not turned round, denied or under a key that denies it.
    let shop = |line: &str| {
        let mut one = bought("Parts Store", "ABC-123", "", "");
        one.items[0].design_notes = vec![line.into()];
        BomReport { buy_by_vendor: vec![one], ..Default::default() }
    };
    assert!(plan(&shop("note: Parts-Store's")).summary.purchase_holds == 1);
    assert!(plan(&shop("note: ABC-123")).summary.ready_to_order);
    for line in ["note: 不要ABC-123", "note: 不要", "note: ≠ABC-123", "note: ABC-123?", "note: ✓", "note: 123-ABC", "do not order: ABC-123", "note: not ABC-123"] {
        open(&shop(line), &format!("the design says “{line}”"));
    }
    for how in ["not specified", "xyz", "FDM or SLA", "or equal"] {
        open(&BomReport { print_3d: vec![print("cap", Some(how))], ..Default::default() }, &format!("printed by “{how}”, which is not read here"));
    }
    // A saved bill's line of cuts that is of packs too is of neither, and `TBD OR EQUAL` names no part.
    let mut cuts = bought("Parts Store", "ABC-123", "", "");
    (cuts.items[0].quantity, cuts.items[0].cuts_mm, cuts.items[0].pack_qty) = (2, vec![2100.0, 400.0], Some(5));
    open(&BomReport { buy_by_vendor: vec![cuts], ..Default::default() }, "2 cut to length and to come in packs of 5: say which");
    for (one, named) in [("TBD OR EQUAL", false), ("Unknown M3 or equal", false), ("OR EQUAL", false), ("Bossard M3 or equal", true), ("Bossard M3 OR EQUAL", true)] {
        assert_eq!(crate::bom::states_maker_number(None, None, Some(one)), named, "{one}");
    }
    for how in [" ", "unknown", "TBD"] {
        open(&BomReport { print_3d: vec![print("cap", Some(how))], ..Default::default() }, "a 3D print is assumed");
    }

    // A bill that lists too few packs for its pieces is ordered by the pieces, at no price it did not work out.
    let mut packs = bought("McMaster-Carr", "91290A111", "", "");
    (packs.items[0].quantity, packs.items[0].pack_qty, packs.items[0].packs_to_order, packs.items[0].order_cost) = (12, Some(10), Some(1), Some(4.2));
    packs.items[0].price = Some(serde_json::from_str(r#"{"currency": "USD", "basis": "pack"}"#).unwrap());
    let p = plan(&BomReport { buy_by_vendor: vec![packs], ..Default::default() });
    let line = &p.handoffs[0].items[0];
    assert_eq!((line.order_quantity, line.order_cost), (2, None));
    assert!(crate::render::render_order_packet_markdown(&p).contains("| 12 | 2 packs of 10 |"));

    // Disputed packs must not reach either the saved bill's CSV or a shop's order pad.
    let mut disputed = bought("McMaster-Carr", "91290A111", "", "");
    let screw = &mut disputed.items[0];
    screw.vendor = disputed.vendor.clone();
    screw.has_vendor = true;
    (screw.quantity, screw.pack_qty) = (101, Some(200));
    screw.price = Some(serde_json::from_str(r#"{"currency":"USD","basis":"pack","pack_qty":100,"pack_price":4.2}"#).unwrap());
    let mut bill = BomReport { buy_by_vendor: vec![disputed], ..Default::default() };
    assert!(crate::bom::render_bom_vendor_carts(&bill).is_empty());
    open(&bill, "packs of 200 and of 100: say which");
    bill.buy_by_vendor[0].items[0].lookup_url = Some("https://example.org/search".into());
    let held = plan(&bill);
    let line = &held.handoffs[0].items[0];
    assert_eq!((line.quantity, line.order_quantity, line.pack_qty, line.url.as_ref()), (101, 0, None, None));
    assert!(line.notes.iter().all(|note| !note.contains("ordering")));
    assert!(matches!(&held.handoffs[0].handoff, HandoffAction::OpenLinks { links, .. } if links.is_empty()));
    for text in [crate::render::render_order_packet_markdown(&held), crate::render::render_order_build_packet_html(&held, &bill)] {
        assert!(text.contains("Held until pack size is confirmed"), "{text}");
    }
    bill.buy_by_vendor[0].items[0].pack_qty = Some(100);
    assert!(crate::bom::render_bom_vendor_carts(&bill)["cart-mcmaster-carr.csv"].contains("91290A111,2"));

    // A price per pack with neither size is not a piece price. Even a saved count can be stale.
    let mut unknown = bill.clone();
    let screw = &mut unknown.buy_by_vendor[0].items[0];
    screw.pack_qty = None;
    screw.price.as_mut().unwrap().pack_qty = None;
    screw.order_cost = Some(4.2);
    for packs in [None, Some(1)] {
        unknown.buy_by_vendor[0].items[0].packs_to_order = packs;
        assert!(crate::bom::render_bom_vendor_carts(&unknown).is_empty());
        open(&unknown, "confirm the pieces per pack");
        let packet = crate::bom::BuildPacket::from_bom(&unknown);
        let row = &packet.vendors[0].items[0];
        assert_eq!((row.design_qty, row.order_qty, row.order_cost, row.url.as_ref()), (101, 0, None, None));
        assert_eq!((packet.cots_verified_usd, packet.readiness.needs_attention.purchase_hold_lines), (0.0, 1));
        assert!(packet.readiness.ready_to_order.vendors.is_empty());
        let held = plan(&unknown);
        let line = &held.handoffs[0].items[0];
        assert_eq!((line.quantity, line.order_quantity, line.order_cost, line.url.as_ref()), (101, 0, None, None));
    }

    // An LCSC number must not reroute the held line and discard the pack evidence.
    let held = &mut unknown.buy_by_vendor[0].items[0];
    held.category = crate::bom::BuyCategory::Electronics;
    held.sku = Some("C25804".into());
    unknown.buy_by_vendor.push(bought("LCSC", "C25805", "", ""));
    let routed = plan(&unknown);
    let seller = routed.handoffs.iter().find(|h| h.vendor == "LCSC").unwrap();
    assert_eq!(seller.items.len(), 1);
    assert_eq!(seller.items[0].sku.as_deref(), Some("C25805"));
    let held = routed.handoffs.iter().find(|h| crate::bom::holds::is_unsourced(&h.vendor)).unwrap();
    assert_eq!((held.items[0].sku.as_deref(), held.items[0].order_quantity), (Some("C25804"), 0));

    // The old subtotal for one pack must not double the savings attributed to pieces already on hand.
    let screw = &mut bill.buy_by_vendor[0].items[0];
    screw.order_cost = Some(4.2);
    let remaining = Some(Box::new(screw.clone()));
    screw.quantity = 201;
    screw.order_cost = Some(12.6);
    screw.on_bench = Some(BenchMatch { bench_name: "100 screws".into(), bench_id: "shop".into(), match_kind: "sku".into(), remaining });
    let packet = plan(&bill);
    assert_eq!(packet.handoffs[0].items[0].order_cost, Some(8.4));
    assert_eq!(packet.bench_subtracted.unwrap().saved_order_cost_usd, Some(4.2));

    // One shop number is one product: given for two makers' numbers, neither line is ordered by it, and both are said.
    let two = |other: &str| {
        let mut shop = bought("Parts Store", "ABC-XYZ-1001", "Maker Ltd", "MTR-12");
        shop.items.extend(bought("Parts Store", "ABC-XYZ-1001", "Maker Ltd", other).items);
        plan(&BomReport { buy_by_vendor: vec![shop], ..Default::default() })
    };
    let p = two("MTR-24");
    assert!(!p.summary.ready_to_order && p.summary.purchase_holds == 2);
    assert!(sources(&p).iter().all(|s| s.how == Had::Open && s.say.contains("Parts Store ABC-XYZ-1001 is given for Maker Ltd MTR-12 and for Maker Ltd MTR-24")));
    assert!(crate::render::render_order_packet_vendor_carts(&p).is_empty());
    let p = two("mtr-12");
    assert!(p.summary.ready_to_order && crate::render::render_order_packet_markdown(&p).contains("(MPN MTR-12)"));

    // Screws of no known pack are so many pieces, and cuts of a wire no number to order.
    let mut screws = bought("McMaster-Carr", "91290A111", "", "");
    (screws.items[0].quantity, screws.items[0].category) = (4, crate::bom::BuyCategory::Fastener);
    let mut wire = bought("Parts Store", "W-18", "", "");
    (wire.items[0].quantity, wire.items[0].cuts_mm) = (4, vec![2100.0, 400.0]);
    let md = crate::render::render_order_packet_markdown(&plan(&BomReport { buy_by_vendor: vec![screws, wire], ..Default::default() }));
    for said in ["| 4 | 4 pieces; check the pack size |", "| 4 | 4 cuts: 2 × (2100 + 400) mm, 5 m in all; check how the shop sells it |"] {
        assert!(md.contains(said), "{said}: {md}");
    }

    // The cuts are a link of their own beside what else the shop sells, and no cart or instruction counts them.
    let mut shop = bought("AndyMark", "am-1", "", "");
    let cuts =
        BuyItem { id: "wire".into(), name: "wire".into(), quantity: 2, cuts_mm: vec![2100.0, 400.0], purchase_url: Some("https://example.com/w".into()), ..shop.items[0].clone() };
    shop.items.push(BuyItem { sku: Some("am-2".into()), ..cuts });
    let p = plan(&BomReport { buy_by_vendor: vec![shop], ..Default::default() });
    assert_eq!(p.handoffs.iter().map(|h| (h.adapter.as_str() == "catalog_fallback", h.items[0].name.as_str())).collect::<Vec<_>>(), [(false, "part"), (true, "wire")]);
    let md = crate::render::render_order_packet_markdown(&p);
    assert!(md.contains("- 2 cuts: 2100 + 400 mm, 2.5 m in all; check how the shop sells it: **wire**") && !md.contains("2x **wire**"), "{md}");

    // Two pack sizes for one line: how many to order is not known, nor what it costs.
    let mut packs = bought("McMaster-Carr", "91290A111", "", "");
    (packs.items[0].quantity, packs.items[0].pack_qty) = (12, Some(20));
    packs.items[0].price = Some(serde_json::from_str(r#"{"currency": "USD", "basis": "pack", "pack_price": 10, "pack_qty": 5}"#).unwrap());
    let p = plan(&BomReport { buy_by_vendor: vec![packs], ..Default::default() });
    assert!(!p.summary.ready_to_order && p.handoffs[0].items[0].order_cost.is_none(), "{:?}", p.handoffs[0].items);
    assert!(sources(&p)[0].say.contains("packs of 20 and of 5"));

    // Of a generic part, the bill names one that fits.
    let mut generic = bought("Unmatched Vendor", "", "", "");
    generic.items[0].or_equal = Some("HellermannTyton 111-01910 or equal".into());
    let p = plan(&BomReport { buy_by_vendor: vec![generic], ..Default::default() });
    assert_eq!(sources(&p), [LineSource { how: Had::Find, say: "find a seller for HellermannTyton 111-01910 or equal".into() }]);
    assert!(p.summary.ready_to_order && p.summary.sourcing_readiness.unwrap().needs_attention.items.is_empty());
    for nothing in ["TBD", "unknown or equal", " "] {
        let mut generic = bought("Unmatched Vendor", "", "", "");
        generic.items[0].or_equal = Some(nothing.into());
        open(&BomReport { buy_by_vendor: vec![generic], ..Default::default() }, "nothing says who sells it");
    }

    // Out of stock, it is found elsewhere by its maker's number, or not at all.
    let mut line = ready.handoffs.iter().flat_map(|h| &h.items).find(|i| i.sku.is_some()).unwrap().clone();
    line.in_stock = Some(false);
    assert_eq!(LineSource::bought("Pololu", &line, "2026-12-25"), LineSource { how: Had::Open, say: "out of stock as of 2026-12-25".into() });
    (line.manufacturer, line.mpn) = (Some("Pololu".into()), Some("2133".into()));
    let elsewhere = LineSource::bought("Pololu", &line, "2026-12-25");
    assert_eq!((elsewhere.how, elsewhere.say.as_str()), (Had::Open, "out of stock as of 2026-12-25: find another seller for Pololu 2133"));
}

/// A sum is said to be of so many lines while any has no price.
#[test]
fn a_sum_is_not_the_cost_of_the_machine_while_a_line_has_no_price() {
    let row = |priced_lines, unpriced_lines| CategoryCostRow { priced_lines, unpriced_lines, ..Default::default() };
    let sum =
        |rows: Vec<CategoryCostRow>, unclassified_parts| OrderPacketSummary { observed_catalog_usd: 212.0, unclassified_parts, category_breakdown: rows, ..Default::default() };
    assert_eq!(sum(vec![row(9, 28), row(0, 1)], 0).cost_note().unwrap(), "$212.00 for 9 of 38 lines; 29 have no price, so this is not what the machine costs");
    assert_eq!(sum(vec![row(9, 0)], 0).cost_note().unwrap(), "$212.00 for all 9 lines, before shipping and tax");
    assert_eq!(sum(vec![row(9, 0)], 2).cost_note().unwrap(), "$212.00 for the 9 lines in this order, and more for what is not in it");
}

#[test]
fn stock_length_blocks_an_otherwise_ready_offline_order() {
    let plan = |bom: &BomReport| plan_from_bom(bom, &default_registry(), &AdapterContext::offline());
    let mut bom = BomReport {
        buy_by_vendor: vec![VendorGroup {
            vendor: "WestCoast Products".into(),
            matched_vendor: true,
            items: vec![BuyItem {
                name: "Carbon fiber tube".into(),
                sku: Some("WCP-0287".into()),
                quantity: 1,
                order_cost: Some(29.99),
                price: Some(ObservedPrice {
                    currency: "USD".into(),
                    basis: PriceBasis::Each,
                    unit_price: Some(29.99),
                    pack_price: None,
                    pack_qty: None,
                    observed_at: None,
                    note: None,
                }),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    let clean = plan(&bom);
    assert!(clean.summary.order_complete && clean.summary.ready_to_procure);
    let warning = "Required 914.4 mm > offcut 300 mm.";
    bom.bench = Some(BomBenchSummary { short_offcut: true, stock_warnings: vec![warning.into()], ..Default::default() });
    let short = plan(&bom);
    assert_eq!(short.summary.stock_warnings, [warning]);
    assert_eq!(short.bench_subtracted.unwrap().subtracted_qty, 0);
    assert_eq!(short.summary.observed_catalog_usd, 29.99);
    assert!(!short.summary.ready_to_procure);

    bom.bench = None;
    bom.buy_by_vendor[0].items[0].purchase_hold = Some("short_stock: required 1000 mm > stock 914.4 mm".into());
    let held = plan(&bom);
    assert_eq!(held.summary.purchase_holds, 1);
    assert!(!held.summary.order_complete && !held.summary.ready_to_procure);
    let item = &mut bom.buy_by_vendor[0].items[0];
    item.purchase_hold = None;
    item.on_bench = Some(BenchMatch { bench_name: "1 WCP-0287, length 300 mm".into(), bench_id: "shop".into(), match_kind: "sku".into(), remaining: None });
    let covered = plan(&bom);
    assert!(covered.summary.ready_to_procure && covered.handoffs.is_empty());
    assert_eq!(covered.bench_subtracted.unwrap().subtracted_qty, 1);
}

#[test]
fn pcb_export_uses_a_matched_tscircuit_archive_and_keeps_quote_required() {
    use crate::bom::PcbFabItem;
    use std::io::Write;
    let dir = std::env::temp_dir().join(format!("ink-buy-pcb-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let archive = dir.join("sensor-gerbers.zip");
    let write = |designator: &str| {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        for (name, text) in [
            ("F_Cu.gbr", "M02*"),
            ("B_Cu.gbr", "M02*"),
            ("Edge_Cuts.gbr", "M02*"),
            ("drill_npth.drl", "M30"),
            ("bom.csv", "Designator,Comment,Value,Footprint,JLCPCB Part #\r\nR1,\"10k, 1%\",,0603,C25804\r\n"),
            ("pick_and_place.csv", &format!("Designator,Mid X,Mid Y,Layer,Rotation\n{designator},-1.2,2.5,top,90\n")),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        crate::manual::fab_manifest::write_for_tests(&dir, "sensor", true, None);
    };
    let bom = BomReport {
        pcb_fab: vec![PcbFabItem {
            name: "sensor".into(),
            suggested_fab: "JLCPCB".into(),
            source_file: dir.join("sensor.circuit.json").display().to_string(),
            quantity: 2,
            component_count: 1,
            width_mm: 30.,
            height_mm: 40.,
            layers: 2,
            thickness_mm: 1.6,
            ..Default::default()
        }],
        ..Default::default()
    };
    let plan = || plan_from_bom(&bom, &default_registry(), &AdapterContext::offline());
    write("R2");
    assert_eq!(plan().summary.preflight_failures, 1);
    write("R1");
    let p = plan();
    assert_eq!(p.summary.quote_required_handoffs, 1);
    assert_eq!(p.summary.preflight_failures, 0);
    assert!(!p.summary.ready_to_procure);
    let HandoffAction::UploadBundle { files, upload_url, .. } = &p.custom_fabrication[0].handoff else { panic!() };
    assert_eq!(upload_url, "https://cart.jlcpcb.com/quote");
    assert_eq!(files.len(), 3);
    crate::render::export_order_packet(&p, &dir).unwrap();
    let folder = dir.join("jlcpcb-1");
    assert_eq!(std::fs::read(folder.join("Gerbers.zip")).unwrap(), std::fs::read(&archive).unwrap());
    assert_eq!(std::fs::read_to_string(folder.join("BOM.csv")).unwrap(), "Comment,Designator,Footprint,LCSC Part #\n\"10k, 1%\",R1,0603,C25804\n");
    assert_eq!(std::fs::read_to_string(folder.join("CPL.csv")).unwrap(), "Designator,Mid X,Mid Y,Layer,Rotation\nR1,-1.2,2.5,Top,90\n");
    write("R2");
    crate::render::export_order_packet(&plan(), &dir).unwrap();
    assert!(dir.join("jlcpcb-2/Gerbers.zip").exists());
    assert!(!dir.join("jlcpcb-2/CPL.csv").exists());
    std::fs::remove_dir_all(dir).unwrap();
    let missing = plan();
    assert!(missing.custom_fabrication[0].preflight.missing_export);
    assert_eq!(missing.custom_fabrication[0].preflight.status, PreflightStatus::Warn);
    assert!(!missing.summary.ready_to_procure);
}

#[test]
fn procurement_hold_counts_read_as_english() {
    let one = OrderPacketSummary { quote_required_handoffs: 1, sheet_lines_to_review: 1, preflight_failures: 1, purchase_holds: 1, budgetary_handoffs: 1, ..Default::default() };
    assert_eq!(
        one.procurement_hold().unwrap(),
        "Procurement on hold · 1 handoff needs a quote, 1 budget estimate only, 1 sheet line to review (countersinks and tapping were neither inferred nor requested), 1 substitution to verify, 1 failed check"
    );
    let many = OrderPacketSummary { quote_required_handoffs: 6, sheet_lines_to_review: 2, ..Default::default() };
    assert_eq!(
        many.procurement_hold().unwrap(),
        "Procurement on hold · 6 handoffs need quotes, 2 sheet lines to review (countersinks and tapping were neither inferred nor requested)"
    );
}

/// Offline, a shop's parts that need a quote are one handoff with a line per part, at the place of its
/// first part. A large assembly should have one set of instructions per shop.
#[test]
fn offline_quotes_are_one_handoff_per_shop_with_a_line_per_part() {
    let part = |id: &str, process, quantity, material: &str, envelope_mm| MachinedPart {
        id: id.into(),
        name: id.into(),
        process,
        quantity,
        material_class: Some("metal".into()),
        material: material.into(),
        envelope_mm,
        process_inferred: id.ends_with("-assumed"),
        ..Default::default()
    };
    let mut bom = sample_multi_vendor_bom();
    bom.cnc_laser = vec![
        part("plate-a", FabProcess::LaserCut, 2, "aluminum-6061", [80.0, 60.0, 3.175]),
        part("hub-assumed", FabProcess::CncMill, 3, "aluminum-7075", [40.0, 40.0, 12.0]),
        part("plate-b", FabProcess::LaserCut, 1, "aluminum-6061", [120.0, 50.0, 3.175]),
        part("spacer", FabProcess::CncTurn, 8, "steel", [12.7, 12.7, 6.0]),
        part("bracket-assumed", FabProcess::CncMill, 1, "aluminum-6061", [30.0, 20.0, 10.0]),
    ];
    bom.cnc_laser[1].solid_volume_cm3 = Some(12.345);
    // A sheet whose note disagrees with its temper is not quoted: it stays on its own.
    let mut conflict = part("plate-c", FabProcess::LaserCut, 5, "aluminum-5052-H34", [50.0, 50.0, 1.6]);
    conflict.material_note = Some("5052-H32, 0.063 in".into());
    bom.cnc_laser.push(conflict);
    let ctx = AdapterContext::offline();
    let packet = plan_from_bom(&bom, &default_registry(), &ctx);
    let shops: Vec<(&str, Vec<(&str, usize)>)> =
        packet.custom_fabrication.iter().map(|h| (h.vendor.as_str(), h.items.iter().map(|i| (i.id.as_str(), i.quantity)).collect())).collect();
    assert_eq!(
        shops,
        [
            ("OSH Cut", vec![("plate-a", 2), ("plate-b", 1)]),
            ("SSG MFG", vec![("hub-assumed", 3), ("spacer", 8), ("bracket-assumed", 1)]),
            ("Custom sheet metal", vec![("plate-c", 5)]),
        ],
        "{:#?}",
        packet.custom_fabrication
    );
    assert_eq!((packet.summary.custom_fab_handoffs, packet.summary.total_qty_to_buy), (3, 18 + 2 + 1 + 3 + 8 + 1 + 5));
    let (osh, ssg) = (&packet.custom_fabrication[0], &packet.custom_fabrication[1]);
    for h in [osh, ssg] {
        assert_eq!((h.pricing.freshness, h.pricing.priced_items, h.pricing.unpriced_items, h.pricing.order_total), (PriceFreshness::QuoteRequired, 0, h.items.len(), None));
        assert!(h.pricing.note.as_deref().is_some_and(|n| n.starts_with(&format!("{} part(s) need a vendor quote.", h.items.len()))), "{:?}", h.pricing.note);
        assert!(!h.safety.order_placed && !h.safety.payment_submitted && h.safety.human_approval_required);
    }
    assert_eq!(osh.preflight.status, PreflightStatus::NotApplicable, "{:#?}", osh.preflight);
    // Each part's own quote command is its own step, under its name; each finding is tagged once.
    let HandoffAction::UploadBundle { upload_url, configurator_steps, .. } = &ssg.handoff else { panic!("{:#?}", ssg.handoff) };
    assert_eq!(upload_url, "https://ssgmfg.com/build");
    assert_eq!(configurator_steps.len(), 3, "{configurator_steps:#?}");
    for (step, (name, qty)) in configurator_steps.iter().zip([("hub-assumed", 3), ("spacer", 8), ("bracket-assumed", 1)]) {
        assert!(step.starts_with(&format!("[{name}] Run `ink buy quote --vendor ssgmfg")) && step.contains(&format!("--qty {qty} --live")), "{step}");
    }
    assert_eq!(ssg.preflight.status, PreflightStatus::Warn);
    let assumed: Vec<&String> = ssg.preflight.warnings.iter().filter(|w| w.contains("was assumed")).collect();
    assert_eq!(assumed.len(), 2, "{:#?}", ssg.preflight.warnings);
    assert!(assumed.iter().all(|w| w.starts_with("[hub-assumed] CNC Mill") || w.starts_with("[bracket-assumed] CNC Mill")), "{assumed:#?}");
    assert!(ssg.preflight.measured_facts.iter().any(|f| f.name == "quantity" && f.value == "[spacer] 8"), "{:#?}", ssg.preflight.measured_facts);
    assert!(ssg.preflight.measured_facts.contains(&MeasuredFact::new("volume_mm3", "[hub-assumed] 12345", Some("mm^3"), "ink-bom solid volume")));
    assert!(ssg.preflight.measured_facts.iter().any(|f| f.name == "volume_mm3" && f.value == "[bracket-assumed] 3000" && f.source.contains("estimated")));
    assert_eq!(ssg.items.iter().filter_map(|i| i.assumed_process).count(), 2);
    assert!(packet.custom_fabrication[2].preflight.warnings.iter().any(|w| w.contains("temper conflict")));
}

#[test]
fn offline_prints_share_a_shop_but_keep_each_stl_and_material() {
    let print = |name: &str, material: &str, quantity, size| PrintPart {
        technology: Some("fdm".into()),
        id: name.into(),
        name: name.into(),
        quantity,
        material: material.into(),
        envelope_mm: [size; 3],
        ..Default::default()
    };
    let bom =
        BomReport { print_3d: vec![print("cap", "pla", 2, 20.), print("huge", "pla", 1, 900.), print("base", "petg", 3, 30.), print("duct", "abs", 4, 40.)], ..Default::default() };
    let ctx = AdapterContext::offline();
    let packet = plan_from_bom(&bom, &default_registry(), &ctx);
    let [shop, failed, manual] = packet.custom_fabrication.as_slice() else { panic!("{:?}", packet.custom_fabrication) };
    assert_eq!(shop.vendor, "Slant 3D");
    assert_eq!(shop.items.iter().map(|i| (i.id.as_str(), i.quantity)).collect::<Vec<_>>(), [("cap", 2), ("base", 3)]);
    assert_eq!(shop.pricing.unpriced_items, 2);
    let HandoffAction::UploadBundle { configurator_steps, material_sku, .. } = &shop.handoff else { panic!() };
    assert!(material_sku.is_none());
    for (name, qty) in [("cap", 2), ("base", 3)] {
        assert!(configurator_steps.iter().any(|s| s.contains(&format!("{name}.stl")) && s.contains(&format!("--qty {qty}"))));
    }
    assert_eq!(failed.preflight.status, PreflightStatus::Fail);
    assert!(failed.preflight.measured_facts.contains(&MeasuredFact::new("bounding_box_mm", "900.0 x 900.0 x 900.0", Some("mm"), "ink-geometry")));
    assert!(!failed.preflight.measured_facts.iter().any(|f| f.name == "flat_envelope" || f.name == "thickness"));
    assert_eq!(manual.adapter, "manual_fabrication");
}

#[test]
fn plan_from_bom_rolls_up_category_cost_breakdown_across_cots_fabrication_wiring_and_non_usd() {
    use crate::bom::{BuyCategory, CostCategory};
    use crate::render::render_order_packet_markdown;

    let price = |cur: &str, cost: f64| ObservedPrice {
        currency: cur.to_owned(),
        basis: PriceBasis::Each,
        unit_price: Some(cost),
        pack_price: None,
        pack_qty: None,
        observed_at: Some("2026-12-19".to_owned()),
        note: None,
    };
    let bom = BomReport {
        schema_version: "1.0.0".to_owned(),
        assembly_name: "category-rollup".to_owned(),
        source_file: "category-rollup.ink".to_owned(),
        buy_by_vendor: vec![
            VendorGroup {
                vendor: "McMaster-Carr".to_owned(),
                matched_vendor: true,
                items: vec![BuyItem {
                    id: "hw-1".to_owned(),
                    name: "M3x8 SHCS".to_owned(),
                    category: BuyCategory::Fastener,
                    vendor: "McMaster-Carr".to_owned(),
                    has_vendor: true,
                    sku: Some("91290A113".to_owned()),
                    quantity: 10,
                    order_cost: Some(20.0),
                    price: Some(price("USD", 2.0)),
                    ..Default::default()
                }],
                ..Default::default()
            },
            VendorGroup {
                vendor: "BerryBase".to_owned(),
                matched_vendor: true,
                items: vec![BuyItem {
                    id: "elec-eur".to_owned(),
                    name: "Raspberry Pi 5".to_owned(),
                    category: BuyCategory::Electronics,
                    vendor: "BerryBase".to_owned(),
                    has_vendor: true,
                    sku: Some("RPI5-8GB".to_owned()),
                    quantity: 1,
                    order_cost: Some(189.0),
                    price: Some(price("EUR", 189.0)),
                    ..Default::default()
                }],
                ..Default::default()
            },
            VendorGroup {
                vendor: "West3D".to_owned(),
                matched_vendor: true,
                items: vec![BuyItem {
                    id: "motion-1".to_owned(),
                    name: "NEMA 17 Stepper Motor".to_owned(),
                    category: BuyCategory::Motion,
                    vendor: "West3D".to_owned(),
                    has_vendor: true,
                    sku: Some("LDO-42STH40".to_owned()),
                    quantity: 1,
                    order_cost: Some(80.0),
                    price: Some(price("USD", 80.0)),
                    ..Default::default()
                }],
                ..Default::default()
            },
            VendorGroup {
                vendor: "DigiKey".to_owned(),
                matched_vendor: true,
                items: vec![BuyItem {
                    id: "wire-1".to_owned(),
                    name: "22 AWG hookup wire, 4-wire motor harness".to_owned(),
                    category: BuyCategory::Electronics,
                    vendor: "DigiKey".to_owned(),
                    has_vendor: true,
                    sku: Some("3050-22-BL-ND".to_owned()),
                    quantity: 4,
                    ..Default::default()
                }],
                ..Default::default()
            },
        ],
        cnc_laser: vec![MachinedPart {
            id: "custom:chassis".to_owned(),
            name: "chassis".to_owned(),
            process: FabProcess::SheetMetal,
            quantity: 1,
            material_class: Some("metal".into()),
            material: "aluminum-5052".to_owned(),
            envelope_mm: [120.0, 80.0, 1.6],
            ..Default::default()
        }],
        ..Default::default()
    };

    let packet = plan_from_bom(&bom, &default_registry(), &AdapterContext::offline());
    let cats = &packet.summary.category_breakdown;
    let find = |c: CostCategory| cats.iter().find(|r| r.category == c).unwrap_or_else(|| panic!("missing {c:?}: {cats:#?}"));

    assert_eq!((find(CostCategory::Hardware).known_usd, find(CostCategory::Hardware).share_usd_pct), (20.0, Some(20.0)));
    assert_eq!((find(CostCategory::Motion).known_usd, find(CostCategory::Motion).share_usd_pct), (80.0, Some(80.0)));
    assert_eq!(find(CostCategory::Electronics).non_usd_subtotals.get("EUR").copied(), Some(189.0));
    assert_eq!((find(CostCategory::Wiring).priced_lines, find(CostCategory::Wiring).unpriced_lines), (0, 1));
    assert_eq!((find(CostCategory::Fabrication).priced_lines, find(CostCategory::Fabrication).unpriced_lines), (0, 1));

    // Exact rollup invariants across the whole packet.
    let sum_usd: f64 = cats.iter().map(|r| r.known_usd).sum();
    assert_eq!(round_money(sum_usd), round_money(packet.summary.live_priced_usd + packet.summary.observed_catalog_usd));
    assert_eq!(cats.iter().map(|r| r.line_items).sum::<usize>(), packet.summary.total_items_to_buy);
    assert_eq!(cats.iter().filter_map(|r| r.non_usd_subtotals.get("EUR")).sum::<f64>(), 189.0);

    let md = render_order_packet_markdown(&packet);
    assert!(md.contains("## Cost Breakdown by Category"), "{md}");
    assert!(md.contains("| Hardware | 1 | 1 / 0 | $20.00 | 20.0% | — |"), "{md}");
    assert!(md.contains("| Motion | 1 | 1 / 0 | $80.00 | 80.0% | — |"), "{md}");
    assert!(md.contains("| Electronics | 1 | 1 / 0 | — | 0.0% | 189.00 EUR |"), "{md}");
    assert!(md.contains("| Wiring | 1 | 0 / 1 | — | 0.0% | — |"), "{md}");
}

#[test]
fn scaled_vendor_switch_keeps_distinct_packet_lines_and_their_own_alternates() {
    use serde_json::json;
    let mut items = Vec::new();
    for id in ["digikey:q8149-nd:aaaa", "digikey:q8149-nd:bbbb", "mirror:digikey:q8149-nd:aaaa", "digikey:q8149-nd", "digikey:other"] {
        items.push(json!({
            "id":id, "name":id, "vendor":"DigiKey","has_vendor":true,"sku":"Q8149-ND","quantity":2,
            "price":{"currency":"USD","basis":"each","unit_price":1.8},"order_cost":3.6,
            "alternate_suppliers":[{"vendor":"Mouser","sku":"562-08149-PK25","interchangeable":true,
                "price":{"currency":"USD","basis":"pack","pack_price":22.0,"pack_qty":25}}]
        }));
    }
    items[1]["alternate_suppliers"].as_array_mut().unwrap().push(json!({"vendor":"Arrow","sku":"ARW-1","interchangeable":true}));
    let bom = BomReport {
        buy_by_vendor: vec![VendorGroup { vendor: "DigiKey".into(), items: serde_json::from_value(json!(items)).unwrap(), ..Default::default() }],
        ..Default::default()
    };
    let plan = || {
        let scaled = crate::bom::scale_bom_report(&bom, 10).unwrap();
        plan_from_bom(&scaled, &default_registry(), &AdapterContext::offline())
    };
    let packet = plan();
    let lines = &packet.handoffs[0].items;
    assert_eq!(lines.len(), 5);
    let ids = |p: &OrderPacket| p.handoffs[0].items.iter().map(|i| i.id.clone()).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids(&packet).len(), 5);
    assert_eq!(ids(&packet), ids(&plan()));
    assert!(ids(&packet).contains("mirror:mouser:562-08149-pk25:aaaa"));
    for line in lines {
        assert_eq!(line.alternate_suppliers.iter().any(|a| a.vendor == "Arrow"), line.name.ends_with(":bbbb"));
    }
}

fn consolidation_chain(drop_in: bool) -> OrderPacket {
    use serde_json::json;
    let groups = [("Pololu", 10.0, "Adafruit", 10.5), ("Adafruit", 20.0, "SparkFun", 21.0), ("SparkFun", 30.0, "", 0.0)]
        .into_iter()
        .map(|(vendor, cost, target, alt)| {
            let mut item = json!({"id":vendor,"name":vendor,"vendor":vendor,"has_vendor":true,"sku":"TEST-1","quantity":1,
                "price":{"currency":"USD","basis":"each","unit_price":cost},"order_cost":cost});
            if !target.is_empty() {
                item["alternate_suppliers"] = json!([{"vendor":target,"sku":"TEST-2","interchangeable":drop_in,
                    "price":{"currency":"USD","basis":"each","unit_price":alt}}]);
            }
            VendorGroup { vendor: vendor.into(), matched_vendor: true, items: vec![serde_json::from_value(item).unwrap()], ..Default::default() }
        })
        .collect();
    plan_from_bom(&BomReport { buy_by_vendor: groups, ..Default::default() }, &default_registry(), &AdapterContext::offline())
}

#[test]
fn consolidation_keeps_the_higher_saving_move_without_eliminating_its_target() {
    let packet = consolidation_chain(true);
    let moves = &packet.optimization.as_ref().unwrap().consolidation_opportunities;
    assert_eq!(moves.len(), 1);
    assert_eq!((moves[0].from_vendor.as_str(), moves[0].to_vendor.as_str(), moves[0].estimated_net_savings_usd), ("Pololu", "Adafruit", 7.49));
}

#[test]
fn consolidation_never_substitutes_incompatible_offers() {
    let packet = consolidation_chain(false);
    assert!(packet.optimization.is_none_or(|o| o.consolidation_opportunities.is_empty()));
}

#[test]
fn vendor_split_discloses_shipping_exclusion() {
    let packet = consolidation_chain(true);
    assert!(crate::render::render_order_packet_markdown(&packet).contains("excludes shipping"));
    assert!(serde_json::to_string(&packet).unwrap().contains("excludes shipping"));
}

/// `ink bom` sends a bought cable assembly as a discrete line (one piece per routed run) and bulk
/// wire as spool with its cut list. The plan buys pieces by count and packs, scales them with the
/// build count, and keeps only the bulk wire on the harness reels.
#[test]
fn bought_cable_assemblies_order_by_the_piece_while_bulk_wire_stays_on_the_reel() {
    use crate::bom::{BuyCategory, HarnessConductor, HarnessCutEntry, HarnessKind};
    let observed = |basis: PriceBasis, unit: Option<f64>, pack: Option<(f64, usize)>| ObservedPrice {
        currency: "USD".into(),
        basis,
        unit_price: unit,
        pack_price: pack.map(|p| p.0),
        pack_qty: pack.map(|p| p.1),
        observed_at: Some("2026-12-01".into()),
        note: None,
    };
    let line = |id: &str, vendor: &str, sku: &str, quantity: usize| BuyItem {
        id: id.into(),
        name: sku.into(),
        category: BuyCategory::Electronics,
        vendor: vendor.into(),
        has_vendor: true,
        sku: Some(sku.into()),
        quantity,
        ..Default::default()
    };
    let group = |vendor: &str, items: Vec<BuyItem>| VendorGroup { vendor: vendor.into(), matched_vendor: true, items, ..Default::default() };
    let ffc = BuyItem {
        price: Some(observed(PriceBasis::Each, Some(1.31), None)),
        extended_cost: Some(1.31),
        order_cost: Some(1.31),
        notes: Some("fixed-length 100 mm cable assembly, bought whole and never cut: covers routed run(s) 60.353 mm; slack 39.647 mm at the longest".into()),
        ..line("digikey:ffc-15p-100", "DigiKey", "FFC-15P-100", 1)
    };
    let wire =
        BuyItem { shop_prep: Some("Cut 4 lead(s) from wire spool: 322.5 mm (0.32 m / 1.1 ft) total".into()), ..line("digikey:3050-22-bl-nd", "DigiKey", "3050-22-BL-ND", 4) };
    let jumper = BuyItem {
        price: Some(observed(PriceBasis::Pack, Some(1.25), Some((12.5, 10)))),
        pack_qty: Some(10),
        packs_to_order: Some(1),
        extended_cost: Some(2.5),
        order_cost: Some(12.5),
        ..line("acme-wire:gh4-200-10", "Acme Wire", "GH4-200-10", 2)
    };
    let conductor = |index: usize, mm: f64| HarnessConductor { index, cut_length_mm: mm, instance_paths: vec![format!("root/mwire-{}", index - 1)], ..Default::default() };
    let loom = HarnessCutEntry {
        manufacturer: None,
        name: "motor-loom".into(),
        kind: HarnessKind::WireBundle,
        quantity: 1,
        conductor_count: 4,
        gauge: Some("22 AWG".into()),
        conductors: vec![conductor(1, 80.938), conductor(2, 80.294), conductor(3, 80.667), conductor(4, 80.565)],
        min_cut_length_mm: 80.294,
        max_cut_length_mm: 80.938,
        total_spool_length_mm: 322.464,
        source: "wire_bundle".into(),
        vendor: Some("DigiKey".into()),
        sku: Some("3050-22-BL-ND".into()),
        ..Default::default()
    };
    let bom = BomReport {
        assembly_name: "wired".into(),
        buy_by_vendor: vec![group("DigiKey", vec![ffc, wire]), group("Acme Wire", vec![jumper])],
        harness_cut_list: vec![loom],
        ..Default::default()
    };
    let plan = |bom: &BomReport| plan_from_bom(bom, &default_registry(), &AdapterContext::offline());
    // (pieces, order quantity, order cost) for each line, the spool prep, and the reel total.
    for (units, ffc, jumper, wire, prep, reel_mm) in [
        (1, (1, 1, Some(1.31)), (2, 1, Some(12.5)), (4, 4, None), "Cut 4 lead(s) from wire spool: 322.5 mm (0.32 m / 1.1 ft) total", 322.464),
        (3, (3, 3, Some(3.93)), (6, 1, Some(12.5)), (12, 12, None), "Cut 12 lead(s) from wire spool: 967.4 mm (0.97 m / 3.2 ft) total", 967.392),
    ] {
        let packet = plan(&crate::bom::scale_bom_report(&bom, units).unwrap());
        let item = |id: &str| packet.handoffs.iter().flat_map(|h| &h.items).find(|i| i.id == id).unwrap_or_else(|| panic!("{id}"));
        let got = |id: &str| (item(id).quantity, item(id).order_quantity, item(id).order_cost);
        assert_eq!(got("digikey:ffc-15p-100"), ffc, "{units}");
        assert_eq!(got("acme-wire:gh4-200-10"), jumper, "{units}");
        assert_eq!(got("digikey:3050-22-bl-nd"), wire, "{units}");
        assert_eq!(item("digikey:3050-22-bl-nd").shop_prep.as_deref(), Some(prep));
        assert!(item("digikey:ffc-15p-100").shop_prep.is_none() && item("acme-wire:gh4-200-10").shop_prep.is_none());
        assert_eq!(packet.summary.observed_catalog_usd, round_money(ffc.2.unwrap() + 12.5));
        assert_eq!((packet.summary.unpriced_lines, packet.summary.missing_sku_lines, packet.summary.purchase_holds), (1, 0, 0));
        let reels = packet.summary.harness_summary.as_ref().unwrap();
        assert_eq!((reels.harness_count, reels.total_conductors, reels.total_spool_length_mm), (1, 4 * units, reel_mm), "{units}");
        assert_eq!(packet.harness_cut_list.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(), ["motor-loom"]);
    }

    // Saved before wires were asked whether they reach, no wire of it is cut or bought, at any number of machines. All else is.
    let read_back = |b: BomReport| crate::bom::parse_bom_json(&serde_json::to_string(&BomReport { schema_version: "1.0.0".into(), ..b }).unwrap()).unwrap();
    let mut linked = bom.clone();
    for item in &mut linked.buy_by_vendor[0].items {
        (item.has_vendor, item.purchase_url) = (true, Some(format!("https://www.digikey.com/{}", item.sku.as_deref().unwrap())));
    }
    // Another shop's part under the wire's number is no wire. A finished lead was picked by its run, and is held like the wire.
    linked.buy_by_vendor.push(group(
        "Bolt Shop",
        vec![BuyItem { has_vendor: true, purchase_url: Some("https://bolts.example/1".into()), ..line("bolt-shop:3050-22-bl-nd", "Bolt Shop", "3050-22-BL-ND", 1) }],
    ));
    let lead = BuyItem {
        notes: Some(format!("fixed-length 152.4 mm {}: covers routed run(s) 100 mm", crate::bom::WHOLE_CABLE)),
        instance_paths: vec!["root/w/lead".into()],
        ..line("jst:lead", "JST Shop", "AGHGH28K152", 1)
    };
    linked.buy_by_vendor.push(group("JST Shop", vec![lead.clone()]));
    let saved = read_back(linked);
    for units in [1, 3] {
        let old = crate::bom::scale_bom_report(&saved, units).unwrap();
        let packet = plan(&old);
        assert!(packet.harness_cut_list.is_empty() && packet.summary.harness_summary.is_none() && !packet.summary.order_complete, "{units}");
        let named: Vec<&str> = packet.summary.wires_not_cut.iter().flatten().map(|w| w.wire.as_str()).collect();
        assert_eq!(named, ["root/mwire-0", "root/mwire-1", "root/mwire-2", "root/mwire-3", "FFC-15P-100", "root/w/lead"]);
        let item = |id: &str| packet.handoffs.iter().flat_map(|h| &h.items).find(|i| i.id == id).unwrap();
        assert!(item("digikey:3050-22-bl-nd").purchase_hold.is_some() && item("digikey:3050-22-bl-nd").shop_prep.as_deref().unwrap().starts_with("Do not cut"));
        assert_eq!(
            (item("bolt-shop:3050-22-bl-nd").quantity, item("bolt-shop:3050-22-bl-nd").purchase_hold.as_deref(), item("jst:lead").purchase_hold.is_some()),
            (units, None, true)
        );
        // No link or list goes to a shop for what is held, and the bolt has its own.
        let sent = serde_json::to_string(&packet.handoffs.iter().map(|h| &h.handoff).collect::<Vec<_>>()).unwrap();
        assert!(sent.contains("https://bolts.example/1") && !sent.contains("digikey.com") && !sent.contains("AGHGH28K152"), "{sent}");
        let views = [
            crate::render::render_order_packet_markdown(&packet),
            crate::render::render_order_packet_html(&packet),
            crate::render::render_order_build_packet_markdown(&packet, &old),
            crate::render::render_order_build_packet_html(&packet, &old),
        ];
        for view in views {
            assert!(view.contains("root/mwire-0") && !view.contains("lead(s) from wire spool") && !view.contains("80.938") && !view.contains("322."), "{view}");
        }
    }
    // So is one with no wire to cut at all.
    let leads = read_back(BomReport { assembly_name: "leads".into(), buy_by_vendor: vec![group("JST Shop", vec![lead])], ..Default::default() });
    let packet = plan(&leads);
    assert!(!packet.summary.order_complete && packet.summary.purchase_holds == 1 && packet.summary.not_laid == ["root/w/lead"]);
    // One that says its wires were asked is planned as it is.
    let asked = BomReport { wires_not_cut: Some(Vec::new()), ..bom.clone() };
    assert_eq!(plan(&read_back(asked)).harness_cut_list, bom.harness_cut_list);

    // A saved bill can still have the old instruction to cut every stretch as a lead.
    let mut partial = bom;
    partial.harness_cut_list[0].conductors[1].incomplete = Some("stretch 2 of wire supply is missing".into());
    let packet = plan(&partial);
    let wire = packet.handoffs.iter().flat_map(|h| &h.items).find(|i| i.id == "digikey:3050-22-bl-nd").unwrap();
    assert!(wire.shop_prep.as_deref().unwrap().starts_with("INCOMPLETE"));
    for output in [crate::render::render_order_build_packet_markdown(&packet, &partial), crate::render::render_order_build_packet_html(&packet, &partial)] {
        assert!(output.contains("INCOMPLETE: stretch 2 of wire supply is missing"));
        assert!(!output.contains("Cut 4 lead(s)"));
    }
}
