use super::*;

fn page() -> Page {
    let mut screws = Group::new(GroupKind::Vendor, "McMaster-Carr");
    screws.subtotals = vec![money(9.42, "USD")];
    screws.usd = 9.42;
    screws.action = Some(Action::Link { label: "Order pad", url: "https://www.mcmaster.com/order/".to_owned(), copy: Some("91290A115\t1".to_owned()) });
    screws.copy_list = Some("91290A115\t1".to_owned());
    screws.csv = Some(("cart.csv".to_owned(), "Part Number,Quantity\r\n91290A115,1\r\n".to_owned()));
    let mut screw = Part::new("M3×10 socket head cap screw", Thumb::Screw, 4);
    screw.number = Some("91290A115".to_owned());
    screw.quantity_note = Some("pack of 100".to_owned());
    screw.price = Price::Amount(money(9.42, "USD"));
    screw.link = Some(("View at McMaster-Carr".to_owned(), "https://www.mcmaster.com/91290A115/".to_owned()));
    screw.facts = vec![("Quantity".to_owned(), "4".to_owned())];
    screw.used_in = (0..11).map(|n| format!("deck › screw-{n}")).collect();
    screws.parts.push(screw);

    let mut shop = Group::new(GroupKind::Vendor, "Bob's <Bolts>");
    let mut photo = Part::new("Photographed part", Thumb::Solid, 1);
    photo.image = Some("data:image/png;base64,AAAA".to_owned());
    photo.link = Some(("View at Bob's".to_owned(), "https://bobs.example/p?a=1&b=2".to_owned()));
    photo.link_on_row = true;
    let mut bad_image = Part::new("Scripted image", Thumb::Gear, 1);
    bad_image.image = Some("javascript:alert(1)".to_owned());
    bad_image.link = Some(("View".to_owned(), "javascript:alert(2)".to_owned()));
    bad_image.link_on_row = true;
    shop.parts.extend([photo, bad_image]);

    let mut make = Group::new(GroupKind::Make, "To make");
    let mut ring = Part::new("Balance ring", Thumb::Shaft, 1);
    ring.spec = Some("CNC turn · Brass".to_owned());
    ring.source = Some("CNC turn".to_owned());
    ring.notes = vec!["Export with `ink step`.".to_owned()];
    make.parts.push(ring);

    let mut unsourced = Group::new(GroupKind::Unsourced, "Unsourced");
    unsourced.parts.push(Part::new("Mystery bracket", Thumb::Plate, 2));

    Page {
        doc_title: "Gimbal — Parts list".to_owned(),
        generator: "ink-test 1.0.0".to_owned(),
        title: "Gimbal".to_owned(),
        subtitle: "Parts list".to_owned(),
        bench: Some(Bench {
            summary: "1 on your bench · $18.40 saved".to_owned(),
            lines: vec![BenchLine { quantity: 2, name: "608 bearing".to_owned(), have: "Bearing kit".to_owned() }],
        }),
        groups: vec![screws, shop, make, unsourced],
        notes: Vec::new(),
        attrs: Vec::new(),
    }
}

#[test]
fn every_integrated_vendor_has_a_vector_logo_in_light_and_dark() {
    for name in ["CubeMars", "McMaster-Carr", "WestCoast Products", "OSH Cut", "Slant 3D", "SendCutSend", "AndyMark", "goBILDA", "ServoCity", "Thorlabs"] {
        let vendor = vendor(name).unwrap_or_else(|| panic!("no logo for {name}"));
        assert_eq!(vendor.name, name);
        for svg in [vendor.light, vendor.dark] {
            assert!(svg.starts_with("<svg") && svg.contains("<path"), "{name} logo is not vector artwork");
            assert!(!svg.contains("<image") && !svg.contains("<text") && !svg.contains("<script"), "{name} logo embeds a bitmap, live text or script");
        }
        assert!(vendor.aspect() > 0.9, "{name}");
    }
    assert_eq!(VENDORS.len(), 10);
    assert_eq!(vendor("mcmaster carr").map(|v| v.key), Some("mcmaster"));
    assert_eq!(vendor("WCP").map(|v| v.key), Some("wcp"));
    assert!(vendor("Pololu").is_none());
}

/// Every spelling bom's and buy's `canonical_vendor` tables knew before they became one, written
/// down from them then as `name: spellings;`. They never named one spelling two ways, so each must
/// still name its vendor.
const NAMES_BEFORE_MERGE: &str = "
DigiKey: digikey digikeyelectronics digikeycorp; McMaster-Carr: mcmaster mcmastercarr mcmastercarrsupply;
WestCoast Products: wcp westcoastproducts westcoast wcproducts; REV Robotics: rev revrobotics; AndyMark: andymark andymarkinc;
KHK: khk khkgears khkusa koharagear; SDP/SI: sdpsi stockdriveproducts stockdriveproductssterlinginstrument; goBILDA: gobilda;
Pololu: pololu pololurobotics; Mouser: mouser mouserelectronics; LCSC: lcsc lcscelectronics; JLCPCB: jlcpcb jlc;
VEX Robotics: vex vexrobotics vexpro; igus: igus; ServoCity: servocity; Thorlabs: thorlabs;
Aircraft Spruce: aircraftspruce aircraftspruceandspecialty; Amazon: amazon amazoncom; Adafruit: adafruit adafruitindustries;
SparkFun: sparkfun sparkfunelectronics; CTR Electronics: ctre ctrelectronics; Swerve Drive Specialties: sds swervedrivespecialties;
The Thrifty Bot: thriftybot thethriftybot; ROBOTIS: robotis robotisamerica; Newark: newark newarkelement14;
MISUMI: misumi misumiusa misumijapan misumijp misumiasia misumieurope misumiuk misumiindia; Seeed Studio: seeed seeedstudio;
OpenBuilds: openbuilds openbuildspartstore; 80/20: 8020 8020inc 8020llc; Omron: omron omronelectronics; KB3D: kb3d; Same Sky: samesky cuidevices;
HIWIN: hiwin; LDO Motors: ldo ldomotors; CubeMars: cubemars; Motedis: motedis; RobotShop: robotshop; DFRobot: dfrobot;
Limelight: limelight limelightvision; T-Motor: tmotor; SendCutSend: sendcutsend scs; OSH Cut: oshcut; Slant 3D: slant3d; Fabworks: fabworks;
Craftcloud: craftcloud craftcloud3d; SSG MFG: ssgmfg ssg ssgmanufacturing;";
/// The logo table's own spellings then, key first: exactly these still draw that logo.
const LOGOS_BEFORE_MERGE: &str = "
cubemars; mcmaster mcmastercarr mcmastercarrsupply; wcp westcoastproducts westcoast wcproducts; oshcut; slant3d; sendcutsend scs;
andymark andymarkinc; gobilda; servocity; thorlabs;";

#[test]
fn every_vendor_spelling_still_names_the_vendor_it_named_before_the_tables_merged() {
    let entries = |text: &'static str| text.split(';').map(str::trim).filter(|entry| !entry.is_empty());
    for (name, spellings) in entries(NAMES_BEFORE_MERGE).map(|entry| entry.split_once(": ").unwrap()) {
        for spelling in spellings.split(' ') {
            let logo = entries(LOGOS_BEFORE_MERGE).find(|logo| logo.split(' ').any(|s| s == spelling)).map(|logo| logo.split(' ').next().unwrap());
            for raw in [spelling.to_owned(), format!(" {} ", spelling.to_uppercase())] {
                assert_eq!(canonical_vendor(&raw), name, "{raw:?}");
                assert_eq!(vendor(&raw).map(|v| v.key), logo, "{raw:?}");
            }
        }
    }
}

#[test]
fn parts_are_drawn_by_kind_and_never_left_blank() {
    for (name, kind) in [
        ("CubeMars GL40 70 KV hollow gimbal motor, 8 mm bore", Thumb::Motor),
        ("ISO 4762 M3×10 socket head cap screw", Thumb::Screw),
        ("6003-2RS deep-groove ball bearing, 17×35×10 mm", Thumb::Bearing),
        ("Flanged bronze bushing, 8 mm", Thumb::Bushing),
        ("Wave disc spring, 25 mm", Thumb::Spring),
        ("Silicone grommet, 6 mm", Thumb::Grommet),
        ("Yoke plate", Thumb::Plate),
        ("3D print PETG shroud", Thumb::Print),
        ("2020 T-slot extrusion, 300 mm", Thumb::Extrusion),
        ("Controller PCB", Thumb::Pcb),
        ("Same Sky AMT102-V capacitive encoder, 6 mm sleeve", Thumb::Pcb),
        ("drive-shaft", Thumb::Shaft),
        ("PJ-005A DC barrel jack, panel mount", Thumb::Connector),
        ("base-harness", Thumb::Cable),
        ("20T spur gears", Thumb::Gear),
        ("cradle", Thumb::Solid),
    ] {
        assert_eq!(Thumb::classify(name, Thumb::Solid), kind, "{name}");
    }
    // Quiet CAD line art: one path, one stroke weight, nothing filled, shaded or written.
    for thumb in Thumb::ALL {
        let svg = thumb.svg();
        assert!(
            svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 28 28\" fill=\"none\" stroke=\"#000\" stroke-width=\"1.25\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M"),
            "{}",
            thumb.key()
        );
        assert_eq!(svg.matches("<path").count(), 1, "{}", thumb.key());
        for gone in ["Gradient", "<text", "<image", "fill=\"#", "opacity"] {
            assert!(!svg.contains(gone), "{} has {gone}", thumb.key());
        }
    }
}

#[test]
fn page_has_both_views_logos_thumbnails_and_a_drawer_for_every_row() {
    let html = render(&page());
    assert!(html.starts_with("<!DOCTYPE html>\n<html lang=\"en\" data-view=\"vendor\">"));
    // By vendor is the default; Spreadsheet is one toggle away and persists.
    assert!(
        html.contains(
            "data-view-set=\"vendor\" aria-pressed=\"true\">By vendor</button><button type=\"button\" data-view-set=\"sheet\" aria-pressed=\"false\">Spreadsheet</button>"
        )
    );
    assert!(html.contains("<span>Part</span><span>Vendor</span><span class=\"r\">Qty</span><span class=\"r\">Price</span>"));
    // Known vendors get a logo in both themes; an unknown one falls back to its escaped name.
    assert!(html.contains(".lg-mcmaster{--lg-l:url(\"data:image/svg+xml,%3Csvg") && html.contains(";--lg-d:url(\"data:image/svg+xml,%3Csvg"));
    assert!(html.contains(":root[data-theme=\"dark\"] .logo { background-image: var(--lg-d); }"));
    assert!(html.contains("<h2 class=\"brand\"><span class=\"logo lg-mcmaster\" role=\"img\" aria-label=\"McMaster-Carr\"></span></h2>"));
    assert!(html.contains("<h2 class=\"brand\">Bob&#39;s &lt;Bolts&gt;</h2>") && !html.contains("<Bolts>"));
    assert!(!html.contains(".lg-cubemars"), "logos the page does not show are not embedded");
    // The vendor's total sits in its heading, as large as the heading, flush right.
    assert!(html.contains("<span class=\"logo lg-mcmaster\" role=\"img\" aria-label=\"McMaster-Carr\"></span></h2><span class=\"subtotal\">$9.42</span></header>"));
    // One action per vendor, with the rest behind a quiet overflow menu.
    assert_eq!(html.matches("class=\"ink-btn act no-print\"").count(), 1);
    assert!(html.contains("href=\"https://www.mcmaster.com/order/\" target=\"_blank\" rel=\"noopener noreferrer\" data-copy=\"91290A115&#9;1\">Order pad<svg"));
    assert!(html.contains("role=\"menuitem\" data-download>Download CSV</button>") && !html.contains("Copy part list"));
    // Thumbnails: the line's own image on a photo tile when it has a safe one, else a glyph of its kind.
    assert!(html.contains("<span class=\"thumb photo\"><img src=\"data:image/png;base64,AAAA\" alt=\"\" loading=\"lazy\"/></span>"));
    assert!(html.contains("<span class=\"thumb th-gear\"></span>") && !html.contains("javascript:"));
    for kind in ["screw", "shaft", "plate", "gear"] {
        assert!(html.contains(&format!(".th-{kind}{{--glyph:url(\"data:image/svg+xml,%3Csvg")), "{kind}");
    }
    assert!(!html.contains(".th-solid{") && !html.contains(".th-motor{"));
    // Every row opens a drawer with its copyable number, facts, a count in the model and its link.
    let rows = html.matches("<div class=\"row\">").count();
    assert_eq!(rows, 5);
    assert_eq!(html.matches("class=\"open\" data-detail=\"p").count(), rows);
    assert!(html.contains("<template id=\"p0\"><div class=\"d-head\"><span class=\"thumb th-screw\"></span><div class=\"d-title\"><h2 class=\"d-name\">M3×10 socket head cap screw</h2><button type=\"button\" class=\"d-pn\" data-copy=\"91290A115\" title=\"Copy part number\"><span>91290A115</span>"));
    assert!(html.contains("<dl class=\"d-facts\"><dt>Quantity</dt><dd>4</dd></dl><p class=\"d-used\">11 in model</p>"));
    assert!(html.contains("href=\"https://www.mcmaster.com/91290A115/\" target=\"_blank\" rel=\"noopener noreferrer\">View at McMaster-Carr<svg"));
    assert!(html.contains("Export with <code>ink step</code>."));
    assert!(html.contains("href=\"https://bobs.example/p?a=1&amp;b=2\" target=\"_blank\" rel=\"noopener noreferrer\" aria-label=\"View at Bob&#39;s\""));
    // Spreadsheet vendor cell: logo, process for made parts, a muted dash when unsourced.
    assert!(html.contains("<span class=\"vendor\"><span class=\"logo lg-mcmaster\""));
    assert!(html.contains("<span class=\"vendor\">CNC turn</span>") && html.contains("<span class=\"vendor\">–</span>"));
    assert!(html.contains("<span class=\"price none\">–</span>") && html.contains("<span class=\"qty\">4<small>pack of 100</small></span>"));
    // The bench is one quiet line that opens in place.
    assert!(html.contains("<details class=\"ink-disclosure bench\" data-section=\"bench\"><summary>1 on your bench · $18.40 saved <svg"));
    // Real money, and no total of the whole while a line has no price on file.
    assert!(html.contains("<div class=\"total\"><span class=\"label\">Priced so far</span><span class=\"amount\">$9.42</span><span class=\"plus\">+ 4 with no price</span></div>"));
    assert!(!html.contains("not priced") && !html.contains("to make<"));
    assert_eq!(html.matches("class=\"ink-btn pay no-print\"").count(), 1);
    assert!(html.contains("<dialog class=\"drawer\" id=\"detail\""));
}

#[test]
fn nothing_is_monospace_and_the_old_furniture_is_gone() {
    assert!(!INK_UI_CSS.contains("stat-pill"));
    let html = render(&page());
    // The only mention of a monospace face is the token inside the vendored ink-ui.css.
    assert!(!REPORT_CSS.contains("font-mono") && !REPORT_CSS.contains("monospace"));
    assert!(REPORT_CSS.contains("code { padding: 1px 4px; border-radius: var(--radius-sm); background: var(--accent); font: inherit; }"));
    let markup = html.split("</style>").nth(1).unwrap();
    assert!(!markup.contains("ink-mono") && !markup.contains("<pre") && !markup.contains("monospace"));
    assert!(REPORT_CSS.contains(".pn { font: 400 12px/16px var(--font-sans); font-variant-numeric: tabular-nums;"));
    assert!(REPORT_CSS.contains(".d-pn {") && REPORT_CSS.contains(".price { text-align: right; font-variant-numeric: tabular-nums;"));
    for gone in [
        "ink-stat",
        "ink-badge",
        "ink-rung",
        "class=\"kind\"",
        "ink-card",
        "Bill of materials",
        "line items",
        "unpriced",
        "Catalog price",
        "Live price",
        "Needs quote",
        "No bench profile",
    ] {
        assert!(!markup.contains(gone), "{gone:?} is back");
    }
    assert_eq!(money(1234.5, "USD"), "$1,234.50");
    assert_eq!(money(-0.0, "USD"), "$0.00");
    assert_eq!(money(0.0001, "USD"), "$0.0001");
    assert_eq!(money(1200.0, "INR"), "1,200.00 INR");
    assert_eq!(humanize("balance-ring"), "Balance ring");
    assert_eq!(humanize("tpu"), "TPU");
    assert_eq!(humanize("aluminum-6061"), "Aluminum 6061");
    assert_eq!(humanize("p-1678-26c-1907"), "p-1678-26c-1907");
    assert_eq!(humanize("McMaster-Carr"), "McMaster-Carr");
    assert_eq!(places(&["root/gimbal/yoke/ring-screw-0".to_owned()]), ["gimbal › yoke › ring-screw-0"]);
    assert_eq!(part_name("WCP-0784 flanged ball bearing", Some("WCP-0784")), "Flanged ball bearing");
    assert_eq!(part_name("6003-2RS", Some("6003-2RS")), "6003-2RS");
    assert_eq!(part_name("M3 screw", Some("M3")), "M3 screw");
}

#[test]
fn a_page_with_no_prices_shows_no_total() {
    let mut page = page();
    page.groups.remove(0);
    let html = render(&page);
    assert!(!html.contains("class=\"total\"") && !html.contains("<footer"));
}

/// The `<section>` of the page whose `data-vendor` is `key`.
fn section<'a>(html: &'a str, key: &str) -> &'a str {
    let marker = format!("data-vendor=\"{key}\"");
    html.split("<section ").find(|section| section.contains(&marker)).unwrap_or_else(|| panic!("no {key} section")).split("</section>").next().unwrap()
}

#[test]
fn a_vendors_action_and_menu_sit_under_its_rows_and_its_flags_beside_them() {
    let mut page = page();
    page.groups[0].flags.push("1 to add by hand".to_owned());
    page.groups[0].detail = Some("<p class=\"d-note\">Open the pad.</p>".to_owned());
    let html = render(&page);
    let mcmaster = section(&html, "mcmaster");
    let head = mcmaster.split("</header>").next().unwrap();
    assert!(!head.contains("ink-btn") && !head.contains("class=\"menu") && !head.contains("flag"), "{head}");
    let foot = mcmaster.split("<footer class=\"group-foot\">").nth(1).expect("no group footer").split("</footer>").next().unwrap();
    // Flag, then the quiet menu, then the one action at the right edge.
    let flag = foot.find("class=\"flag\" data-detail=\"g0\">1 to add by hand</button>").unwrap();
    let menu = foot.find("<details class=\"menu no-print\">").unwrap();
    let act = foot.find("class=\"ink-btn act no-print\"").unwrap();
    assert!(flag < menu && menu < act);
    assert!(mcmaster.rfind("<div class=\"row\">").unwrap() < mcmaster.find("<footer class=\"group-foot\">").unwrap());
    // A group with nothing to do has no footer; the spreadsheet hides footers and opens menus upward.
    assert!(!section(&html, "bobsbolts").contains("group-foot"));
    assert!(REPORT_CSS.contains(":root[data-view=\"sheet\"] .group-head, :root[data-view=\"sheet\"] .group-foot { display: none; }"));
    assert!(REPORT_CSS.contains(".group-foot .menu-list { top: auto; bottom: calc(100% + 4px); }"));
}

#[test]
fn only_a_real_photo_gets_a_hero_and_the_model_tree_never_shows() {
    let html = render(&page());
    // The photographed part: its photo large above the heading, and no glyph beside the title.
    assert!(html.contains("<template id=\"p1\"><div class=\"d-hero\"><img src=\"data:image/png;base64,AAAA\" alt=\"\" loading=\"lazy\"/></div><div class=\"d-head\"><div class=\"d-title\"><h2 class=\"d-name\">Photographed part</h2>"));
    let mut web = page();
    web.groups[1].parts[0].image = Some("https://cdn.shopify.com/s/files/part.jpg".to_owned());
    assert!(render(&web).contains("<div class=\"d-hero\"><img src=\"https://cdn.shopify.com/s/files/part.jpg\""));
    // Every other part (including one whose image is unsafe) keeps its small glyph beside the title.
    assert_eq!(html.matches("class=\"d-hero\"").count(), 1);
    assert!(html.contains("<div class=\"d-head\"><span class=\"thumb th-gear\"></span><div class=\"d-title\"><h2 class=\"d-name\">Scripted image</h2>"));
    // How many the model uses, never where: no instance paths, no tree separators.
    let markup = html.split("</style>").nth(1).unwrap();
    assert!(!markup.contains('›') && !markup.contains("screw-0") && !markup.contains("Used in"));
    assert!(markup.contains("<p class=\"d-used\">11 in model</p>"));
    // One placement of a single part says nothing the quantity does not.
    let mut single = page();
    single.groups[2].parts[0].used_in = vec!["shade › balance-ring".to_owned()];
    assert!(!render(&single).contains(">1 in model<"));
    // Command-line plumbing never reaches the drawer.
    let mut noisy = page();
    noisy.groups[0].parts[0].notes = vec!["Offline mode: pass `--live` to check stock.".to_owned(), "Keep dry.".to_owned()];
    let noisy = render(&noisy);
    assert!(!noisy.contains("Offline mode") && !noisy.contains("--live") && noisy.contains("<p class=\"d-note\">Keep dry.</p>"));
}

#[test]
fn totals_add_only_real_money_and_count_quotes_beside_it() {
    // Only quotes: the count alone, never `$0.00`.
    let mut quotes = page();
    quotes.groups.remove(0);
    let mut fab = Group::new(GroupKind::Vendor, "SendCutSend");
    for name in ["Enc plate", "Rear cover", "Bracket"] {
        let mut part = Part::new(name, Thumb::Plate, 1);
        part.price = Price::Quote;
        fab.parts.push(part);
    }
    fab.action = Some(Action::Link { label: "Get quote", url: "https://sendcutsend.com/".to_owned(), copy: None });
    quotes.groups.insert(0, fab);
    let html = render(&quotes);
    assert!(html.contains("<div class=\"total\"><span class=\"amount quote\">3 quotes</span></div>"));
    assert!(section(&html, "sendcutsend").contains("<span class=\"subtotal quote\">Quote</span></header>"));
    assert!(!html.contains("$0.00") && !html.contains("class=\"label\">Total"));
    // Priced and quoted: the dollars, then the quotes.
    let mut both = page();
    both.groups.push(quotes.groups.remove(0));
    let html = render(&both);
    assert!(html.contains(
        "<span class=\"label\">Priced so far</span><span class=\"amount\">$9.42</span><span class=\"plus\">+ 3 quotes</span><span class=\"plus\">+ 4 with no price</span></div>"
    ));
    // A catalog line with no price is a muted dash, never `Quote`, and its vendor shows no subtotal.
    let bobs = section(&html, "bobsbolts");
    assert!(bobs.contains("<span class=\"price none\">–</span>") && !bobs.contains("Quote") && !bobs.contains("subtotal"));
    // A dollar figure that rounds to nothing is not a total.
    let mut zero = page();
    zero.groups[0].usd = 0.0;
    zero.groups[0].subtotals.clear();
    zero.groups[0].parts[0].price = Price::Amount(money(0.0, "USD"));
    let html = render(&zero);
    assert!(!html.contains("class=\"total\"") && !html.contains("$0.00 +"));
}
