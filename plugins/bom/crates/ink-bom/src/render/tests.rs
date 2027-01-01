use super::*;
use crate::types::{BomSummary, VendorGroup};

fn report() -> BomReport {
    BomReport {
        source_fingerprint: String::new(),
        schema_version: "1.0.0".to_owned(),
        assembly_name: "Window shade".to_owned(),
        source_file: "window_shades.ink".to_owned(),
        made_with: None,
        target: None,
        batch_units: 1,
        load_ms: 0.0,
        extract_ms: 0.0,
        total_placed_instances: 28,
        excluded_reference_instances: 0,
        solder_joints: 0,
        total_line_items: 3,
        buy_by_vendor: vec![
            group("McMaster-Carr", item("McMaster-Carr", "90128A231", None, "Screw, \"zinc\"\r\nplated", 25, Some(1), &[])),
            group("DigiKey", item("DigiKey", "A-ND", Some("A-1"), "Connector", 1, None, &["J1"])),
            group("JLCPCB", item("JLCPCB", "C25804", None, "10k resistor", 2, None, &["R1", "R2"])),
        ],
        print_3d: Vec::new(),
        cnc_laser: Vec::new(),
        pcb_fab: Vec::new(),
        harness_cut_list: Vec::new(),
        not_laid: Vec::new(),
        wires_not_cut: None,
        not_laid_note: None,
        mass_doubts: Vec::new(),
        unclassified: Vec::new(),
        summary: BomSummary { cots_line_items: 3, cots_missing_price: 3, ..BomSummary::default() },
        bench: None,
    }
}

fn group(vendor: &str, item: BuyItem) -> VendorGroup {
    VendorGroup {
        vendor: vendor.to_owned(),
        matched_vendor: true,
        line_count: 1,
        total_quantity: item.quantity,
        priced_subtotal_usd: None,
        order_subtotal_usd: None,
        non_usd_subtotals: BTreeMap::new(),
        priced_lines: 0,
        unpriced_lines: 1,
        items: vec![item],
    }
}

fn item(vendor: &str, sku: &str, mpn: Option<&str>, name: &str, quantity: usize, packs: Option<usize>, designators: &[&str]) -> BuyItem {
    BuyItem {
        catalog_path: None,
        trust: None,
        catalog_match: None,
        id: sku.to_owned(),
        name: name.to_owned(),
        category: if designators.is_empty() { BuyCategory::Fastener } else { BuyCategory::Electronics },
        family: None,
        manufacturer: None,
        mpn: mpn.map(str::to_owned),
        or_equal: None,
        vendor: vendor.to_owned(),
        has_vendor: true,
        sku: Some(sku.to_owned()),
        quantity,
        cuts_mm: Vec::new(),
        packs_to_order: packs,
        min_order_qty: None,
        pack_qty: packs.map(|_| 25),
        price: None,
        price_tiers: Vec::new(),
        tier_metadata: None,
        offer_index: 0,
        extended_cost: None,
        order_cost: None,
        purchase_url: None,
        lookup_url: None,
        footprint: (vendor == "JLCPCB").then(|| "0603".to_owned()),
        designators: designators.iter().map(|designator| (*designator).to_owned()).collect(),
        unit_mass_g: None,
        mass_estimate: None,
        total_mass_g: None,
        instance_paths: Vec::new(),
        alternate_suppliers: Vec::new(),
        source: "test".to_owned(),
        source_ref_in_definition: false,
        notes: None,
        design_notes: Vec::new(),
        shop_prep: None,
        purchase_hold: None,
        discontinued: None,
        ended_numbers: Vec::new(),
        stock_requirement: None,
        on_bench: None,
        image_url: None,
        status: None,
    }
}

#[test]
fn csv_splits_stock_from_the_repriced_purchase() {
    let mut r = report();
    let full = &mut r.buy_by_vendor[1].items[0];
    let mut net = full.clone();
    net.order_cost = Some(42.);
    full.quantity = 6;
    full.order_cost = Some(228.);
    full.on_bench = Some(crate::types::BenchMatch { remaining: Some(Box::new(net)), bench_id: "bench".into(), bench_name: "5 A-ND".into(), match_kind: "sku".into() });
    let csv = render_csv(&r);
    assert!(csv.contains("On Bench,DigiKey,A-ND,A-1,,Connector,Electronics,,5,,,,,,,,,5 A-ND"), "{csv}");
    assert!(csv.contains("Buy,DigiKey,A-ND,A-1,,Connector,Electronics,,1,,,,,42,"), "{csv}");
    assert!(!csv.contains("228"));
}

#[test]
fn csv_escapes_commas_quotes_and_embedded_crlf() {
    let csv = render_csv(&report());
    assert!(csv.starts_with(
        "Section,Vendor,SKU,MPN,Manufacturer,Name,Category/Process,Material/Footprint,Qty,Packs,Pack Size,Unit Price,Currency,Order Cost,Envelope/Stock (mm),Mass (g),URL,Notes\r\n"
    ));
    assert!(csv.contains("Buy,McMaster-Carr,90128A231,,,\"Screw, \"\"zinc\"\"\r\nplated\",Fastener,,25,1,25,,,,,,,\r\n"));
    assert!(csv.contains(",\"R1, R2\"\r\n"));
}

#[test]
fn carts_match_vendor_headers_and_pack_quantities() {
    let carts = render_vendor_carts(&report());
    assert_eq!(carts.len(), 3);
    assert_eq!(carts["cart-mcmaster-carr.csv"], "Part Number,Quantity\r\n90128A231,1\r\n");
    assert_eq!(carts["cart-digikey.csv"], "Quantity,Part Number,Manufacturer Part Number,Customer Reference\r\n1,A-ND,A-1,J1\r\n");
    assert_eq!(carts["cart-lcsc.csv"], "LCSC Part #,Quantity,Comment,Designator,Footprint\r\nC25804,2,10k resistor,\"R1, R2\",0603\r\n");
}

#[test]
fn markdown_keeps_prices_and_completeness_explicit() {
    let mut report = report();
    report.buy_by_vendor[1].items[0].name = "Pin | header <dev>".to_owned();
    report.buy_by_vendor[1].items[0].lookup_url = Some("https://www.digikey.com/search?q=A-1".to_owned());
    let md = render_markdown(&report);
    assert!(md.starts_with("# BOM: Window shade\n\n- 28 instances → 3 line items\n"));
    assert!(md.contains("Known COTS order cost (USD) — (partial)"));
    assert!(md.contains("3 unpriced"));
    assert!(md.contains("| 1 pack of 25 (you need 25) | 90128A231 | Screw, \"zinc\" plated | — | — | — |"));
    assert!(md.contains("| 1 | A-ND / A-1 | Pin \\| header &lt;dev&gt; (J1) | — | — | [Lookup](https://www.digikey.com/search?q=A-1) |"));
    assert!(!md.contains("## PCB Fabrication"));
    assert!(!md.contains("## Unclassified"));
    assert!(!md.contains(['<', '>']));
    assert!(md.chars().all(|ch| ch.is_ascii() || "—→·".contains(ch)));
    assert_eq!(money(Some(0.07 * 3.0), "USD"), "$0.21");
    assert_eq!(money(Some(0.0001), "USD"), "$0.0001");
}

#[test]
fn html_groups_by_vendor_and_keeps_bench_made_and_unsourced_parts_quiet() {
    use crate::render_html::render_html;
    use crate::types::BenchMatch;
    use crate::types::{FabProcess, MachinedPart, ObservedPrice, PriceBasis, UnclassifiedPart};
    let mut report = report();
    report.assembly_name = "window-shade".to_owned();
    let screw = &mut report.buy_by_vendor[0].items[0];
    screw.name = "M3 screw".to_owned();
    screw.price = Some(ObservedPrice {
        currency: "USD".to_owned(),
        basis: PriceBasis::Pack,
        unit_price: Some(0.3768),
        pack_price: Some(9.42),
        pack_qty: Some(25),
        observed_at: Some("2026-11-02T10:00:00Z".to_owned()),
        note: None,
    });
    screw.order_cost = Some(9.42);
    screw.instance_paths = vec!["root/shade/screw-0".to_owned(), "root/shade/screw-1".to_owned()];
    screw.image_url = Some("https://images.example/screw.jpg".to_owned());
    report.buy_by_vendor[1].items[0].name = "Pin <dev> & \"header\"".to_owned();
    report.buy_by_vendor[1].items[0].purchase_url = Some("https://example.com/p?a=1&b=<2>".to_owned());
    report.buy_by_vendor[2].items[0].on_bench =
        Some(BenchMatch { remaining: None, bench_id: "resistor-kit".to_owned(), bench_name: "0603 resistor kit".to_owned(), match_kind: "term".to_owned() });
    report.bench = Some(crate::types::BomBenchSummary {
        profile_path: "/nonexistent/profiles/default.md".to_owned(),
        profile_item_count: 41,
        matched_lines: 1,
        matched_qty: 2,
        need_to_order_lines: 2,
        need_to_order_qty: 26,
        saved_order_cost_usd: Some(18.4),
        need_to_order_cost_usd: Some(9.42),
        ..Default::default()
    });
    let mut bearing = item("Unmatched Vendor", "", Some("6003-2RS"), "6003-2RS deep-groove ball bearing", 2, None, &[]);
    bearing.sku = None;
    bearing.has_vendor = false;
    bearing.lookup_url = Some("https://octopart.com/search?q=6003-2RS".to_owned());
    let mut stray = group("Unmatched Vendor", bearing);
    stray.matched_vendor = false;
    report.buy_by_vendor.push(stray);
    report.cnc_laser.push(MachinedPart {
        cutting_axis: None,
        placed_cutting_axis: None,
        id: "custom:balance-ring".to_owned(),
        name: "balance-ring".to_owned(),
        process: FabProcess::CncTurn,
        process_inferred: false,
        quantity: 1,
        material: "brass".to_owned(),
        material_class: Some("metal".to_owned()),
        material_note: None,
        design_notes: Vec::new(),
        bends: Vec::new(),
        material_inferred: false,
        envelope_mm: [12.0, 43.0, 50.0],
        raw_stock_mm: [45.0, 45.0, 55.0],
        stock_form: "round bar".to_owned(),
        solid_volume_cm3: None,
        unit_mass_g: None,
        mass_estimate: None,
        total_mass_g: Some(-0.0),
        raw_stock_mass_g: None,
        sheet_thickness_mm: None,
        flat_blank_mm: None,
        bend_count: None,
        unresolved_fold: false,
        classification_reason: "turned finish".to_owned(),
        fixes: Vec::new(),
        mirror_image_of: None,
        instance_paths: vec!["root/shade/balance-ring".to_owned()],
        image_url: None,
        status: None,
    });
    report.unclassified.push(UnclassifiedPart {
        id: "custom:base-harness".to_owned(),
        name: "base-harness".to_owned(),
        quantity: 1,
        material: Some("tpu".to_owned()),
        material_note: None,
        cut_length_mm: None,
        envelope_mm: [60.0, 24.0, 69.0],
        solid_volume_cm3: None,
        unit_mass_g: None,
        mass_estimate: None,
        total_mass_g: None,
        reason: "harness: assembled from wire stock".to_owned(),
        mirror_image_of: None,
        instance_paths: Vec::new(),
        image_url: None,
        status: None,
        fixes: Vec::new(),
    });

    let html = render_html(&report);
    assert!(html.starts_with("<!DOCTYPE html>\n"));
    for needle in [
        "<title>Window shade — Parts list</title>",
        "<h1>Window shade</h1><p class=\"sub\">Parts list</p>",
        "@media print",
        // By vendor: logo, subtotal, one action that copies the list and opens the order pad.
        "<h2 class=\"brand\"><span class=\"logo lg-mcmaster\" role=\"img\" aria-label=\"McMaster-Carr\"></span></h2>",
        "<span class=\"subtotal\">$9.42</span>",
        "href=\"https://www.mcmaster.com/order/\" target=\"_blank\" rel=\"noopener noreferrer\" data-copy=\"90128A231&#9;1\">Order pad",
        "data-filename=\"cart-mcmaster-carr.csv\"",
        "role=\"menuitem\" data-download>Download CSV</button>",
        // A vendor with no logo on file and no order pad: its name, a copy action, links on rows.
        "<h2 class=\"brand\">DigiKey</h2>",
        "data-copy=\"A-ND&#9;1\">Copy list",
        "Pin &lt;dev&gt; &amp; &quot;header&quot;",
        "<a class=\"go no-print\" href=\"https://example.com/p?a=1&amp;b=&lt;2&gt;\"",
        // The line's own image, its number in the UI sans, pack size and price.
        "<span class=\"thumb photo\"><img src=\"https://images.example/screw.jpg\" alt=\"\" loading=\"lazy\"/></span>",
        "<span class=\"pn\">90128A231</span>",
        "<span class=\"qty\">25<small>1 pack of 25</small></span><span class=\"price\">$9.42</span>",
        // Its drawer: its photo large, copyable number, price with its date, how many the model uses.
        "<div class=\"d-hero\"><img src=\"https://images.example/screw.jpg\" alt=\"\" loading=\"lazy\"/></div>",
        "class=\"d-pn\" data-copy=\"90128A231\" title=\"Copy part number\"><span>90128A231</span>",
        "<dt>Price</dt><dd>$9.42 · $9.42 per pack · as of 2026-11-02</dd>",
        "<dt>Vendor</dt><dd>McMaster-Carr</dd>",
        "<p class=\"d-used\">2 in model</p>",
        "<dt>Designators</dt><dd>J1</dd>",
        "<dt>Maker part no.</dt><dd>A-1</dd>",
        // The bench is one quiet line that opens to what covers each part.
        "<summary>1 on your bench · $18.40 saved ",
        "<li><span>2</span><span>10k resistor</span><span>0603 resistor kit</span></li>",
        // Made parts read as words and show their process where a vendor would be.
        ">Balance ring</button>",
        "<span class=\"pn\">CNC turn · Brass</span></span><span class=\"vendor\">CNC turn</span>",
        "<dt>Stock</dt><dd>45.00 × 45.00 × 55.00 mm · round bar</dd>",
        // No vendor or price yet: one quiet group, a muted dash, a search link.
        "<h2 class=\"brand plain\">Unsourced</h2>",
        "<span class=\"pn\">6003-2RS</span></span><span class=\"vendor\">–</span><span class=\"qty\">2</span><span class=\"price none\">–</span>",
        "aria-label=\"Search for this part\"",
        ">Base harness</button></span><span class=\"pn\">TPU</span>",
        "<p class=\"d-note\">Harness: assembled from wire stock</p>",
        // Real money, and no total of the whole while a line has no price on file.
        "<span class=\"label\">Priced so far</span><span class=\"amount\">$9.42</span><span class=\"plus\">+ 4 with no price</span></div>",
    ] {
        assert!(html.contains(needle), "missing {needle:?}");
    }
    for kind in ["connector", "shaft", "bearing", "cable"] {
        assert!(html.contains(&format!("th-{kind}{{--glyph:url(")), "no {kind} glyph");
    }
    let section = |html: &str, marker: &str| html.find(marker).unwrap_or_else(|| panic!("missing {marker}"));
    let order = [
        section(&html, "data-section=\"vendor\" data-vendor=\"mcmaster\""),
        section(&html, "data-section=\"vendor\" data-vendor=\"digikey\""),
        section(&html, "data-section=\"make\""),
        section(&html, "data-section=\"unsourced\""),
    ];
    assert!(order.is_sorted());
    // The bench line is confirmation only: its part is never an order row.
    assert!(!html.contains("data-vendor=\"jlcpcb\"") && !html.contains(">10k resistor</button>"));
    let markup = html.split("</style>").nth(1).unwrap();
    for gone in [
        "<dev>",
        "-0.0",
        "ink-mono",
        "ink-badge",
        "ink-stat",
        "data-variant=\"warning\"",
        "Bill of materials",
        "instances",
        "No bench profile",
        "Catalog price",
        "unpriced",
        "Unpriced",
        "›",
        "Used in",
        "Quote",
    ] {
        assert!(!markup.contains(gone), "{gone:?} is on the page");
    }

    // Without a bench there is no bench line at all, and nothing is priced so nothing is totalled.
    let plain = render_html(&super::tests::report());
    assert!(!plain.contains("data-section=\"bench\"") && !plain.contains("class=\"total\""));
    assert_eq!(plain.matches("data-section=\"vendor\"").count(), 3);
    assert!(plain.contains("<span class=\"vendor\">JLCPCB</span>"));
}

#[test]
fn catalog_terms_follow_the_handwheel_price_in_each_report() {
    use crate::types::{ObservedPrice, PriceBasis};
    let mut report = report();
    let mut wheel = item("Ganter", "322-200-B20-R", None, "Handwheel", 1, None, &[]);
    let terms = "Germany, net. Small order fee €10 from €25 to €49.99 net.";
    wheel.price = Some(ObservedPrice {
        currency: "EUR".into(),
        basis: PriceBasis::Each,
        unit_price: Some(49.43),
        pack_price: None,
        pack_qty: None,
        observed_at: Some("2026-12-11".into()),
        note: Some(terms.into()),
    });
    wheel.order_cost = Some(49.43);
    report.buy_by_vendor = vec![group("Ganter", wheel)];
    let html = crate::render_html(&report);
    // Details templates and the drawer are absent from a printed packet.
    assert!(html.split("<div class=\"row\">").skip(1).any(|row| row.split("</div>").next().unwrap().contains(terms)));
    for text in [render_csv(&report), render_markdown(&report), html] {
        assert!(text.contains(terms) && text.contains("49.43"));
    }
}

#[test]
fn markdown_summary_includes_non_usd_cots_totals() {
    let mut r = report();
    r.summary.known_cots_order_cost_usd = 91.34;
    r.summary.known_cots_non_usd.insert("EUR".to_owned(), 189.0);
    r.summary.known_cots_non_usd.insert("CHF".to_owned(), 1.2);
    let md = render_markdown(&r);
    assert!(md.contains("Known COTS order cost (USD) $91.34 + 1.20 CHF, 189.00 EUR (partial)"), "{md}");
}

#[test]
fn csv_and_vendor_carts_neutralize_formula_injection_and_honor_order_quantities() {
    let mut r = report();
    // Formula-injection payloads across leading =, +, -, @, and whitespace+formula.
    let mut mc = item("McMaster-Carr", "91290A115", None, "=HYPERLINK(\"https://evil.test\",\"M3\")", 101, None, &[]);
    mc.pack_qty = Some(100);
    let mut dk = item("DigiKey", "3050-ND", Some("+3050-MPN"), "@22 AWG, wire", 25, None, &[]);
    dk.min_order_qty = Some(10); // quantity (25) > MOQ (10) -> must order 25, NOT 10.
    let mut mouser = item("Mouser", "TBD", Some("NE8FDY-C6"), "-Panel jack", 3, None, &[]);
    mouser.purchase_hold = None;
    let mut uline = item("Uline", "S-26012", None, " =SUM(A1:A2)", 1, Some(8), &[]);
    uline.pack_qty = Some(12);
    let mut held = item("MISUMI", "HFS5-2020-360", None, "Held extrusion", 2, None, &[]);
    held.purchase_hold = Some("unverified substitute".to_owned());
    r.buy_by_vendor = vec![group("McMaster-Carr", mc), group("DigiKey", dk), group("Mouser", mouser), group("Uline", uline), group("MISUMI", held)];

    let csv = render_csv(&r);
    assert!(csv.contains("\"'=HYPERLINK(\"\"https://evil.test\"\",\"\"M3\"\")\""), "{csv}");
    assert!(csv.contains("'+3050-MPN"), "{csv}");
    assert!(csv.contains("\"'@22 AWG, wire\""), "{csv}");
    assert!(csv.contains("'-Panel jack"), "{csv}");
    assert!(csv.contains("' =SUM(A1:A2)"), "{csv}");

    let carts = render_vendor_carts(&r);
    // Pack quantity inferred cleanly even when packs_to_order is None (101 / 100 -> 2 packs).
    assert_eq!(carts["cart-mcmaster-carr.csv"], "Part Number,Quantity\r\n91290A115,2\r\n");
    // DigiKey honors quantity > min_order_qty (25, not 10) and neutralizes +/@ cells.
    assert_eq!(carts["cart-digikey.csv"], "Quantity,Part Number,Manufacturer Part Number,Customer Reference\r\n25,3050-ND,'+3050-MPN,\"'@22 AWG, wire\"\r\n");
    // Mouser strips placeholder SKU ("TBD") and falls back to MPN in column 1; neutralizes - in ref.
    assert_eq!(carts["cart-mouser.csv"], "Mouser Part Number,Quantity,Customer Part Number\r\nNE8FDY-C6,3,'-Panel jack\r\n");
    // Uline honors minimum-packs (8 packs) and neutralizes leading whitespace + '='.
    assert!(carts["cart-uline.csv"].contains("S-26012,8,,' =SUM(A1:A2),"), "{}", carts["cart-uline.csv"]);
    // Held items never appear in vendor quick-order carts.
    assert!(!carts.contains_key("cart-misumi.csv"), "{carts:?}");
}

#[test]
fn markdown_renders_harness_cut_list_and_category_cost_breakdown() {
    use crate::types::{CategoryCostRow, CostCategory, HarnessConductor, HarnessCutEntry, HarnessCutSummary, HarnessKind};
    let mut r = report();
    r.harness_cut_list = vec![
        HarnessCutEntry {
            manufacturer: None,
            name: "motor-loom".into(),
            kind: HarnessKind::WireBundle,
            quantity: 1,
            conductor_count: 4,
            gauge: Some("22 AWG".into()),
            jacket_diameter_mm: Some(1.1),
            conductors: vec![
                HarnessConductor { index: 1, cut_length_mm: 258.3, color: Some("#EF2521".into()), instance_paths: vec!["root/mwire-0".into()], ..Default::default() },
                HarnessConductor { index: 2, cut_length_mm: 257.9, color: Some("#1258FE".into()), instance_paths: vec!["root/mwire-1".into()], ..Default::default() },
                HarnessConductor { index: 3, cut_length_mm: 258.2, color: Some("#0CA94B".into()), instance_paths: vec!["root/mwire-2".into()], ..Default::default() },
                HarnessConductor { index: 4, cut_length_mm: 258.0, color: Some("#191C24".into()), instance_paths: vec!["root/mwire-3".into()], ..Default::default() },
            ],
            min_cut_length_mm: 257.9,
            max_cut_length_mm: 258.3,
            total_spool_length_mm: 1032.4,
            source: "wire_bundle".into(),
            vendor: Some("DigiKey".into()),
            sku: Some("3050-22-BL-ND".into()),
            ..Default::default()
        },
        HarnessCutEntry {
            manufacturer: None,
            name: "flex".into(),
            kind: HarnessKind::RibbonCable,
            quantity: 1,
            conductor_count: 1,
            width_mm: Some(20.0),
            thickness_mm: Some(0.65),
            conductors: vec![HarnessConductor {
                index: 1,
                cut_length_mm: 333.188,
                color: Some("#E4D2B0".into()),
                instance_paths: vec!["root/ribbon".into()],
                ..Default::default()
            }],
            min_cut_length_mm: 333.188,
            max_cut_length_mm: 333.188,
            total_spool_length_mm: 333.188,
            source: "ribbon_cable".into(),
            ..Default::default()
        },
    ];
    r.summary.harness_summary = Some(HarnessCutSummary {
        harness_count: 2,
        total_conductors: 5,
        total_wire_spool_mm: 1032.4,
        total_ribbon_length_mm: 333.188,
        total_spool_length_mm: 1365.588,
        reels: Vec::new(),
    });
    let mut eur = BTreeMap::new();
    eur.insert("EUR".to_owned(), 189.0);
    r.summary.category_breakdown = vec![
        CategoryCostRow {
            category: CostCategory::Hardware,
            line_items: 4,
            total_quantity: 20,
            priced_lines: 4,
            unpriced_lines: 0,
            known_usd: 25.0,
            share_usd_pct: Some(25.0),
            non_usd_subtotals: BTreeMap::new(),
        },
        CategoryCostRow {
            category: CostCategory::Electronics,
            line_items: 3,
            total_quantity: 3,
            priced_lines: 2,
            unpriced_lines: 1,
            known_usd: 75.0,
            share_usd_pct: Some(75.0),
            non_usd_subtotals: eur,
        },
    ];
    let md = render_markdown(&r);
    assert!(md.contains("- Harness cut list · 2 harnesses, 5 conductors, 1365.6 mm (1.37 m) total spool length (1032.4 mm wire + 333.2 mm ribbon)"), "{md}");
    assert!(md.contains("## Cost Breakdown by Category"), "{md}");
    assert!(md.contains("| Electronics | 3 | 2 / 1 | $75.00 | 75.0% | 189.00 EUR |"), "{md}");
    assert!(md.contains("## Harness Cut List"), "{md}");
    assert!(md.contains("| motor-loom (DigiKey 3050-22-BL-ND) | Wire bundle | 1 | 4 | 22 AWG, OD 1.10 mm | 258.300, 257.900, 258.200, 258.000 | 1032.400 |"), "{md}");
    assert!(md.contains("| flex | Ribbon cable | 1 | 1 | 20.00 x 0.65 mm | 333.188 | 333.188 |"), "{md}");
    assert!(md.contains("Total spool length: 1365.588 mm (1.366 m) — 1032.400 mm (1.032 m) wire + 333.188 mm (0.333 m) ribbon."), "{md}");
}

#[test]
fn markdown_renders_separate_custom_fab_estimate_section_and_preserves_cots_total() {
    use crate::types::{FabProcess, MachinedPart, estimate_custom_fab_for_bom};
    let mut r = report();
    r.summary.known_cots_order_cost_usd = 25.0;
    r.cnc_laser.push(MachinedPart {
        id: "custom:block".to_owned(),
        name: "pillow-block".to_owned(),
        process: FabProcess::CncMill,
        quantity: 1,
        material: "aluminum-6061".to_owned(),
        envelope_mm: [104.0, 46.0, 60.0],
        raw_stock_mm: [110.0, 52.0, 66.0],
        solid_volume_cm3: Some(132.47),
        unit_mass_g: Some(357.67),
        total_mass_g: Some(357.67),
        raw_stock_mass_g: Some(1019.3),
        ..Default::default()
    });
    r.summary.custom_fab_estimate = estimate_custom_fab_for_bom(&r);
    let md = render_markdown(&r);
    assert!(md.contains("## Estimated Custom Fabrication (Offline Planning — Separate from Verified COTS)"), "{md}");
    assert!(md.contains("Known COTS order cost (USD): **$25.00**"), "{md}");
    assert!(md.contains("pillow-block") && md.contains("estimated: true"), "{md}");
    assert_eq!(crate::catalog::canonical_vendor("ruthex"), "Ruthex");
}
