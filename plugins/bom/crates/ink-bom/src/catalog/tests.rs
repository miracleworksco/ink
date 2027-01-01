//! Record parsing, price spellings, pack math, and line-item building.

use super::offer::{StatedBasis, Verbatim, parse_verbatim, priced};
use super::*;
use crate::bench::{ShopProfile, Stock};
use crate::types::BomReport;
use serde_json::json;

fn rec(v: Value) -> CatalogRecord {
    CatalogRecord::parse(&v, Some("catalog/parts/fastener/X.json")).expect("a part record")
}

fn only_price(v: Value) -> ObservedPrice {
    rec(v).best_offer().and_then(|o| o.price.clone()).expect("a price")
}

#[test]
fn vendor_names_are_canonical() {
    for (raw, want) in [
        ("Digi-Key", "DigiKey"),
        ("DigiKey", "DigiKey"),
        ("McMaster", "McMaster-Carr"),
        ("McMaster-Carr", "McMaster-Carr"),
        ("WCP", "WestCoast Products"),
        ("WestCoast Products", "WestCoast Products"),
        ("REV", "REV Robotics"),
        ("REV Robotics", "REV Robotics"),
        ("andymark", "AndyMark"),
        ("KHK", "KHK"),
        ("SDP/SI", "SDP/SI"),
        ("GoBilda", "goBILDA"),
        ("Pololu", "Pololu"),
        ("Mouser Electronics", "Mouser"),
        ("LCSC", "LCSC"),
        ("JLCPCB", "JLCPCB"),
        ("VEX Robotics", "VEX Robotics"),
        ("igus", "igus"),
        ("ServoCity", "ServoCity"),
        ("Thorlabs", "Thorlabs"),
        ("Aircraft Spruce", "Aircraft Spruce"),
        ("Amazon.com", "Amazon"),
        ("  DOLD Mechatronik ", "DOLD Mechatronik"),
    ] {
        assert_eq!(canonical_vendor(raw), want, "{raw}");
    }
}

#[test]
fn non_part_json_is_not_a_record() {
    for v in [json!([1, 2]), json!({}), json!({"name": "my config"}), json!({"speed": 5}), json!({"suppliers": [{"supplier": "McMaster-Carr"}]})] {
        assert!(CatalogRecord::parse(&v, None).is_none(), "{v}");
    }
    let iso = CatalogRecord::parse(&json!({"name": "ISO 4762 M3x8", "family": "iso4762", "mass-g": 0.9}), None).unwrap();
    assert!(!iso.is_bought() && iso.vendor() == UNMATCHED_VENDOR && iso.mass_g == Some(0.9));
}

#[test]
fn price_object_each_and_pack() {
    let p = only_price(
        json!({"name": "AN3-12", "suppliers": [{"supplier": "Aircraft Spruce", "number": "AN3-12", "url": "u", "price": {"currency": "USD", "each": 1.82, "observed": "2026-12-05"}}]}),
    );
    assert_eq!((p.basis, p.unit_price, p.pack_price, p.observed_at.as_deref()), (PriceBasis::Each, Some(1.82), None, Some("2026-12-05")));
    let p = only_price(
        json!({"name": "7566K25", "suppliers": [{"supplier": "McMaster-Carr", "number": "7566K25", "pack-quantity": 50, "price": {"currency": "USD", "pack": 11.03, "observed": "2026-10-22"}}]}),
    );
    assert_eq!((p.basis, p.pack_price, p.pack_qty), (PriceBasis::Pack, Some(11.03), Some(50)));
    assert!((p.unit_price.unwrap() - 0.2206).abs() < 1e-12);
    // An each price on a packed offer is still sold in whole packs.
    let p = only_price(json!({"name": "UT4", "suppliers": [{"supplier": "RSP Supply", "number": "3044102", "price": {"currency": "USD", "each": 1.09}, "pack-quantity": 50}]}));
    assert_eq!((p.basis, p.unit_price, p.pack_price, p.pack_qty), (PriceBasis::Pack, Some(1.09), Some(54.5), Some(50)));
}

#[test]
fn price_object_per_link_per_lb_and_foreign_currency() {
    let p = only_price(json!({"name": "igus", "suppliers": [{"supplier": "igus", "number": "04.07.015.0", "price": {"currency": "USD", "each-link": 0.52}}]}));
    assert_eq!((p.basis, p.unit_price), (PriceBasis::PerLink, Some(0.52)));
    let p = only_price(json!({"name": "rivet", "suppliers": [{"supplier": "Aircraft Spruce", "number": "AN426", "price": {"currency": "USD", "per-lb": 32.5}}]}));
    assert_eq!(p.basis, PriceBasis::PerLb);
    let c = order_costs(&p, &[], None, 10);
    assert_eq!((c.extended, c.order), (None, None));
    let p = only_price(json!({"name": "slip ring", "suppliers": [{"supplier": "Evelta", "number": "530", "price": {"currency": "INR", "each": 7245.0, "note": "excluding GST"}}]}));
    assert_eq!((p.currency.as_str(), p.unit_price, p.note.as_deref()), ("INR", Some(7245.0), Some("excluding GST")));
}

#[test]
fn bare_number_price_is_the_pack_price_on_packed_offers() {
    let p = only_price(json!({"name": "VEX gear", "suppliers": [{"supplier": "VEX Robotics", "number": "276-2251", "price": 24.29, "currency": "USD", "pack-quantity": 12}]}));
    assert_eq!((p.basis, p.pack_price, p.pack_qty), (PriceBasis::Pack, Some(24.29), Some(12)));
    let p = only_price(json!({"name": "shaft", "suppliers": [{"supplier": "ServoCity", "number": "2101", "price": 2.79, "currency": "USD"}]}));
    assert_eq!((p.basis, p.unit_price), (PriceBasis::Each, Some(2.79)));
    // No currency: not priced.
    let r = rec(json!({"name": "x", "suppliers": [{"supplier": "Somebody", "number": "1", "price": 3.5}]}));
    assert!(r.best_offer().unwrap().price.is_none() && r.best_offer().unwrap().notes[0].contains("no currency"));
}

#[test]
fn flat_currency_keys() {
    let p = only_price(json!({"name": "jaws", "suppliers": [{"supplier": "Orange Vise", "number": "DSJ", "price-usd": 65.95, "retrieved": "2026-10-23"}]}));
    assert_eq!((p.currency.as_str(), p.basis, p.unit_price, p.observed_at.as_deref()), ("USD", PriceBasis::Each, Some(65.95), Some("2026-10-23")));
    let p = only_price(json!({"name": "screw", "suppliers": [{"supplier": "McMaster-Carr", "number": "92981A030", "each-usd": 3.88}]}));
    assert_eq!((p.basis, p.unit_price), (PriceBasis::Each, Some(3.88)));
    let p = only_price(
        json!({"name": "nut", "suppliers": [{"supplier": "WestCoast Products", "number": "WCP-0251", "pack-quantity": 50, "price-per-pack-usd": 3.99, "price-observed": "2026-10-17"}]}),
    );
    assert_eq!((p.basis, p.pack_price, p.pack_qty, p.observed_at.as_deref()), (PriceBasis::Pack, Some(3.99), Some(50), Some("2026-10-17")));
    let p = only_price(json!({"name": "washer", "suppliers": [{"supplier": "McMaster-Carr", "number": "93441A401", "pack-quantity": 25, "pack-price-usd": 7.37}]}));
    assert_eq!((p.basis, p.pack_price), (PriceBasis::Pack, Some(7.37)));
    let p = only_price(json!({"name": "clamp", "suppliers": [{"supplier": "Sorotec", "number": "ZSP", "price-eur": 69.0, "price-includes-vat": true}]}));
    assert_eq!((p.currency.as_str(), p.unit_price, p.note.as_deref()), ("EUR", Some(69.0), Some("price includes VAT")));
}

#[test]
fn supplier_price_observed_object() {
    let p = only_price(
        json!({"name": "display", "suppliers": [{"supplier": "Adafruit", "number": "3651", "price-observed": {"amount-text": "39.95", "currency": "USD", "pack": "Each", "retrieved": "2026-12-05"}}]}),
    );
    assert_eq!((p.basis, p.unit_price, p.observed_at.as_deref()), (PriceBasis::Each, Some(39.95), Some("2026-12-05")));
    let r = rec(
        json!({"name": "frame", "suppliers": [{"supplier": "BETAFPV", "number": "1", "price-observed": {"amount-text": "4.99", "currency": "USD", "availability": "out of stock"}}]}),
    );
    let o = r.best_offer().unwrap();
    assert_eq!(o.price.as_ref().unwrap().unit_price, Some(4.99));
    assert!(o.notes.iter().any(|n| n.contains("out of stock")));
}

#[test]
fn bounded_prices_stop_at_the_last_published_quantity() {
    let r = rec(json!({"name": "spring", "suppliers": [{"supplier": "Lee Spring", "number": "LC063G08M",
    "price": {"currency": "USD", "tiers": [
        {"quantity_min": 1, "quantity_max": 19, "unit_price": 8.57},
        {"quantity_min": 20, "quantity_max": 49, "unit_price": 5.17},
        {"quantity_min": 1000, "quantity_max": 1000, "unit_price": 0.717}
    ]}}]}));
    let line = |n| buy_item(&r, n, "catalog_scope", vec![]);
    let offer = r.best_offer().unwrap();
    assert_eq!(offer.alternate(50, true).price, None);
    assert_eq!(offer.alternate(20, true).price.unwrap().unit_price, Some(5.17));
    assert_eq!(line(3).order_cost, Some(25.71));
    assert_eq!(line(20).order_cost, Some(103.40));
    assert_eq!(line(1000).order_cost, Some(717.00));
    for n in [50, 1001] {
        let item = line(n);
        assert_eq!((item.price, item.extended_cost, item.order_cost), (None, None, None));
        assert_eq!(item.sku.as_deref(), Some("LC063G08M"));
    }
}

#[test]
fn structured_price_observation_with_tiers() {
    let r = rec(
        json!({"name": "standoff", "suppliers": [{"supplier": "McMaster-Carr", "number": "94669A014", "price-observation": {"currency": "USD", "basis": "each", "tiers": [{"quantity": "25-99", "price": 1.84}, {"quantity": "1-24", "price": 2.17}, {"quantity": "100-Up", "price": 1.63}], "retrieved_at": "2026-10-22T06:43:51Z"}}]}),
    );
    let o = r.best_offer().unwrap();
    let p = o.price.clone().unwrap();
    assert_eq!((p.basis, p.unit_price), (PriceBasis::Each, Some(2.17)));
    assert_eq!(o.tiers.iter().map(|t| t.min_qty).collect::<Vec<_>>(), vec![1, 25, 100]);
    let c = order_costs(&p, &o.tiers, None, 30);
    assert_eq!((c.extended, c.order), (Some(55.2), Some(55.2)));
    assert!(c.tier_note.unwrap().contains("25+"));
    assert_eq!(order_costs(&p, &o.tiers, None, 4).order, Some(8.68));
    let line = buy_item(&r, 30, "catalog_scope", vec![]);
    assert_eq!(line.price.unwrap().unit_price, Some(1.84));
    assert_eq!(buy_item(&r, 100, "catalog_scope", vec![]).price.unwrap().unit_price, Some(1.63));
    assert_eq!(buy_item(&r, 24, "catalog_scope", vec![]).price.unwrap().unit_price, Some(2.17));
    let p = only_price(
        json!({"name": "shoulder washer", "suppliers": [{"supplier": "McMaster-Carr", "number": "92107A112", "price-observation": {"currency": "USD", "basis": "package", "package_quantity": 1, "price": 4.0}}]}),
    );
    assert_eq!((p.basis, p.unit_price), (PriceBasis::Each, Some(4.0)));
}

#[test]
fn verbatim_listing_text_needs_explicit_amounts() {
    let r = rec(
        json!({"name": "screw", "suppliers": [{"supplier": "McMaster-Carr", "number": "90097A191", "price-observation": {"verbatim": ["$11.09 per pack of 25 /", "$0.44 per piece", "Pack of 25"], "retrieved_at": "2026-10-22T06:47:30Z"}}]}),
    );
    let o = r.best_offer().unwrap();
    let p = o.price.clone().unwrap();
    assert_eq!((p.currency.as_str(), p.basis, p.pack_price, p.pack_qty, o.pack_qty), ("USD", PriceBasis::Pack, Some(11.09), Some(25), Some(25)));
    let c = order_costs(&p, &[], None, 30);
    assert_eq!((c.packs_to_order, c.order, c.extended), (Some(2), Some(22.18), Some(13.31)));
    // Text with no dollar amount stays unpriced, and says why.
    let r = rec(json!({"name": "screw", "suppliers": [{"supplier": "McMaster-Carr", "number": "1", "price-observation": {"verbatim": ["Call for price"]}}]}));
    let o = r.best_offer().unwrap();
    assert!(o.price.is_none() && o.notes.iter().any(|n| n.contains("not parsed")));
    assert_eq!(parse_verbatim(&["$6.93 per pack of 25 /", "$0.28 per piece", "Pack of 25"]), Some(Verbatim { pack_price: Some(6.93), each: Some(0.28), pack_qty: Some(25) }));
}

#[test]
fn record_level_price_observed_variants() {
    let mc = |po: Value, pack: Option<u64>| {
        let mut s = json!({"supplier": "McMaster-Carr", "number": "59985K101", "url": "https://www.mcmaster.com/59985K101/"});
        if let Some(n) = pack {
            s["pack-quantity"] = json!(n);
        }
        rec(json!({"name": "coupling", "price-observed": po, "suppliers": [s]}))
    };
    let each = |r: &CatalogRecord| r.best_offer().unwrap().price.as_ref().map(|p| (p.basis, p.unit_price));
    assert_eq!(each(&mc(json!({"text": "$20.90", "unit": "Each"}), Some(1))), Some((PriceBasis::Each, Some(20.9))));
    assert_eq!(each(&mc(json!({"value": 20.9, "currency-symbol": "$", "unit": "Each"}), Some(1))), Some((PriceBasis::Each, Some(20.9))));
    assert_eq!(each(&mc(json!({"amount-text": "14.53", "quantity-tier": "1–24 each", "currency-context": "Dollar symbol"}), Some(1))), Some((PriceBasis::Each, Some(14.53))));
    assert_eq!(each(&mc(json!({"amount_text": "95.80", "currency_context": "$ symbol", "unit": "Each", "pack_quantity": 1}), None)), Some((PriceBasis::Each, Some(95.8))));
    assert_eq!(each(&mc(json!({"prices_text": ["24.44"], "pack": "Each", "currency_note": "Dollar-sign context"}), Some(1))), Some((PriceBasis::Each, Some(24.44))));
    // No unit and no pack size recorded: the basis is unknown, so no price.
    let r = mc(json!({"date": "2026-10-23", "amount-text": "17.20"}), None);
    assert!(each(&r).is_none());
    assert!(r.best_offer().unwrap().notes.iter().any(|n| n.contains("neither each nor pack")));
    // ... but a recorded single-unit offer settles it.
    assert_eq!(each(&mc(json!({"date": "2026-10-23", "amount-text": "17.20"}), Some(1))), Some((PriceBasis::Each, Some(17.2))));
}

#[test]
fn fractional_cents_round_after_multiplying_the_decimal_rate() {
    // Adjacent rates must stay on their respective sides of the half cent.
    for (unit, qty, total) in [
        (1.007_f64.next_down(), 15, 15.10),
        (1.007, 15, 15.11),
        (1.007_f64.next_up(), 15, 15.11),
        (12.529, 85, 1064.97),
        (0.000_000_125, 40_000, 0.01),
        (f64::MIN_POSITIVE, usize::MAX, 0.0),
    ] {
        let price = priced("USD", unit, StatedBasis::Each, None, None, None);
        let c = order_costs(&price, &[], None, qty);
        assert_eq!((c.extended, c.order), (Some(total), Some(total)), "{unit} x {qty}");
    }
}

#[test]
fn a_prorated_pack_rate_is_not_a_published_decimal() {
    // VEX 276-2289: three channels use exactly half of the six-pack.
    let p = only_price(json!({
        "name": "VEX C-channel",
        "suppliers": [{"supplier": "VEX Robotics", "number": "276-2289", "price": 44.69, "currency": "USD", "pack-quantity": 6}]
    }));
    let c = order_costs(&p, &[], None, 3);
    assert_eq!((c.extended, c.order), (Some(22.35), Some(44.69)));
}

#[test]
fn pack_math_rounds_up_to_whole_packs() {
    let p = priced("USD", 11.03, StatedBasis::Pack, Some(50), None, None);
    let c = order_costs(&p, &[], None, 51);
    assert_eq!((c.packs_to_order, c.order, c.extended), (Some(2), Some(22.06), Some(11.25)));
    let c = order_costs(&p, &[], None, 50);
    assert_eq!((c.packs_to_order, c.order), (Some(1), Some(11.03)));
    let c = order_costs(&p, &[], None, 1);
    assert_eq!((c.packs_to_order, c.order, c.extended), (Some(1), Some(11.03), Some(0.22)));
    // Minimum order quantity on an each price.
    let e = priced("USD", 5.562, StatedBasis::Each, None, None, None);
    let c = order_costs(&e, &[], Some(10), 2);
    assert_eq!((c.extended, c.order), (Some(11.12), Some(55.62)));
    // A pack price with no pack size: no cost.
    let u = priced("USD", 9.0, StatedBasis::PackUnknownSize, None, None, None);
    assert_eq!(order_costs(&u, &[], None, 3).order, None);
}

#[test]
fn best_offer_prefers_priced_usd_and_keeps_alternates() {
    let r = rec(json!({
        "name": "608-2RS", "mpn": "608-2RS",
        "suppliers": [
            {"supplier": "Somebody", "number": "A1", "url": "https://a"},
            {"supplier": "Evelta", "number": "E1", "url": "https://e", "price": {"currency": "INR", "each": 100.0}},
            {"supplier": "Digi-Key", "number": "D1", "url": "https://d", "price": {"currency": "USD", "each": 2.5}}
        ]
    }));
    let b = buy_item(&r, 4, "catalog_scope", vec!["a".into()]);
    assert_eq!((b.vendor.as_str(), b.sku.as_deref(), b.extended_cost, b.order_cost, b.purchase_url.as_deref()), ("DigiKey", Some("D1"), Some(10.0), Some(10.0), Some("https://d")));
    assert_eq!(b.alternate_suppliers.iter().map(|a| a.vendor.as_str()).collect::<Vec<_>>(), vec!["Somebody", "Evelta"]);
    assert!(b.has_vendor && b.lookup_url.is_none() && b.id == "digikey:d1");
}

#[test]
fn urls_are_direct_or_lookups_never_guessed() {
    let r = rec(json!({"name": "screw", "suppliers": [{"supplier": "McMaster", "number": "91290A115"}]}));
    let b = buy_item(&r, 1, "catalog_scope", vec![]);
    assert_eq!((b.vendor.as_str(), b.purchase_url.as_deref(), b.lookup_url.as_deref()), ("McMaster-Carr", Some("https://www.mcmaster.com/91290A115/"), None));
    let r =
        CatalogRecord::parse(&json!({"name": "AMT102-V encoder", "manufacturer": "Same Sky", "mpn": "AMT102-V", "family": "encoder"}), Some("catalog/parts/sensor/AMT102-V.json"))
            .unwrap();
    let b = buy_item(&r, 2, "shape_node_match", vec![]);
    assert!(!b.has_vendor && b.vendor == UNMATCHED_VENDOR && b.purchase_url.is_none());
    assert_eq!(b.lookup_url.as_deref(), Some("https://www.digikey.com/en/products/result?keywords=AMT102-V"));
    assert_eq!(b.category, BuyCategory::Sensor);
    let r = CatalogRecord::parse(&json!({"name": "MR105ZZ bearing", "mpn": "MR105ZZ", "family": "deep-groove-bearing"}), Some("catalog/parts/bearing/MR105ZZ.json")).unwrap();
    assert_eq!(r.lookup_url().as_deref(), Some("https://octopart.com/search?q=MR105ZZ"));
    let r = CatalogRecord::parse(&json!({"name": "ISO 4762 M3x8", "family": "iso4762", "mass-g": 0.9}), None).unwrap();
    assert_eq!(r.lookup_url().as_deref(), Some("https://www.mcmaster.com/products/?s=ISO+4762+M3x8"));
    let r = CatalogRecord::parse(&json!({"name": "Seeed XIAO ESP32-C3 development board", "family": "mcu", "mass-g": 3.0}), None).unwrap();
    assert_eq!(r.lookup_url().as_deref(), Some("https://www.digikey.com/en/products/result?keywords=Seeed+XIAO+ESP32-C3+development+board"));
    let r = rec(json!({"name": "mystery chip", "suppliers": [{"number": "XYZ-42"}]}));
    assert_eq!(r.lookup_url().as_deref(), Some("https://octopart.com/search?q=XYZ-42"));
    assert_eq!(canonical_vendor("Seeed Studio"), "Seeed Studio");
    assert_eq!(canonical_vendor("seeed"), "Seeed Studio");
    assert_eq!(canonical_vendor("CUI Devices"), "Same Sky");
    assert_eq!(canonical_vendor("MISUMI UK"), "MISUMI");
    assert_eq!(canonical_vendor("MISUMI India"), "MISUMI");
}

#[test]
fn categories_from_catalog_dir_then_text() {
    let cat = |path: &str, v: Value| CatalogRecord::parse(&v, Some(path)).unwrap().category();
    assert_eq!(cat("catalog/parts/fastener/ISO4762-M3x8.json", json!({"name": "x", "family": "iso4762"})), BuyCategory::Fastener);
    assert_eq!(cat("catalog/parts/bearing/608.json", json!({"name": "x", "family": "y"})), BuyCategory::Motion);
    assert_eq!(cat("catalog/parts/connector/67068.json", json!({"name": "x", "family": "y"})), BuyCategory::Electronics);
    assert_eq!(cat("catalog/parts/din-device/WAGO-249-116.json", json!({"name": "DIN-35 end stop", "family": "din-rail-end-stop"})), BuyCategory::Hardware);
    assert_eq!(cat("catalog/parts/din-device/FINDER.json", json!({"name": "SPDT DIN rail relay interface", "family": "din-relay-module"})), BuyCategory::Electronics);
    assert_eq!(
        cat("catalog/parts/din-device/DN-R35.json", json!({"name": "DINnector 35 × 7.5 mm unslotted DIN rail, 1000 mm", "family": "automationdirect_dinnector_rail"})),
        BuyCategory::Hardware
    );
    assert_eq!(
        cat("catalog/parts/din-device/DN-ASB1.json", json!({"name": "DINnector angled DIN rail support bracket, 49 mm", "family": "automationdirect_dinnector_accessories"})),
        BuyCategory::Hardware
    );
    let ut = json!({"name": "Phoenix Contact UT 2,5 (3044076) DIN rail feed-through terminal, 5.15 mm CAD width", "family": "din-block"});
    assert_eq!(cat("catalog/parts/cable/UT2.5-STYLE.json", ut), BuyCategory::Electronics);
    let end_bracket = json!({"name": "Phoenix Contact E/NS 35 N (0800886) DIN rail end bracket, 9.5 mm CAD width", "family": "din-block"});
    assert_eq!(cat("catalog/parts/cable/ENS35N-STYLE.json", end_bracket), BuyCategory::Hardware);
    assert_eq!(
        cat("catalog/parts/cable/TS35-15-SLOTTED.json", json!({"name": "TS35-15-SLOTTED DIN rail, 35×15 mm, slotted, 100 mm long", "family": "din-rail"})),
        BuyCategory::Hardware
    );
    assert_eq!(cat("catalog/parts/frc-structure/WCP-0613.json", json!({"name": "x", "family": "y"})), BuyCategory::Hardware);
    assert_eq!(cat("elsewhere/x.json", json!({"name": "M3 hex nut", "family": "nut"})), BuyCategory::Fastener);
    assert_eq!(cat("elsewhere/x.json", json!({"name": "HTD belt", "family": "belt"})), BuyCategory::Motion);
    assert_eq!(cat("elsewhere/x.json", json!({"name": "widget", "family": "thing"})), BuyCategory::Mechanical);
}

#[test]
fn material_spellings() {
    let m = |v: Value| CatalogRecord::parse(&json!({"name": "x", "family": "y", "material": v}), None).unwrap().material;
    assert_eq!(m(json!("aluminum")).as_deref(), Some("aluminum"));
    assert_eq!(m(json!({"description": "6061-T6"})).as_deref(), Some("6061-T6"));
    assert_eq!(m(json!({"housing": "Aluminum", "bearing": "Steel"})).as_deref(), Some("bearing: Steel; housing: Aluminum"));
    assert_eq!(m(json!(["17-4 PH", "316L"])).as_deref(), Some("17-4 PH, 316L"));
}

#[test]
fn record_level_price_price_observed_and_listing_variants() {
    // 1. Top-level `price` with `tiers` (`quantity_min` / `unit_price`, e.g. bearing/57155K569.json).
    let r = rec(json!({
        "name": "57155K569 bearing",
        "price": {
            "currency": "USD",
            "sale_unit": "each",
            "pack_quantity": 1,
            "observed": "2026-10-22T07:46:23.076Z",
            "tiers": [
                {"quantity_min": 1, "quantity_max": 9, "unit_price": 15.37},
                {"quantity_min": 10, "quantity_max": null, "unit_price": 13.50}
            ]
        },
        "suppliers": [{"supplier": "McMaster-Carr", "number": "57155K569"}]
    }));
    let b = buy_item(&r, 12, "catalog_scope", vec![]);
    assert_eq!(b.order_cost, Some(162.0));
    assert_eq!(b.price.unwrap().unit_price, Some(13.50));
    assert!(b.notes.iter().any(|n| n.contains("10+")));

    // 2. Top-level `price` with `amount-usd` + `pack-quantity` (e.g. pin/91611A079.json).
    let r = rec(json!({
        "name": "91611A079 dowel pin",
        "price": {"amount-usd": 6.65, "pack-quantity": 100, "retrieved": "2026-10-22"},
        "suppliers": [{"supplier": "McMaster-Carr", "number": "91611A079"}]
    }));
    let b = buy_item(&r, 150, "catalog_scope", vec![]);
    assert_eq!((b.pack_qty, b.packs_to_order, b.order_cost), (Some(100), Some(2), Some(13.3)));

    // 3. Top-level `price` with `package-price` + `package-quantity` (e.g. strut/3201T11.json).
    let r = rec(json!({
        "name": "3201T11 strut nut",
        "price": {"currency": "USD", "package-quantity": 5, "package-price": 4.79, "date-seen": "2026-10-22"},
        "suppliers": [{"supplier": "McMaster-Carr", "number": "3201T11"}]
    }));
    let b = buy_item(&r, 6, "catalog_scope", vec![]);
    assert_eq!((b.pack_qty, b.packs_to_order, b.order_cost), (Some(5), Some(2), Some(9.58)));

    // 4. Top-level `price_observed` (underscore) with numeric `each` (e.g. seal/5154T111.json).
    let r = rec(json!({
        "name": "5154T111 shaft seal",
        "price_observed": {"currency": "USD", "each": 3.25, "retrieved": "2026-10-22"},
        "suppliers": [{"supplier": "McMaster-Carr", "number": "5154T111"}]
    }));
    let b = buy_item(&r, 2, "catalog_scope", vec![]);
    assert_eq!(b.order_cost, Some(6.5));

    // 5. Top-level `listing` with `"USD $2.75"` + `pack-quantity: 10` (e.g. frc-structure/REV-21-2003.json).
    let r = rec(json!({
        "name": "REV-21-2003 hex spacer",
        "listing": {"url": "https://www.revrobotics.com/.5in-Hex-Shaft-Spacers/", "price": "USD $2.75", "ordering-sku": "REV-21-2003-PK10", "pack-quantity": 10, "seen": "2026-10-17"},
        "suppliers": [{"supplier": "REV Robotics", "number": "REV-21-2003"}]
    }));
    let b = buy_item(&r, 12, "catalog_scope", vec![]);
    assert_eq!((b.sku.as_deref(), b.pack_qty, b.packs_to_order, b.order_cost), (Some("REV-21-2003-PK10"), Some(10), Some(2), Some(5.5)));

    // 6. Strict rejection of ranges, kit prices, approximations, and multi-number strings!
    for bad_price in
        ["USD 5.40–9.20 family range", "$5.40-$9.20", "USD 5.40 - 9.20", "$5.40 to $9.20", "from $5.00", "~$5.00", "USD $58.50 (the kit of six)", "10-pack $20.00", "2 for $5.00"]
    {
        let r = rec(json!({
            "name": "am-2647 Stealth Wheel",
            "manufacturer": "AndyMark",
            "mpn": "am-2647",
            "listing": {"url": "https://andymark.com/products/stealth-and-sushi-wheels", "price": bad_price, "seen": "2026-10-17"}
        }));
        let b = buy_item(&r, 2, "catalog_scope", vec![]);
        assert!(b.price.is_none() && b.order_cost.is_none(), "non-exact price {bad_price:?} must stay unpriced");
    }

    // 7. Kit sub-part (`"kit": "REV-25-3062"`) must NOT apply the kit's listing price to a single part!
    let r = rec(json!({
        "name": "REV-21-3067 adapter block",
        "manufacturer": "REV Robotics",
        "mpn": "REV-21-3067",
        "kit": "REV-25-3062",
        "listing": {"seen": "2026-10-17", "price": "USD 75"}
    }));
    let b = buy_item(&r, 1, "catalog_scope", vec![]);
    assert!(b.price.is_none() && b.order_cost.is_none());

    // 8. Explicit `pack` basis without `pack_quantity` must NEVER silently become `Each`!
    let r = rec(json!({
        "name": "Mystery pack",
        "price": {"currency": "USD", "sale_unit": "pack", "amount": 12.0},
        "suppliers": [{"supplier": "McMaster-Carr", "number": "99999A1"}]
    }));
    let b = buy_item(&r, 3, "catalog_scope", vec![]);
    assert_eq!(b.order_cost, None, "pack without pack size must have unknown order cost");
    assert_eq!(b.price.as_ref().unwrap().basis, PriceBasis::Pack);

    // 9. Foreign dollar prefix `C$10.00` parses as CAD, never USD.
    let r = rec(json!({
        "name": "Canadian bracket",
        "listing": {"price": "C$10.00"},
        "suppliers": [{"supplier": "TestVendor", "number": "CB-1"}]
    }));
    assert_eq!(r.best_offer().unwrap().price.as_ref().unwrap().currency, "CAD");
}

#[test]
fn direct_storefront_vendors_match_honestly_without_inventing_skus() {
    // 1. Seeed XIAO ESP32-C3 with own-stem seeedstudio.com provenance -> Seeed Studio, SKU stays None (never fabricated!).
    let xiao = CatalogRecord::parse(
        &json!({
            "name": "Seeed XIAO ESP32-C3 development board, 21×17.8 mm",
            "family": "catalog-dev-board",
            "sources": ["Seeed-XIAO-ESP32-C3/files.seeedstudio.com", "Adafruit-Feather-Generic/source"]
        }),
        Some("catalog/parts/board/Seeed-XIAO-ESP32-C3.json"),
    )
    .unwrap();
    let b = buy_item(&xiao, 1, "catalog_scope", vec![]);
    assert!(b.has_vendor && b.vendor == "Seeed Studio");
    assert_eq!(b.sku, None, "must not fabricate a Seeed SKU");
    assert!(b.lookup_url.as_deref().unwrap().starts_with("https://www.seeedstudio.com/"));

    // 2. Adafruit AS5600 (SKU 6357) with learn.adafruit.com + ADAFRUIT-AS5600-6357 -> Adafruit SKU 6357 + direct product URL.
    let as5600 = CatalogRecord::parse(
        &json!({
            "name": "Adafruit 6357 AS5600 magnetic angle sensor board, QT, 12-bit, I2C",
            "mpn": "ADAFRUIT-AS5600-6357",
            "family": "sensor-board",
            "electrical": {"source-url": "https://learn.adafruit.com/adafruit-as5600-magnetic-angle-sensor"}
        }),
        Some("catalog/parts/sensor/ADAFRUIT-AS5600-6357.json"),
    )
    .unwrap();
    let b = buy_item(&as5600, 1, "catalog_scope", vec![]);
    assert!(b.has_vendor && b.vendor == "Adafruit");
    assert_eq!(b.sku.as_deref(), Some("6357"));
    assert_eq!(b.purchase_url.as_deref(), Some("https://www.adafruit.com/product/6357"));

    // 3. Competitor cross-reference in `sources[]` (`CTRE-MINION/source-3`) must NEVER override REV MPN!
    let rev_motor = CatalogRecord::parse(
        &json!({
            "name": "REV NEO Vortex + SPARK Flex",
            "mpn": "REV-21-1652-SPARK-FLEX",
            "family": "frc-motor",
            "sources": ["CTRE-MINION/source-3"]
        }),
        Some("catalog/parts/frc-motor/REV-21-1652-SPARK-FLEX.json"),
    )
    .unwrap();
    let b = buy_item(&rev_motor, 1, "catalog_scope", vec![]);
    assert_eq!(b.vendor, "REV Robotics");

    // 4. Generic parts & datasheet hosts (HC-SR04/cdn.sparkfun.com, TM1637-4DIGIT-GENERIC) must stay Unmatched Vendor!
    let hcsr04 = CatalogRecord::parse(
        &json!({"name": "HC-SR04 ultrasonic sensor", "family": "sensor", "sources": ["HC-SR04/cdn.sparkfun.com"]}),
        Some("catalog/parts/electronics/HC-SR04.json"),
    )
    .unwrap();
    assert!(!buy_item(&hcsr04, 1, "catalog_scope", vec![]).has_vendor);

    // 5. AndyMark RSL made by WERMA (`mpn: "206.300.00"`) must NOT emit Werma's MPN as AndyMark's SKU!
    let rsl = CatalogRecord::parse(
        &json!({
            "name": "AndyMark Robot Signal Light (RSL), Werma Permanent Light 206",
            "manufacturer": "WERMA Signaltechnik",
            "mpn": "206.300.00",
            "sources": ["am-3583/source"]
        }),
        Some("catalog/parts/frc-motor/am-3583.json"),
    )
    .unwrap();
    let b = buy_item(&rsl, 1, "catalog_scope", vec![]);
    assert_eq!((b.vendor.as_str(), b.sku.as_deref()), ("AndyMark", Some("am-3583")));

    // 6. Compound / prose MPNs (`"3056 + 3081"`, `"WCP-1703 (Right)"`, `"WCP-Swerve-X"`) must NEVER become cart SKUs!
    let compound = CatalogRecord::parse(
        &json!({"name": "Pololu motor + mount", "manufacturer": "Pololu", "mpn": "3056 + 3081", "family": "gearmotor"}),
        Some("catalog/parts/gearmotor/pololu-3056-3081.json"),
    )
    .unwrap();
    assert_eq!(buy_item(&compound, 1, "catalog_scope", vec![]).sku, None);

    // 7. Direct-sale manufacturer (MISUMI) matches vendor + SKU cleanly; OEMs (Molex, LDO Motors) stay Unmatched Vendor!
    let tnut = CatalogRecord::parse(
        &json!({"name": "Misumi HNTA5-3 T-nut", "manufacturer": "MISUMI", "mpn": "HNTA5-3", "family": "MISUMI-HNTA5"}),
        Some("catalog/parts/fastener/HNTA5-3.json"),
    )
    .unwrap();
    let b = buy_item(&tnut, 4, "catalog_scope", vec![]);
    assert!(b.has_vendor && b.vendor == "MISUMI" && b.sku.as_deref() == Some("HNTA5-3"));

    for (mfr, mpn) in [("Molex", "530471210"), ("LDO Motors", "LDO-42STH34-1334MA")] {
        let oem = CatalogRecord::parse(&json!({"name": format!("{mfr} {mpn}"), "manufacturer": mfr, "mpn": mpn, "family": "part"}), None).unwrap();
        let b = buy_item(&oem, 1, "catalog_scope", vec![]);
        assert!(!b.has_vendor && b.vendor == UNMATCHED_VENDOR, "OEM {mfr} should stay Unmatched Vendor");
    }
}

#[test]
fn linear_stock_length_and_bar_packing() {
    let shaft = rec(json!({
        "name": "WCP-0915 1/2 in hex shaft, Aluminum 7075-T6",
        "family": "shaft",
        "demonstration-length": 101.6,
        "mass-params": {"length": 914.4},
        "mass-g": 358.34,
        "suppliers": [{"supplier": "WestCoast Products", "number": "WCP-0915", "length-mm": 914.4}]
    }));
    assert_eq!(shaft.stock_length_mm, Some(914.4));

    // Fixed-length non-stock parts (e.g. a bearing or bucket) must not parse as linear cut stock.
    let bearing = rec(json!({"name": "688ZZ bearing", "family": "bearing", "mass-g": 4.0}));
    assert_eq!(bearing.stock_length_mm, None);

    // Three pieces per bar, with two blade widths between them. The same cuts
    // need a third bar if the remaining millimetre cannot cover both kerfs.
    let cuts = vec![540.0, 450.0, 270.0, 180.0, 180.0, 180.0];
    assert_eq!(bar_loads(cuts.clone(), 901.0, 0.5), [901.0, 901.0]);
    assert_eq!(bar_loads(cuts, 900.9, 0.5).len(), 3);

    // Kepler turret: 180.69 + 170 + 170 = 520.69 mm (+3 mm kerf/cut) fits in 1 x 914.4 mm stick.
    assert_eq!(pack_bar_stock_cuts(&[180.69, 170.0, 170.0], 914.4, 3.0), 1);
    // Kepler feed: 237 + 237 = 474 mm fits in 1 x 914.4 mm stick.
    assert_eq!(pack_bar_stock_cuts(&[237.0, 237.0], 914.4, 3.0), 1);
    // Three 400 mm pieces need 2 sticks (400 + 3 + 400 = 803 <= 914.4; third opens stick 2).
    assert_eq!(pack_bar_stock_cuts(&[400.0, 400.0, 400.0], 914.4, 3.0), 2);
}

#[test]
fn bulk_stock_lengths_kinds_and_counts() {
    // Chain sold in 10 ft boxes says so at the top level, whatever its family.
    let chain = rec(json!({
        "name": "#25 Roller Chain (10 feet)", "family": "chain-straight", "stock-length-mm": 3048, "material": "steel",
        "chain": {"mass-g-per-m": 129.47}, "suppliers": [{"supplier": "WestCoast Products", "number": "WCP-0764"}]
    }));
    assert_eq!((chain.stock_length_mm, chain.mass_g_per_m, chain.stock_kind()), (Some(3048.0), Some(129.47), StockKind::Joined));
    // Six #25 loops (2 x 1714 + 2 x 1778 + 2 x 1658 mm = 10.3 m) join across boxes: 4 boxes, not 6.
    let loops = [1714.0, 1714.0, 1778.0, 1778.0, 1658.0, 1658.0];
    assert_eq!(joined_stock_count(&loops, 3048.0), 4);
    assert_eq!(pack_bar_stock_cuts(&loops, 3048.0, 0.0), 6);
    // A polymer tube's only length is its geometry: blade-cut, 20 x 4.4 mm sleeves fit one 100 mm tube.
    let ptfe = rec(json!({"name": "PTFE tube, 4 mm OD, 2 mm ID, 100 mm long", "family": "tube", "geometry": {"od": 4, "id": 2, "length": 100}, "material": "PTFE"}));
    assert_eq!((ptfe.stock_length_mm, ptfe.stock_kind()), (Some(100.0), StockKind::Flexible));
    assert_eq!(pack_bar_stock_cuts(&[4.4; 20], 100.0, StockKind::Flexible.kerf_mm()), 1);
    assert_eq!(pack_bar_stock_cuts(&[4.4; 20], 100.0, StockKind::Rigid.kerf_mm()), 2);
    // Rigid tube and rod saw with a 3 mm kerf.
    let tube = rec(json!({"name": "6061 round tube", "family": "AL6061-round-tube-inch", "geometry": {"od": 15.9, "length": 1828.8}, "material": "aluminum-6061"}));
    assert_eq!((tube.stock_length_mm, tube.stock_kind()), (Some(1828.8), StockKind::Rigid));
    // Fixed hardware named after the stock it fits is never stock, nor are spacers, pins, or bolts.
    for family in ["tube-plug", "extrusion-nut", "angle-bracket", "shaft-support", "chain-sprocket-stock", "bar-loadcell", "spacer", "ISO8734", "socket-head-cap-screw"] {
        let r = rec(json!({"name": "a part", "family": family, "geometry": {"length": 24}}));
        assert_eq!(r.stock_length_mm, None, "{family}");
    }
    // A cut within 0.5 % over a full length is that full length (envelope rounding), not two.
    assert_eq!(pack_bar_stock_cuts(&[914.9], 914.4, 3.0), 1);
}

fn sized_pin(suppliers: Value) -> CatalogRecord {
    CatalogRecord::parse(
        &json!({"name": "ISO 8734 6×24 hardened dowel pin", "family": "ISO8734", "default-length-mm": 24, "mass-g": 5.3, "suppliers": suppliers}),
        Some("catalog/parts/pin/ISO8734-6x24.json"),
    )
    .expect("a part record")
}

fn mcmaster(sku: &str, len: f64) -> Value {
    json!({"supplier": "McMaster-Carr", "number": sku, "url": format!("https://www.mcmaster.com/{sku}/"), "pack-quantity": 25, "length-mm": len})
}

fn length(value: f64, default: Option<f64>) -> SizeParam {
    SizeParam { name: "length".into(), value, default }
}

#[test]
fn a_part_drawn_at_its_default_length_orders_that_lengths_sku() {
    // The record lists one McMaster SKU per length; the first (6 mm) is not the 24 mm pin.
    let pin = sized_pin(json!([mcmaster("91595A149", 6.0), mcmaster("91595A446", 16.0), mcmaster("91595A458", 24.0)]));
    for params in [vec![], vec![length(24.0, None)], vec![length(24.0, Some(24.0))]] {
        let r = pin.sized(&params).expect("narrowed to the 24 mm SKU");
        assert_eq!(r.best_offer().and_then(|o| o.sku.as_deref()), Some("91595A458"));
        assert_eq!((r.mass_g, r.name.as_deref()), (Some(5.3), pin.name.as_deref()));
    }
    // Finish, pose, and explode params never touch the SKU.
    let posed = vec![length(24.0, None), SizeParam { name: "explode".into(), value: 3.0, default: Some(0.0) }, SizeParam { name: "angle".into(), value: 30.0, default: Some(0.0) }];
    assert_eq!(pin.sized(&posed).and_then(|r| r.best_offer()?.sku.clone()).as_deref(), Some("91595A458"));
}

#[test]
fn a_length_override_orders_the_listed_length_or_strips_the_sku() {
    let pin = sized_pin(json!([mcmaster("91595A149", 6.0), mcmaster("91595A446", 16.0), mcmaster("91595A449", 18.0), mcmaster("91595A458", 24.0)]));
    // 16 mm is listed: order it, as its own line, with the 24 mm mass dropped.
    let r = pin.sized(&[length(16.0, Some(24.0))]).expect("resized");
    let item = buy_item(&r, 6, "catalog_scope", vec![]);
    assert_eq!((item.sku.as_deref(), item.has_vendor), (Some("91595A446"), true));
    assert!(item.name.contains("16 mm") && item.unit_mass_g.is_none(), "{item:?}");
    assert_ne!(r.key(), pin.sized(&[]).unwrap().key());
    // 17 mm is not: no SKU, vendor, price or URL; the name, notes and prep say what happened.
    let r = pin.sized(&[length(17.0, Some(24.0))]).expect("custom");
    let item = buy_item(&r, 6, "catalog_scope", vec![]);
    assert_eq!((item.vendor.as_str(), item.has_vendor, item.sku.as_deref(), item.purchase_url.as_deref()), (UNMATCHED_VENDOR, false, None, None));
    assert_eq!((item.price.as_ref(), item.packs_to_order, item.pack_qty, item.unit_mass_g), (None, None, None, None));
    assert!(item.name.ends_with("[custom length: 17 mm, modified from 24 mm]"), "{}", item.name);
    let notes = item.notes.as_deref().unwrap_or_default();
    assert!(notes.contains("length 24 mm -> 17 mm") && notes.contains("original vendor SKU 91595A458 stripped"), "{notes}");
    assert_eq!(item.shop_prep.as_deref(), Some("Custom length 17 mm: no listed SKU; buy McMaster-Carr 91595A449 (18 mm) and cut/grind to 17 mm"));
    // A record with one SKU and no per-length listing: any length change strips it.
    let single = CatalogRecord::parse(
        &json!({"name": "M4x20 screw", "default-length-mm": 20, "pieces-per-pack": 100, "suppliers": [{"supplier": "McMaster-Carr", "number": "91290A168"}]}),
        Some("catalog/parts/fastener/ISO4762-M4x20.json"),
    )
    .unwrap();
    let r = single.sized(&[length(25.0, Some(20.0))]).expect("custom");
    assert!(r.offers.is_empty() && r.mpn.is_none() && r.notes[0].contains("91290A168"), "{r:?}");
    let item = buy_item(&r, 2, "catalog_scope", vec![]);
    assert_eq!((single.pack_qty, item.pack_qty, item.packs_to_order), (Some(100), None, None), "a pack is of the size sold");
    // A non-length size change strips too; a generic parametric record just names the size used.
    let r = single.sized(&[SizeParam { name: "diameter".into(), value: 5.0, default: Some(4.0) }]).expect("custom");
    assert!(r.offers.is_empty() && r.name.as_deref().unwrap().contains("custom diameter: 5 mm, modified from 4 mm"));
    let rivet = CatalogRecord::parse(&json!({"name": "3/16 in solid rivet, length parametric", "default-length-mm": 12.7, "family": "ASME-B18.1.1"}), None).unwrap();
    let r = rivet.sized(&[length(7.9, Some(12.7))]).expect("named");
    assert_eq!(r.name.as_deref(), Some("3/16 in solid rivet, length parametric [length 7.9 mm]"));
    assert!(r.notes.is_empty() && r.shop_prep.is_none());
    let rail = rec(json!({"name": "TS35-15-SLOTTED DIN rail, 35×15 mm, slotted, 100 mm long", "family": "din-rail"}));
    let resized = rail.sized(&[length(150.0, Some(100.0))]).unwrap();
    assert_eq!(resized.display_name(), "TS35-15-SLOTTED DIN rail, 35×15 mm, slotted [length 150 mm]");
    assert!(!resized.lookup_url().unwrap().contains("100"));
    // Cut-to-length stock keeps its SKU at any length: the cut list handles it.
    let shaft = rec(
        json!({"name": "WCP-0915 hex shaft", "family": "shaft", "mass-params": {"length": 914.4}, "suppliers": [{"supplier": "WestCoast Products", "number": "WCP-0915", "length-mm": 914.4}]}),
    );
    assert_eq!(shaft.sized(&[length(444.0, Some(101.6))]), None);
}

/// Dogfood-50 build 12: `CPB20.ink` imported with `(bore-b 8)` drew an 8 mm bore and ordered
/// `CPB20-5-10`. A size word names a dimension wherever it sits in the param's name.
#[test]
fn a_bore_override_strips_the_default_bores_sku() {
    let coupling = rec(json!({"name": "CPB20 bellows coupling, 5 mm to 10 mm bores", "manufacturer": "MISUMI", "mpn": "CPB20", "family": "bellows",
        "suppliers": [{"supplier": "MISUMI UK", "number": "CPB20-5-10", "url": "https://uk.misumi-ec.com/vona2/detail/110300126550/?HissuCode=CPB20-5-10"}]}));
    let bores = |b: f64| vec![SizeParam { name: "bore-a".into(), value: 5.0, default: Some(5.0) }, SizeParam { name: "bore-b".into(), value: b, default: Some(10.0) }];
    // Set to the bores the SKU names: bought exactly as recorded.
    assert_eq!(coupling.sized(&bores(10.0)), None);
    // Any other bore: no SKU, part number or URL is left to order the default bores by, and no other is guessed.
    let r = coupling.sized(&bores(8.0)).expect("custom");
    let item = buy_item(&r, 1, "catalog_scope", vec![]);
    assert_eq!((item.vendor.as_str(), item.has_vendor, item.sku.as_deref(), item.mpn.as_deref(), item.purchase_url.as_deref()), (UNMATCHED_VENDOR, false, None, None, None));
    assert!(item.name.ends_with("[custom bore-b: 8 mm, modified from 10 mm]"), "{}", item.name);
    assert!(item.name.starts_with("CPB20 bellows coupling, 5 mm to 8 mm bores "));
    assert!(item.notes.as_deref().is_some_and(|n| n.contains("bore-b 10 mm -> 8 mm") && n.contains("original vendor SKU CPB20-5-10 stripped")), "{item:?}");
    assert_ne!(r.key(), coupling.key());
    // A pose named after a dimension stays a pose.
    for pose in ["pull-length", "bend-angle", "head-pitch"] {
        assert_eq!(coupling.sized(&[SizeParam { name: pose.into(), value: 3.0, default: Some(0.0) }]), None, "{pose}");
    }
}

/// The CNC's: its maker keeps those bores, so the coupling is ordered with them, and any other bore is still a custom one.
#[test]
fn a_coupling_with_its_makers_own_bores_is_no_custom_one() {
    let coupling = rec(json!({"name": "HC20S JIT helical beam coupling, 4 mm to 10 mm bores", "manufacturer": "JIT", "mpn": "HC20S", "family": "beam",
        "stock-bores-mm": [4, 5, 6, 6.35, 8, 10], "suppliers": [{"supplier": "MISUMI Japan", "number": "HC20S-4-10"}]}));
    let made = |a: f64, b: f64| {
        let bore = |name: &str, value, default| SizeParam { name: name.into(), value, default: Some(default) };
        coupling.sized(&[bore("bore-a", a, 4.0), bore("bore-b", b, 10.0)]).unwrap()
    };
    let r = made(6.35, 8.0);
    assert_eq!((r.display_name().as_str(), r.mpn.as_deref()), ("HC20S JIT helical beam coupling, 6.35 mm to 8 mm bores", Some("HC20S, bores 6.35 and 8 mm")));
    assert!(r.offers.is_empty() && r.key() != made(5.0, 8.0).key());
    assert!(made(7.0, 8.0).mpn.is_none());
}

/// An encoder kit's sleeves are all in the box, so any of them orders the kit. One ordered with a single sleeve is another
/// product at another size, though its record lists the same sleeves as made.
#[test]
fn a_size_that_comes_in_the_box_is_the_same_purchase() {
    let bore = |value: f64| SizeParam { name: "shaft-bore".into(), value, default: Some(6.0) };
    let sleeves = json!([2, 4.76, 6, 8]);
    let kit = rec(json!({"name": "E1 encoder kit", "manufacturer": "Acme", "mpn": "E1-V", "mass-g": 20.5, "included-sizes-mm": {"shaft-bore": sleeves},
        "suppliers": [{"supplier": "Acme", "number": "E1-V"}]}));
    for (size, mass) in [(6.0, Some(20.5)), (8.0, None), (4.76, None)] {
        let r = kit.sized(&[bore(size)]).unwrap();
        assert_eq!((r.key(), &r.name, &r.offers, r.mass_g, &r.shop_prep), (kit.key(), &kit.name, &kit.offers, mass, &None), "{size}");
        assert_eq!(r.notes, [format!("shaft-bore {size} mm: supplied with E1-V")]);
    }
    let single = rec(json!({"name": "E1 encoder, 6 mm sleeve", "manufacturer": "Acme", "mpn": "E1-6000", "references": {"sleeve-diameters-mm": sleeves}}));
    let longer = SizeParam { name: "length".into(), value: 12.0, default: Some(10.0) };
    for r in [kit.sized(&[bore(7.99)]), kit.sized(&[bore(8.0), longer]), single.sized(&[bore(8.0)])] {
        let r = r.unwrap();
        assert!(r.mpn.is_none() && r.offers.is_empty() && r.mass_g.is_none() && r.shop_prep.is_some(), "{r:?}");
    }
}

/// A screw made to length is offered at the length drawn, set or not; and what fits a part of one size is not offered for another.
#[test]
fn one_that_fits_is_of_the_size_drawn() {
    let screw = rec(
        json!({"name": "SFU1204-BKBF ball screw", "family": "ball-screw", "mass-params": {"length": 200}, "or-equal": {"manufacturer": "Mecheltron", "mpn": "1001-204-xxxx, {length-mm} mm long,"}}),
    );
    let offered = |r: &CatalogRecord, params: &[SizeParam]| r.sized(params).unwrap_or_else(|| r.clone()).or_equal;
    let of = |l: u32| Some(format!("Mecheltron 1001-204-xxxx, {l} mm long, or equal"));
    assert_eq!([offered(&screw, &[length(200.0, None)]), offered(&screw, &[length(458.0, Some(200.0))])], [of(200), of(458)]);
    let ring = rec(json!({"name": "O-ring", "family": "oring", "or-equal": {"manufacturer": "Acme", "mpn": "10"}}));
    let board = rec(json!({"name": "Board", "family": "board", "or-equal": {"manufacturer": "Acme", "mpn": "B1", "choice": "any colour"}}));
    assert_eq!(board.or_equal.as_deref(), Some("Acme B1 or equal (any colour)"));
    let across = |value: f64| [SizeParam { name: "diameter".into(), value, default: Some(10.0) }];
    assert_eq!([offered(&ring, &across(10.0)), offered(&ring, &across(12.0))], [Some("Acme 10 or equal".to_owned()), None]);
}

#[test]
fn configured_coupling_lookups_keep_both_ends_and_the_body_dimensions() {
    let params = [SizeParam { name: "bore-b".into(), value: 8.0, default: Some(10.0) }, SizeParam { name: "bore-a".into(), value: 5.0, default: Some(4.0) }];
    for bores in ["4 mm to 10 mm bores", "4 mm bores", "6.35 mm (1/4 in) to 12.7 mm (1/2 in) bores"] {
        let part = rec(json!({"name": format!("Beam coupling, {bores}, 20 mm OD, 25 mm long"), "mpn": "beam"}));
        let custom = part.sized(&params).unwrap();
        assert_eq!(custom.lookup_name.as_deref(), Some("Beam coupling, 5 mm to 8 mm bores, 20 mm OD, 25 mm long"));
        assert!(custom.mpn.is_none() && custom.offers.is_empty());
    }
}

#[test]
fn tabular_listing_each_tiers_and_packages() {
    let mcm = |sku: &str, listing: Value| rec(json!({"name": format!("{sku} bracket"), "listing": listing, "suppliers": [{"supplier": "McMaster-Carr", "number": sku}]}));

    // Direct `Each` (bare on a USD-only storefront, or `$`-prefixed): bracket/2312N26.json, 2312N33.json.
    for (cell, want) in [("7.91", 7.91), ("$5.42", 5.42)] {
        let b = buy_item(&mcm("2312N26", json!({"Thk.": "6 mm", "Column 12": "2312N26", "Each": cell, "Offer column": ""})), 3, "catalog_scope", vec![]);
        let p = b.price.as_ref().unwrap();
        assert_eq!((p.currency.as_str(), p.basis, p.unit_price), ("USD", PriceBasis::Each, Some(want)));
        assert_eq!(b.order_cost, Some(round_money(want * 3.0)));
    }

    // Tiered `Each > 1-49` / `Each > 50-Up` (bracket/1030A11.json): the tier the order reaches.
    let r = mcm("1030A11", json!({"Each > 1-49": "$1.17", "Each > 50-Up": "$0.88", "Table section": ["Dull Zinc-Plated Steel"], "Offer column": ""}));
    assert_eq!(r.best_offer().unwrap().tiers, vec![PriceTier { min_qty: 1, max_qty: None, unit_price: 1.17 }, PriceTier { min_qty: 50, max_qty: None, unit_price: 0.88 }]);
    assert_eq!(buy_item(&r, 10, "catalog_scope", vec![]).order_cost, Some(11.7));
    let b = buy_item(&r, 60, "catalog_scope", vec![]);
    assert_eq!(b.order_cost, Some(52.8));
    assert_eq!(b.price.unwrap().unit_price, Some(0.88));
    assert!(b.notes.as_deref().unwrap_or("").contains("50+"), "{:?}", b.notes);
    // Three tiers (fixture/20125K63.json), stated without `$` on McMaster-Carr.
    let r = mcm("20125K63", json!({"Each > 1-24": "17.20", "Each > 25-99": "15.91", "Each > 100-Up": "14.62"}));
    assert_eq!(buy_item(&r, 30, "catalog_scope", vec![]).order_cost, Some(477.3));

    // `Pkg.` + `Pkg. Qty.` (circlip/91663A510.json): whole packages.
    let b = buy_item(&mcm("91663A510", json!({"Pkg. Qty.": "25", "Pkg.": "$10.17", "Offer column": ""})), 30, "catalog_scope", vec![]);
    assert_eq!((b.pack_qty, b.packs_to_order, b.order_cost), (Some(25), Some(2), Some(20.34)));

    // Several material groups: only the explicit `Offer column` is read (strut/30555T35.json) ...
    let strut = json!({
        "Galvanized Steel": "30555T35", "Galvanized Steel > Each": "13.39",
        "304 Stainless Steel": "30555T45", "304 Stainless Steel > Each": "28.48",
        "Offer column": "Galvanized Steel"
    });
    assert_eq!(buy_item(&mcm("30555T35", strut.clone()), 2, "catalog_scope", vec![]).order_cost, Some(26.78));
    // ... a grouped package price too (strut/29605T64.json), ignoring the other group's columns.
    let plates =
        json!({"U-Bolts > Pkg. Qty.": "1", "U-Bolts > Pkg.": "500.19", "Mounting Plates > Pkg. Qty.": "1", "Mounting Plates > Pkg.": "172.00", "Offer column": "Mounting Plates"});
    assert_eq!(buy_item(&mcm("29605T64", plates), 1, "catalog_scope", vec![]).order_cost, Some(172.0));
    // A lone material group needs no `Offer column`.
    let lone = json!({"Black-Oxide Steel > Each": "$4.44", "Offer column": ""});
    assert_eq!(buy_item(&mcm("3060T134", lone), 1, "catalog_scope", vec![]).order_cost, Some(4.44));

    // Never guess: two groups without (or with a non-matching) `Offer column`, or unlabeled duplicates.
    for ambiguous in [
        json!({"Galvanized Steel > Each": "13.39", "304 Stainless Steel > Each": "28.48", "Offer column": ""}),
        json!({"Galvanized Steel > Each": "13.39", "304 Stainless Steel > Each": "28.48", "Offer column": "Zinc-Plated Steel"}),
        json!({"Each [column 354]": "141.08", "Each [column 356]": "141.08"}),
        json!({"Each": "1.00", "Galvanized Steel > Each": "2.00"}),
    ] {
        let b = buy_item(&mcm("30555T35", ambiguous.clone()), 2, "catalog_scope", vec![]);
        assert!(b.price.is_none() && b.order_cost.is_none(), "ambiguous listing {ambiguous} must stay unpriced");
        assert!(b.notes.as_deref().is_some_and(|n| n.contains("not guessing")), "{:?}", b.notes);
    }
    // A bare number on a storefront that is not USD-only has no currency.
    let r = rec(json!({"name": "x", "listing": {"Each": "7.91"}, "suppliers": [{"supplier": "TestVendor", "number": "T1"}]}));
    assert!(r.best_offer().unwrap().price.is_none());
    // A `$`-prefixed one does.
    let r = rec(json!({"name": "x", "listing": {"Each": "$7.91"}, "suppliers": [{"supplier": "TestVendor", "number": "T1"}]}));
    assert_eq!(r.best_offer().unwrap().price.as_ref().map(|p| (p.currency.as_str(), p.unit_price)), Some(("USD", Some(7.91))));
}

#[test]
fn listing_price_observed_with_quantity_breaks() {
    // bracket/2313N52.json: one `prices_text` per `quantity_breaks` entry.
    let r = rec(json!({
        "name": "2313N52 corner bracket",
        "listing": {
            "supplier": "McMaster-Carr",
            "ordering-sku": "2313N52",
            "price-observed": {"prices_text": ["8.54", "7.29"], "pack": "Each", "retrieved_at": "2026-10-22T06:57:30.734Z", "quantity_breaks": ["1-19", "20-Up"]}
        },
        "suppliers": [{"supplier": "McMaster-Carr", "number": "2313N52", "pack-quantity": 1}]
    }));
    let o = r.best_offer().unwrap();
    assert_eq!(o.price.as_ref().map(|p| (p.basis, p.unit_price, p.observed_at.as_deref())), Some((PriceBasis::Each, Some(8.54), Some("2026-10-22T06:57:30.734Z"))));
    assert_eq!(buy_item(&r, 4, "catalog_scope", vec![]).order_cost, Some(34.16));
    assert_eq!(buy_item(&r, 20, "catalog_scope", vec![]).order_cost, Some(145.8));
}

#[test]
fn numeric_mpn_lookups_name_the_maker() {
    let r = CatalogRecord::parse(&json!({"name": "Keystone 24383 standoff", "manufacturer": "Keystone", "mpn": "24383", "family": "standoff"}), None).unwrap();
    assert_eq!(r.lookup_url().as_deref(), Some("https://octopart.com/search?q=Keystone+24383"));
    let b = buy_item(&r, 4, "shape_node_match", vec![]);
    assert_eq!((b.vendor.as_str(), b.lookup_url.as_deref()), (UNMATCHED_VENDOR, Some("https://octopart.com/search?q=Keystone+24383")));
    // Without a maker, or with a part number that already says what it is, the MPN alone.
    let r = CatalogRecord::parse(&json!({"name": "standoff", "mpn": "24383", "family": "standoff"}), None).unwrap();
    assert_eq!(r.lookup_url().as_deref(), Some("https://octopart.com/search?q=24383"));
    let r = CatalogRecord::parse(&json!({"name": "3M SJ5027 bumper", "manufacturer": "3M", "mpn": "SJ5027", "family": "bumper"}), None).unwrap();
    assert_eq!(r.lookup_url().as_deref(), Some("https://octopart.com/search?q=SJ5027"));
}

#[test]
fn mcmaster_and_fastener_pack_quantities_round_packs_cleanly() {
    // Unpriced McMaster fastener with `pack-quantity` (like ISO4762-M3x8 / 91290A113 once backfilled).
    let m3 = rec(json!({
        "name": "ISO 4762 M3x8 SHCS",
        "suppliers": [{"supplier": "McMaster-Carr", "number": "91290A113", "pack-quantity": 100}]
    }));
    let b8 = buy_item(&m3, 8, "catalog_scope", vec![]);
    assert_eq!((b8.pack_qty, b8.packs_to_order), (Some(100), Some(1)));
    let b101 = buy_item(&m3, 101, "catalog_scope", vec![]);
    assert_eq!((b101.pack_qty, b101.packs_to_order), (Some(100), Some(2)));

    // Underscore `pack_quantity` spelling on supplier and unpriced listing `Pkg. Qty.` both work too.
    let underscore = rec(json!({
        "name": "M2.5x6 SHCS",
        "suppliers": [{"supplier": "McMaster-Carr", "number": "91290A101", "pack_quantity": 50}]
    }));
    let b = buy_item(&underscore, 4, "catalog_scope", vec![]);
    assert_eq!((b.pack_qty, b.packs_to_order), (Some(50), Some(1)));

    let unpriced_listing = rec(json!({
        "name": "M4x10 SHCS",
        "listing": {"Pkg. Qty.": "100"},
        "suppliers": [{"supplier": "McMaster-Carr", "number": "91290A160"}]
    }));
    let b = buy_item(&unpriced_listing, 12, "catalog_scope", vec![]);
    assert_eq!((b.pack_qty, b.packs_to_order), (Some(100), Some(1)));
}

/// R5A P2-7: a retail kit stated on the record (no offer says so) orders `ceil(placed / kit)` kits,
/// keeping the placed count; single units and a one-module "kit" are unchanged.
#[test]
fn record_level_kit_size_orders_whole_kits() {
    let ddr5 = rec(json!({"name": "2×16GB DDR5 kit", "manufacturer": "G.Skill", "mpn": "F5-KIT", "memory": {"modules": 2, "module-capacity-GB": 16}}));
    assert_eq!(ddr5.pack_qty, Some(2));
    for (placed, kits) in [(1, 1), (2, 1), (3, 2)] {
        let b = buy_item(&ddr5, placed, "catalog_scope", Vec::new());
        assert_eq!((b.quantity, b.pack_qty, b.packs_to_order), (placed, Some(2), Some(kits)), "{placed} placed modules");
    }
    // `pieces-per-pack` becomes every offer's pack size, so a per-SKU price is a pack price.
    let brackets = rec(json!({"name": "bracket", "pieces-per-pack": 4, "suppliers": [{"supplier": "WCP", "number": "WCP-1", "price-usd": 10.0}]}));
    let b = buy_item(&brackets, 5, "catalog_scope", Vec::new());
    assert_eq!((b.pack_qty, b.packs_to_order, b.order_cost), (Some(4), Some(2), Some(20.0)));
    // A pack can be stated away from the price. An offer's own size is that offer's alone.
    for (record, size) in [
        (json!({"name":"bolt","suppliers":[{"supplier":"WCP","number":"ABC"}],"accessory":{"pack-quantity":12}}), None),
        (json!({"name":"kit member","mpn":"W1","kit":"assortment","listing":{"pack-quantity":20}}), None),
        (json!({"name":"spacer","mpn":"A","listing":{"mpn":"A","source":"catalog","pack-size":5}}), None),
        (json!({"name":"M3 screw","suppliers":[{"supplier":"WCP","number":"ABC"},{"supplier":"WCP","number":"XYZ"}],"listing":{"pack-quantity":12}}), None),
        (json!({"name": "M3 screw", "manufacturer": "REV Robotics", "mpn": "REV-41-1123-PK100", "dimensions": {"length-mm": 10, "package-quantity": 100}}), Some(100)),
        (json!({"name": "union", "specifications": {"Pkg. Qty.": "5"}, "suppliers": [{"supplier": "McMaster-Carr", "number": "5016K577"}]}), Some(5)),
        (
            json!({"name": "ring", "supplier-data": {"price-observation": {"package-quantity": 100}}, "suppliers": [{"supplier": "McMaster-Carr", "number": "92133A104"}]}),
            Some(100),
        ),
        (
            json!({"name": "rod", "suppliers": [{"supplier": "Thorlabs", "number": "ER8", "price-usd": 13.54}, {"supplier": "Thorlabs", "number": "ER8-P4", "pack-quantity": 4}]}),
            None,
        ),
    ] {
        let b = buy_item(&rec(record), 2, "catalog_scope", Vec::new());
        assert_eq!((b.quantity, b.pack_qty, b.packs_to_order), (2, size, size.map(|_| 1)), "{}", b.name);
    }
    for single in [json!({"name": "one DIMM", "mpn": "D1", "memory": {"modules": 1}}), json!({"name": "block", "mpn": "13446", "manufacturer": "Alphacool"})] {
        let r = rec(single);
        let b = buy_item(&r, 3, "catalog_scope", Vec::new());
        assert_eq!((r.pack_qty, b.quantity, b.pack_qty, b.packs_to_order), (None, 3, None, None));
    }
}

#[test]
fn cited_product_pages_preserve_the_difference_between_a_seller_and_a_maker() {
    let mut record = json!({
        "manufacturer":"Neutrik", "mpn":"NAUSB-W", "sources":["usb/listing"],
        "listing":{"supplier":"Mouser","mpn":"NAUSB-W","source":"usb/listing","url":"https://no.mouser.com/ProductDetail/Neutrik/NAUSB-W"}
    });
    let item = |v: &Value| buy_item(&rec(v.clone()), 2, "catalog", vec![]);
    let seller = item(&record);
    assert_eq!((seller.vendor.as_str(), seller.purchase_url.as_deref()), ("Mouser", record["listing"]["url"].as_str()));
    assert!(seller.sku.is_none() && seller.price.is_none() && seller.order_cost.is_none());
    let mut stocked = record.clone();
    stocked["suppliers"] = json!([{"supplier":"DigiKey","number":"USB-ND"}]);
    let other = item(&stocked);
    assert_eq!(other.vendor, "DigiKey");
    assert!(other.purchase_url.is_none());
    record["listing"]["mpn"] = json!("NAUSB-W-B");
    assert!(!item(&record).has_vendor);
    record["listing"]["mpn"] = json!("NAUSB-W");
    record["sources"] = json!(["usb/drawing"]);
    assert!(!item(&record).has_vendor);

    let reference = item(&json!({
        "manufacturer":"PEM", "mpn":"CLS-M3-1", "sources":["nuts"],
        "listing":{"mpn":"CLS-M3-1","source":"nuts","url":"https://catalog.pemnet.com/item/cls-m3-1"}
    }));
    assert!(!reference.has_vendor && reference.purchase_url.is_none());
    assert_eq!(reference.lookup_url.as_deref(), Some("https://catalog.pemnet.com/item/cls-m3-1"));
}

#[test]
fn a_matching_brand_beats_a_priced_substitute() {
    let r = rec(json!({"manufacturer":"Maker", "mpn":"1234", "load-ratings":{"C0-N":590}, "suppliers":[
        {"supplier":"Store", "number":"1234-other", "brand":"Other", "each-usd":1.99},
        {"supplier":"Store", "number":"1234-original", "manufacturer":"Maker"}
    ]}));
    let item = buy_item(&r, 1, "catalog_scope", vec![]);
    assert_eq!(item.sku.as_deref(), Some("1234-original"));
    assert!(item.has_vendor && item.purchase_hold.is_none() && item.alternate_suppliers.is_empty() && item.notes.is_none());
}

#[test]
fn minimum_packs_enforced_and_item_unit_pack_notes_read_naturally() {
    // Uline 3M 17021 pattern: pack of 12 strips with minimum-packs: 8.
    let r = CatalogRecord::parse(
        &json!({
            "name": "3M 17021 Command medium refill mounting strip",
            "manufacturer": "3M",
            "mpn": "17021",
            "family": "mounting-tape",
            "suppliers": [{
                "supplier": "Uline",
                "number": "S-26012",
                "pack-quantity": 12,
                "pack-price-usd": 5.05,
                "minimum-packs": 8,
                "unit": "strip"
            }]
        }),
        Some("catalog/parts/mounting-tape/17021.json"),
    )
    .unwrap();
    assert_eq!(r.category(), BuyCategory::Hardware);
    let below = buy_item(&r, 4, "catalog_scope", vec![]);
    assert_eq!((below.pack_qty, below.packs_to_order, below.order_cost), (Some(12), Some(8), Some(40.40)));
    let notes = below.notes.as_deref().unwrap_or("");
    assert!(notes.contains("minimum order 8 packs"), "{notes}");
    assert!(notes.contains("pack of 12 strips") && !notes.contains("sold per strip"), "{notes}");
    let above = buy_item(&r, 100, "catalog_scope", vec![]);
    assert_eq!((above.packs_to_order, above.order_cost), (Some(9), Some(45.45)));

    // MISUMI HFCN5 cable clamp: wiring-hardware clamp classifies as Hardware with "pack of 50 clamps".
    let clamp = CatalogRecord::parse(
        &json!({
            "name": "MISUMI HFCN5 2020 extrusion snap-in diamond cable clamp, 6 mm slot",
            "manufacturer": "MISUMI",
            "mpn": "HFCN5",
            "family": "misumi-2020-cable-clamp",
            "suppliers": [{"supplier": "MISUMI", "number": "HFCN5PACK", "pack-quantity": 50, "unit": "clamp"}]
        }),
        Some("catalog/parts/wiring-hardware/MISUMI-HFCN5.json"),
    )
    .unwrap();
    assert_eq!(clamp.category(), BuyCategory::Hardware);
    let clamp_item = buy_item(&clamp, 6, "catalog_scope", vec![]);
    assert_eq!(clamp_item.notes.as_deref(), Some("pack of 50 clamps"));

    // Kabelschlepp drag chain in wiring-hardware classifies as Motion.
    let chain = CatalogRecord::parse(
        &json!({
            "name": "Tsubaki Kabelschlepp MONO 0130.15-28 openable cable drag chain",
            "manufacturer": "Tsubaki Kabelschlepp",
            "mpn": "0130.15-28",
            "family": "kabelschlepp-mono-0130",
            "suppliers": [{"supplier": "Tsubaki Kabelschlepp", "number": "0130.15-28"}]
        }),
        Some("catalog/parts/wiring-hardware/KS-0130.15-28.json"),
    )
    .unwrap();
    assert_eq!(chain.category(), BuyCategory::Motion);

    // Quantity + container unit (no pack-quantity) preserves "sold per pair of 2".
    let pair = rec(json!({
        "name": "Drawer slide pair",
        "suppliers": [{"supplier": "McMaster-Carr", "number": "3351N12", "quantity": 2, "unit": "pair", "price-usd": 42.0}]
    }));
    let pair_item = buy_item(&pair, 2, "catalog_scope", vec![]);
    assert!(pair_item.notes.as_deref().unwrap_or("").contains("sold per pair of 2"), "{:?}", pair_item.notes);

    // Adhesive rubber bumper in the caster family classifies as Hardware (not Motion),
    // goBILDA timing belts classify as Motion (not Hardware), and motor wire harnesses stay Electronics/Wiring.
    let bumper = CatalogRecord::parse(&json!({"name": "3M SJ5027 Bumpon adhesive bumper, 16x7.93 mm", "family": "bumper"}), Some("catalog/parts/caster/SJ5027.json")).unwrap();
    assert_eq!(bumper.category(), BuyCategory::Hardware);

    let belt = CatalogRecord::parse(
        &json!({"name": "2mm Pitch GT2 Timing Belt (6mm Width, 648mm Pitch Length, 324 Tooth)", "family": "gt2"}),
        Some("catalog/parts/gobilda/3423-0006-0648.json"),
    )
    .unwrap();
    assert_eq!(belt.category(), BuyCategory::Motion);

    let wire = CatalogRecord::parse(&json!({"name": "22 AWG hookup wire, NEMA 17 4-wire motor harness", "family": "hookup-wire"}), None).unwrap();
    assert_eq!(wire.category(), BuyCategory::Electronics);
    assert_eq!(crate::types::CostCategory::for_buy_item(&buy_item(&wire, 4, "attr", vec![])), crate::types::CostCategory::Wiring);
    assert!(!crate::types::is_wiring_text("7x19 wire rope, 0.6 mm, cut 148.4 mm"));
}

#[test]
fn categories_and_canonical_urls() {
    // 1. Noctua NF-A4x20 PWM in the PC cooling family classifies as Electronics (matching NF-A8-PWM) and gets DigiKey lookup.
    let fan40 = CatalogRecord::parse(
        &json!({"name": "Noctua NF-A4x20 PWM 40 mm PWM axial fan", "manufacturer": "Noctua", "mpn": "NF-A4x20 PWM", "family": "axial-fan"}),
        Some("catalog/parts/pc-cooling/NF-A4x20-PWM.json"),
    )
    .unwrap();
    assert_eq!(fan40.category(), BuyCategory::Electronics);
    assert_eq!(fan40.lookup_url().as_deref(), Some("https://www.digikey.com/en/products/result?keywords=NF-A4x20+PWM"));

    // 2. Qualtek wire finger guards classify as Hardware (NOT Wiring or Electronics).
    let guard = CatalogRecord::parse(
        &json!({"name": "Qualtek 08132 bright nickel-chrome wire finger guard for 80 mm fans", "manufacturer": "Qualtek Electronics", "mpn": "08132", "family": "fan-guard"}),
        Some("catalog/parts/thermal/QUALTEK-08132.json"),
    )
    .unwrap();
    assert_eq!(guard.category(), BuyCategory::Hardware);
    let guard_item = buy_item(&guard, 1, "catalog_scope", vec![]);
    assert_eq!(crate::types::CostCategory::for_buy_item(&guard_item), crate::types::CostCategory::Hardware);

    // 3. Explicit AWG power feed classifies as Wiring even without the literal word "wire".
    let feed = CatalogRecord::parse(&json!({"name": "18 AWG switched DC power feed to controller bay", "cots": true}), None).unwrap();
    assert_eq!(feed.category(), BuyCategory::Electronics);
    assert_eq!(crate::types::CostCategory::for_buy_item(&buy_item(&feed, 2, "attr_buy", vec![])), crate::types::CostCategory::Wiring);

    // 4. Sensor-endpoint wire harness classifies as Electronics / Wiring (NOT BuyCategory::Sensor).
    let sensor_wire = CatalogRecord::parse(&json!({"name": "28 AWG silicone hookup wire, STEMMA QT 4-wire sensor harness", "cots": true}), None).unwrap();
    assert_eq!(sensor_wire.category(), BuyCategory::Electronics);
    assert_eq!(crate::types::CostCategory::for_buy_item(&buy_item(&sensor_wire, 4, "attr_buy", vec![])), crate::types::CostCategory::Wiring);

    // 5. Pneumatic check valve and polyurethane tubing classify as Hardware (NOT Other/Mechanical).
    let valve = CatalogRecord::parse(
        &json!({"name": "SMC AKH04-00 straight pneumatic check valve", "manufacturer": "SMC", "mpn": "AKH04-00"}),
        Some("catalog/parts/check-valve/AKH04-00.json"),
    )
    .unwrap();
    assert_eq!(valve.category(), BuyCategory::Hardware);
    let tubing = CatalogRecord::parse(&json!({"name": "4 mm OD x 2.5 mm ID blue polyurethane pneumatic supply tubing, cut 21 mm", "cots": true}), None).unwrap();
    assert_eq!(tubing.category(), BuyCategory::Hardware);

    // 6. Canonical product URLs for McMaster-Carr and numeric Adafruit SKUs + WAGO hyphenated numeric MPN lookup.
    assert_eq!(canonical_product_url("McMaster-Carr", "5108K41").as_deref(), Some("https://www.mcmaster.com/5108K41/"));
    assert_eq!(canonical_product_url("Adafruit", "4399").as_deref(), Some("https://www.adafruit.com/product/4399"));
    assert_eq!(canonical_product_url("Adafruit", "ADAFRUIT-FOO"), None);

    let wago = CatalogRecord::parse(
        &json!({"name": "WAGO 221-500 mounting carrier for 221 Series 4 mm² connectors, DIN-35 / screw mount", "manufacturer": "WAGO", "mpn": "221-500"}),
        Some("catalog/parts/power-wiring/WAGO-221-500.json"),
    )
    .unwrap();
    assert_eq!(wago.lookup_url().as_deref(), Some("https://octopart.com/search?q=WAGO+221-500"));
}

#[test]
fn supplier_level_material_is_recovered_when_top_level_material_is_omitted() {
    let collar = CatalogRecord::parse(
        &json!({
            "name": "McMaster-Carr 6063K16 Clamping Two-Piece Shaft Collar",
            "suppliers": [{
                "supplier": "McMaster-Carr",
                "number": "6063K16",
                "url": "https://www.mcmaster.com/6063K16/",
                "material": "black-oxide 1215 carbon steel"
            }]
        }),
        Some("catalog/parts/coupling/6063K16.json"),
    )
    .unwrap();
    assert_eq!(collar.material.as_deref(), Some("black-oxide 1215 carbon steel"));
}

#[test]
fn multi_vendor_selection_picks_lowest_pack_rounded_landed_cost_per_qty_and_isolates_currencies() {
    // 1. Pack-rounded landed cost across vendors changes optimal supplier between N=1 (qty 2) and N=10 (qty 20):
    //    - DigiKey: Each @ $1.80 (tier $1.50 @ 10+) -> qty 2 = $3.60, qty 20 = $30.00
    //    - Mouser:  25-pack @ $22.00                -> qty 2 = $22.00, qty 20 = $22.00
    //    - Adafruit: Each @ $2.10                   -> qty 2 = $4.20, qty 20 = $42.00
    let guard = rec(json!({
        "name": "Qualtek 08149 wire finger guard",
        "mpn": "08149",
        "suppliers": [
            {"supplier": "Adafruit", "number": "Q08149", "url": "https://www.adafruit.com/product/9999", "price": {"currency": "USD", "each": 2.10}},
            {"supplier": "Mouser", "number": "562-08149-PK25", "url": "https://www.mouser.com/p/562-08149", "pack-quantity": 25, "pack-price-usd": 22.00},
            {"supplier": "DigiKey", "number": "Q8149-ND", "url": "https://www.digikey.com/p/Q8149-ND", "price": {"currency": "USD", "tiers": [{"quantity_min": 1, "unit_price": 1.80}, {"quantity_min": 10, "unit_price": 1.50}]}}
        ]
    }));
    let b1 = buy_item(&guard, 2, "catalog_scope", vec![]);
    assert_eq!((b1.vendor.as_str(), b1.sku.as_deref(), b1.order_cost), ("DigiKey", Some("Q8149-ND"), Some(3.60)));
    assert_eq!(b1.alternate_suppliers.len(), 2);
    assert_eq!(b1.alternate_suppliers[1].vendor, "Mouser");
    assert_eq!(b1.alternate_suppliers[1].order_cost, Some(22.00));

    let b10 = buy_item(&guard, 20, "catalog_scope", vec![]);
    assert_eq!((b10.vendor.as_str(), b10.sku.as_deref(), b10.packs_to_order, b10.order_cost), ("Mouser", Some("562-08149-PK25"), Some(1), Some(22.00)));
    assert_eq!(b10.id, "mouser:562-08149-pk25");
    assert_eq!(b10.alternate_suppliers.len(), 2);
    let dk_alt = b10.alternate_suppliers.iter().find(|a| a.vendor == "DigiKey").unwrap();
    assert_eq!(dk_alt.order_cost, Some(30.00));

    // 2. Minimum-packs floor: Uline min 6 packs ($34.80) loses to FindTape 1 pack ($3.27) at both qty 2 and qty 20!
    let strip = rec(json!({
        "name": "3M 17206 Command strip",
        "suppliers": [
            {"supplier": "Uline", "number": "S-19702", "url": "https://www.uline.com/S-19702", "pack-quantity": 4, "pack-price-usd": 5.80, "minimum-packs": 6},
            {"supplier": "FindTape", "number": "17206-ES", "url": "https://www.findtape.com/p2762/", "pack-quantity": 4, "pack-price-usd": 3.27}
        ]
    }));
    let s1 = buy_item(&strip, 2, "catalog_scope", vec![]);
    assert_eq!((s1.vendor.as_str(), s1.sku.as_deref(), s1.order_cost), ("FindTape", Some("17206-ES"), Some(3.27)));
    assert_eq!(s1.alternate_suppliers[0].vendor, "Uline");
    assert_eq!(s1.alternate_suppliers[0].min_packs, Some(6));
    assert_eq!(s1.alternate_suppliers[0].order_cost, Some(34.80));

    // 3. Deterministic tie-breaking: exact same landed USD cost prefers URL+SKU over bare SKU, then record order.
    let tied = rec(json!({
        "name": "Teensy 4.1",
        "mpn": "TEENSY41",
        "suppliers": [
            {"supplier": "PJRC", "number": "TEENSY41", "price": {"currency": "USD", "each": 29.95}},
            {"supplier": "Adafruit", "number": "4622", "url": "https://www.adafruit.com/product/4622", "price": {"currency": "USD", "each": 29.95}},
            {"supplier": "SparkFun", "number": "DEV-16771", "url": "https://www.sparkfun.com/teensy-4-1.html", "price": {"currency": "USD", "each": 29.95}}
        ]
    }));
    let t = buy_item(&tied, 1, "catalog_scope", vec![]);
    assert_eq!((t.vendor.as_str(), t.sku.as_deref()), ("Adafruit", Some("4622")));
    assert_eq!(t.alternate_suppliers.iter().map(|a| a.vendor.as_str()).collect::<Vec<_>>(), vec!["PJRC", "SparkFun"]);

    // 4. Strict currency isolation: EUR 189.00 vs USD 200.00 never compares numerically; USD stays primary, EUR stays isolated backup.
    let pi5 = rec(json!({
        "name": "Raspberry Pi 5 8GB",
        "mpn": "SC1112",
        "suppliers": [
            {"supplier": "BerryBase", "number": "RPI5-8GB", "url": "https://www.berrybase.de/rpi5", "price": 189.0, "currency": "EUR"},
            {"supplier": "Adafruit", "number": "5813", "url": "https://www.adafruit.com/product/5813", "price": 200.0, "currency": "USD"},
            {"supplier": "SparkFun", "number": "DEV-23551", "url": "https://www.sparkfun.com/rpi5"}
        ]
    }));
    let p = buy_item(&pi5, 1, "catalog_scope", vec![]);
    assert_eq!((p.vendor.as_str(), p.sku.as_deref(), p.order_cost), ("Adafruit", Some("5813"), Some(200.0)));
    assert_eq!(p.alternate_suppliers[0].vendor, "BerryBase");
    assert_eq!(p.alternate_suppliers[0].price.as_ref().unwrap().currency, "EUR");
    assert_eq!(p.alternate_suppliers[0].order_cost, Some(189.0));

    // 5. Non-USD currency isolation: EUR offers compare only against EUR, never against JPY/GBP!
    let eu_only = rec(json!({
        "name": "Metric idler",
        "suppliers": [
            {"supplier": "VendorDE", "number": "DE-1", "url": "https://de.example/1", "price": {"currency": "EUR", "each": 5.00}},
            {"supplier": "VendorJP", "number": "JP-1", "url": "https://jp.example/1", "price": {"currency": "JPY", "each": 400.0}},
            {"supplier": "VendorFR", "number": "FR-1", "url": "https://fr.example/1", "price": {"currency": "EUR", "each": 4.20}}
        ]
    }));
    let e = buy_item(&eu_only, 5, "catalog_scope", vec![]);
    assert_eq!((e.vendor.as_str(), e.order_cost), ("VendorFR", Some(21.00)));

    // 6. Same-vendor material/finish variants are NEVER silently swapped for cheaper finishes!
    let screw = rec(json!({
        "name": "ISO 4762 M5x16 SHCS",
        "suppliers": [
            {"supplier": "McMaster-Carr", "number": "91290A232", "material": "alloy steel", "finish": "black oxide", "pack-quantity": 100, "price-per-pack-usd": 17.27},
            {"supplier": "McMaster-Carr", "number": "90128A244", "material": "alloy steel", "finish": "zinc plated", "pack-quantity": 100, "price-per-pack-usd": 12.00}
        ]
    }));
    let sc = buy_item(&screw, 10, "catalog_scope", vec![]);
    assert_eq!((sc.vendor.as_str(), sc.sku.as_deref(), sc.order_cost), ("McMaster-Carr", Some("91290A232"), Some(17.27)));

    // 7. Bounded tier overflow on Vendor A at qty=10 automatically falls over to Vendor B that IS priced at qty=10!
    let bounded = rec(json!({
        "name": "GT2 idler",
        "suppliers": [
            {"supplier": "Motedis", "number": "IW-1", "url": "https://motedis.example/1", "price": {"currency": "USD", "tiers": [{"quantity_min": 1, "quantity_max": 9, "unit_price": 2.50}]}},
            {"supplier": "DigiKey", "number": "DK-1", "url": "https://digikey.example/1", "price": {"currency": "USD", "each": 3.00}}
        ]
    }));
    assert_eq!(buy_item(&bounded, 2, "catalog_scope", vec![]).vendor, "Motedis");
    let b10_fallover = buy_item(&bounded, 10, "catalog_scope", vec![]);
    assert_eq!((b10_fallover.vendor.as_str(), b10_fallover.order_cost), ("DigiKey", Some(30.00)));
}

#[test]
fn bench_hardware_neutrik_ethercon_classifies_as_electronics() {
    let ne8 = CatalogRecord::parse(
        &json!({
            "name": "Neutrik NE8FDP etherCON CAT5e RJ45 feedthrough",
            "manufacturer": "Neutrik",
            "mpn": "NE8FDP",
            "family": "ethercon",
            "suppliers": [{"supplier": "Neutrik", "number": "NE8FDP", "url": "https://www.neutrik.com/en/product/ne8fdp"}]
        }),
        Some("catalog/parts/bench-hardware/NE8FDP.json"),
    )
    .unwrap();
    assert_eq!(ne8.category(), BuyCategory::Electronics);
    let item = buy_item(&ne8, 1, "catalog_scope", vec![]);
    assert_eq!(crate::types::CostCategory::for_buy_item(&item), crate::types::CostCategory::Electronics);
}

#[test]
fn cheaper_vendors_never_swap_the_stated_material_finish_or_property_class() {
    // The limestone drivetrain bolt: McMaster lists alloy-steel black-oxide 91251A355; WCP lists
    // WCP-0270 as plain "steel" with no finish. A cheaper landed cost is not a reason to change
    // what the bolt is made of, so McMaster stays the buy at every quantity.
    let bolt = rec(json!({
        "name": "ASME B18.3 #10-32 x 2-1/2 in SHCS",
        "suppliers": [
            {"supplier": "McMaster-Carr", "number": "91251A355", "url": "https://www.mcmaster.com/91251A355/", "material": "alloy steel", "finish": "black oxide", "pack-quantity": 25, "price-per-pack-usd": 19.66},
            {"supplier": "WestCoast Products", "number": "WCP-0270", "url": "https://wcproducts.com/products/wcp-0270", "material": "steel", "pack-quantity": 50, "price-per-pack-usd": 15.99}
        ]
    }));
    for qty in [1, 20, 200] {
        let b = buy_item(&bolt, qty, "catalog_scope", vec![]);
        assert_eq!((b.vendor.as_str(), b.sku.as_deref()), ("McMaster-Carr", Some("91251A355")), "qty {qty}");
    }

    // A 12.9 black-oxide screw never becomes a cheaper zinc 8.8 one from another vendor, but a
    // vendor stating the same material, finish and class competes on price (spelling aside).
    let m5 = rec(json!({
        "name": "ISO 4762 M5x16 SHCS",
        "suppliers": [
            {"supplier": "McMaster-Carr", "number": "91290A232", "url": "https://www.mcmaster.com/91290A232/", "material": "alloy steel", "finish": "black oxide", "property-class": "12.9", "pack-quantity": 100, "price-per-pack-usd": 17.27},
            {"supplier": "Bolt Depot", "number": "BD-ZN-M5", "url": "https://www.boltdepot.com/m5-zn", "material": "alloy steel", "finish": "zinc plated", "property-class": "8.8", "pack-quantity": 100, "price-per-pack-usd": 6.10},
            {"supplier": "Fastenal", "number": "F-M5-129", "url": "https://www.fastenal.com/m5-129", "material": "Alloy Steel", "finish": "Black-Oxide", "property-class": "12.9", "pack-quantity": 100, "price-per-pack-usd": 14.50}
        ]
    }));
    let b = buy_item(&m5, 10, "catalog_scope", vec![]);
    assert_eq!((b.vendor.as_str(), b.sku.as_deref(), b.order_cost), ("Fastenal", Some("F-M5-129"), Some(14.50)));
    // bom.json marks which alternates are drop-in second sources (re-scaling and backups use only those).
    let flags: Vec<(&str, bool)> = b.alternate_suppliers.iter().map(|a| (a.vendor.as_str(), a.interchangeable)).collect();
    assert_eq!(flags, vec![("McMaster-Carr", true), ("Bolt Depot", false)]);

    // O-rings: a cheaper Canyon EPDM ring is a different compound, not a second source for Buna-N.
    let oring = rec(json!({
        "name": "AS568-001 O-ring",
        "suppliers": [
            {"supplier": "McMaster-Carr", "number": "9452K111", "url": "https://www.mcmaster.com/9452K111/", "material": "Buna-N", "pack-quantity": 100, "price-per-pack-usd": 3.10},
            {"supplier": "Canyon Components", "number": "EP70BK00-OR-001", "url": "https://www.canyoncomponents.com/product/ep70bk00-or-001", "material": "EPDM", "price": {"currency": "USD", "each": 0.01}}
        ]
    }));
    assert_eq!(buy_item(&oring, 4, "catalog_scope", vec![]).sku.as_deref(), Some("9452K111"));

    // Same vendor: when the black-oxide SKU's published tiers stop short of the order, the line
    // stays black oxide and goes unpriced (a tier overflow to quote), never the zinc SKU.
    let tiered = rec(json!({
        "name": "ISO 4762 M4x10 SHCS",
        "suppliers": [
            {"supplier": "McMaster-Carr", "number": "91290A116", "url": "https://www.mcmaster.com/91290A116/", "material": "alloy steel", "finish": "black oxide", "price": {"currency": "USD", "tiers": [{"quantity_min": 1, "quantity_max": 49, "unit_price": 0.30}]}},
            {"supplier": "McMaster-Carr", "number": "90128A211", "url": "https://www.mcmaster.com/90128A211/", "material": "alloy steel", "finish": "zinc plated", "price": {"currency": "USD", "each": 0.20}}
        ]
    }));
    assert_eq!(buy_item(&tiered, 10, "catalog_scope", vec![]).sku.as_deref(), Some("91290A116"));
    let over = buy_item(&tiered, 60, "catalog_scope", vec![]);
    assert_eq!((over.sku.as_deref(), over.order_cost), (Some("91290A116"), None));
}

/// The order is for the part the design was checked with: an offer that says it is another material, or weaker, is neither the
/// pick nor an alternate at any price, and the line says why. With no other offer the line is held and says what to look for.
#[test]
fn an_offer_weaker_than_the_checked_part_is_never_ordered() {
    let buna = json!({"supplier": "McMaster-Carr", "number": "9262K111", "url": "https://www.mcmaster.com/9262K111/", "material": "Buna-N",
        "price": {"currency": "USD", "each": 0.01}});
    let cool = json!({"supplier": "McMaster-Carr", "number": "1", "url": "https://www.mcmaster.com/1/", "material": "FKM", "limits": {"temp-max-degC": 200}});
    let own = json!({"supplier": "Canyon Components", "number": "VT75BK00-1.5X1", "url": "https://www.canyoncomponents.com/product/vt75", "material": "FKM", "price": {"currency": "USD", "each": 9.0}});
    let ring = |offers: &[&Value]| rec(json!({"name": "1.5 x 1 mm O-ring", "material": "FKM", "limits": {"temp-max-degC": 225}, "suppliers": offers}));

    let both = ring(&[&buna, &cool, &own]);
    for qty in [1, 500] {
        let line = buy_item(&both, qty, "catalog_scope", vec![]);
        assert_eq!((line.sku.as_deref(), line.has_vendor, line.purchase_hold.as_deref()), (Some("VT75BK00-1.5X1"), true, None));
        assert!(line.alternate_suppliers.is_empty(), "{:?}", line.alternate_suppliers);
        let notes = line.notes.unwrap();
        assert!(notes.contains("left out: McMaster-Carr 9262K111 is Buna-N, the part checked is FKM"), "{notes}");
        assert!(notes.contains("left out: McMaster-Carr 1 states temp max 200 °C, the part checked has 225 °C"), "{notes}");
    }

    let line = buy_item(&ring(&[&buna]), 1, "catalog_scope", vec![]);
    assert_eq!(line.purchase_hold.as_deref(), Some("McMaster-Carr 9262K111 is Buna-N, the part checked is FKM. Look for one in FKM."));
    assert!(!line.has_vendor && line.purchase_url.is_none() && line.alternate_suppliers.is_empty());

    let bearing = rec(json!({
        "name": "692 bearing", "manufacturer": "EZO", "mpn": "692", "load-ratings": {"C-N": 330},
        "suppliers": [
            {"supplier": "McMaster-Carr", "number": "7487N15", "url": "https://www.mcmaster.com/7487N15/", "load-ratings": {"C-lbf": 37}},
            {"supplier": "Shop", "number": "692-NSK", "url": "https://example.com/692", "manufacturer": "NSK"}
        ]
    }));
    let hold = buy_item(&bearing, 1, "catalog_scope", vec![]).purchase_hold.unwrap();
    assert!(hold.starts_with("McMaster-Carr 7487N15 states C 37 lbf, the part checked has 330 N. Shop 692-NSK listed as NSK."), "{hold}");
    assert!(hold.ends_with("Look for EZO 692."), "{hold}");
}

/// A discontinued part is no order, wherever its record says so, and keeps the numbers that stock on hand is known by.
#[test]
fn what_no_seller_has_any_more_is_held() {
    let line = |more: Value, offers: Value| {
        let mut record = json!({"name": "servo", "manufacturer": "Power HD", "mpn": "HD-1501MG", "suppliers": offers});
        record.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let mut item = buy_item(&rec(record), 1, "catalog_scope", vec![]);
        item.hold_discontinued();
        item
    };
    let sold = |number: &str, says: Value| {
        let mut offer = json!({"supplier": "Pololu", "number": number, "url": "https://www.pololu.com/product/1057"});
        offer.as_object_mut().unwrap().extend(says.as_object().unwrap().clone());
        offer
    };
    let gone = json!({"availability": "Discontinued by Pololu"});
    let held = line(json!({}), json!([sold("1057", gone.clone())]));
    assert_eq!(
        held.purchase_hold.as_deref(),
        Some("Pololu 1057: Discontinued by Pololu. Look for another seller of Power HD HD-1501MG, or a replacement that passes this design's checks.")
    );
    assert_eq!(held.sku.as_deref(), Some("1057"));
    // Said once of the record, however many sell it, or none.
    for offers in [json!([sold("1", json!({})), sold("2", json!({}))]), json!([])] {
        let hold = line(json!({"discontinued": true}), offers).purchase_hold.unwrap();
        assert!(hold.starts_with("Power HD HD-1501MG: discontinued. Look for"), "{hold}");
    }
    let live = line(json!({}), json!([sold("1057", gone.clone()), sold("S-1", json!({"availability": "out of stock"}))]));
    assert_eq!((live.sku.as_deref(), live.purchase_hold.as_deref(), &live.ended_numbers[..]), (Some("S-1"), None, &["1057".to_owned()][..]));
    assert!(live.notes.unwrap().contains("left out: Pololu 1057: Discontinued by Pololu") && live.alternate_suppliers.is_empty());
    assert_eq!(line(json!({"lifecycle": "Discontinued"}), json!([sold("1057", json!({"availability": "in stock"}))])).purchase_hold, None);
    // A weaker offer is not what is left where the right one has ended.
    let weak = json!({"supplier": "Shop", "number": "W-1", "material": "nitrile"});
    let both = line(json!({"material": "FKM"}), json!([weak, sold("1057", gone)]));
    assert_eq!(both.sku.as_deref(), Some("1057"));
    assert!(both.purchase_hold.unwrap().contains("Discontinued by Pololu"));
}

/// What is left of a part whose own offer has ended is not another material, nor another length of it.
#[test]
fn an_ended_offer_is_not_replaced_by_another_part() {
    let sold = |number: &str, more: Value| {
        let mut offer = json!({"supplier": format!("Shop {number}"), "number": number});
        offer.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        offer
    };
    let line = |offers: Value, length: f64| {
        let r = rec(json!({"name": "pin", "manufacturer": "Acme", "mpn": "P", "default-length-mm": 24, "suppliers": offers}));
        let r = r.sized(&[SizeParam { name: "length".into(), value: length, default: Some(24.) }]).unwrap_or(r);
        let mut item = buy_item(&r, 1, "catalog_scope", vec![]);
        item.hold_discontinued();
        (item.sku.unwrap_or_default(), item.purchase_hold.is_some())
    };
    let gone = "Discontinued";
    let steel = json!([sold("S", json!({"material": "303 stainless steel", "availability": gone})), sold("A", json!({"material": "aluminum"}))]);
    assert_eq!(line(steel, 24.), ("S".into(), true));
    for (at, ended) in [(16., true), (24., false)] {
        let lengths = json!([sold("L16", json!({"length-mm": 16, "availability": gone})), sold("L24", json!({"length-mm": 24}))]);
        assert_eq!(line(lengths, at), (format!("L{at}"), ended));
    }
}

/// `ink bom --units N` for one record: the N-build line and its 1-vs-N batch comparison.
fn direct_batch(rec: &CatalogRecord, per_build: usize, units: usize) -> (BuyItem, crate::types::BatchScalingSummary) {
    let single = buy_item(rec, per_build, "catalog_scope", vec![]);
    let batch = buy_item(rec, per_build * units, "catalog_scope", vec![]);
    let mut acc = crate::types::BatchScalingAcc::new(units);
    acc.record_pair(&single, &batch, None);
    (batch, acc.finish())
}

/// `ink bom --units 1 --out b1.json` then `ink buy --bom b1.json --units N`: the 1-build line
/// written to JSON (optionally edited, e.g. into an older BOM), read back and rescaled.
fn rescaled_batch(rec: &CatalogRecord, per_build: usize, units: usize, edit: impl Fn(&mut Value)) -> (BuyItem, crate::types::BatchScalingSummary) {
    let line = buy_item(rec, per_build, "catalog_scope", vec![]);
    let report = crate::types::BomReport {
        schema_version: crate::types::BOM_SCHEMA_VERSION.into(),
        batch_units: 1,
        buy_by_vendor: vec![crate::types::VendorGroup { vendor: line.vendor.clone(), items: vec![line], ..Default::default() }],
        ..Default::default()
    };
    let mut saved = serde_json::to_value(&report).unwrap();
    edit(&mut saved);
    let saved: crate::types::BomReport = serde_json::from_value(saved).expect("a saved bom.json reads back");
    let mut scaled = crate::types::scale_bom_report(&saved, units).unwrap();
    let summary = scaled.summary.batch_scaling.take().expect("a batch comparison");
    (scaled.buy_by_vendor.remove(0).items.remove(0), summary)
}

/// What a buyer is quoted for one line, alternates compared as a set (their order is not priced).
fn quoted(item: &BuyItem) -> Value {
    let mut alternates: Vec<Value> = item.alternate_suppliers.iter().map(|a| json!([a.vendor, a.sku, a.price, a.order_cost, a.price_tiers, a.interchangeable])).collect();
    alternates.sort_by_key(|a| a.to_string());
    json!({
        "id": item.id, "vendor": item.vendor, "sku": item.sku, "quantity": item.quantity, "packs": item.packs_to_order, "moq": item.min_order_qty,
        "pack_qty": item.pack_qty, "price": item.price, "tiers": item.price_tiers, "extended": item.extended_cost, "order": item.order_cost,
        "url": item.purchase_url, "notes": item.notes, "alternates": alternates,
    })
}

/// Rescaling a saved 1-build BOM must order exactly what extracting N builds directly orders.
fn assert_rescale_parity(rec: &CatalogRecord, per_build: usize, units: usize) -> (BuyItem, crate::types::BatchScalingSummary) {
    let (direct, direct_summary) = direct_batch(rec, per_build, units);
    let (rescaled, rescaled_summary) = rescaled_batch(rec, per_build, units, |_| {});
    assert_eq!(quoted(&rescaled), quoted(&direct), "{per_build} per build x {units} builds");
    assert_eq!(serde_json::to_value(&rescaled_summary).unwrap(), serde_json::to_value(&direct_summary).unwrap(), "{per_build} per build x {units} builds");
    (direct, direct_summary)
}

#[test]
fn rescaled_bom_switches_vendor_where_a_tier_ceiling_ends_like_ink_bom_units() {
    // DigiKey prices 1-9 at $1.80; Mouser sells a 25-pack for $45. Two per build: DigiKey for one
    // build ($3.60), Mouser's pack for ten (20 pieces), never $36 of DigiKey past its ceiling.
    let guard = rec(json!({
        "name": "Qualtek 08149 guard",
        "suppliers": [
            {"supplier": "DigiKey", "number": "Q8149-ND", "url": "https://www.digikey.com/p/Q8149-ND", "price": {"currency": "USD", "tiers": [{"quantity_min": 1, "quantity_max": 9, "unit_price": 1.80}]}},
            {"supplier": "Mouser", "number": "562-08149-PK25", "url": "https://www.mouser.com/p/562-08149", "pack-quantity": 25, "price-per-pack-usd": 45.00}
        ]
    }));
    let one = buy_item(&guard, 2, "catalog_scope", vec![]);
    assert_eq!((one.vendor.as_str(), one.order_cost), ("DigiKey", Some(3.60)));
    let (ten, summary) = assert_rescale_parity(&guard, 2, 10);
    assert_eq!((ten.vendor.as_str(), ten.packs_to_order, ten.order_cost), ("Mouser", Some(1), Some(45.00)));
    let digikey = ten.alternate_suppliers.iter().find(|a| a.vendor == "DigiKey").unwrap();
    assert_eq!((digikey.order_cost, digikey.price.as_ref().and_then(|p| p.unit_price)), (None, None), "past its ceiling DigiKey has no rate: {digikey:#?}");
    assert_eq!((summary.excluded_tier_overflow_lines, summary.single_unit_cots_order_cost_usd, summary.batch_cots_order_cost_usd), (0, 3.60, 45.00), "{summary:#?}");
}

#[test]
fn rescaled_bom_takes_a_volume_price_break_like_ink_bom_units() {
    // DigiKey steps down to $1.50 from ten pieces; Mouser's 25-pack is $32. Twenty pieces cost $30
    // at DigiKey's break: rescaling the 1-build $1.80 rate would have picked Mouser's $32 instead.
    let guard = rec(json!({
        "name": "Qualtek 08149 guard",
        "suppliers": [
            {"supplier": "DigiKey", "number": "Q8149-ND", "url": "https://www.digikey.com/p/Q8149-ND", "price": {"currency": "USD", "tiers": [{"quantity_min": 1, "quantity_max": 9, "unit_price": 1.80}, {"quantity_min": 10, "unit_price": 1.50}]}},
            {"supplier": "Mouser", "number": "562-08149-PK25", "url": "https://www.mouser.com/p/562-08149", "pack-quantity": 25, "price-per-pack-usd": 32.00}
        ]
    }));
    let one = buy_item(&guard, 2, "catalog_scope", vec![]);
    assert_eq!((one.vendor.as_str(), one.order_cost), ("DigiKey", Some(3.60)));
    let (ten, summary) = assert_rescale_parity(&guard, 2, 10);
    assert_eq!((ten.vendor.as_str(), ten.order_cost, ten.price.as_ref().and_then(|p| p.unit_price)), ("DigiKey", Some(30.00), Some(1.50)));
    assert!(ten.notes.as_deref().is_some_and(|n| n.contains("quantity break 10+ at 1.5 USD each")), "{ten:#?}");
    assert_eq!((summary.price_break_savings_usd, summary.total_cots_savings_usd), (6.00, 6.00), "{summary:#?}");
}

#[test]
fn rescaled_bom_flags_a_line_whose_only_batch_price_is_another_currency() {
    // Past DigiKey's USD ceiling only a EUR offer prices 20 pieces. Both paths buy it, and the
    // batch comparison names the line instead of silently dropping it (no exchange rate is guessed).
    let guard = rec(json!({
        "name": "Qualtek 08149 guard",
        "suppliers": [
            {"supplier": "DigiKey", "number": "Q8149-ND", "url": "https://www.digikey.com/p/Q8149-ND", "price": {"currency": "USD", "tiers": [{"quantity_min": 1, "quantity_max": 9, "unit_price": 1.80}]}},
            {"supplier": "EuroDist", "number": "EU-8149", "url": "https://eurodist.example/8149", "price": {"currency": "EUR", "each": 2.00}}
        ]
    }));
    let (ten, summary) = assert_rescale_parity(&guard, 2, 10);
    assert_eq!((ten.vendor.as_str(), ten.order_cost), ("EuroDist", Some(40.00)));
    assert_eq!((summary.excluded_currency_change_names.as_slice(), summary.excluded_tier_overflow_lines), (["Qualtek 08149 guard".to_owned()].as_slice(), 0));
    assert!(summary.currency_change_warning().is_some_and(|w| w.contains("different currency at 10 units")), "{summary:#?}");
}

#[test]
fn an_older_bom_without_tier_tables_reads_and_never_extrapolates_a_tiered_price() {
    // A bom.json written before tier tables were saved still reads. A line whose notes say its
    // rate was a bounded quantity break is unpriced at other quantities rather than extrapolated.
    let strip = |v: &mut Value| {
        for item in v["buy_by_vendor"][0]["items"].as_array_mut().unwrap() {
            item.as_object_mut().unwrap().remove("price_tiers");
            for alt in item.get_mut("alternate_suppliers").and_then(Value::as_array_mut).into_iter().flatten() {
                alt.as_object_mut().unwrap().remove("price_tiers");
            }
        }
    };
    let idler = rec(json!({
        "name": "GT2 idler",
        "suppliers": [{"supplier": "Motedis", "number": "IW-1", "url": "https://motedis.example/1", "price": {"currency": "EUR", "tiers": [{"quantity_min": 1, "quantity_max": 9, "unit_price": 2.59}]}}]
    }));
    let (line, summary) = rescaled_batch(&idler, 2, 10, strip);
    assert_eq!((line.vendor.as_str(), line.quantity, line.price.as_ref(), line.order_cost), ("Motedis", 20, None, None), "{line:#?}");
    assert!(line.notes.as_deref().is_some_and(|n| n.contains("does not recompute for 10 units")), "{line:#?}");
    assert_eq!(summary.excluded_tier_overflow_lines, 0, "an unknown tier is not a known ceiling: {summary:#?}");

    // With a costed drop-in alternate, the older BOM buys from it, a price the supplier publishes.
    let guard = rec(json!({
        "name": "Qualtek 08149 guard",
        "suppliers": [
            {"supplier": "DigiKey", "number": "Q8149-ND", "url": "https://www.digikey.com/p/Q8149-ND", "price": {"currency": "USD", "tiers": [{"quantity_min": 1, "quantity_max": 9, "unit_price": 1.80}]}},
            {"supplier": "Mouser", "number": "562-08149-PK25", "url": "https://www.mouser.com/p/562-08149", "pack-quantity": 25, "price-per-pack-usd": 45.00}
        ]
    }));
    let (line, _) = rescaled_batch(&guard, 2, 10, strip);
    assert_eq!((line.vendor.as_str(), line.order_cost), ("Mouser", Some(45.00)));

    // A flat price (no quantity-break note) still rescales as before.
    let flat =
        rec(json!({"name": "Spacer", "suppliers": [{"supplier": "DigiKey", "number": "S-1", "url": "https://www.digikey.com/p/S-1", "price": {"currency": "USD", "each": 0.25}}]}));
    let (line, _) = rescaled_batch(&flat, 4, 10, strip);
    assert_eq!((line.quantity, line.order_cost), (40, Some(10.00)));
}

#[test]
fn rescale_reaches_a_tier_above_the_saved_quantity() {
    let mut part = json!({"name":"Spring","suppliers":[
        {"supplier":"Lee Spring","number":"LC063G08M","price":{"currency":"EUR","tiers":[{"quantity_min":10,"unit_price":1.25}]}}
    ]});
    let (line, _) = assert_rescale_parity(&rec(part.clone()), 1, 10);
    assert_eq!(line.order_cost, Some(12.50));
    part["suppliers"].as_array_mut().unwrap().push(json!({"supplier":"Store","number":"S-02","price":{"currency":"EUR","each":3.0}}));
    let r = rec(part);
    let single = buy_item(&r, 1, "test", vec![]);
    let alt = &single.alternate_suppliers[0];
    assert!(alt.price.is_none());
    assert_eq!(crate::types::recompute_alternate_costs(alt, 10).3, Some(12.50));
    let (line, _) = assert_rescale_parity(&r, 1, 10);
    assert_eq!(line.sku.as_deref(), Some("LC063G08M"));
}

#[test]
fn rescale_preserves_catalog_order_on_a_batch_price_tie() {
    let r = rec(json!({"name":"Guard","suppliers":[
        {"supplier":"Mouser","number":"M-01","price":{"currency":"USD","tiers":[{"quantity_min":1,"unit_price":2.0},{"quantity_min":10,"unit_price":1.0}]}},
        {"supplier":"DigiKey","number":"D-01","price-usd":1.0}
    ]}));
    assert_eq!(buy_item(&r, 1, "test", vec![]).vendor, "DigiKey");
    assert_eq!(assert_rescale_parity(&r, 1, 10).0.vendor, "Mouser");
}

#[test]
fn rescale_keeps_the_new_each_price_when_a_legacy_tier_is_unknown() {
    let r = rec(json!({"name":"Guard","suppliers":[
        {"supplier":"DigiKey","number":"D-01","price":{"currency":"USD","tiers":[{"quantity_min":1,"quantity_max":9,"unit_price":1.0}]}},
        {"supplier":"Mouser","number":"M-01","price-usd":2.0}
    ]}));
    let (line, _) = rescaled_batch(&r, 1, 10, |v| {
        v["buy_by_vendor"][0]["items"][0].as_object_mut().unwrap().remove("price_tiers");
    });
    assert_eq!((line.vendor.as_str(), line.order_cost, line.usd_order_cost()), ("Mouser", Some(20.0), Some(20.0)));
    assert!(line.alternate_suppliers[0].price.is_none());
}

#[test]
fn rescale_rejects_overflow_in_lines_and_totals() {
    use crate::types::{BomReport, VendorGroup, scale_bom_report};
    for quantities in [vec![usize::MAX], vec![usize::MAX / 2, 1]] {
        let items = quantities.into_iter().map(|quantity| BuyItem { quantity, ..Default::default() }).collect();
        let report = BomReport { buy_by_vendor: vec![VendorGroup { items, ..Default::default() }], ..Default::default() };
        assert!(scale_bom_report(&report, 2).is_err());
    }
}

#[test]
fn rescale_prices_only_the_packs_still_needed_after_bench_stock() {
    let r = rec(json!({"name":"Guard","suppliers":[
        {"supplier":"Mouser","number":"M-01","pack-quantity":10,"price-per-pack-usd":5.0}
    ]}));
    let (line, _) = rescaled_batch(&r, 6, 2, |v| {
        v["buy_by_vendor"][0]["items"][0]["on_bench"] = json!({"bench_id":"lab","bench_name":"6 M-01","match_kind":"sku"});
    });
    let net = line.to_order().unwrap();
    assert_eq!((net.quantity, net.packs_to_order, net.order_cost), (6, Some(1), Some(5.0)));

    // Gross demand exceeds the ceiling, but the six still needed have a published price.
    let tiered = rec(json!({"name":"Guard","suppliers":[
        {"supplier":"Mouser","number":"M-01","price":{"currency":"USD","tiers":[{"quantity_min":1,"quantity_max":9,"unit_price":1.0}]}}
    ]}));
    let (line, _) = rescaled_batch(&tiered, 6, 2, |v| {
        v["buy_by_vendor"][0]["items"][0]["on_bench"] = json!({"bench_id":"lab","bench_name":"6 M-01","match_kind":"sku"});
    });
    assert!(line.price.is_none());
    assert_eq!(line.to_order().unwrap().usd_order_cost(), Some(6.0));
}

#[test]
fn a_cut_number_needs_a_stated_template_or_misumis_configured_series() {
    let profile = |ordering: Value, supplier: Value| {
        rec(json!({"name": "Profile", "mpn": "P", "family": "extrusion", "section": {"mass-kg-per-m": 1.0}, "ordering": ordering, "suppliers": [supplier]}))
    };
    let range = json!({"min": 10, "max": 1000, "increment": 1});
    // A record states its own grammar for any supplier.
    let stated = profile(json!({"cut-length-mm": range, "part-number": "ACME-{length-mm}-AL"}), json!({"supplier": "Acme", "number": "ACME"}));
    assert_eq!(stated.profile_piece(250.0).unwrap().offers[0].sku.as_deref(), Some("ACME-250-AL"));
    // A template that cannot say the length, an unconfigured row, or another seller's series: no number, a quote as before.
    for (ordering, supplier) in [
        (json!({"cut-length-mm": range, "part-number": "ACME-AL"}), json!({"supplier": "Acme", "number": "ACME"})),
        (json!({"cut-length-mm": range}), json!({"supplier": "MISUMI", "number": "HFS5-2020"})),
        (json!({"cut-length-mm": {"min": 10, "max": 1000}}), json!({"supplier": "MISUMI", "number": "HFS5-2020", "configuration": "Cut length selected when ordering"})),
        (json!({"cut-length-mm": range}), json!({"supplier": "80/20", "number": "1030", "configuration": "Clear anodized, cut length selected when ordering"})),
    ] {
        let cut = profile(ordering.clone(), supplier).profile_piece(250.0).unwrap();
        assert_eq!(cut.cut_part_number, None, "{ordering}");
        assert!(cut.offers[0].sku.is_none() && cut.offers[0].quote_only && cut.mpn.is_none(), "{ordering}");
    }
}

fn cable(lengths: &[Value], record_length: Option<f64>, assembly: bool) -> CatalogRecord {
    let suppliers: Vec<Value> = lengths.to_vec();
    let mut v = json!({"name": "GH 4-pin jumper", "manufacturer": "Acme", "mpn": "GH4", "family": "cable", "suppliers": suppliers});
    if assembly {
        v["ordering"] = json!({"cable-assembly": true});
    }
    if let Some(l) = record_length {
        v["length-mm"] = json!(l);
    }
    CatalogRecord::parse(&v, Some("catalog/parts/cable/GH4.json")).unwrap()
}

/// A cable sold finished, ends fitted, is a part bought whole: the shortest listed length that
/// covers the run, one piece per run, never a reel to cut.
#[test]
fn a_cable_assembly_buys_the_shortest_length_that_covers_its_run() {
    let offer = |sku: &str, mm: f64, each: f64| json!({"supplier": "DigiKey", "number": sku, "length-mm": mm, "each-usd": each, "price-observed": "2026-12-01"});
    let family = cable(&[offer("GH4-50", 50.0, 1.10), offer("GH4-150", 150.0, 1.40), offer("GH4-300", 300.0, 1.90)], None, true);
    assert_eq!((family.stock_length_mm, family.cable_assembly), (None, true));
    for (run, sku) in [(12.0, "GH4-50"), (137.2, "GH4-150"), (150.0, "GH4-150"), (150.0000001, "GH4-150"), (151.0, "GH4-300"), (300.0, "GH4-300")] {
        let piece = family.cable_piece(Some(run), false, |_| false).unwrap();
        let line = buy_item(&piece, 2, "attr_sku", Vec::new());
        assert_eq!(line.sku.as_deref(), Some(sku), "{run}");
        assert!(piece.purchase_hold.is_none() && piece.name.as_deref().unwrap().ends_with(" mm]"), "{run}");
    }
    let line = buy_item(&family.cable_piece(Some(137.2), false, |_| false).unwrap(), 2, "attr_sku", Vec::new());
    assert_eq!((line.quantity, line.order_cost, line.name.as_str()), (2, Some(2.80), "GH 4-pin jumper [length 150 mm]"));
    for (run, hold) in [
        (
            Some(300.5),
            "routed run 300.5 mm is longer than every listed cable assembly (50, 150, 300 mm). A terminated cable is never spliced: choose a longer one or shorten the route",
        ),
        (None, "cable assembly sold in 50, 150, 300 mm: state its routed run (attr cut-length-mm) to choose a length"),
    ] {
        let held = family.cable_piece(run, false, |_| false).unwrap();
        assert_eq!(held.purchase_hold.as_deref(), Some(hold));
        let line = buy_item(&held, 1, "attr_sku", Vec::new());
        assert_eq!((line.vendor.as_str(), line.sku.as_deref(), line.order_cost), (UNMATCHED_VENDOR, None, None));
    }

    // One length stated on the record: every offer is that length, and an unmeasured run buys it as recorded.
    let single = cable(&[json!({"supplier": "DigiKey", "number": "GH4-200", "pack-quantity": 10, "price-per-pack-usd": 12.5, "price-observed": "2026-12-01"})], Some(200.0), true);
    assert_eq!(single.offers[0].length_mm, Some(200.0));
    assert_eq!(single.cable_piece(None, false, |_| false), None);
    // Routed but unmeasured, it is held however few lengths it is sold in: a route exists that it may not reach.
    let unmeasured =
        "routed run not measured: a fixed-length cable bought blind may not reach it. State the run, e.g. (attr cut-length-mm (nth (cut-lengths CABLE) 0)), to choose a length";
    for record in [&single, &family] {
        let held = record.cable_piece(None, true, |_| false).unwrap();
        assert_eq!((held.purchase_hold.as_deref(), held.name.as_deref().unwrap().ends_with(" [routed run not measured]")), (Some(unmeasured), true));
        assert!(record.cable_piece(Some(180.0), true, |_| false).unwrap().purchase_hold.is_none());
    }
    let line = buy_item(&single.cable_piece(Some(180.0), false, |_| false).unwrap(), 3, "attr_sku", Vec::new());
    assert_eq!((line.name.as_str(), line.packs_to_order, line.order_cost), ("GH 4-pin jumper", Some(1), Some(12.5)));
    assert!(single.cable_piece(Some(200.5), false, |_| false).unwrap().purchase_hold.is_some());
    // No length stated at all: nothing shows it reaches.
    let lengthless = cable(&[json!({"supplier": "DigiKey", "number": "GH4"})], None, true);
    assert_eq!(
        lengthless.cable_piece(Some(80.0), false, |_| false).unwrap().purchase_hold.as_deref(),
        Some("cable assembly states no length: cannot show it covers the 80 mm routed run")
    );

    // The same record without the statement stays reel stock, cut to length as before.
    let reel = cable(&[json!({"supplier": "DigiKey", "number": "GH4-200", "length-mm": 200})], None, false);
    assert_eq!((reel.stock_length_mm, reel.cable_assembly), (Some(200.0), false));
}

/// A stated length tolerance must be covered too: the shortest length that reaches even when it
/// arrives short is bought, and a run none is sure to reach is held. A route drawn longer than it
/// needs to be reaches where the router says it does.
#[test]
fn a_cable_assembly_steps_up_or_holds_when_its_length_tolerance_leaves_the_run_short() {
    let offer = |sku: &str, mm: f64, tolerance: Value| json!({"supplier": "DigiKey", "number": sku, "length-mm": mm, "length-tolerance-mm": tolerance});
    let bought = |record: &CatalogRecord, run: f64, needs: f64| {
        let piece = record.cable_piece(Some(run), false, |short| short >= needs).unwrap();
        piece.purchase_hold.map_or_else(|| Ok(piece.offers.iter().map(|o| o.sku.clone().unwrap()).collect::<Vec<_>>().join(" ")), Err)
    };
    let family = cable(&[offer("A-100", 100.0, json!(4)), offer("A-150", 150.0, json!([-2, 6])), offer("A-200", 200.0, json!([0, 5]))], None, true);
    for (run, sku) in [(96.0, "A-100"), (96.1, "A-150"), (148.0, "A-150"), (149.0, "A-200"), (200.0, "A-200")] {
        assert_eq!(bought(&family, run, run).as_deref(), Ok(sku), "{run}");
    }
    // Drawn at 100 mm between ports that need 96, or 97.
    assert_eq!((bought(&family, 100.0, 96.0).as_deref(), bought(&family, 100.0, 97.0).as_deref()), (Ok("A-100"), Ok("A-150")));
    assert!(bought(&family, 200.5, 0.0).unwrap_err().contains("longer than every listed cable assembly"));
    // No length is sure to reach: a deviation wholly below the nominal never does.
    for (tolerance, short) in [(json!([-5, -2]), 95), (json!(4), 96)] {
        assert_eq!(
            bought(&cable(&[offer("SHORT", 100.0, tolerance)], None, true), 99.0, 99.0).unwrap_err(),
            format!("routed run 99 mm: by its length tolerance the 100 mm cable assembly can arrive {short} mm long, short of the run. Choose a longer one or shorten the route")
        );
    }
    // Two sellers of one length: only the one that holds it closely enough is offered.
    let sellers = cable(&[offer("LOOSE", 100.0, json!(5)), offer("CLOSE", 100.0, json!(1)), offer("LONG", 200.0, json!(5))], None, true);
    for (run, skus) in [(90.0, "LOOSE CLOSE"), (98.0, "CLOSE"), (99.5, "LONG")] {
        assert_eq!(bought(&sellers, run, run).as_deref(), Ok(skus), "{run}");
    }

    // The record can say it once, beside whichever length it states: top level, `cable` or `lead`.
    for at in ["", "cable", "lead"] {
        let mut v = json!({"name": "Jumper", "mpn": "J", "ordering": {"cable-assembly": true}, "suppliers": [{"supplier": "DigiKey", "number": "J-200"}], "length-mm": 200});
        let stated = if at.is_empty() { &mut v } else { &mut v[at] };
        stated["length-tolerance-mm"] = json!(5);
        let single = rec(v);
        assert_eq!((bought(&single, 195.0, 195.0).as_deref(), bought(&single, 195.5, 195.5).is_err()), (Ok("J-200"), true), "{at}");
    }
    // Only a number is a tolerance: text, money and a backwards pair are not.
    for bad in [json!(-4), json!("4"), json!("$1"), json!("5 mm"), json!([5, -5]), json!([-5]), json!(["-5", "5"]), Value::Null] {
        assert_eq!(cable(&[offer("A", 100.0, bad.clone())], None, true).offers[0].length_minus_mm, None, "{bad}");
    }
}

/// A cable assembly drawn at a length no SKU is listed for is held. The next longer one is never
/// bought to cut down, as a pin or a shaft would be.
#[test]
fn a_cable_assembly_drawn_at_an_unlisted_length_is_held_never_cut() {
    let offer = |sku: &str, mm: f64| json!({"supplier": "DigiKey", "number": sku, "length-mm": mm, "each-usd": 1.4, "price-observed": "2026-12-01"});
    let family = cable(&[offer("GH4-50", 50.0), offer("GH4-150", 150.0), offer("GH4-300", 300.0)], None, true);
    for drawn in [120.0, 400.0] {
        let held = family.sized(&[length(drawn, Some(150.0))]).expect("held");
        let hold = format!(
            "cable assembly drawn {drawn} mm long: no listed SKU of that length (sold in 50, 150, 300 mm). A terminated cable is never cut to length: draw a listed length"
        );
        assert_eq!((held.purchase_hold.as_deref(), held.shop_prep.as_deref(), held.cable_assembly), (Some(hold.as_str()), None, true));
        assert_eq!(held.name.as_deref(), Some(format!("GH 4-pin jumper [drawn {drawn} mm]").as_str()));
        // A run stated on it neither orders a length nor replaces the reason.
        for run in [None, Some(100.0), Some(500.0)] {
            assert_eq!((held.cable_piece(run, false, |_| false), held.cable_piece(run, true, |_| false)), (None, None), "{run:?}");
        }
        let line = buy_item(&held, 1, "catalog_scope", Vec::new());
        assert_eq!((line.vendor.as_str(), line.sku.as_deref(), line.order_cost, line.shop_prep.as_deref()), (UNMATCHED_VENDOR, None, None, None));
        assert_eq!((line.purchase_hold.as_deref(), line.notes.as_deref()), (Some(hold.as_str()), Some(hold.as_str())));
    }
    // A listed length is still ordered by its own number.
    let listed = family.sized(&[length(300.0, Some(150.0))]).expect("resized");
    assert_eq!((listed.best_offer().and_then(|o| o.sku.as_deref()), listed.purchase_hold.as_deref()), (Some("GH4-300"), None));
}

/// Re-pricing a bench remainder pinned to its vendor fell back to that vendor's
/// first unnumbered offer, whatever it was made of. Here that is zinc-plated steel at $0.50 for a
/// line bought as stainless at $2.00: the order would have arrived as a different part.
#[test]
fn a_pinned_reprice_never_swaps_the_material_it_was_bought_in() {
    let screw = rec(json!({
        "name": "M4 x 12 socket head cap screw", "family": "shcs",
        "suppliers": [
            {"supplier": "WCP", "number": "WCP-0412", "url": "https://example.com/wcp-0412", "material": "18-8 stainless steel", "price-usd": 3.0},
            {"supplier": "McMaster-Carr", "material": "zinc-plated steel", "price-usd": 0.5},
            {"supplier": "McMaster-Carr", "material": "18-8 stainless steel", "price-usd": 2.0}
        ]
    }));
    let stainless = screw.offers[0].spec.clone();
    assert_ne!(screw.offers[1].spec, stainless, "the zinc offer is another part");
    let line = buy_item(&screw, 10, "test", vec![]);
    assert_eq!((line.vendor.as_str(), line.sku.as_deref()), ("McMaster-Carr", None));
    assert_eq!(line.price.as_ref().and_then(|p| p.unit_price), Some(2.0));
    let remainder = buy_item_for_vendor_sku(&screw, &line.vendor, line.sku.as_deref(), 4, "test", vec![]);
    assert_eq!(screw.offers[remainder.offer_index].spec, stainless);
    assert_eq!((remainder.vendor.as_str(), remainder.sku.as_deref()), ("McMaster-Carr", None));
    assert_eq!(remainder.price.as_ref().and_then(|p| p.unit_price), Some(2.0));
    assert_eq!(remainder.order_cost, Some(8.0));
    // A vendor with no offer in the line's material falls back to the best offer in it, never another.
    let only_zinc = buy_item_for_vendor_sku(&screw, "Grainger", None, 4, "test", vec![]);
    assert_eq!(screw.offers[only_zinc.offer_index].spec, stainless);
}

#[test]
fn a_rate_per_length_is_read_only_when_every_clause_is_understood() {
    let offer = |note: &str| {
        let r = rec(json!({"name": "Belt", "family": "open-timing-belt", "stock-length-mm": 90000, "suppliers": [{"supplier": "Shop", "number": "B6", "price-note": note}]}));
        assert!(r.offers[0].price.is_none(), "a rate alone never prices a line: {note}");
        r.offers[0].length_price.clone().map(|p| (p.step_mm, p.price.unit_price.unwrap(), p.price.currency))
    };
    for (note, step, each, currency) in [
        ("USD 0.49 per 100 mm on 2026-12-22; sold in 100 mm steps and supplied as one piece", 100.0, 0.49, "USD"),
        ("USD 4.90 per m; sold in 100 mm steps", 100.0, 0.49, "USD"),
        ("EUR 3.20 per meter", 1000.0, 3.2, "EUR"),
        ("$0.62 per foot", 304.8, 0.62, "USD"),
        ("USD 1.10 per 2 ft; sold in 1 ft increments", 304.8, 0.55, "USD"),
        ("USD 1,234.50 per 100 m; sold in 100 m steps", 100_000.0, 1234.5, "USD"),
        ("USD 0.49 per 100 mm; sold in 100 mm steps and sold in 0.1 m increments", 100.0, 0.49, "USD"),
    ] {
        assert_eq!(offer(note), Some((step, each, currency.to_owned())), "{note}");
    }
    for note in [
        "0.49 per 100 mm",
        "USD 0.49 per 100",
        "USD 0.49 per piece",
        "USD 0.49 per kg",
        "USD 0.49 per 0 mm",
        "USD per 100 mm",
        "USD 0.40-0.49 per 100 mm",
        "USD 0.49 per 100 mm on request",
        "USD 0.49 per 100 mm; sold in 100 steps",
        "USD 0.49 per 100 mm; minimum 500 mm",
        // A comma may be a decimal one: €0.49 was read as €49, and 0,1 m as 1 m.
        "EUR 0,49 per 100 mm",
        "EUR 0.49 per 0,1 m",
        "EUR 4.90 per m; sold in 0,1 m steps",
        "EUR 1,234 per 100 m",
        "EUR 0.49 per 1,000 mm",
        "EUR 1.234,50 per 100 m",
        // Two steps, one of them wrong.
        "EUR 0.49 per 100 mm; sold in 100 mm steps and sold in 1000 mm steps",
        "EUR 0.49 per 100 mm; sold in 1000 mm steps and sold in 100 mm steps",
        "EUR 0.49 per 100 mm; sold in 100 mm steps; sold in 1 m increments",
        "Sold by the foot.",
        "Listing requires quote; no dependable numeric price.",
    ] {
        assert_eq!(offer(note), None, "{note}");
    }
}

#[test]
fn a_rate_per_length_without_a_cut_or_beside_a_stated_price_costs_nothing_new() {
    let belt = |extra: Value| {
        let mut supplier = json!({"supplier": "Shop", "number": "B6", "price-note": "USD 0.49 per 100 mm"});
        supplier.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        rec(json!({"name": "Belt", "family": "open-timing-belt", "stock-length-mm": 90000, "suppliers": [supplier]}))
    };
    let item = buy_item(&belt(json!({})), 1, "test", vec![]);
    assert!(item.price.is_none() && item.order_cost.is_none());
    assert_eq!(item.notes.as_deref(), Some("priced at USD 0.49 per 100 mm: cost needs the cut length, (attr cut-length-mm N) on the body"));
    let roll = belt(json!({"price-usd": 310}));
    assert!(roll.sold_by_step().is_none());
    assert_eq!(buy_item(&roll, 1, "test", vec![]).order_cost, Some(310.0));
}

#[test]
fn a_comma_groups_thousands_or_the_amount_is_not_a_price() {
    let price = |stated: &str| {
        let r = rec(json!({"name": "Bracket", "mpn": "B1", "suppliers": [{"supplier": "Shop", "number": "B1", "price": stated}]}));
        r.offers[0].price.as_ref().and_then(|p| p.unit_price)
    };
    assert_eq!(["$1,234.50", "USD 1,234", "USD 12,345,678", "EUR 0.49"].map(price), [Some(1234.5), Some(1234.0), Some(12_345_678.0), Some(0.49)]);
    for no in ["EUR 0,49", "EUR 12,50", "EUR 0,490", "EUR 1.234,50", "EUR 12,34,567", "EUR ,49"] {
        assert_eq!(price(no), None, "{no}");
    }
}

#[test]
fn any_stated_excess_over_a_step_takes_another() {
    for (mm, steps) in [(99.999, 1), (100.0, 1), (100.0001, 2), (100.0009, 2), (100.001, 2), (100.0011, 2), (91_440.0, 915)] {
        assert_eq!(length_steps(&[mm], 100.0), steps, "{mm}");
    }
    // Binary dust is no excess: 3 * 100.1 is 300.29999999999995 or a hair over, never a fourth step.
    assert_eq!((length_steps(&[100.1 * 3.0], 100.1), length_steps(&[0.1 + 0.2], 0.1)), (3, 3));
}

#[test]
fn only_an_envelope_with_no_room_to_bend_gives_round_stock_its_length() {
    let tube = rec(json!({"name": "PTFE tube", "family": "tube", "geometry": {"od": 4, "id": 2, "length": 100}, "material": "PTFE"}));
    assert!(tube.bends());
    for (envelope, length) in [([4.0, 80.0, 4.0], Some(80.0)), ([4.0, 4.0, 4.4], Some(4.4)), ([1.5, 4.0, 4.0], Some(1.5)), ([4.0, 60.0, 80.0], None), ([4.0, 5.0, 80.0], None)] {
        assert_eq!(tube.straight_length_mm(envelope), length, "{envelope:?}");
    }
    let belt = rec(json!({"name": "Belt", "family": "open-timing-belt", "geometry": {"width": 6, "belt-height": 1.38}, "stock-length-mm": 90000, "mpn": "B"}));
    assert!(belt.bends() && belt.straight_length_mm([1.38, 6.0, 300.0]).is_none());
    let carbon = rec(json!({"name": "Tube", "family": "wcp-carbon-fiber-round-tubing", "geometry": {"length": 914.4}, "material": "Carbon Fiber"}));
    assert!(!carbon.bends(), "stiff tubing is measured end to end");
}

#[test]
fn bench_credits_only_drop_in_codes_after_a_vendor_switch() {
    // Synthetic equivalent supplier. The real WCP-0270 lists only steel,
    // so the real catalog must not treat it as a black-oxide substitute.
    let record = CatalogRecord::parse(
        &serde_json::json!({
            "name":"Socket head cap screw", "mpn":"BOLT-1234",
            "suppliers":[
                {"supplier":"McMaster-Carr","number":"91251A355","material":"alloy steel","finish":"black oxide","grade":"12.9","price-usd":2.0},
                {"supplier":"WCP","number":"TEST-0270","material":"alloy steel","finish":"black oxide","grade":"12.9","price-usd":1.0},
                {"supplier":"Store","number":"ZINC-123","material":"alloy steel","finish":"zinc","grade":"12.9","price-usd":0.5}
            ]
        }),
        None,
    )
    .unwrap();
    let mut item = buy_item(&record, 20, "test", vec![]);
    assert_eq!(item.sku.as_deref(), Some("TEST-0270"));
    item.catalog_path = Some("fastener/BOLT-M4x12.ink".into());
    let mut shop = ShopProfile::new("lab");
    shop.body = "# On hand\n- 20x 91251A355 #10-32 x 2-1/2 in socket head cap screw".into();
    let mut stock = Stock::new(&shop);
    allocate(&mut stock, &mut item, &record);
    assert_eq!(item.stocked_qty(), 20);
    assert!(stock.warnings().is_empty());
    allocate(&mut stock, &mut item, &record);
    assert_eq!(item.stocked_qty(), 0);
    shop.body = "- 20x ZINC-123 BOLT-1234 socket head cap screw".into();
    assert!(Stock::new(&shop).find(&item).is_none());
    shop.body = "- 1x BOLT-M4x12".into();
    assert_eq!(Stock::new(&shop).find(&item).unwrap().match_kind, "catalog");
    shop.body = "- 5x TEST-0270\n- 3x BOLT-1234\n- 2x 91251A355".into();
    allocate(&mut Stock::new(&shop), &mut item, &record);
    assert_eq!(item.to_order().unwrap().quantity, 10);
}

#[test]
fn bench_variants_keep_their_exact_sku_in_either_order() {
    for (base, variant, base_price, variant_price) in [("TW-01-15", "TW-01-15-HKA", 56.64, 78.40), ("CP32", "CP32/M", 22.11, 22.11)] {
        for (lines, missing, cost) in
            [(vec![variant, base], None, 0.), (vec![base, variant], None, 0.), (vec![variant], Some(base), base_price), (vec![base], Some(variant), variant_price)]
        {
            let mut shop = ShopProfile::new("lab");
            shop.body = "## On-Hand Stock & Hardware\n".to_owned() + &lines.iter().map(|sku| format!("- 1 {sku}\n")).collect::<String>();
            for order in [[base, variant], [variant, base]] {
                let mut stock = Stock::new(&shop);
                let items = order
                    .into_iter()
                    .map(|sku| {
                        let price = if sku == base { base_price } else { variant_price };
                        let rec = CatalogRecord::parse(
                            &serde_json::json!({
                                "name": sku, "mpn": sku, "suppliers": [{"supplier":"Store", "number":sku, "price-usd":price}]
                            }),
                            None,
                        )
                        .unwrap();
                        let mut item = buy_item(&rec, 1, "test", vec![]);
                        allocate(&mut stock, &mut item, &rec);
                        assert_eq!(item.to_order().and_then(|net| net.sku.as_deref()), missing.filter(|&m| m == sku), "{lines:?} / {sku}");
                        if Some(sku) != missing {
                            let hit = item.on_bench.as_ref().unwrap();
                            assert_eq!(hit.match_kind, "sku");
                            assert_eq!(hit.bench_name, format!("1 {sku}"));
                        }
                        item
                    })
                    .collect();
                let mut report = BomReport { buy_by_vendor: crate::extract::vendor_groups(items), ..Default::default() };
                stock.finish(&mut report);
                assert_eq!(report.bench.unwrap().need_to_order_cost_usd, Some(cost));
            }
        }
    }
}

#[test]
fn partial_subtotals_distinguish_free_and_unknown() {
    let mut shop = ShopProfile::new("lab");
    shop.body = "1 unrelated".into();
    let rec = CatalogRecord::parse(&serde_json::json!({"mpn":"TEST","suppliers":[{"supplier":"Store","price":{"currency":"USD","each":2}}]}), None).unwrap();
    let line = buy_item(&rec, 3, "test", vec![]);
    let mut report = BomReport { buy_by_vendor: crate::extract::vendor_groups(vec![line.clone(), line]), ..Default::default() };
    report.buy_by_vendor[0].items[0].order_cost = None;
    Stock::new(&shop).finish(&mut report);
    let summary = report.bench.clone().unwrap();
    assert_eq!((summary.need_to_order_cost_usd, summary.known_order_subtotal_usd, summary.unpriced_lines), (None, Some(6.), 1));
    // A held line is needed still, at a cost that is not settled.
    let mut held = report.clone();
    (held.buy_by_vendor[0].items[0].order_cost, held.buy_by_vendor[0].items[0].purchase_hold) = (Some(6.), Some("check".into()));
    Stock::new(&shop).finish(&mut held);
    let summary = held.bench.unwrap();
    assert_eq!((summary.need_to_order_lines, summary.need_to_order_cost_usd, summary.known_order_subtotal_usd), (2, None, Some(6.)));
    for item in &mut report.buy_by_vendor[0].items {
        item.order_cost = Some(0.);
    }
    report.bench = None;
    Stock::new(&shop).finish(&mut report);
    assert_eq!(report.bench.unwrap().need_to_order_cost_usd, Some(0.));
}
