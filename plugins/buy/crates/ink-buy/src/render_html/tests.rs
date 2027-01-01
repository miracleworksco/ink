use super::*;
use crate::schema::{
    BenchSubtractedItem, BenchSubtraction, BundleFile, CitedRule, ItemLink, MeasuredFact, OrderPacketSummary, PROCUREMENT_SCHEMA_VERSION, PreflightReport, PricingInfo, Rung,
    SafetyInvariant,
};

fn handoff(vendor: &str, rung: Rung, action: HandoffAction, freshness: PriceFreshness) -> ProcurementHandoff {
    let mut pricing = PricingInfo::quote_required(1, "Upload for a quote.");
    pricing.freshness = freshness;
    if freshness != PriceFreshness::QuoteRequired {
        pricing.currency = Some("USD".to_owned());
        pricing.order_total = Some(12.5);
        pricing.priced_items = 1;
        pricing.unpriced_items = 0;
        pricing.note = None;
    }
    let priced = freshness != PriceFreshness::QuoteRequired;
    ProcurementHandoff {
        rung,
        vendor: vendor.to_owned(),
        adapter: vendor.to_lowercase().replace(' ', "_"),
        preflight: PreflightReport::not_applicable(),
        pricing,
        handoff: action,
        items: vec![ProcurementItem {
            sku: Some("SKU-1".to_owned()),
            order_quantity: 1,
            pack_qty: Some(10),
            in_stock: Some(true),
            unit_price: priced.then_some(1.25),
            order_cost: priced.then_some(12.5),
            currency: priced.then(|| "USD".to_owned()),
            notes: vec!["Sold in packs of 10; ordering 1 pack(s) for 3 pcs".to_owned()],
            instance_paths: vec!["root/shade/part-0".to_owned()],
            ..ProcurementItem::base(format!("{vendor}-1"), format!("{vendor} part <b>"), 3, freshness)
        }],
        safety: SafetyInvariant::enforced(),
    }
}

#[test]
fn a_held_row_cannot_borrow_a_namesakes_link() {
    let link = ItemLink { name: "Belt".into(), sku: None, quantity: 1, url: "https://example.org/belt".into(), is_direct_product_url: false };
    let action = HandoffAction::OpenLinks { links: vec![link], instructions: String::new() };
    let order = handoff("Unmatched Vendor", Rung::Rung1, action, PriceFreshness::QuoteRequired);
    let mut belt = ProcurementItem::base("belt", "Belt", 1, PriceFreshness::QuoteRequired);
    assert!(part(&order, &belt, GroupKind::Unsourced, false).link.is_some());
    belt.purchase_hold = Some("Make the list again".into());
    assert!(part(&order, &belt, GroupKind::Unsourced, false).link.is_none());
}

#[test]
fn catalog_dates_belong_to_the_lines_observed_on_that_day() {
    use crate::bom::{BuyItem, ObservedPrice, PriceBasis};
    use crate::catalog::{buy_item_to_observed_procurement_item, summarize_observed_pricing};

    let motor = |date: Option<&str>| BuyItem {
        quantity: 1,
        price: Some(ObservedPrice {
            currency: "USD".into(),
            basis: PriceBasis::Each,
            unit_price: Some(119.0),
            observed_at: date.map(str::to_owned),
            pack_price: None,
            pack_qty: None,
            note: None,
        }),
        ..Default::default()
    };
    let days = [Some("2026-10-23"), Some("2026-12-10"), None];
    let items = days.map(motor);
    let mut order = handoff("ODrive", Rung::Rung1, HandoffAction::OpenLinks { links: vec![], instructions: String::new() }, PriceFreshness::ObservedCatalog);
    order.pricing = summarize_observed_pricing(&items);
    for (item, date) in items.iter().zip(days) {
        let row = part(&order, &buy_item_to_observed_procurement_item(item), GroupKind::Vendor, false);
        let price = &row.facts.iter().find(|(label, _)| label == "Price").unwrap().1;
        assert_eq!(price, &format!("$119.00 · catalog price{}", date.map_or(String::new(), |d| format!(" from {d}"))));
    }
    assert_eq!(order.pricing.observed_at, None);
    assert_eq!(summarize_observed_pricing(&items[1..]).observed_at, None);
    assert_eq!(summarize_observed_pricing(&items[..1]).observed_at.as_deref(), days[0]);
    // Legacy packets only carried a vendor date, even for mixed orders.
    order.pricing.observed_at = Some("2026-12-10".into());
    order.items.push(order.items[0].clone());
    let legacy = part(&order, &order.items[0], GroupKind::Vendor, false);
    assert!(legacy.facts.iter().all(|(_, value)| !value.contains("2026-12-10")));
}

fn custom(vendor: &str, rung: Rung, action: HandoffAction, name: &str, note: &str) -> ProcurementHandoff {
    let mut handoff = handoff(vendor, rung, action, PriceFreshness::QuoteRequired);
    let item = &mut handoff.items[0];
    item.name = name.to_owned();
    item.sku = None;
    item.pack_qty = None;
    item.in_stock = None;
    item.quantity = 1;
    item.notes = vec![note.to_owned()];
    handoff
}

fn upload(file: &str) -> HandoffAction {
    HandoffAction::UploadBundle {
        upload_url: "https://sendcutsend.example/upload".to_owned(),
        material_sku: Some("AL-5052-0.125".to_owned()),
        files: vec![
            BundleFile { csv_content: None, path: file.to_owned(), format: "dxf".to_owned(), purpose: "Cut profile".to_owned(), exists: false },
            BundleFile {
                csv_content: None,
                path: "flat.dxf".to_owned(),
                format: "DXF (.dxf) or STEP (.step)".to_owned(),
                purpose: "Export via `ink step export` (3D/bent) or `ink drawing` (2D flat DXF, $INSUNITS=4 mm)".to_owned(),
                exists: false,
            },
        ],
        configurator_steps: vec!["Choose 5052 aluminum".to_owned(), "Set qty 2".to_owned()],
        instructions: "Upload the DXF.".to_owned(),
    }
}

fn packet() -> OrderPacket {
    let checkout = HandoffAction::OpenCheckoutUrl {
        url: "https://slant3d.example/checkout/SECRET-TOKEN".to_owned(),
        quote_id: Some("Q-42".to_owned()),
        is_private_link: true,
        instructions: "Review the quote, then pay.".to_owned(),
    };
    let cart = HandoffAction::OpenCartUrl {
        url: "https://wcproducts.example/cart/1:2".to_owned(),
        order_guid: None,
        is_private_link: false,
        unresolved_skus: vec!["WCP-9".to_owned()],
        instructions: "Open the cart.".to_owned(),
    };
    let pad = HandoffAction::CopyOrderPad {
        format: "mcmaster_order_pad".to_owned(),
        paste_text: "91290A113\t1\n91290A154\t2".to_owned(),
        csv_content: "Part Number,Quantity\r\n91290A113,1\r\n".to_owned(),
        filename: "order-pad-mcmaster-carr.csv".to_owned(),
        upload_url: "https://www.mcmaster.com/order-pad".to_owned(),
        instructions: "Paste into the `order pad`.".to_owned(),
    };
    let links = HandoffAction::OpenLinks {
        links: vec![ItemLink {
            name: "Pololu part <b>".to_owned(),
            sku: Some("3061".to_owned()),
            quantity: 2,
            url: "https://www.pololu.com/search?q=3061".to_owned(),
            is_direct_product_url: false,
        }],
        instructions: "Open each link.".to_owned(),
    };
    let mut plate = custom("SendCutSend", Rung::Rung2, upload("plate.dxf"), "enc-plate", "Material: aluminum-6061 | Process: sheet/laser");
    plate.preflight = PreflightReport::from_checks(
        vec![MeasuredFact::new("part_kind", "sheet_metal", None, "ink-geometry")],
        vec![CitedRule {
            rule: "min_hole_diameter".to_owned(),
            limit: "≥ 0.125 in".to_owned(),
            passed: false,
            source_url: "https://sendcutsend.example/guidelines".to_owned(),
            detail: Some("hole is 0.08 in".to_owned()),
        }],
        vec!["Offline: `--live` checks the feed.".to_owned()],
        Vec::new(),
    );
    let cover = custom("SendCutSend", Rung::Rung2, upload("cover.dxf"), "rear-cover", "Material: aluminum-5052 | Process: sheet/laser");
    let mut shroud = handoff("Slant 3D", Rung::Rung4, checkout, PriceFreshness::LiveQuote);
    shroud.items[0].image_url = Some("data:image/png;base64,SHROUD".to_owned());
    let milled = HandoffAction::OpenLinks { links: Vec::new(), instructions: "Export 'cradle' via `ink step` and request a quote.".to_owned() };
    let cradle = custom("Custom CNC Mill", Rung::Rung1, milled, "cradle", "Process: CNC Mill | Material: aluminum-6061");
    let mut order_pad = handoff("McMaster-Carr", Rung::Rung2, pad, PriceFreshness::ObservedCatalog);
    order_pad.items[0].in_stock = None;
    order_pad.pricing.observed_at = Some("2026-11-02".to_owned());
    let mut pololu = handoff("Pololu", Rung::Rung1, links, PriceFreshness::ObservedCatalog);
    pololu.items[0].notes = vec!["30:1 metal gearbox | 12 V".to_owned()];
    pololu.items[0].in_stock = Some(false);
    let search = HandoffAction::OpenLinks {
        links: vec![ItemLink {
            name: "6003-2RS bearing".to_owned(),
            sku: None,
            quantity: 2,
            url: "https://octopart.com/search?q=6003-2RS".to_owned(),
            is_direct_product_url: false,
        }],
        instructions: "Open each Unmatched Vendor link.".to_owned(),
    };
    let mut stray = custom("Unmatched Vendor", Rung::Rung1, search, "6003-2RS bearing", "Check the fit");
    stray.items[0].mpn = Some("6003-2RS".to_owned());
    stray.preflight = PreflightReport::from_checks(Vec::new(), Vec::new(), vec!["Missing vendor SKU for '6003-2RS bearing'".to_owned()], Vec::new());
    OrderPacket {
        schema_version: PROCUREMENT_SCHEMA_VERSION.to_owned(),
        assembly_name: "window-shade".to_owned(),
        source_file: "/build/box/window_shades.ink".to_owned(),
        made_with: None,
        live_network_used: false,
        bench_subtracted: Some(BenchSubtraction {
            profile_path: "profiles/bench.json".to_owned(),
            subtracted_lines: 1,
            subtracted_qty: 2,
            saved_order_cost_usd: Some(18.4),
            subtracted_items: vec![BenchSubtractedItem {
                name: "608 bearing".to_owned(),
                vendor: "Unmatched Vendor".to_owned(),
                sku: None,
                quantity: 2,
                bench_id: "bearings-608".to_owned(),
                bench_name: "608 bearing kit".to_owned(),
            }],
        }),
        handoffs: vec![order_pad, stray, handoff("WestCoast Products", Rung::Rung3, cart, PriceFreshness::LiveStorePrice), pololu],
        custom_fabrication: vec![shroud, plate, cradle, cover],
        unclassified: Vec::new(),
        harness_cut_list: Vec::new(),
        optimization: None,
        summary: OrderPacketSummary {
            vendor_handoffs: 4,
            custom_fab_handoffs: 4,
            total_items_to_buy: 8,
            total_qty_to_buy: 15,
            live_priced_usd: 25.0,
            observed_catalog_usd: 25.0,
            budgetary_estimate_usd: 0.0,
            quote_required_handoffs: 4,
            preflight_failures: 1,
            unclassified_parts: 2,
            unclassified_units: 3,
            ..OrderPacketSummary::default()
        },
        safety: SafetyInvariant::enforced(),
    }
}

/// Each `<section>` of the page, by its `data-vendor` key.
fn section<'a>(html: &'a str, vendor: &str) -> &'a str {
    let marker = format!("data-vendor=\"{vendor}\"");
    html.split("<section ").find(|section| section.contains(&marker)).unwrap_or_else(|| panic!("no {vendor} section")).split("</section>").next().unwrap()
}

#[test]
fn every_vendor_gets_a_logo_one_action_and_rows_with_private_links_contained() {
    let html = render_order_packet_html(&packet());
    assert!(html.starts_with("<!DOCTYPE html>\n"));
    // By vendor is the default view, Spreadsheet is one toggle away.
    assert!(html.contains("<html lang=\"en\" data-view=\"vendor\">") && html.contains(">By vendor</button>") && html.contains(">Spreadsheet</button>"));
    assert!(
        html.contains("<title>Window shade — Order parts</title>")
            && html.contains("<h1>Window shade</h1><p class=\"sub\">Order parts · INCOMPLETE ORDER: 2 unclassified design lines (3 units) excluded — NOT in this order</p>")
    );
    // One action per hand-off kind; the two SendCutSend parts share one section and one button.
    for (label, count) in [("Checkout<svg", 1), ("Open cart<svg", 1), ("Order pad<svg", 1), (">Upload files</button>", 1)] {
        assert_eq!(html.matches(label).count(), count, "{label}");
    }
    assert_eq!(html.matches("class=\"ink-btn act no-print\"").count(), 4);
    assert_eq!(html.matches("<section class=\"group\"").count(), 7);
    // Vendor orders run from the most capable hand-off down, then custom vendors, made parts, unsourced.
    let order: Vec<usize> = ["wcp", "mcmaster", "pololu", "slant3d", "sendcutsend", "make", "unsourced"]
        .iter()
        .map(|key| html.find(&format!("data-section=\"{key}\"")).or_else(|| html.find(&format!("data-vendor=\"{key}\""))).unwrap_or_else(|| panic!("no {key}")))
        .collect();
    assert!(order.is_sorted(), "{order:?}");
    // Real logos, light and dark, for the vendors Ink knows; a plain name for the rest.
    for key in ["wcp", "mcmaster", "slant3d", "sendcutsend"] {
        assert!(html.contains(&format!(".lg-{key}{{--lg-l:url(\"data:image/svg+xml,")) && html.contains(&format!("<span class=\"logo lg-{key}\" role=\"img\"")), "{key}");
    }
    assert!(section(&html, "pololu").contains("<h2 class=\"brand\">Pololu</h2>"));
    assert!(section(&html, "wcp").contains("<span class=\"lockup\" aria-hidden=\"true\">WestCoast Products</span>"));

    // Subtotals per vendor, one sum: priced lines added, quotes and lines with no price counted beside it.
    assert!(section(&html, "wcp").contains("<span class=\"subtotal\">$12.50</span>"));
    assert!(html.contains(
        "<span class=\"label\">Priced so far</span><span class=\"amount\">$50.00</span><span class=\"plus\">+ 3 quotes</span><span class=\"plus\">+ 1 with no price</span></div>"
    ));
    assert!(section(&html, "wcp").contains(
        "aria-label=\"WestCoast Products\"></span><span class=\"lockup\" aria-hidden=\"true\">WestCoast Products</span></h2><span class=\"subtotal\">$12.50</span></header>"
    ));
    // The spreadsheet's checkout bar: one logo button per vendor with something to open.
    assert_eq!(html.matches("class=\"ink-btn pay no-print\"").count(), 4);
    assert!(html.contains("title=\"Open cart at WestCoast Products\"") && html.contains("<span class=\"lockup\" aria-hidden=\"true\">WCP</span>"));

    // Order pad: one click copies the list and opens the pad; the CSV sits in the overflow menu.
    let pad = section(&html, "mcmaster");
    assert!(pad.contains("href=\"https://www.mcmaster.com/order-pad\" target=\"_blank\" rel=\"noopener noreferrer\" data-copy=\"91290A113&#9;1&#10;91290A154&#9;2\">Order pad"));
    assert!(pad.contains("data-filename=\"order-pad-mcmaster-carr.csv\"") && pad.contains("data-download>Download CSV</button>") && pad.contains(">Order details</button>"));
    assert!(pad.contains("Paste into the <code>order pad</code>."));
    assert!(pad.contains("<dt>Price</dt><dd>$12.50 · catalog price from 2026-11-02</dd>"));
    assert!(pad.contains("<span class=\"qty\">3<small>1 pack of 10</small></span><span class=\"price\">$12.50</span>"));
    assert!(pad.contains("<span class=\"pn\">SKU-1</span>") && pad.contains("<p class=\"d-used\">1 in model</p>") && !pad.contains("Sold in packs"));
    // The action and its menu sit in a footer under the vendor's rows, never in its heading.
    let head = pad.split("</header>").next().unwrap();
    assert!(!head.contains("ink-btn") && !head.contains("class=\"menu"));
    let foot = pad.split("<footer class=\"group-foot\">").nth(1).unwrap().split("</footer>").next().unwrap();
    assert!(foot.find("<details class=\"menu no-print\">").unwrap() < foot.find(">Order pad").unwrap());
    // Cart: what it could not hold is the one flag, beside the action under the rows, and it opens the list.
    let cart = section(&html, "wcp");
    assert!(cart.contains("<footer class=\"group-foot\"><button type=\"button\" class=\"flag\" data-detail=\"g0\">1 to add by hand</button>"));
    assert!(
        cart.contains("class=\"flag\" data-detail=\"g0\">1 to add by hand</button>") && cart.contains("<h3 class=\"d-h\">Add by hand</h3><ul class=\"d-list\"><li>WCP-9</li></ul>")
    );
    assert!(cart.contains("<dt>Price</dt><dd>$12.50 · live price</dd><dt>Stock</dt><dd>In stock</dd>"));
    assert!(cart.contains("<div class=\"print-only\">https://wcproducts.example/cart/1:2</div>"));
    // Link-only vendor: no button, each row links out, a search says so, out of stock is flagged.
    let pololu = section(&html, "pololu");
    assert!(!pololu.contains("ink-btn act") && !pololu.contains("class=\"menu"));
    assert!(pololu.contains("<a class=\"go no-print\" href=\"https://www.pololu.com/search?q=3061\"") && pololu.contains("aria-label=\"Search for this part\""));
    assert!(pololu.contains("<span class=\"pn\">SKU-1 · <span class=\"bad\">Out of stock</span></span>") && pololu.contains("<p class=\"d-note\">30:1 metal gearbox · 12 V</p>"));
    // Two uploads to one vendor: one section, one drawer with each part's files and steps.
    let scs = section(&html, "sendcutsend");
    assert_eq!(scs.matches("<div class=\"row\">").count(), 2);
    assert!(scs.contains("class=\"flag\" data-detail=\"g4\">1 part failed checks</button>") && scs.contains("data-detail=\"g4\">Upload files</button>"));
    for needle in [
        "<h3 class=\"d-h d-part\">Enc plate</h3><p class=\"d-note\">Upload the DXF.</p>",
        "<h3 class=\"d-h d-part\">Rear cover</h3>",
        "<li>plate.dxf <span class=\"quiet\">dxf · Cut profile · not exported yet</span></li>",
        "<li>flat.dxf <span class=\"quiet\">DXF (.dxf) or STEP (.step) · not exported yet</span></li>",
        "<ol class=\"d-list\"><li>Choose 5052 aluminum</li><li>Set qty 2</li></ol>",
        "<li><span class=\"bad\">Min hole diameter</span> <span class=\"quiet\">limit ≥ 0.125 in · hole is 0.08 in</span>",
        "<dt>Part kind</dt><dd>Sheet metal</dd>",
        "href=\"https://sendcutsend.example/upload\" target=\"_blank\" rel=\"noopener noreferrer\">Open SendCutSend<svg",
        ">Enc plate</button></span><span class=\"pn\">Aluminum 6061 · Sheet/laser · <span class=\"bad\">Failed checks</span></span>",
        ">Rear cover</button></span><span class=\"pn\">Aluminum 5052 · Sheet/laser</span>",
        "<dt>Material</dt><dd>Aluminum 6061</dd><dt>Process</dt><dd>Sheet/laser</dd>",
        "<span class=\"price quote\">Quote</span>",
        "<span class=\"subtotal quote\">Quote</span></header>",
        "<span class=\"thumb th-plate\"></span>",
    ] {
        assert!(scs.contains(needle), "missing {needle:?}");
    }
    assert!(!scs.contains("ink step export") && !scs.contains("ink drawing"));
    // A part with a process but no shop: under "To make"; CLI export hints are stripped.
    let make = section(&html, "tomake");
    assert!(make.contains("<h2 class=\"brand plain\">To make</h2>") && make.contains("<span class=\"vendor\">CNC mill</span>"));
    assert!(make.contains(">Cradle</button></span><span class=\"pn\">CNC mill · Aluminum 6061</span>") && !make.contains("via <code>ink step</code>"));
    // No vendor: a quiet group with a muted dash and a search link; its boilerplate is dropped.
    let unsourced = section(&html, "nosellernamed");
    assert!(
        unsourced.contains("<h2 class=\"brand plain\">No seller named</h2>")
            && unsourced.contains("<span class=\"vendor\">–</span>")
            && unsourced.contains("<span class=\"price none\">–</span>")
    );
    assert!(unsourced.contains("aria-label=\"Search for this part\"") && !unsourced.contains("Missing vendor SKU") && !unsourced.contains("<template id=\"g"));
    // The part's own picture when the line has one, otherwise a drawing of its kind.
    let slant = section(&html, "slant3d");
    assert!(slant.contains("<span class=\"thumb photo\"><img src=\"data:image/png;base64,SHROUD\" alt=\"\" loading=\"lazy\"/></span>"));
    assert!(slant.contains("<div class=\"d-hero\"><img src=\"data:image/png;base64,SHROUD\""));
    assert_eq!(html.matches("class=\"d-hero\"").count(), 1, "a drawn glyph is never blown up to hero size");
    for kind in ["plate", "bearing", "solid"] {
        assert!(html.contains(&format!(".th-{kind}{{--glyph:url(")), "{kind}");
    }

    // The bench: one quiet line that opens.
    assert!(html.contains("<summary>1 on your bench · $18.40 saved ") && html.contains("<li><span>2</span><span>608 bearing</span><span>608 bearing kit</span></li>"));
    // One short line each for what is missing from the order and for what Ink never does.
    assert!(html.contains("<p class=\"fine\">2 unclassified parts are not included in this order.</p>"));
    assert_eq!(html.matches("Nothing is ordered until you check out with each vendor.").count(), 1);
    assert!(html.contains("<main class=\"page\" data-order-placed=\"false\" data-payment-submitted=\"false\">"));

    // The private checkout URL lives only in the section marked data-private and never prints.
    let secret = "SECRET-TOKEN";
    let total = html.matches(secret).count();
    assert!(total > 0);
    let private: Vec<&str> =
        html.split("<section ").skip(1).map(|section| section.split("</section>").next().unwrap()).filter(|section| section.contains(" data-private")).collect();
    assert_eq!(private.len(), 1);
    assert!(private[0].contains("data-vendor=\"slant3d\"") && private[0].contains("<div class=\"print-only\">Private link, open from the digital packet</div>"));
    // Once on its button, once on the same action in the checkout bar; nowhere in print.
    assert_eq!(private[0].matches(secret).count() + 1, total);
    assert!(html.contains("class=\"ink-btn pay no-print\" data-variant=\"outline\" href=\"https://slant3d.example/checkout/SECRET-TOKEN\""));
    assert!(private[0].contains("<p class=\"d-note quiet\">Quote Q-42</p>") && private[0].contains("<dt>Price</dt><dd>$12.50 · live quote</dd>"));

    let markup = html.split("</style>").nth(1).unwrap();
    for gone in [
        "<b>",
        "`",
        "-0.0",
        "ink-mono",
        "<pre",
        "ink-badge",
        "ink-stat",
        "ink-rung",
        "ink-card",
        "Order packet",
        "Rung",
        "Services",
        "No paid order placed",
        "Offline plan",
        "Live prices",
        "Catalog prices",
        "Needs quote",
        "unpriced",
        "data-variant=\"warning\"",
        "window_shades.ink",
        "›",
        "Offline",
        "--live",
        "catalog snapshot",
        "not priced",
        "$0.00",
    ] {
        assert!(!markup.contains(gone), "{gone:?} is on the page");
    }
    assert!(markup.contains("part &lt;b&gt;"));
}

#[test]
fn budgetary_estimates_show_as_approximate_and_stay_out_of_totals() {
    let mut packet = packet();
    packet.bench_subtracted.as_mut().unwrap().subtracted_items.clear();
    packet.handoffs.clear();
    let builder = HandoffAction::OpenCheckoutUrl { url: "https://ssgmfg.com/build?spec=x".to_owned(), quote_id: None, is_private_link: false, instructions: "Review.".to_owned() };
    packet.custom_fabrication = vec![handoff("SSG MFG", Rung::Rung4, builder, PriceFreshness::BudgetaryEstimate)];
    packet.summary.unclassified_parts = 0;
    let html = render_order_packet_html(&packet);
    assert!(html.contains("≈ $12.50") && html.contains("budgetary estimate"), "{html}");
    assert!(!html.contains("class=\"total\"") && !html.contains("<span class=\"subtotal\">$12.50</span>"));
}

/// Two of each part at 12.50, from the distributor's own response to the page.
#[test]
fn a_packet_with_nothing_priced_has_no_total_and_no_bench_line_when_nothing_matched() {
    let mut packet = packet();
    packet.bench_subtracted.as_mut().unwrap().subtracted_items.clear();
    packet.handoffs.retain(|handoff| handoff.vendor == "Pololu");
    packet.handoffs[0].pricing = PricingInfo::quote_required(1, "No prices on file.");
    packet.handoffs[0].items[0].order_cost = None;
    packet.custom_fabrication.clear();
    packet.summary.unclassified_parts = 0;
    let html = render_order_packet_html(&packet);
    assert!(!html.contains("data-section=\"bench\"") && !html.contains("class=\"total\"") && !html.contains("<footer"));
    assert!(html.contains("<span class=\"price none\">–</span>") && !html.contains("not in this order"));
}

#[test]
fn offline_plumbing_never_reaches_the_page_and_unpriced_stores_read_as_a_dash() {
    let mut packet = packet();
    packet.handoffs.clear();
    // Catalog stores with nothing priced yet: a muted dash on every line, never `Quote`.
    for vendor in ["AndyMark", "WestCoast Products", "CubeMars", "McMaster-Carr", "VEX", "Pololu"] {
        let links = HandoffAction::OpenLinks { links: Vec::new(), instructions: "Open each link.".to_owned() };
        let mut store = handoff(vendor, Rung::Rung1, links, PriceFreshness::QuoteRequired);
        store.items[0].notes = vec![
            "Sold in packs of 10; ordering 1 pack(s) for 3 pcs".to_owned(),
            "Pack size 10, minimum order 1 pack".to_owned(),
            "Prices are observed catalog snapshots; no live price check.".to_owned(),
        ];
        store.preflight =
            PreflightReport::from_checks(Vec::new(), Vec::new(), vec![format!("1 of 1 line(s) have no observed catalog price; check live pricing on {vendor}.")], Vec::new());
        packet.handoffs.push(store);
    }
    // A print with no live quote, as the offline Slant 3D adapter writes it.
    let print = HandoffAction::UploadBundle {
        upload_url: "https://www.slant3d.com/quote".to_owned(),
        material_sku: Some("PLA".to_owned()),
        files: vec![BundleFile { csv_content: None, path: "shroud.stl".to_owned(), format: "STL".to_owned(), purpose: "Mesh".to_owned(), exists: true }],
        configurator_steps: vec!["Re-run with `--live` for live Slant 3D multi-quantity FDM pricing.".to_owned(), "Choose PLA".to_owned()],
        instructions: "Re-run with `--live` to upload to Slant 3D MCP for live pricing and checkout handoff.".to_owned(),
    };
    let mut shroud = custom("Slant 3D", Rung::Rung4, print, "shroud", "3D Print (FDM) | Material: PLA");
    shroud.pricing = PricingInfo::quote_required(1, "Pass `--live` to fetch live Slant 3D multi-quantity pricing via keyless MCP.");
    shroud.preflight = PreflightReport::from_checks(
        Vec::new(),
        Vec::new(),
        vec!["Offline mode: pass `--live` to upload STL to Slant 3D MCP for live multi-quantity FDM pricing and printability feedback.".to_owned()],
        Vec::new(),
    );
    packet.custom_fabrication = vec![shroud];
    let html = render_order_packet_html(&packet);
    let markup = html.split("</style>").nth(1).unwrap();
    for gone in ["Offline", "--live", "catalog snapshot", "no live price check", "Sold in packs", "minimum order", "Pack size", "<h3 class=\"d-h\">Checks</h3>", "$0.00", "›"] {
        assert!(!markup.contains(gone), "{gone:?} is on the page");
    }
    for key in ["andymark", "wcp", "cubemars", "mcmaster", "vex", "pololu"] {
        let store = section(&html, key);
        assert!(store.contains("<span class=\"price none\">–</span>") && !store.contains("Quote") && !store.contains("subtotal"), "{key}");
    }
    // Only the custom print waits on a quote: its heading and the total say so, and nothing more.
    assert_eq!(markup.matches(">Quote</span>").count(), 2);
    assert!(section(&html, "slant3d").contains("<span class=\"subtotal quote\">Quote</span></header>"));
    assert!(html.contains("<div class=\"total\"><span class=\"amount quote\">1 quote</span></div>"));
    assert!(section(&html, "slant3d").contains("<ol class=\"d-list\"><li>Choose PLA</li></ol>"));
}

#[test]
fn a_packet_that_claims_an_order_was_placed_is_refused() {
    let mut packet = packet();
    packet.custom_fabrication[0].safety.order_placed = true;
    assert!(safety_violation(&packet).is_some());
    let html = render_order_packet_html(&packet);
    assert!(html.contains("Refused to render this packet."));
    assert!(!html.contains("<section") && !html.contains("SECRET-TOKEN") && !html.contains("Nothing is ordered"));
}

#[test]
fn export_writes_the_html_page_and_refuses_unsafe_packets() {
    let dir = std::env::temp_dir().join(format!("ink-buy-html-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let files = crate::render::export_order_packet(&packet(), &dir).unwrap();
    for key in ["json", "md", "html", "order-pad-mcmaster-carr"] {
        assert!(files[key].is_string(), "{key}: {files:?}");
    }
    let path = dir.join("order-packet.html");
    assert_eq!(files["html"].as_str(), Some(path.display().to_string().as_str()));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), render_order_packet_html(&packet()));
    let _ = std::fs::remove_dir_all(&dir);

    let mut unsafe_packet = packet();
    unsafe_packet.safety.payment_submitted = true;
    assert!(crate::render::export_order_packet(&unsafe_packet, &dir).unwrap_err().contains("refusing"));
    assert!(!dir.exists());
}
