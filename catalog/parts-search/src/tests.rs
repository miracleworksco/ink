use serde_json::json;

fn part(rel: &str, record: serde_json::Value) -> super::Part {
    let (fam, name) = rel.split_once('/').unwrap();
    super::Part::of_record(rel, name.trim_end_matches(".ink").rsplit('/').next().unwrap(), fam, Some(record), Default::default())
}

fn member(rel: &str, template: &str, record: serde_json::Value) -> super::Part {
    let (fam, name) = rel.split_once('/').unwrap();
    super::Part::of_family_record(rel, name.trim_end_matches(".ink").rsplit('/').next().unwrap(), fam, Some(record), Default::default(), Some(template))
}

fn matches(rel: &str, record: serde_json::Value, q: &str) -> Option<usize> {
    let c = super::Catalog::new(vec![part(rel, record)]);
    let terms = super::terms(&[q.to_string()]).unwrap();
    let scores: Vec<_> = terms
        .iter()
        .map(|t| {
            let fit = matches!(t.kind, super::Kind::Word(_)).then(|| super::word_hit(&t.said));
            super::scores(&c.words, 1, t, fit.as_ref())
        })
        .collect();
    let h = super::score(&c.parts[0], &terms, &scores, false);
    (h.count == terms.iter().filter(|t| t.counted()).count()).then_some(h.ambiguous.len())
}

#[test]
fn exported_estimates_fill_missing_fields_from_member_notes_then_family_notes() {
    let record = json!({"family":"F", "geometry-table":"T", "estimated":{"depth":"member"}});
    let notes = json!({"F":{"estimated":{"width":"family","height":"family"}}, "T":{"estimated":{"height":"table","depth":"table"}}});
    let p = super::Part::of_record("f/x.ink", "x", "f", Some(record), notes.as_object().unwrap().clone());
    let exported = super::Part::of_export(&p.export(Default::default())).unwrap();
    assert_eq!(exported.summary()["estimated"], json!({"width":"family","height":"table","depth":"member"}));
    assert_eq!(exported.summary()["notes"], json!({"F":{"estimated":{"height":"family"}}, "T":{"estimated":{"depth":"table"}}}));
}

#[test]
fn a_hyphenated_letter_belongs_with_its_word() {
    let c = super::Catalog::new(vec![
        part("safety/red.ink", json!({"name":"Red mushroom", "tags":["E-stop"]})),
        part("safety/AB6E-3BV01PTY.ink", json!({"name":"Yellow stop button"})),
        part("din/WAGO-249-116.ink", json!({"name":"End stop"})),
        part("seal/a.ink", json!({"name":"O ring"})),
        part("seal/b.ink", json!({"name":"Outer retaining ring"})),
        part("shaft/a.ink", json!({"name":"Universal joint"})),
        part("shaft/b.ink", json!({"name":"Small U-joint"})),
        part("electronics/IRF520.ink", json!({"name":"N type single channel MOSFET driver"})),
    ]);
    for query in ["e-stop", "E-stops", "\"E-stop\""] {
        let found = ask(&c, query, None);
        assert_eq!(found["matches"], 3, "{query}");
        assert_eq!(found["parts"][0]["import"], "parts/safety/red.ink");
    }
    let joints = ask(&c, "u-joint", None);
    assert_eq!(joints["matches"], 2);
    assert_eq!(joints["parts"][0]["import"], "parts/shaft/b.ink");
    assert_eq!(joints["parts"][1]["import"], "parts/shaft/a.ink");
    assert_eq!(ask(&c, "n-channel mosfet", None)["parts"][0]["import"], "parts/electronics/IRF520.ink");
    assert_eq!(ask(&c, "AB6E-3BV01PTY", None)["parts"][0]["import"], "parts/safety/AB6E-3BV01PTY.ink");
    assert_eq!(ask(&c, "o-ring", None)["parts"][0]["import"], "parts/seal/a.ink");
    assert_eq!(ask(&c, "ring", None)["matches"], 2);
}

#[test]
fn a_component_in_prose_and_an_unrelated_dimension_do_not_identify_a_part() {
    let radio = || {
        part(
            "frc-motor/WCP-2212.ink",
            json!({
                "name": "FRC Robot Radio V2", "material": "moulded polymer, metal and light pipes",
                "geometry": {"network-cavity-depth": 3}
            }),
        )
    };
    let board = || {
        part(
            "electronics/B.ink",
            json!({
                "name": "Indicator board", "description": "The enclosure has a 3 mm LED light pipe.",
                "material": {"base": "aluminum", "caveats": "A 3 mm light pipe is optional."}
            }),
        )
    };
    let c = super::Catalog::new(vec![radio(), board()]);
    let strict = |c, q: &str| super::answer(c, &super::Query { words: &words(q), strict: true, ..Default::default() }, &|_| Some(Default::default())).unwrap();
    for q in ["light pipe", "light pipe 3mm", "3mm LED", "indicator light pipe", "indicator 3mm"] {
        assert_eq!(strict(&c, q)["parts"], json!([]), "{q}");
    }
    let fallback = ask(&c, "light pipe 3mm", None);
    assert_eq!(fallback["exact_matches"], 0);
    assert_eq!(fallback["parts"][0]["missed"], json!(["light", "pipe"]));
    for q in ["WCP-2212", "FRC rad", "radio metal", "radio network-cavity-depth=3", "aluminum board"] {
        assert_eq!(strict(&c, q)["exact_matches"], 1, "{q}");
    }
    let pipe = part("optics/L.ink", json!({"name": "Light pipe", "geometry": {"diameter": 3}}));
    let c = super::Catalog::new(vec![radio(), board(), pipe]);
    for q in ["light pipe 3mm", "light pip diameter=3"] {
        let out = ask(&c, q, None);
        assert_eq!(out["exact_matches"], 1);
        assert_eq!(out["parts"][0]["import"], "parts/optics/L.ink");
    }
}

#[test]
fn a_slash_in_a_record_is_one_word() {
    let lens = json!({"name": "Edmund 59-780 35 mm f/2 M12 lens, 2/3 inch sensor"});
    let score = |q: &str| matches("lens/EO-59-780.ink", lens.clone(), q);
    assert_eq!(score("3 inch"), None);
    assert_eq!(score("2 inch"), None);
    assert_eq!(score("3"), None);
    assert_eq!(score("2/3 lens"), Some(0));
    let scc = json!({"name": "charge controller, 20 A, 12/24 V"});
    assert_eq!(matches("solar/scc.ink", scc.clone(), "24V"), None);
    assert_eq!(matches("solar/scc.ink", scc, "12/24"), Some(0));
    let stated = json!({"name": "charge controller, 20 A, 12/24 V", "ratings": {"system-V": [12, 24]}});
    assert_eq!(matches("solar/scc.ink", stated, "24V"), Some(0));
}

#[test]
fn a_slash_in_a_query_is_one_word() {
    let damper = json!({"name": "ACE MC10M shock absorber, M8×1 thread, 1.25 Nm per cycle", "mpn": "MC10M",
        "geometry": {"size": "MC10M", "length": 28.5, "travel": 0, "heel-height": 0}});
    assert_eq!(matches("fixture/ACE-MC-MC10M.ink", damper, "1/10 shock"), None);
    let car = json!({"name": "1/10 scale touring car shock"});
    assert_eq!(matches("rc/shock.ink", car.clone(), "1/10 shock"), Some(0));
    assert_eq!(matches("rc/shock.ink", car, "1/1 shock"), None);
    assert!(super::word_hit("1/10")("1/100").is_none());
    assert_eq!(super::missing(["1/16", "shock"].into_iter(), &super::terms(&["1/10 shock".to_string()]).unwrap()).as_deref(), Some("no part has '1/10'"));
}

#[test]
fn fields_differing_in_case_are_two_facts() {
    let record = json!({"name": "FR3ZZ", "catalog-data": {"d": 4.762, "D": 12.7}, "geometry": {"H": 30, "h": 8.5}});
    let score = |q: &str| matches("bearing/FR3ZZ.ink", record.clone(), q);
    assert_eq!(score("catalog-data.d=4.762"), Some(0));
    assert_eq!(score("catalog-data.d=12.7"), None);
    assert_eq!(score("catalog-data.D=12.7"), Some(0));
    assert_eq!(score("h=30"), None);
    assert_eq!(score("H=30"), Some(0));
    assert_eq!(score("CATALOG-DATA.D=12.7"), Some(1));
    assert_eq!(score("Catalog-Data.r=1"), None);
}

#[test]
fn a_record_number_is_in_its_key_unit() {
    use super::{UNITS, Unit, unit_of};
    let of = |u: &str| Unit::Of(UNITS.iter().position(|x| x.0 == u).unwrap());
    assert_eq!(unit_of("ratings.output-V"), of("V"));
    assert_eq!(unit_of("dimensions-inch.ring-height-reference"), of("inch"));
    assert_eq!(unit_of("mechanical.rotation-range-deg"), of("deg"));
    assert_eq!(unit_of("mechanical.stall-torque-kg-mm"), Unit::Unread);
    assert_eq!(unit_of("mechanical.speed-mm-s"), Unit::Unread);
    assert_eq!(unit_of("mass-kg-per-m"), Unit::Unread);
    assert_eq!(unit_of("catalog-data.C"), Unit::Plain);
    assert_eq!(unit_of("geometry.length"), Unit::Plain);
}

#[test]
fn a_quantity_matches_numbers_of_its_dimension() {
    let psu = json!({"name": "IRM-20-5 power supply, 5 V 4 A, 52.4×27.2×24 mm", "ratings": {"output-V": 5}, "geometry": {"length": 52.4}});
    let score = |q: &str| matches("psu/IRM-20-5.ink", psu.clone(), q);
    assert_eq!(score("24V power supply"), None);
    assert_eq!(score("24"), Some(0));
    assert_eq!(score("24 mm"), Some(0));
    assert_eq!(score("5V"), Some(0));
    assert_eq!(score("4a"), Some(0));
    assert_eq!(score("27.2mm"), Some(0));
    assert_eq!(score("52.4 V"), None);
    let collar = json!({"name": "7552K6 hex shaft collar, 5/8\" nominal shaft", "geometry": {"bore": 15.875, "width": 8}});
    let score = |q: &str| matches("coupling/7552K6.ink", collar.clone(), q);
    assert_eq!(score("collar 5 8"), None);
    assert_eq!(score("collar 5/8"), Some(0));
    assert_eq!(score("collar 5/8in"), Some(0));
    assert_eq!(score("collar 15.875mm"), Some(0));
    assert_eq!(score("collar 0.625 inch"), Some(0));
    let scc = json!({"name": "Victron BlueSolar PWM solar charge controller, 20 A, 12/24 V", "ratings": {"output-V": 3, "system-V": [12, 24]},
        "ordering": {"cut-length-mm": {"min": 50, "max": 4000}}});
    let score = |q: &str| matches("solar/BlueSolar-PWM-20.ink", scc.clone(), q);
    assert_eq!(score("24V charge controller"), Some(0));
    assert_eq!(score("12 V"), Some(0));
    assert_eq!(score("0.5V"), None);
    assert_eq!(score("3"), Some(0));
    assert_eq!(score("608"), None);
    assert_eq!(score("608mm"), Some(0));
    let score = |rel: &str, record: serde_json::Value| {
        let c = super::Catalog::new(vec![part(rel, record)]);
        let terms = super::terms(&["625".to_string()]).unwrap();
        super::score(&c.parts[0], &terms, &[super::scores(&c.words, 1, &terms[0], None)], false).score
    };
    assert_eq!(
        score("bearing/625.ink", json!({"name": "625 deep-groove ball bearing"})),
        score("bearing/RB50050UU.ink", json!({"name": "RB50050UU crossed roller bearing, 500×625×50 mm", "geometry": {"D": 625}}))
    );
}

#[test]
fn words_inside_words_and_number_words() {
    use super::{Fit, word_hit};
    assert!(matches!(word_hit("phone")("iphone"), Some(Fit::Inside)));
    assert!(word_hit("pin")("spindle").is_none());
    assert!(matches!(word_hit("pin")("pinion"), Some(Fit::Start)));
    assert!(matches!(word_hit("bearings")("bearing"), Some(Fit::Whole)));
    assert!(word_hit("10")("100").is_none());
    assert!(word_hit("sch40")("sch40s").is_none());
    assert!(word_hit("usb3")("usb3.1").is_some());
    assert!(word_hit("usb2")("usb2.0").is_some());
    let mount = json!({"name": "GoPro-style 3-prong finger mount"});
    assert_eq!(matches("mount/GOPRO-3-PRONG.ink", mount.clone(), "gopro mount three-prong"), Some(0));
    assert_eq!(matches("mount/GOPRO-3-PRONG.ink", mount, "gopro two-prong"), None);
}

fn words(q: &str) -> Vec<String> {
    q.split(' ').filter(|w| !w.is_empty()).map(String::from).collect()
}

#[test]
fn a_command_word_said_first_is_no_search_word() {
    use super::{lists, searched};
    assert!(searched(&words("list")).is_empty() && lists(&words("list")) && lists(&[]));
    assert_eq!(searched(&words("search 608 bearing")), words("608 bearing"));
    assert_eq!(searched(&["search  608 bearing".to_string()]), words("608 bearing"), "a query given as one text is its words");
    assert_eq!(searched(&words("info parts/bearing/608.ink")), words("parts/bearing/608.ink"));
    assert_eq!(searched(&words("search")), words("search"), "said alone, it is the word");
    assert_eq!(searched(&words("info")), words("info"));
    assert_eq!(searched(&words("list bearings")), words("list bearings"));
    assert!(!lists(&words("608")) && !lists(&words("search 608")));
}

fn widgets() -> super::Catalog {
    let mut held = part("widget/HELD.ink", json!({"name": "held widget"}));
    held.held = true;
    super::Catalog::new(vec![
        part("bearing/608.ink", json!({"name": "608 deep-groove ball bearing", "geometry": {"bore": 8}})),
        part("widget/W5.ink", json!({"name": "zorblat widget 5"})),
        member("widget/W10.ink", "widget/widget.ink", json!({"name": "zorblat widget 10", "family": "zorblat"})),
        member("widget/608.ink", "widget/widget.ink", json!({"name": "zorblat widget 608", "family": "zorblat"})),
        held,
    ])
}

fn ask(c: &super::Catalog, q: &str, family: Option<&str>) -> serde_json::Map<String, serde_json::Value> {
    let words = words(q);
    super::answer(c, &super::Query { words: &words, family, ..Default::default() }, &|_| Some(Default::default())).unwrap()
}

#[test]
fn a_spelling_suggestion_must_exist_on_a_visible_part() {
    let c = widgets();
    assert!(!ask(&c, "hedd", None)["hint"].as_str().unwrap().contains("'held'"));
    assert!(ask(&c, "held", None)["hint"].as_str().unwrap().contains("no part has 'held'"));
    assert!(ask(&c, "widgte", None)["hint"].as_str().unwrap().contains("'widget'"));
}

#[test]
fn shaft_sizes_outrank_screw_and_slider_dimensions() {
    let c = super::Catalog::new(vec![
        part("coupling/S6.ink", json!({"name":"12 mm bore shaft collar, M6 x 6 set screw", "geometry":{"bore":12,"screw-length":6}})),
        part("coupling/true.ink", json!({"name":"Shaft collar", "geometry":{"bore":6}})),
        part(
            "coupling/oldham.ink",
            json!({"name":"Oldham shaft coupling", "geometry":{
            "slider-bore":5, "width":16, "height":16, "length":26, "offset":1, "gap":0.4, "bore-a":5, "bore-b":8}}),
        ),
        part("coupling/MSC.ink", json!({"name":"Shaft collar", "geometry":{"bore-a":14,"bore-b":14}})),
        part("coupling/GN.ink", json!({"name":"Rigid coupling", "geometry":{"bore":14}})),
        part("coupling/A.ink", json!({"name":"Coupling", "geometry":{"bore-a":6,"bore-b":3}})),
        part("coupling/B.ink", json!({"name":"Coupling", "geometry":{"bore-a":6,"bore-b":6}})),
    ]);
    for q in ["shaft collar 6", "shaft collar 6mm", "shaft collar 0.6cm"] {
        let rows = ask(&c, q, None);
        assert_eq!(rows["parts"][0]["fields"]["geometry.bore"], 6);
    }
    let screw = ask(&c, "shaft collar screw-length=6", None);
    assert_eq!(screw["parts"][0]["import"], "parts/coupling/S6.ink");
    assert_eq!(ask(&c, "coupling 14 14", None)["parts"][0]["import"], "parts/coupling/GN.ink");
    for q in ["coupling bore-b=6 6", "coupling 6 bore-b=6"] {
        assert_eq!(ask(&c, q, None)["parts"][0]["import"], "parts/coupling/B.ink");
    }
    let pair = ask(&c, "coupling 5 8", None);
    assert_eq!(pair["parts"][0]["fields"]["geometry.bore-a"], 5);
    assert_eq!(pair["parts"][0]["fields"]["geometry.bore-b"], 8);
    for q in ["coupling 6 6", "coupling 6mm 6mm"] {
        let pair = ask(&c, q, None);
        assert_eq!(pair["parts"][0]["fields"]["geometry.bore-a"], 6);
        assert_eq!(pair["parts"][0]["fields"]["geometry.bore-b"], 6);
    }
}

#[test]
fn fit_numbers_include_the_hole_as_well_as_the_part() {
    let insert = part(
        "insert/RX.ink",
        json!({
            "geometry": {"length":5.7, "outer-d":4.6, "pilot-d":3.9, "knurl-teeth":24, "thread-d":3, "pitch":0.5},
            "installation": {"hole-diameter":4, "blind-hole-depth-min":6.7, "offsets":[1,2,3]},
            "sources": ["drawing"]
        }),
    );
    let screw = part("fastener/screw.ink", json!({"dimensions":{"d":5, "dk":{"min":9.43,"max":11.2}, "k":{"max":3.1}}}));
    let c = super::Catalog::new(vec![insert, screw]);
    let brief = ask(&c, "RX", None);
    assert_eq!(brief["parts"][0]["fields"].as_object().unwrap().len(), 6);
    let full = ask(&c, "info parts/insert/RX.ink parts/fastener/screw.ink", None);
    let row = &full["parts"][0];
    assert_eq!(row["sources"], json!(["drawing"]));
    assert_eq!(row["fields"]["geometry.pilot-d"], 3.9);
    assert_eq!(row["fields"]["installation.hole-diameter"], 4.0);
    assert_eq!(row["fields"]["installation.blind-hole-depth-min"], 6.7);
    assert!(row["fields"].get("installation.offsets").is_none());
    assert_eq!(full["parts"][1]["fields"]["dimensions.k.max"], 3.1);
    assert_eq!(full["parts"][1]["fields"]["dimensions.dk"], json!({"lower":9.43,"upper":11.2}));
}

#[test]
fn fit_numbers_omit_default_sizes_and_keep_installation_limits_together() {
    // A gear20 computes its own tip when outer-diameter is zero.
    let gear = part(
        "gear/g.ink",
        json!({
            "geometry": {"teeth":18, "dp":20, "pressure-angle":14.5, "shift":0, "backlash":0.1, "bore-af":12.7, "outer-diameter":0},
            "mounting": {"board-seating-z":0}
        }),
    );
    let stud = part(
        "insert/stud.ink",
        json!({
            "geometry": {"length":6, "pitch":0.5, "head":4, "thread":3, "pilot":2, "shoulder":1},
            "installation": {"sheet-hole-diameter":3, "sheet-thickness-min":1.53, "edge-distance-min":3.8, "attached-part-hole-diameter-max":3.7,
                             "sheet-hardness-max-HRB":55, "sheet-hardness-max-HB":83, "sheet-hole-diameter-max":3.08}
        }),
    );
    let full = ask(&super::Catalog::new(vec![gear, stud]), "info parts/gear/g.ink parts/insert/stud.ink", None);
    let fields = &full["parts"][0]["fields"];
    assert!(fields.get("geometry.outer-diameter").is_none(), "{fields}");
    assert_eq!(fields["geometry.shift"], 0);
    assert_eq!(fields["mounting.board-seating-z"], 0.0);
    let fields = &full["parts"][1]["fields"];
    assert_eq!(fields["installation.sheet-hole-diameter"], 3.0);
    assert_eq!(fields["installation.sheet-hole-diameter-max"], 3.08);
    assert!(fields.as_object().unwrap().len() <= 12);
}

#[test]
fn a_listing_counts_the_parts_indexed_standalone_and_generated() {
    let c = widgets();
    let all = ask(&c, "", None);
    assert_eq!(all, ask(&c, "list", None), "list is the families");
    let families: u64 = all["families"].as_object().unwrap().values().map(|n| n.as_u64().unwrap()).sum();
    assert_eq!((all["parts_indexed"].clone(), families), (json!(4), 4), "every part a search finds, the held one not: {all:?}");
    assert_eq!((&all["parts_standalone"], &all["parts_virtual"], &all["families_count"]), (&json!(2), &json!(2), &json!(2)));
    assert!(all["note"].as_str().is_some_and(|n| n.contains("families.json") && n.contains("(import")), "{all:?}");
    let fam = ask(&c, "", Some("widget"));
    assert_eq!(fam, ask(&c, "list", Some("widget")));
    assert_eq!(
        [&fam["parts_indexed"], &fam["family"], &fam["family_parts"], &fam["standalone_parts"], &fam["virtual_parts"], &fam["import"]],
        [&json!(4), &json!("widget"), &json!(3), &json!(1), &json!(2), &json!("parts/widget/NAME.ink")]
    );
    assert!(fam["note"].as_str().is_some_and(|n| n.starts_with("2 of these") && n.contains("parts/widget/NAME.ink")), "{fam:?}");
    let bearings = ask(&c, "", Some("bearing"));
    assert!(bearings["virtual_parts"] == 0 && bearings.get("note").is_none(), "no note where no member is generated: {bearings:?}");
    let found = ask(&c, "zorblat", None);
    assert!(found["parts_indexed"] == 4 && found["matches"] == 3, "a search says the parts indexed too: {found:?}");
}

#[test]
fn a_generated_member_says_so_in_a_match_and_in_full() {
    let c = widgets();
    let found = ask(&c, "search zorblat 608", None);
    let parts = found["parts"].as_array().unwrap();
    assert_eq!(parts[0]["import"], "parts/widget/608.ink", "search is no word: {found:?}");
    assert!(parts[0]["virtual"] == true && parts[0]["family_template"] == "parts/widget/widget.ink", "{found:?}");
    let own = ask(&c, "608 bearing", None);
    assert!(own["parts"][0]["import"] == "parts/bearing/608.ink" && own["parts"][0].get("virtual").is_none(), "a file of its own is no member: {own:?}");
    let full = ask(&c, "info parts/widget/608.ink parts/bearing/608.ink", None);
    let (m, f) = (&full["parts"][0], &full["parts"][1]);
    assert!(
        m["virtual"] == true && m["family_template"] == "parts/widget/widget.ink" && m["families_index"] == "parts/widget/families.json" && m["record"] == "parts/widget/608.json",
        "a member in full: its family file and families.json, and the record path it imports by: {m:?}"
    );
    assert!(f["import"] == "parts/bearing/608.ink" && f.get("virtual").is_none() && f.get("family_template").is_none() && f.get("families_index").is_none(), "{f:?}");
}

#[test]
fn an_export_keeps_a_member_generated_and_reads_a_line_without() {
    let c = widgets();
    let line = |rel: &str| c.parts.iter().find(|p| p.rel == rel).unwrap().export(Default::default());
    let (m, own) = (line("widget/608.ink"), line("bearing/608.ink"));
    let again = |p: &super::Part| serde_json::from_str::<serde_json::Value>(&p.export(Default::default())).unwrap();
    let parsed = |l: &str| serde_json::from_str::<serde_json::Value>(l).unwrap();
    let read = super::Part::of_export(&m).unwrap();
    assert_eq!((read.family_template(), again(&read)), (Some("parts/widget/widget.ink"), parsed(&m)), "a member's line reads back the same");
    assert_eq!(read.export(Default::default()), m, "and in the same order, key for key");
    let o: serde_json::Value = serde_json::from_str(&m).unwrap();
    assert!(o["virtual"] == true && o["family_template"] == "parts/widget/widget.ink", "{o}");
    assert!(!own.contains("virtual") && !own.contains("family_template"), "a part of its own says neither: {own}");
    let read = super::Part::of_export(&own).unwrap();
    assert_eq!((read.family_template(), again(&read)), (None, parsed(&own)), "a line without them, as a format-4 export before them wrote it");
}

#[test]
fn pipe_size_and_schedule_are_complete_designations() {
    let c = super::Catalog::new(vec![
        part("stock/NPS1_2-STD.ink", json!({"name": "NPS 1/2 STD / SCH40 pipe"})),
        part("stock/NPS1-STD.ink", json!({"name": "NPS 1 STD / SCH40 pipe", "geometry": {"length": 50.8}})),
        part("stock/NPS1-1_2-STD.ink", json!({"name": "NPS 1-1/2 STD / SCH40 pipe"})),
        part("stock/NPS2-STD.ink", json!({"name": "NPS 2 STD / SCH40 pipe", "geometry": {"d": 60.3}})),
        part("stock/NPS16-XS.ink", json!({"name": "NPS 16 XS / SCH40 pipe"})),
        part("stock/NPS16-SCH40S.ink", json!({"name": "NPS 16 SCH40S pipe", "aliases": [{"designation": "NPS 16 Schedule 40S"}]})),
        part("stock/NPS3_8-SCH80.ink", json!({"name": "NPS 3/8 SCH80 pipe", "geometry": {"dn": 10}})),
        part("stock/NPS10-SCH80.ink", json!({"name": "NPS 10 SCH80 pipe", "geometry": {"t": 15.09}})),
        part("plumbing/PVC40.ink", json!({"name": "Schedule 40 PVC pipe, 2 in (60.33 mm OD)"})),
        part("pump/valve.ink", json!({"name": "Water valve, 1/2 in NPS, 1–30 L/min"})),
        part("stock/NPS2-1_2-STD.ink", json!({"name": "NPS 2-1/2 STD / SCH40 pipe"})),
    ]);
    let strict = |q: &str| super::answer(&c, &super::Query { words: &words(q), strict: true, ..Default::default() }, &|_| Some(Default::default())).unwrap();
    for (q, file) in [
        ("NPS 1/2 SCH40", "stock/NPS1_2-STD"),
        ("NPS1 schedule 40", "stock/NPS1-STD"),
        ("NPS 1-1/2 SCH 40", "stock/NPS1-1_2-STD"),
        ("NPS1-1/2 pipe", "stock/NPS1-1_2-STD"),
        ("NPS 1 1/2", "stock/NPS1-1_2-STD"),
        ("NPS 2 sch40", "stock/NPS2-STD"),
        ("NPS 10 sch80", "stock/NPS10-SCH80"),
        ("NPS 16 Schedule 40", "stock/NPS16-XS"),
        ("NPS16 sch 40s", "stock/NPS16-SCH40S"),
        ("2 inch Schedule 40 PVC pipe", "plumbing/PVC40"),
        ("NPS 2 SCH40 60.3 mm", "stock/NPS2-STD"),
        ("NPS 1 SCH40 2 inch", "stock/NPS1-STD"),
        ("NPS 1/2 valve", "pump/valve"),
        ("NPS 2\" SCH40", "stock/NPS2-STD"),
        ("NPS-2, SCH 40", "stock/NPS2-STD"),
        ("(NPS 2 inch); Schedule 40", "stock/NPS2-STD"),
        ("NPS 1/2\" SCH40", "stock/NPS1_2-STD"),
        ("NPS1/2in SCH40", "stock/NPS1_2-STD"),
        ("1 1/2 inch schedule 40 pipe", "stock/NPS1-1_2-STD"),
        ("schedule 40 pipe 2 1/2 inch", "stock/NPS2-1_2-STD"),
        ("pipe 1-1/2\" SCH40", "stock/NPS1-1_2-STD"),
    ] {
        let out = strict(q);
        assert_eq!(out["exact_matches"], 1, "{q}: {out:?}");
        assert_eq!(out["parts"][0]["import"], format!("parts/{file}.ink"), "{q}");
    }
    for q in ["2 inch schedule 40 pipe", "sch40 2-inch pipe", "pipe sch40 2in"] {
        let out = strict(q);
        assert_eq!(out["exact_matches"], 2, "{q}");
        assert!(out["parts"].as_array().unwrap().iter().any(|p| p["import"] == "parts/stock/NPS2-STD.ink"));
    }
    assert_eq!(strict("2 inch pipe")["exact_matches"], 2);
    for q in ["NPS 2 sch 40S", "NPS 3/8 schedule 10", "NPS 10 SCH80S", "NPS 10 SCH80 t=12.7", "NPS 2 elbow", "NPS 2 2 inch"] {
        assert_eq!(strict(q)["parts"], json!([]), "{q}");
    }
}

#[test]
fn pipe_sizes_survive_punctuation_in_fitting_titles() {
    let cap = "Generic butt-weld cap, NPS 1 1/4, schedule XXS";
    let c = super::Catalog::new(vec![
        part("pipe-fitting/cap.ink", json!({"name": cap})),
        part("pipe-fitting/tee.ink", json!({"name": "Generic straight tee, NPS 1 1/2, schedule XS"})),
        part("pipe-fitting/small.ink", json!({"name": "Generic reducer, NPS 1 x 1/2, schedule XS"})),
        part("pipe-fitting/large.ink", json!({"name": "Generic reducer, NPS 20 x 16, schedule 40", "geometry": {"offset": 50.8}})),
    ]);
    let strict = |q: &str| super::answer(&c, &super::Query { words: &words(q), strict: true, ..Default::default() }, &|_| Some(Default::default())).unwrap();
    assert_eq!(strict(cap)["parts"][0]["import"], "parts/pipe-fitting/cap.ink");
    for q in ["NPS 1 1/2, schedule XS", "NPS 1-1/2in; schedule XS"] {
        let out = strict(q);
        assert_eq!(out["exact_matches"], 1, "{q}");
        assert_eq!(out["parts"][0]["import"], "parts/pipe-fitting/tee.ink");
    }
    for q in ["NPS 2\" SCH40", "NPS 2, SCH40", "schedule 40 pipe 2 inch"] {
        assert_eq!(strict(q)["parts"], json!([]), "{q}");
    }
}

#[test]
fn metric_screw_designations_keep_diameter_and_length_together() {
    let c = super::Catalog::new(vec![
        part("fastener/ISO4762-M6x10.ink", json!({"name": "ISO 4762 M6×10 screw"})),
        part("fastener/ISO4762-M6x100.ink", json!({"name": "ISO 4762 M6×100 screw", "dimensions": {"dk": 10, "d": 6}})),
        part("fastener/ISO4762-M64x80.ink", json!({"name": "ISO 4762 M64×80 screw"})),
        part("fastener/ISO4762-M2.5x10.ink", json!({"name": "ISO 4762 M2.5×10 screw"})),
    ]);
    let strict = |q: &str| {
        let words = words(q);
        super::answer(&c, &super::Query { words: &words, strict: true, ..Default::default() }, &|_| Some(Default::default())).unwrap()
    };
    for q in ["ISO4762-M6x10", "M6×10", "m6X10mm screw", "ISO4762-M6 × 10", "M6 x 10"] {
        let out = strict(q);
        assert_eq!(out["exact_matches"], 1, "{q}: {out:?}");
        assert_eq!(out["parts"][0]["import"], "parts/fastener/ISO4762-M6x10.ink");
    }
    assert_eq!(ask(&c, "M6 screw", None)["exact_matches"], 2);
    assert_eq!(ask(&c, "M2 screw", None)["exact_matches"], 0);
    for q in ["ISO4762-M6x80", "M6 × 80", "M6x6", "M2×10"] {
        let out = ask(&c, q, None);
        assert_eq!(out["exact_matches"], 0, "{q}: {out:?}");
        assert_eq!(out["partial"], true);
        assert_eq!(strict(q)["parts"], json!([]), "{q}");
    }
}

#[test]
fn a_metric_prefix_can_end_at_a_length_or_a_model_suffix() {
    let fine = json!({"name": "ISO 4762 M10×1.25×30 socket head cap screw"});
    assert_eq!(matches("fastener/ISO4762-M10x1.25x30.ink", fine.clone(), "ISO4762-M10x1.25"), Some(0));
    assert_eq!(matches("fastener/ISO4762-M10x1.25x30.ink", fine, "ISO4762-M10x1.2"), None);
    for separator in ["x", "×"] {
        let handle = json!({"name": format!("Handle with M8 {separator} 1.25 mm Threaded 63 mm Long Stud")});
        assert_eq!(matches("hardware/2832N61.ink", handle, "2832N61 M8x1.25"), Some(0));
    }
    let switch = json!({"name": "NKK M2022SS1W01 DPDT solder-lug panel toggle"});
    assert_eq!(matches("bench-hardware/M2022SS1W01.ink", switch, "NKK M2022"), Some(0));
}

#[test]
fn imperial_thread_query_matches_imperial_not_metric() {
    let c = super::Catalog::new(vec![
        part("fastener/ISO4762-M10x40.ink", json!({"name": "ISO 4762 M10×40 socket head cap screw", "family": "socket-cap", "geometry": {"thread-length": 32}})),
        part("fastener-imperial/B18.3-SHCS-No10-32x0.5in.ink", json!({"name": "ASME B18.3 #10-32×1/2 in socket head cap screw, 12.7 mm long", "family": "socket-cap"})),
        part("gobilda/1610-3240-0010.ink", json!({"name": "goBILDA 1610-3240-0010 socket head screw"})),
    ]);
    for q in ["10-32 socket head screw", "#10-32 socket head screw", "No10-32 socket head screw"] {
        let out = ask(&c, q, None);
        let parts = out["parts"].as_array().unwrap();
        assert_eq!(parts.len(), 1, "{q}: {out:?}");
        assert_eq!(parts[0]["import"], "parts/fastener-imperial/B18.3-SHCS-No10-32x0.5in.ink", "{q}: {out:?}");
    }
}

#[test]
fn a_named_reference_beats_a_similar_generic_option() {
    let c = super::Catalog::new(vec![
        part("coupling/MCO20-6-7.ink", json!({"name":"MCO20-6-7 coupling", "product":"generic"})),
        part("coupling/MCO20-6-6.ink", json!({"name":"MCO20-6-6 coupling", "product":"reference"})),
    ]);
    assert_eq!(ask(&c, "MCO20-6-6", None)["parts"][0]["import"], "parts/coupling/MCO20-6-6.ink");
    assert_eq!(ask(&c, "coupling", None)["parts"][0]["import"], "parts/coupling/MCO20-6-7.ink");
}

#[test]
fn ordered_sizes_do_not_match_swapped_bores_or_unrelated_dimensions() {
    let c = super::Catalog::new(vec![
        part("coupling/MCO20-6-12.ink", json!({"name":"Coupling","geometry":{"bore-a":6,"bore-b":12,"screw":3}})),
        part("motor/NEMA17.ink", json!({"name":"NEMA17 motor", "geometry":{"length":48}})),
        part("gear/SWG1.5-R2.ink", json!({"name":"SWG1.5-R2"})),
        part("coupling/MCOG20-6-10.ink", json!({"name":"MCOG20-6-10"})),
    ]);
    for q in ["SWG1-R2", "SWG1–R2", "MCO20−12−6", "MCO-20-10-6", "MCO20-12-6", "MCO20-3-12", "MCO20-6-6", "MCO-20-12-6", "MCO20-12-6mm"] {
        assert_eq!(ask(&c, q, None)["exact_matches"], 0, "{q}");
    }
    for q in ["SWG1.5-R2", "MCO20-6-12", "coupling 12 6", "NEMA17-48"] {
        assert_eq!(ask(&c, q, None)["exact_matches"], 1, "{q}");
    }
}

#[test]
fn a_printed_order_number_survives_a_different_filename_layout() {
    let c = super::Catalog::new(vec![
        part("actuator/PA14-12-150-24IN.ink", json!({"mpn":"PA-14-24-150"})),
        part("aerospace/CR3213-4-04.ink", json!({"suppliers":[{"supplier":"Shop","number":"CR3213-4-4","url":"https://example.org"}]})),
        part("bushing/GFM-1618-060.ink", json!({"mpn":"GFM-1618-060","aliases":[{"manufacturer":"igus","mpn":"GFM-1618-06"}]})),
    ]);
    for (q, path) in [("PA-14-24-150", "actuator/PA14-12-150-24IN"), ("CR3213-4-4", "aerospace/CR3213-4-04"), ("GFM-1618-06", "bushing/GFM-1618-060")] {
        assert_eq!(ask(&c, q, None)["parts"][0]["import"], format!("parts/{path}.ink"));
    }
}

#[test]
fn a_printed_number_can_end_in_a_unit_symbol() {
    let mut bearing = part("bearing/SKF-16064-MA.ink", json!({"mpn":"16064 MA", "manufacturer":"SKF"}));
    let supply = || part("power/supply.ink", json!({"name":"Power supply, 16064 mA"}));
    let c = super::Catalog::new(vec![supply(), part("bearing/SKF-16064-MA.ink", json!({"mpn":"16064 MA", "manufacturer":"SKF"}))]);
    assert_eq!(ask(&c, "16064 MA", None)["parts"][0]["import"], "parts/bearing/SKF-16064-MA.ink");
    for q in ["SKF 16064 MA", "skf 16064 ma", "SKF bearing 16064 MA", "SKF 16064 MA bearing"] {
        assert_eq!(ask(&c, q, None)["parts"][0]["import"], "parts/bearing/SKF-16064-MA.ink");
    }
    assert_eq!(ask(&c, "16064 mA", None)["parts"][0]["import"], "parts/power/supply.ink");
    bearing.held = true;
    let c = super::Catalog::new(vec![supply(), bearing]);
    assert_eq!(ask(&c, "16064 MA", None)["parts"][0]["import"], "parts/power/supply.ink");
}

#[test]
fn an_exact_distributor_code_outranks_shuffled_dimensions() {
    let codes = ["W0020-FP-005-0005-S4", "W0020-FP-005-0020-S4"];
    let make = |id: &str| part(&format!("shim/MBA-{id}.ink"), json!({"name": format!("MBA {id} shim"), "vendor-designation": id}));
    let rows = codes.map(make).into_iter().map(|p| super::Part::of_export(&p.export(Default::default())).unwrap()).collect::<Vec<_>>();
    let c = super::Catalog::unpack(super::Catalog::new(rows).pack().unwrap()).unwrap();
    for q in [codes[1], "w0020-fp-005-0020-s4", "W0020-FP-005-0020-S4 shim"] {
        let out = ask(&c, q, None);
        let first = &out["parts"][0];
        assert_eq!(first["import"], "parts/shim/MBA-W0020-FP-005-0020-S4.ink");
        assert!(first.get("mpn").is_none() && first.get("suppliers").is_none());
    }
    let c = super::Catalog::new(vec![make(codes[1]), part("shim/W0020-FP-005-0020-S4.ink", json!({}))]);
    assert_eq!(ask(&c, codes[1], None)["parts"][0]["import"], "parts/shim/W0020-FP-005-0020-S4.ink");
}

#[test]
fn partial_fallbacks_report_zero_exact_matches_and_strict_omits_them() {
    let c = super::Catalog::new(vec![
        part("pulley/HTD3M-6W.ink", json!({"name": "HTD 3M timing belt", "geometry": {"pitch": 3, "width": 6}})),
        part("pulley/GT2-20T.ink", json!({"name": "GT2 2 mm timing pulley", "geometry": {"pitch": 2, "belt-width": 6}})),
    ]);
    let words: Vec<String> = ["belt", "pitch=2", "width=6"].into_iter().map(String::from).collect();
    let fallback = super::answer(&c, &super::Query { words: &words, family: Some("pulley"), ..Default::default() }, &|_| Some(Default::default())).unwrap();
    assert_eq!(fallback["exact_matches"], json!(0), "{fallback:?}");
    assert_eq!(fallback["partial"], json!(true), "{fallback:?}");
    assert!(fallback["matches"].as_u64().unwrap() > 0, "{fallback:?}");
    assert_eq!(fallback["parts"][0]["missed"], json!(["pitch=2"]), "{fallback:?}");
    assert!(fallback["hint"].as_str().unwrap().contains("--strict"), "{fallback:?}");

    let strict = super::answer(&c, &super::Query { words: &words, family: Some("pulley"), strict: true, ..Default::default() }, &|_| Some(Default::default())).unwrap();
    assert_eq!(strict["exact_matches"], json!(0), "{strict:?}");
    assert_eq!(strict["matches"], json!(0), "{strict:?}");
    assert!(strict.get("partial").is_none(), "{strict:?}");
    assert_eq!(strict["parts"], json!([]), "{strict:?}");
    assert!(strict["hint"].as_str().unwrap().contains("strict"), "{strict:?}");

    let exact_words: Vec<String> = ["belt", "pitch=3", "width=6"].into_iter().map(String::from).collect();
    let exact = super::answer(&c, &super::Query { words: &exact_words, family: Some("pulley"), strict: true, ..Default::default() }, &|_| Some(Default::default())).unwrap();
    assert_eq!(exact["exact_matches"], json!(1), "{exact:?}");
    assert_eq!(exact["matches"], json!(1), "{exact:?}");
    assert!(exact.get("partial").is_none(), "{exact:?}");
    assert_eq!(exact["parts"][0]["import"], json!("parts/pulley/HTD3M-6W.ink"), "{exact:?}");
}

fn varied() -> Vec<super::Part> {
    let mut held = part("bearing/held.ink", json!({"name": "held 608 bearing"}));
    held.held = true;
    vec![
        part(
            "bearing/608.ink",
            json!({
                "name": "608 ball bearing 8×22×7", "kind": "ball bearing", "mpn": "608-2RS", "manufacturer": "SKF",
                "geometry": {"bore": 8, "outer-diameter": 22, "width": {"nominal": 7}, "clearance": {"lower": 0.01, "upper": 0.02}},
                "ratings": {"speed-rpm": 32000, "load-n-per-mm": 3.5}, "suppliers": [{"supplier": "Acme", "number": "A-608", "bore": 8}],
                "aliases": [{"name": "skate bearing"}]
            }),
        ),
        member("widget/608.ink", "widget/widget.ink", json!({"name": "608 widget", "family": "widget", "voltage-v": 24, "length": 30.5})),
        part("motor/nema17.ink", json!({"name": "NEMA 17 stepper motor 24V", "product": "reference", "shaft": {"diameter": 5}, "torque-ncm": 40})),
        part("fastener/ISO4762-M3x8.ink", json!({"name": "ISO 4762 M3×8 socket head cap screw", "family": "socket-cap", "standard": "ISO 4762"})),
        part("fastener/empty.ink", json!({})),
        held,
    ]
}

#[test]
fn indexed_weights_match_the_words_in_each_record() {
    let c = super::Catalog::new(varied());
    let packed = super::Catalog::unpack(c.pack().unwrap()).unwrap();
    for catalog in [&c, &packed] {
        for t in super::terms(&words("608 60 24V M3x8mm DIN 912 socket bearings earin sk zzqq")).unwrap() {
            let fit = matches!(t.kind, super::Kind::Word(_)).then(|| super::word_hit(&t.said));
            let indexed = super::scores(&catalog.words, catalog.parts.len(), &t, fit.as_ref());
            for p in &catalog.parts {
                let weight = |(w, k): (&str, u8)| match &t.kind {
                    super::Kind::Quantity(_, _, whole) => (w == whole).then_some(k as u32),
                    super::Kind::Number(_) => (w == t.said).then_some(k as u32),
                    _ => fit.as_ref().unwrap()(w).map(|f| f.score(k)),
                };
                assert_eq!(indexed[p.index], p.data.words().filter_map(weight).max().unwrap_or(0), "{} in {}", t.said, p.rel);
            }
        }
    }
}

#[test]
fn a_pack_reads_back_the_catalog_it_was() {
    let c = super::Catalog::new(varied());
    let back = super::Catalog::unpack(c.pack().unwrap()).expect("a pack reads back");
    assert_eq!(back.parts.len(), c.parts.len());
    for (a, b) in c.parts.iter().zip(&back.parts) {
        assert_eq!(a.head(), serde_json::to_string(&a.summary()).unwrap(), "{}: a summary's text is serde_json's", a.rel);
        assert_eq!(a.head.pieces().concat(), a.head(), "{}: its pieces join to it", a.rel);
        let said = |p: &super::Part| {
            (p.rel.clone(), p.head().to_string(), p.export(Default::default()), p.family_template().map(String::from), p.record_family().map(String::from), p.held)
        };
        assert_eq!(said(b), said(a));
    }
    let words = |c: &super::Catalog| c.words.iter().map(|(w, has)| (w.to_string(), has.collect::<Vec<_>>())).collect::<Vec<_>>();
    assert_eq!(words(&back), words(&c));
    for q in ["", "608", "bearing 608", "24V 30mm", "bore=5", "width=7", "clearance=0.015", "M3x8 screw", "nema stepper", "zzqq", "parts/bearing/608.ink", "skate"] {
        for family in [None, Some("bearing")] {
            for strict in [false, true] {
                let words = [q.to_string()];
                let ask = |c: &super::Catalog| {
                    let q = super::Query { words: &words, family, limit: Some("3"), strict, ..Default::default() };
                    super::answer(c, &q, &|_| Some(Default::default())).map(serde_json::Value::Object).map_err(|r| r.message)
                };
                assert_eq!(ask(&back), ask(&c), "{q:?} --family {family:?} strict {strict}");
            }
        }
    }
}

#[test]
fn a_pack_cut_short_or_of_another_layout_reads_as_none() {
    let bytes = super::Catalog::new(varied()).pack().unwrap();
    for n in [0, 7, 12, 40, bytes.len() / 2, bytes.len() - 1] {
        assert!(super::Catalog::unpack(bytes[..n].to_vec()).is_none(), "cut at {n}");
    }
    let mut layout = bytes.clone();
    layout[8] ^= 1;
    assert!(super::Catalog::unpack(layout).is_none());
    assert!(super::Catalog::unpack([&bytes[..], &[0]].concat()).is_none(), "a byte past its end");
}

/// A pack of these texts, index runs and parts as `pack` lays them out, each place as given.
fn laid_out(text_ends: &[u32], texts: &[u8], runs: [&[u8]; 4], part_ends: &[u32], parts: &[u8]) -> Vec<u8> {
    let mut b = b"inkpack\0".to_vec();
    b.extend(2u32.to_le_bytes());
    b.extend((text_ends.len() as u32).to_le_bytes());
    text_ends.iter().for_each(|e| b.extend(e.to_le_bytes()));
    b.extend(texts);
    for run in runs {
        b.extend((run.len() as u32).to_le_bytes());
        b.extend(run);
    }
    b.extend((part_ends.len() as u32).to_le_bytes());
    part_ends.iter().for_each(|e| b.extend(e.to_le_bytes()));
    b.extend(parts);
    b
}

#[test]
fn a_pack_whose_places_are_not_its_own_reads_as_none() {
    let none = |b: Vec<u8>| super::Catalog::unpack(b).is_none();
    assert!(!none(laid_out(&[], b"", [b"", b"", b"", b""], &[], b"")), "an empty catalog's pack reads back");
    assert!(none(laid_out(&[], b"", [b"", b"", b"", &[7]], &[], b"")), "an empty index with a stray byte of places");
    assert!(none(laid_out(&[], b"", [b"", b"", b"", &[0; 5]], &[], b"")), "an empty index with a place of no word");
    assert!(none(laid_out(&[3, 1, 4], b"abcd", [b"", b"", b"", b""], &[], b"")), "a text ending before the last");
    assert!(none(laid_out(&[1, 9], b"ab", [b"", b"", b"", b""], &[], b"")), "texts ending past theirs");
    assert!(none(laid_out(&[2, 3], "a×".as_bytes(), [b"", b"", b"", b""], &[], b"")), "a text ending inside a character");
    assert!(none(laid_out(&[u32::MAX], b"", [b"", b"", b"", b""], &[], b"")), "a text past the pack");
    let mut many = laid_out(&[], b"", [b"", b"", b"", b""], &[], b"");
    many[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(none(many), "more texts than the pack holds");
    // A part's record whose first section is not where its header says.
    let bytes = super::Catalog::new(varied()).pack().unwrap();
    let back = super::Catalog::unpack(bytes.clone()).unwrap();
    let record = match &back.parts[0].data.0 {
        crate::record::Bytes::Packed(_, at, _) => *at,
        crate::record::Bytes::Own(_) => unreachable!(),
    };
    let mut moved = bytes.clone();
    moved[record] ^= 4;
    assert!(none(moved), "a record's header saying another place");

    // Corrupting a summary's opening brace to a NUL byte passes UTF-8 but must be rejected
    // upfront by `unpack` rather than silently returning an empty summary.
    let brace = bytes.windows(2).position(|w| w == b"{\"").expect("summary opening brace");
    let mut bad_brace = bytes.clone();
    bad_brace[brace] = 0;
    assert!(none(bad_brace), "summary with corrupted opening brace must not unpack");

    // Paired valid-JSON, valid-record fixture: 15 * 64 KiB (< 1 MiB) unpacks cleanly,
    // while 17 * 64 KiB (> 1 MiB) is rejected solely by `MAX_HEAD_BYTES`.
    let make_sized_pack = |repeats: usize| {
        let base_part = part("a/b.ink", json!({"name": "pin"}));
        let prefix = r#"{"name":""#;
        let chunk = "a".repeat(65_536);
        let suffix = r#""}"#;
        let mut texts = Vec::new();
        let mut t_ends = Vec::new();
        for s in [prefix, chunk.as_str(), suffix] {
            texts.extend_from_slice(s.as_bytes());
            t_ends.push(texts.len() as u32);
        }
        let mut body = Vec::new();
        let put_n = |v: &mut Vec<u8>, n: usize| v.extend_from_slice(&(n as u32).to_le_bytes());
        put_n(&mut body, 7);
        body.extend_from_slice(b"a/b.ink");
        body.extend_from_slice(&[0, 0]);
        put_n(&mut body, 0);
        body.push(0);
        put_n(&mut body, repeats + 2);
        put_n(&mut body, 0);
        for _ in 0..repeats {
            put_n(&mut body, 1);
        }
        put_n(&mut body, 2);
        body.extend_from_slice(base_part.data.bytes());
        laid_out(&t_ends, &texts, [b"", b"", b"", b""], &[body.len() as u32], &body)
    };
    assert!(!none(make_sized_pack(15)), "valid repeated-piece summary under MAX_HEAD_BYTES must unpack");
    assert!(none(make_sized_pack(17)), "zip-bomb summary repeating valid piece ID past MAX_HEAD_BYTES must be rejected");

    // Unpaired UTF-16 surrogates and overflowing floats fail serde_json and must be rejected upfront.
    let make_raw_head_pack = |raw_head: &str| {
        let base_part = part("a/b.ink", json!({"name": "pin"}));
        let mut body = Vec::new();
        let put_n = |v: &mut Vec<u8>, n: usize| v.extend_from_slice(&(n as u32).to_le_bytes());
        put_n(&mut body, 7);
        body.extend_from_slice(b"a/b.ink");
        body.extend_from_slice(&[0, 0]);
        put_n(&mut body, 0);
        body.push(0);
        put_n(&mut body, 1);
        put_n(&mut body, 0);
        body.extend_from_slice(base_part.data.bytes());
        laid_out(&[raw_head.len() as u32], raw_head.as_bytes(), [b"", b"", b"", b""], &[body.len() as u32], &body)
    };
    assert!(none(make_raw_head_pack(r#"{"name":"\uD800"}"#)), "unpaired surrogate summary must not unpack");
    assert!(none(make_raw_head_pack(r#"{"x":1e999}"#)), "overflowing float summary must not unpack");

    // A retained summary field (`source`) nested 40 objects deep survives both pack and unpack.
    let mut nested = json!(1);
    for _ in 0..40 {
        nested = json!({"a": nested});
    }
    let deep_bytes = super::Catalog::new(vec![part("a/deep.ink", json!({"name": "deep", "source": nested}))]).pack().unwrap();
    let deep_back = super::Catalog::unpack(deep_bytes).expect("40-deep nested summary must round-trip cleanly");
    assert_eq!(deep_back.parts[0].summary().get("source"), Some(&nested), "nested summary field must survive pack/unpack");
}

#[test]
fn a_pack_changed_anywhere_reads_back_whole_or_not_at_all() {
    let parts = vec![
        part(
            "bearing/608.ink",
            json!({"name": "608 ball bearing 8×22", "geometry": {"bore": 8, "clearance": {"lower": 0.01, "upper": 0.02}}, "suppliers": [{"supplier": "A", "number": "1"}]}),
        ),
        member("widget/w-1.ink", "widget/widget.ink", json!({"name": "w one 24V", "voltage-v": 24})),
    ];
    let bytes = super::Catalog::new(parts).pack().unwrap();
    let words = [String::from("608 bearing 24V bore=8")];
    for at in 0..bytes.len() {
        for value in [0, 0xff] {
            let mut changed = bytes.clone();
            changed[at] = value;
            if let Some(c) = super::Catalog::unpack(changed) {
                // What reads back is read as any catalog is, whatever it says.
                let q = super::Query { words: &words, ..Default::default() };
                _ = super::answer(&c, &q, &|_| Some(Default::default()));
                c.parts.iter().for_each(|p| _ = (p.summary(), p.export(Default::default())));
            }
        }
    }
}

#[test]
fn trust_requires_evidence_scoped_to_the_claim() {
    let sha = "b".repeat(64);
    let sources = json!({"cad":{"sha256":sha,"tier":"vendor-cad"}, "photo":{"sha256":"c".repeat(64),"tier":"visual"}});
    let mut record = json!({"name":"widget", "sources":["cad","photo"], "geometry":{"diameter":12},
        "source-fields":{"geometry.diameter":{"source":"photo"}, "geometry.absent":{"source":"cad"}},
        "suppliers":[{"supplier":"Shop","number":"A","url":"https://example.org","price-observation":{"tiers":[{"price":1}]}}]});
    let evidence = |r: &serde_json::Value| super::trust::evidence(r, &mut crate::part::offers(r.as_object().unwrap(), "widget"), &Default::default(), sources.as_object().unwrap());
    let t = evidence(&record);
    assert_eq!(t["provenance"]["points"], 4);
    assert_eq!(t["provenance"]["fields"]["geometry.diameter"], json!({"tier":"visual","source_index":1}));
    assert_eq!(t["coverage"]["geometry"], "vendor-cad-reference");
    record["sources"] = json!(["photo"]);
    assert_eq!(evidence(&record)["coverage"]["geometry"], "unverified");
    record["sources"] = json!(["cad", "photo"]);
    assert_eq!(t["coverage"]["price"], "recorded");
    record["product"] = json!("envelope");
    assert_eq!(evidence(&record)["provenance"]["points"], 1);
    record["sources"] = json!([{"tier":"vendor-cad","sha256":sha}]);
    record["product"] = json!("generic");
    assert_eq!(evidence(&record)["provenance"]["best_source"], "fingerprinted");
    record["sources"] = json!(["unresolved"]);
    assert_eq!(evidence(&record)["provenance"]["points"], 0);
}

#[test]
fn trust_distinguishes_the_listed_brand_from_the_seller() {
    for (brand, conflict) in [("NSK", true), ("ezo", false), ("Kitanihon Seiki", false)] {
        let p = part(
            "bearing/test.ink",
            json!({"manufacturer":"EZO / Kitanihon Seiki","load-ratings":{"C0-N":590},
            "suppliers":[{"supplier":"Other","number":"688ZZ","brand":brand}]}),
        );
        let info = p.summary();
        assert_eq!(info["load-ratings"]["C0-N"], 590);
        assert_eq!(info["trust"]["provenance"]["conflicts"], conflict);
    }
}

#[test]
fn compact_offers_exclude_disputed_listings_but_info_keeps_the_evidence() {
    let bearing = part(
        "bearing/608.ink",
        json!({"manufacturer":"JTEKT / Koyo", "load-ratings":{"C-N":4100}, "suppliers":[
            {"supplier":"A","number":"608-2rs-fag","brand":"FAG"},
            {"supplier":"B","number":"608","manufacturer-verified":false},
            {"supplier":"C","number":"608ZZ","manufacturer":"Koyo","load-ratings":{"C-N":3296}},
            {"supplier":"D","number":"608 2RS","manufacturer":"Koyo"}]}),
    );
    // The summary omits the record's material. The check needs to survive the web export.
    let seal = part("seal/ring.ink", json!({"material":"EPDM","suppliers":[{"supplier":"A","number":"NBR-42","material":"nitrile"}]}));
    let c = super::Catalog::new([bearing, seal].iter().map(|p| super::Part::of_export(&p.export(Default::default())).unwrap()).collect());
    let expected = json!([{"supplier":"D","number":"608 2RS"}]);
    let brief = ask(&c, "608", None);
    assert_eq!(brief["parts"][0]["suppliers"], expected);
    assert!(brief["parts"][0].get("suppliers-count").is_none());
    assert!(ask(&c, "ring", None)["parts"][0].get("suppliers").is_none());
    let paths = "info parts/bearing/608.ink parts/seal/ring.ink";
    let q = super::Query { words: &words(paths), fields: Some("compact"), ..Default::default() };
    let compact = super::answer(&c, &q, &|_| Some(Default::default())).unwrap();
    assert_eq!(compact["parts"][0]["suppliers"], expected);
    assert_eq!(compact["parts"][1]["suppliers"], json!([]));
    let full = ask(&c, paths, None);
    let listings = &full["parts"][0]["suppliers"];
    assert_eq!(listings.as_array().unwrap().len(), 4);
    for (i, reason) in ["FAG", "maker unverified", "3296"].iter().enumerate() {
        assert!(listings[i]["purchase-warning"].as_str().unwrap().contains(reason));
    }
    assert_eq!(full["parts"][1]["suppliers"][0]["number"], "NBR-42");
}

#[test]
fn a_part_is_discontinued_only_where_that_is_what_is_said() {
    let says = |record: serde_json::Value, offer: serde_json::Value| {
        let mut r = json!({"manufacturer":"Power HD","mpn":"HD-1501MG"});
        r.as_object_mut().unwrap().extend(record.as_object().unwrap().clone());
        let mut o = json!({"supplier":"Pololu","number":"1057"});
        o.as_object_mut().unwrap().extend(offer.as_object().unwrap().clone());
        super::trust::discontinued(&r, o.as_object().unwrap())
    };
    for (text, ended) in [
        ("Discontinued by Pololu", true),
        ("DISCONTINUED", true),
        ("Discontinued; the current one is another and is not this record.", true),
        ("Discontinued, no replacement", true),
        ("https://schema.org/Discontinued", true),
        ("not discontinued", false),
        ("NOT YET DISCONTINUED", false),
        ("will be discontinued", false),
        ("out of stock", false),
        ("OUT OF STOCK", false),
        ("backorder", false),
    ] {
        for key in ["availability", "status", "lifecycle"] {
            assert_eq!(says(json!({}), json!({key: text})).is_some(), ended, "{key}: {text}");
        }
        assert_eq!(says(json!({}), json!({"price-observed":{"availability":text}})).is_some(), ended, "{text}");
    }
    for (value, ended) in [
        (json!(true), Some("discontinued")),
        (json!("2015-05-20"), Some("discontinued 2015-05-20")),
        (json!(false), None),
        (json!("no"), None),
        (json!("No"), None),
        (json!("not yet"), None),
        (json!(""), None),
        (serde_json::Value::Null, None),
    ] {
        assert_eq!(says(json!({"discontinued": value}), json!({})), ended.map(|e| format!("Power HD HD-1501MG: {e}")), "{value}");
    }
    // The maker has ended it. Only a seller that says it has some is believed over that.
    for (text, stocked) in [
        ("in stock", true),
        ("In Stock", true),
        ("in-stock", true),
        ("China warehouse, in stock", true),
        ("https://schema.org/InStock", true),
        ("not in stock", false),
        ("NO LONGER IN STOCK", false),
        ("0 in stock", false),
        ("in stock: 0", false),
        ("in stock soon", false),
        ("0 pcs. deliverable in 1-2 days", false),
        ("out of stock", false),
        ("vendor-listing", false),
    ] {
        for offer in [json!({"availability":text}), json!({"price-observation":{"availability":text}})] {
            assert_eq!(says(json!({"lifecycle":"Discontinued"}), offer).is_none(), stocked, "{text}");
        }
    }
    assert_eq!(says(json!({}), json!({"availability":"Discontinued by Pololu."})).as_deref(), Some("Pololu 1057: Discontinued by Pololu"));
    assert!(says(json!({"listing":{"status":"Discontinued by manufacturer"}}), json!({})).is_some());
}

#[test]
fn hardware_constraints_bind_the_requested_dimension() {
    let c = super::Catalog::new(vec![
        part("servo/hub.ink", json!({"name":"servo hub 25T", "geometry":{"spline-teeth":25}})),
        part("servo/other.ink", json!({"name":"servo hub 25 tooth", "geometry":{"spline-teeth":24,"height":25}})),
        part("bearing/608.ink", json!({"name":"ball bearing", "geometry":{"bore-diameter":8,"outer-diameter":22}})),
        part("bearing/other.ink", json!({"name":"ball bearing", "geometry":{"bore-diameter":7,"width":8,"outer-diameter":22}})),
        part("pulley/20T.ink", json!({"name":"GT2 pulley", "geometry":{"teeth":20,"bore":5,"overall-length":19}})),
        part("pulley/19T.ink", json!({"name":"GT2 pulley", "geometry":{"teeth":19,"bore":6,"width":5}})),
    ]);
    let (_, inch) = crate::intent::Intent::parse(&words("bearing 3/8 in"), None).unwrap();
    assert!(matches!(inch[1].kind, super::Kind::Quantity(_, "length", _)));
    for q in ["servo hub 25 tooth", "servo hub 25T", "servo hub 25-tooth"] {
        let a = ask(&c, q, None);
        assert_eq!(a["exact_matches"], 1);
        assert_eq!(a["parts"][0]["import"], "parts/servo/hub.ink");
    }
    let a = ask(&c, "bearing for 8 mm shaft in 2.2 cm housing", None);
    assert_eq!(a["exact_matches"], 1);
    assert_eq!(a["parts"][0]["import"], "parts/bearing/608.ink");
    for q in ["19T GT2 pulley 5mm bore", "GT2 pulley teeth=19 bore=5", "19T GT2 pulley 5-mm bore"] {
        let a = ask(&c, q, None);
        assert_eq!(a["parts"], json!([]));
        assert_eq!(a["exact_matches"], 0);
        assert_eq!(a["alternatives"][0]["replace_with"], "teeth=20");
        assert_eq!(a["alternatives"][1]["replace_with"], "bore=6");
    }
}

#[test]
fn a_requested_rule_breaks_a_tie_before_the_overall_trust_grade() {
    let record = json!({"name":"ball bearing", "geometry":{"bore":8}});
    let c = super::Catalog::new(vec![part("bearing/a.ink", record.clone()), part("bearing/b.ink", record)]);
    let show = |p: &super::Part| {
        let row = if p.rel == "bearing/a.ink" { json!({"trust":{"score":10}}) } else { json!({"trust":{"score":5},"rated":{"bearing":{"ratings":["life"]}}}) };
        row.as_object().cloned()
    };
    let a = super::answer(&c, &super::Query { words: &words("bearing bore=8 rating=life"), ..Default::default() }, &show).unwrap();
    assert_eq!(a["parts"][0]["import"], "parts/bearing/b.ink");
    assert_eq!(a["parts"][0]["requested_rating"], "rule_available");
    assert_eq!(a["parts"][1]["requested_rating"], "unknown");
}

#[test]
fn search_distinguishes_product_kind_from_compatibility_and_material() {
    let c = super::Catalog::new(vec![
        part("fastener/DIN985-M3.ink", json!({"name":"DIN 985 M3 nylon-insert lock nut","family":"DIN985","kind":"lock nut"})),
        part("fastener/hex.ink", json!({"name":"M3 hex nut","kind":"nut"})),
        part("spacer/steel.ink", json!({"name":"M3 steel spacer"})),
        part("nema/m.ink", json!({"name":"NEMA 17 stepper motor"})),
        part("bracket/b.ink", json!({"name":"NEMA 17 stepper motor mounting bracket"})),
        part("bracket/c.ink", json!({"name":"NEMA 23 stepper motor mounting bracket"})),
        part("controller/pi.ink", json!({"name":"Motor controller for Raspberry Pi (No Connectors or Standoffs)"})),
        part("connector/x.ink", json!({"name":"Cable clamp connector"})),
        part("din-device/x.ink", json!({"name":"DIN rail 125 mm"})),
    ]);
    for (query, path) in [("M3 nylock nut", "fastener/DIN985-M3"), ("NEMA 17 motor", "nema/m"), ("NEMA 17 motor bracket", "bracket/b")] {
        let a = ask(&c, query, None);
        assert_eq!(a["parts"][0]["import"], format!("parts/{path}.ink"), "{a:?}");
        assert_eq!(a["exact_matches"], 1);
        assert_eq!(a["partial_matches"], 0);
    }
    assert_eq!(ask(&c, "NEMA 17", None)["parts"][0]["import"], "parts/nema/m.ink");
    assert_eq!(ask(&c, "DIN 985", None)["exact_matches"], 1);
    let positive = super::Catalog::new(vec![part("fixture/y.ink", json!({"name":"C-clamp"})), part("hardware/y.ink", json!({"name":"Standoff for Raspberry Pi"}))]);
    for query in ["C clamp", "Pi standoff"] {
        assert_eq!(ask(&positive, query, None)["exact_matches"], 1);
    }
    let fallback = ask(&c, "nylon spacer", None);
    assert_eq!(fallback["exact_matches"], 0);
    assert_eq!(fallback["partial_matches"], fallback["matches"]);
    for query in ["nylon spacer", "NEMA 23 motor", "M8 anchor", "Pi standoff", "C clamp", "DIN 125"] {
        let a = super::answer(&c, &super::Query { words: &words(query), strict: true, ..Default::default() }, &|_| Some(Default::default())).unwrap();
        assert_eq!(a["matches"], 0, "{query}: {a:?}");
    }
}

#[test]
fn en_dash_ranges_and_superscript_mm2_match_ascii_queries() {
    let c = super::Catalog::new(vec![
        part("power-wiring/TE-31890.ink", json!({"name": "TE PIDG 31890 insulated ring terminal, M4 screw (#8 stud), 22–16 AWG, red nylon", "kind": "ring terminal"})),
        part("power-wiring/JST-FLVDDF2-187A-8.ink", json!({"name": "JST FLVDDF2-187A-8 insulated female quick-connect, 4.75 × 0.8 mm tab, 16–14 AWG, blue vinyl"})),
        part("cable/WEIDMULLER-9019430000.ink", json!({"name": "Weidmüller 9019430000 (H1,5/14) insulated wire ferrule, 1.5 mm²"})),
    ]);
    assert_eq!(ask(&c, "ring terminal 22-16 AWG M4", None)["exact_matches"], 1);
    assert_eq!(ask(&c, "female quick connect 16-14", None)["exact_matches"], 1);
    assert_eq!(ask(&c, "wire ferrule 1.5 mm2", None)["exact_matches"], 1);
}

/// An offer is held against the record it is for: its material, then its ratings and limits. What it leaves unsaid is not.
#[test]
fn an_offer_of_another_material_or_a_weaker_figure_is_not_the_part() {
    let judge = |record: serde_json::Value, offer: serde_json::Value| super::weaker_offer(&record, offer.as_object().unwrap()).map(|u| (u.why, u.instead));
    let material = |a: &str, b: &str| judge(json!({"material": a}), json!({"supplier": "S", "number": "1", "material": b})).is_some();
    for (a, b) in [
        ("EPDM", "Buna-N"),
        ("zinc-plated steel", "zinc-plated brass"),
        ("304 stainless steel", "zinc-plated steel"),
        ("6061-T6 aluminum", "7075-T6 Aluminum"),
        ("black nylon", "Black Acetal"),
        ("S45C", "brass"),
        ("440C stainless steel", "304 stainless steel"),
        ("SUS440C stainless", "AISI304 stainless"),
        ("stainless steel, nitrile seal", "chrome steel, nitrile seal"),
        ("A2 tool steel", "18-8 stainless steel"),
    ] {
        assert!(material(a, b) && material(b, a), "{a} / {b}");
    }
    for (a, b) in [
        ("Nitrile rubber", "NBR (Buna-N)"),
        ("Delrin acetal homopolymer (POM-H)", "Acetal"),
        ("PTFE", "Teflon"),
        ("anodized aluminium", "6061 aluminum"),
        ("Viton", "FKM"),
        ("nickel-plated brass", "Brass"),
        ("AISI304 A2 stainless", "18-8 stainless steel"),
        ("steel, grade unspecified", "304 stainless steel"),
        ("C45 1.0503 steel", "1045 carbon steel"),
        ("steel", "4140 Alloy Steel"),
        ("S45C", "1045 carbon steel"),
        ("304 SS", "18-8 stainless steel"),
        ("SUS316L", "316 stainless steel"),
        ("100Cr6", "52100 bearing steel"),
        ("rubber", "Buna-N"), // names no base: not judged
        ("igumid G", "Rulon J"),
        ("steel", ""),
    ] {
        assert!(!material(a, b) && !material(b, a), "{a} / {b}");
    }
    let ring = json!({"material": {"base": "FKM", "compound": "VT75"}});
    let (why, instead) = judge(ring, json!({"supplier": "McMaster-Carr", "number": "9262K111", "material": "Buna-N"})).unwrap();
    assert_eq!((why.as_str(), instead.as_str()), ("McMaster-Carr 9262K111 is Buna-N, the part checked is FKM, VT75", "one in FKM, VT75"));

    let part = json!({
        "manufacturer": "EZO", "mpn": "692",
        "load-ratings": {"C-N": 330, "C0-N": 99, "tensile-load-min-N": 1000, "max-dynamic-load-N": 50, "max-dynamic-load-N-at": {"speed-rpm": 100}},
        "limits": {"temp-min-degC": -40, "temp-max-degC": 125, "stroke-V": 9},
        "electrical": {"voltage-max-V": 30, "current-rated-A": 5, "current-A": 2, "voltage-V": 24, "voltage-min-V": 12, "leakage-max-mA": 2, "supply-current-max-A": 1},
    });
    let stated = |offer: serde_json::Value| judge(part.clone(), offer);
    let (why, instead) = stated(json!({"supplier": "McMaster-Carr", "number": "7487N15", "load-ratings": {"C-lbf": 37}})).unwrap();
    assert_eq!((why.as_str(), instead.as_str()), ("McMaster-Carr 7487N15 states C 37 lbf, the part checked has 330 N", "EZO 692"));
    for weaker in [
        json!({"limits": {"temp-max-degF": 215}}),
        json!({"limits": {"temp-min-degF": -30}}),
        json!({"electrical": {"voltage-max-V": 24}}),
        json!({"electrical": {"current-rated-mA": 3000}}),
        json!({"electrical": {"voltage-min-V": 18}}),
        json!({"load-ratings": {"tensile-load-min-N": 800}}),
        json!({"load-ratings": {"max-dynamic-load-N": 40, "max-dynamic-load-N-at": {"speed-rpm": 100}}}),
    ] {
        assert!(stated(weaker.clone()).is_some(), "{weaker}");
    }
    for fits in [
        json!({}),
        json!({"load-ratings": {"C-lbf": 74}}),                                                           // 329 N: pounds, rounded
        json!({"load-ratings": {"max-dynamic-load-N": 40, "max-dynamic-load-N-at": {"speed-rpm": 500}}}), // at another speed
        json!({"load-ratings": {"Cu-N": 1}}),                                                             // the part has none to hold it to
        json!({"limits": {"temp-max-degF": 257, "temp-min-degF": -40, "stroke-V": 1}}),
        json!({"load-ratings": {"tensile-load-min-N": 1200}}),
        json!({"electrical": {"current-A": 1, "voltage-V": 12, "voltage-max-V": 60}}), // draws less, runs on another voltage
        json!({"electrical": {"leakage-max-mA": 1, "supply-current-max-A": 0.5, "voltage-min-V": 9}}),
    ] {
        assert!(stated(fits.clone()).is_none(), "{fits}");
    }
    let nameless = json!({"limits": {"temp-max-degC": 125, "temp-min-degC": -40}});
    assert_eq!(judge(nameless.clone(), json!({"limits": {"temp-max-degC": 100}})).unwrap().1, "one with temp max 125 °C or higher");
    assert_eq!(judge(nameless, json!({"limits": {"temp-min-degC": 0}})).unwrap().1, "one with temp min -40 °C or lower");
}

#[test]
fn compact_info_keeps_the_precaution_and_search_flags_it() {
    let c = super::Catalog::new(vec![
        part("sensor/MR.ink", json!({"electrical":{"warning":"Fit a fast fuse."}})),
        part("sensor/BR.ink", json!({"estimated":{"ports":"The model fuses the tabs."}})),
    ]);
    let ask = |q: &str, fields| super::answer(&c, &super::Query { words: &words(q), fields, ..Default::default() }, &|_| Some(Default::default())).unwrap();
    let info = ask("info parts/sensor/MR.ink parts/sensor/BR.ink", Some("compact"));
    assert_eq!(info["parts"][0]["warning"], "Fit a fast fuse.");
    assert!(info["parts"][1].get("warning").is_none());
    assert_eq!(ask("MR", None)["parts"][0]["warning"], true);
    assert!(ask("BR", None)["parts"][0].get("warning").is_none());
}
