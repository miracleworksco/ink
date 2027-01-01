use super::*;

fn part<'a>(name: &'a str, material: Option<&'a str>, envelope_mm: [f64; 3], volume: Option<f64>) -> CustomPart<'a> {
    CustomPart { name, body_file: "assy.ink", material, envelope_mm, solid_volume_cm3: volume, ..CustomPart::default() }
}

fn machined(f: Fab) -> MachinedPart {
    match f {
        Fab::Machined(m) => m,
        other => panic!("expected machined, got {other:?}"),
    }
}

fn printed(f: Fab) -> PrintPart {
    match f {
        Fab::Print(p) => p,
        other => panic!("expected print, got {other:?}"),
    }
}

#[test]
fn explicit_process_wins_over_material() {
    let mut p = part("bracket", Some("aluminum-6061"), [40.0, 30.0, 20.0], Some(10.0));
    p.process = Some("FDM print");
    assert!(matches!(classify(&p, "a".into(), 1, vec![]), Fab::Print(_)));
    let mut p = part("cover", Some("petg"), [40.0, 30.0, 20.0], Some(10.0));
    p.fabrication = Some("waterjet");
    assert_eq!(machined(classify(&p, "a".into(), 1, vec![])).process, FabProcess::LaserCut);
    let mut p = part("x", None, [40.0, 30.0, 20.0], None);
    p.process = Some("magic");
    assert!(matches!(classify(&p, "a".into(), 1, vec![]), Fab::Unclassified(u) if u.reason.contains("magic")));
}

#[test]
fn print_estimates_follow_the_stated_model() {
    // 50 cm³ solid PETG, 60 × 50 × 30 mm: 38% fill.
    let p = printed(classify(&part("housing", Some("petg"), [60.0, 50.0, 30.0], Some(50.0)), "h".into(), 2, vec![]));
    let filament_cm3 = 50.0 * PRINT_FILL_FACTOR;
    let rho = material_density("petg").unwrap().0;
    assert_eq!(p.est_filament_mass_g, Some(round_to(filament_cm3 * rho, 1)));
    // No measured surface: all of it goes down at the shell's flow.
    let minutes = (filament_cm3 * 1000.0 / 5.8 + 3.5 * 150.0) / 60.0;
    assert_eq!(p.est_print_time_min, Some(round_to(minutes, 1)));
    assert_eq!(p.total_filament_mass_g, Some(round_to(p.est_filament_mass_g.unwrap() * 2.0, 1)));
    assert!(p.estimation_assumptions.contains("38%") && p.estimation_assumptions.contains("150 layers"));
    assert!(!p.material_inferred);
    // Thin parts print solid.
    let p = printed(classify(&part("clip", Some("pla"), [3.0, 40.0, 20.0], Some(2.0)), "c".into(), 1, vec![]));
    assert_eq!(p.est_filament_mass_g, Some(round_to(2.0 * material_density("pla").unwrap().0, 1)));
    assert!(p.estimation_assumptions.contains("100%"));
    // No volume, no estimate.
    let p = printed(classify(&part("bracket", Some("asa"), [60.0, 50.0, 30.0], None), "b".into(), 1, vec![]));
    assert_eq!((p.est_filament_mass_g, p.est_print_time_min), (None, None));
}

#[test]
fn print_shell_infill_estimates_hollow_solid_and_thin_parts() {
    let petg = material_density("petg").unwrap().0;
    let pla = material_density("pla").unwrap().0;

    // Hollow thin-walled shroud (V = 15.013 cm³, A = 11,651.7 mm², PETG): ~82% fill -> 15.7 g.
    let mut shroud = part("shroud", Some("petg"), [36.0, 46.0, 34.0], Some(15.013));
    shroud.surface_area_mm2 = Some(11_651.7);
    let p = printed(classify(&shroud, "s".into(), 1, vec![]));
    let expected_shroud = round_to((11_651.7 + PRINT_INFILL * (15_013.0 - 11_651.7)) / 1000.0 * petg, 1);
    assert_eq!(p.est_filament_mass_g, Some(expected_shroud));
    assert!((p.est_filament_mass_g.unwrap() - 15.7).abs() <= 0.1, "{p:?}");
    assert!(p.estimation_assumptions.contains("1.0 mm shell") && p.estimation_assumptions.contains("20% infill"), "{}", p.estimation_assumptions);

    // Pulley idler-block (V = 10.1285 cm³, A = 5,774.2 mm², PETG): ~66% fill -> 8.4 g.
    let mut idler = part("idler-block", Some("petg"), [31.0, 32.0, 17.55], Some(10.1285));
    idler.surface_area_mm2 = Some(5_774.2);
    let p = printed(classify(&idler, "i".into(), 1, vec![]));
    assert!((p.est_filament_mass_g.unwrap() - 8.4).abs() <= 0.1, "{p:?}");

    // Analytic solid cubes (PLA): 20 mm cube -> 4.4 g, 50 mm cube -> 45.9 g.
    let mut c20 = part("cube-20", Some("pla"), [20.0, 20.0, 20.0], Some(8.0));
    c20.surface_area_mm2 = Some(2_400.0);
    assert_eq!(printed(classify(&c20, "c20".into(), 1, vec![])).est_filament_mass_g, Some(round_to(3.52 * pla, 1)));

    let mut c50 = part("cube-50", Some("pla"), [50.0, 50.0, 50.0], Some(125.0));
    c50.surface_area_mm2 = Some(15_000.0);
    assert_eq!(printed(classify(&c50, "c50".into(), 1, vec![])).est_filament_mass_g, Some(round_to(37.0 * pla, 1)));

    // Thin 100 x 100 x 2 mm plate: shell = min(V, A * 1.0) = V -> 100% solid (24.8 g).
    let mut plate = part("thin-plate", Some("pla"), [100.0, 100.0, 2.0], Some(20.0));
    plate.surface_area_mm2 = Some(20_800.0);
    let p = printed(classify(&plate, "pl".into(), 1, vec![]));
    assert_eq!(p.est_filament_mass_g, Some(round_to(20.0 * pla, 1)));
    assert!(p.estimation_assumptions.contains("100%") && p.estimation_assumptions.contains("fills 100% of solid"), "{}", p.estimation_assumptions);

    // Only FDM prints need a surface measurement.
    assert_eq!(measurement(&shroud), Some(Measurement::FdmSurface));
    let mut fdm = part("cap", Some("aluminum-6061"), [20.0; 3], Some(8.0));
    fdm.process = Some("fdm");
    assert_eq!(measurement(&fdm), Some(Measurement::FdmSurface));
    let mut sla = fdm.clone();
    sla.process = Some("sla");
    assert_eq!(measurement(&sla), None);
    let cnc = part("plate", Some("aluminum-6061"), [50.0, 50.0, 5.0], Some(12.5));
    assert_eq!(measurement(&cnc), Some(Measurement::BlindFeatures));
    let bought = part("motor", Some("petg"), [40.0; 3], Some(20.0));
    assert_eq!(measurement(&bought), None);
}

/// Geometry the BOM measured, and what `ink print slice` took to print it on its thinnest axis
/// (everyday intent, 22 Dec 2026). A flat 10 mm³/s read the smart collar at 55 min against 87.
#[test]
fn print_time_tracks_the_slicer_on_shells_brackets_and_blocks() {
    // name, material, envelope mm, volume cm³, surface cm², minutes on a Prusa MINI and on a Bambu X1.
    let sliced = [
        ("collar-cup", "petg", [66.4, 38.4, 17.5], 18.217, 115.2, 44.5, 23.5),
        ("collar-cradle", "petg", [66.4, 38.4, 14.706], 19.775, 108.0, 45.7, 24.0),
        ("open-box", "petg", [60.0, 40.0, 25.0], 13.632, 138.9, 41.0, 22.7),
        ("shroud", "abs", [78.6, 121.5, 42.7], 61.783, 312.0, 121.7, 64.6),
        ("rear-corner", "petg", [88.0, 121.0, 43.5], 86.741, 312.6, 141.5, 73.4),
        ("jaw", "petg", [20.0, 41.0, 14.0], 10.881, 37.7, 17.1, 10.8),
        ("plate", "pla", [100.0, 100.0, 3.0], 30.0, 206.2, 57.9, 31.9),
        ("block", "pla", [80.0, 60.0, 25.0], 120.0, 163.6, 96.1, 50.6),
        ("cube-50", "petg", [50.0; 3], 125.0, 146.5, 100.6, 52.3),
        // Small sections wait for each layer to cool, on any printer.
        ("cube-20", "petg", [20.0; 3], 8.0, 23.4, 14.7, 13.6),
    ];
    let mut collar = 0.0;
    for (name, material, envelope, volume, surface_cm2, mini, fast) in sliced {
        let mut p = part(name, Some(material), envelope, Some(volume));
        p.surface_area_mm2 = Some(surface_cm2 * 100.0);
        let p = printed(classify(&p, name.into(), 1, vec![]));
        let est = p.est_print_time_min.unwrap();
        assert!((est / mini - 1.0).abs() <= 0.16, "{name}: {est} min against {mini} sliced");
        let text = &p.estimation_assumptions;
        assert!(text.contains("time is for a Prusa MINI"), "{text}");
        let quoted: f64 = text.split("about ").nth(1).and_then(|t| t.split(' ').next()).unwrap().parse().unwrap();
        assert!((quoted / fast - 1.0).abs() <= 0.21, "{name}: {quoted} min against {fast} sliced on the fast printer");
        if name.starts_with("collar") {
            collar += est;
        }
    }
    // As the maker printed them, the cradle on its side: 45 + 42 min.
    assert!((collar / 87.0 - 1.0).abs() <= 0.10, "collar {collar} min against 87 sliced");
}

#[test]
fn filenames_do_not_specify_a_print_and_explicit_technologies_survive() {
    let mut p = part("printed-cap", None, [80.0, 20.0, 20.0], Some(12.0));
    p.body_file = "project/prints/link-1.ink";
    assert!(matches!(classify(&p, "l".into(), 1, vec![]), Fab::Unclassified(_)));
    for tech in ["fdm", "sla", "sls", "mjf"] {
        p.process = Some(tech);
        let pp = printed(classify(&p, "l".into(), 1, vec![]));
        assert!(pp.material_inferred && pp.material.contains("unspecified"));
        assert_eq!(pp.technology.as_deref(), Some(tech));
        assert_eq!(pp.est_print_time_min.is_some(), tech == "fdm");
    }
}

#[test]
fn thin_flat_metal_is_laser_cut_on_standard_stock() {
    let m = machined(classify(&part("side-plate", Some("aluminum-6061"), [200.0, 3.0, 120.0], Some(60.0)), "p".into(), 2, vec![]));
    assert_eq!(m.process, FabProcess::LaserCut);
    assert_eq!(m.raw_stock_mm, [205.0, 3.0, 125.0]);
    let m = machined(classify(&part("plate", Some("6061"), [100.0, 80.0, 5.5], Some(40.0)), "p".into(), 1, vec![]));
    assert_eq!(m.raw_stock_mm, [105.0, 85.0, 6.0]);
    let rho = material_density("6061").unwrap().0;
    assert_eq!(m.raw_stock_mass_g, Some(round_to(105.0 * 85.0 * 6.0 / 1000.0 * rho, 1)));
    assert_eq!(m.unit_mass_g, Some(round_to(40.0 * rho, 2)));
    assert_eq!(m.total_mass_g, m.unit_mass_g);
}

#[test]
fn sheet_alloy_or_bend_note_is_sheet_metal() {
    let m = machined(classify(&part("shield", Some("aluminum-5052"), [80.0, 1.5, 60.0], Some(7.0)), "s".into(), 1, vec![]));
    assert_eq!(m.process, FabProcess::SheetMetal);
    let mut p = part("cover", Some("steel"), [80.0, 40.0, 60.0], Some(10.0));
    p.material_note = Some("bent 1.2 mm sheet");
    let m = machined(classify(&p, "c".into(), 1, vec![]));
    assert_eq!((m.process, m.raw_stock_mass_g), (FabProcess::SheetMetal, None));
    assert!(m.stock_form.contains("flat pattern not derived"));
}

#[test]
fn round_parts_are_turned() {
    // 20 mm round, 80 mm long, solid: fills pi/4 of its box.
    let v = std::f64::consts::FRAC_PI_4 * 20.0 * 20.0 * 80.0 / 1000.0;
    let m = machined(classify(&part("roller-core", Some("stainless-304"), [20.0, 20.0, 80.0], Some(v)), "r".into(), 1, vec![]));
    assert_eq!(m.process, FabProcess::CncTurn);
    assert_eq!(m.raw_stock_mm, [22.0, 22.0, 85.0]);
    assert!(m.stock_form.contains("round bar"));
    // A square block with equal sides fills its box: milled.
    let m = machined(classify(&part("block", Some("aluminum"), [40.0, 40.0, 25.0], Some(38.0)), "b".into(), 1, vec![]));
    assert_eq!(m.process, FabProcess::CncMill);
    assert_eq!(m.raw_stock_mm, [46.0, 46.0, 31.0]);
    // The name settles it without a volume.
    let m = machined(classify(&part("drive-shaft", Some("stainless-304"), [12.0, 12.0, 60.0], None), "d".into(), 1, vec![]));
    assert_eq!((m.process, m.unit_mass_g), (FabProcess::CncTurn, None));
    // A turned finish does too.
    let mut p = part("balance", Some("brass"), [12.0, 60.0, 60.0], Some(20.0));
    p.grain = Some("turned");
    assert_eq!(machined(classify(&p, "b".into(), 1, vec![])).process, FabProcess::CncTurn);
}

#[test]
fn density_alone_marks_metal_and_stated_mass_wins() {
    let mut p = part("thing", None, [30.0, 30.0, 30.0], Some(10.0));
    p.density_g_cm3 = Some(7.8);
    p.mass = Some(Measure::stated(77.0));
    let m = machined(classify(&p, "t".into(), 3, vec![]));
    assert!(m.material_inferred && m.material.contains("7.80"));
    assert_eq!((m.unit_mass_g, m.total_mass_g), (Some(77.0), Some(231.0)));
}

#[test]
fn material_notes_and_stock_name_everyday_materials() {
    for (note, stock, want) in [
        (Some("17-4PH (AMS 5643) H1025 stainless round bar, rack milled on one flat, aged after machining"), None, Some("17-4PH (AMS 5643) H1025 stainless")),
        (Some("black walnut, oiled"), None, Some("black walnut")),
        (Some("black walnut, turned, oiled; threaded M10 ferrule insert"), None, Some("black walnut")),
        (Some("food-grade silicone (VMQ), 60 Shore A"), None, Some("food-grade silicone (VMQ)")),
        (None, Some("C932 bearing bronze, reamed to 12 mm"), Some("C932 bearing bronze")),
        (None, Some("black walnut turning blank 35 x 35 x 120 mm"), Some("black walnut")),
        (None, Some("3 mm food-grade silicone sheet, die/laser-cut ring 70 x 58.4"), Some("food-grade silicone")),
        (None, Some("1.5 x 1.5 x 1/8 in 6061-T6 angle, cut 2.5 in, 6 holes"), Some("6061-T6")),
        (Some("bent 1.2 mm sheet"), None, None),
        (None, Some("6 x 20 x 150 mm strip"), None),
    ] {
        assert_eq!(stated_material(note, stock).as_deref(), want, "{note:?} {stock:?}");
    }
    // The note names the material on a machined part with only a stated density ...
    let mut p = part("pinion", None, [20.0, 20.0, 60.0], Some(15.0));
    p.density_g_cm3 = Some(7.8);
    p.material_note = Some("17-4PH (AMS 5643) H1025 stainless, pinion cut then aged");
    let m = machined(classify(&p, "p".into(), 1, vec![]));
    assert_eq!((m.material.as_str(), m.material_inferred), ("17-4PH (AMS 5643) H1025 stainless", false));
    // ... and everyday materials have densities.
    for (name, d) in [
        ("17-4PH", 7.80),
        ("black walnut", 0.616),
        ("food-grade silicone (VMQ)", 1.15),
        ("C932 bearing bronze", 8.91),
        ("acetal", 1.41),
        ("Oilite SAE-841", 6.60),
        ("maple", 0.70),
        ("plywood", 0.60),
        ("aluminum", 2.70),
        ("anodized aluminium sheet", 2.70),
        ("Stainless steel", 7.90),
        ("stainless-steel", 7.90),
    ] {
        let got = material_density(name);
        assert!(got.as_ref().is_some_and(|g| (g.0 - d).abs() < 0.05), "{name}: {got:?}");
        let std = ["17-4PH", "black walnut", "food-grade silicone (VMQ)", "C932 bearing bronze", "acetal"].contains(&name);
        assert_eq!(got.unwrap().1.starts_with("std/materials.ink"), std, "{name}");
    }
    for name in ["Stainless steel", "stainless-steel"] {
        assert_eq!(material_density(name).unwrap().1, "typical reference density for stainless, of stainless-304", "{name}");
    }
    for name in ["aluminum-filled", "aluminum-steel", "aluminium-steel"] {
        assert_eq!(material_density(name), None, "{name}");
    }
    // Walnut with no density stated is machined wood, never sheet metal.
    let mut lid = part("lid", None, [80.0, 80.0, 4.0], Some(20.0));
    lid.material_note = Some("black walnut, oiled");
    let m = machined(classify(&lid, "l".into(), 1, vec![]));
    assert_eq!((m.process, m.material.as_str()), (FabProcess::LaserCut, "black walnut"));
    assert_eq!(m.unit_mass_g, Some(round_to(20.0 * 0.616, 2)));
}

#[test]
fn unclassified_says_why() {
    match classify(&part("blob", None, [30.0, 30.0, 30.0], Some(10.0)), "b".into(), 1, vec![]) {
        Fab::Unclassified(u) => assert_eq!(u.reason, "no catalog record and no material/process attribute"),
        other => panic!("{other:?}"),
    }
    match classify(&part("yoke-harness", Some("tpu"), [10.0, 10.0, 200.0], Some(3.0)), "h".into(), 1, vec![]) {
        Fab::Unclassified(u) => assert!(u.reason.contains("harness")),
        other => panic!("{other:?}"),
    }
    match classify(&part("pad", Some("unobtainium"), [30.0, 30.0, 3.0], Some(1.0)), "p".into(), 1, vec![]) {
        Fab::Unclassified(u) => assert!(u.reason.contains("unobtainium")),
        other => panic!("{other:?}"),
    }
    match classify(&part("microswitch", Some("steel"), [20.0, 10.0, 6.0], Some(1.0)), "m".into(), 2, vec![]) {
        Fab::Unclassified(u) => assert!(u.reason.contains("bought component") && u.quantity == 2),
        other => panic!("{other:?}"),
    }
    assert!(matches!(classify(&part("motor-mount", Some("aluminum"), [40.0, 40.0, 5.0], Some(5.0)), "m".into(), 1, vec![]), Fab::Machined(_)));
}

#[test]
fn compound_part_names_use_head_noun_not_modifier() {
    // Fabricated housings/guards/trims/lids named after a bought component stay fabricated.
    for name in [
        "belt-guard",
        "belt-trim",
        "belt-guard-front",
        "camera-plate",
        "camera-back",
        "battery-top",
        "motor-end",
        "switch-housing",
        "sensor-hood",
        "bearing-block",
        "cable-guide",
        "plate-belt",
        "plate-motor",
        "bracket-camera",
        "mount-servo",
        "guard-chain",
    ] {
        let m = machined(classify(&part(name, Some("aluminum-6061"), [60.0, 20.0, 10.0], Some(6.0)), name.into(), 1, vec![]));
        assert_eq!(m.name, name);
    }
    // Bought components with prefixes, plurals, camelCase, glued indices, or positional/wrapper suffixes stay unclassified.
    for (name, expected) in [
        ("gt2-belt", "belt"),
        ("beltA", "belt"),
        ("drive-belts", "belt"),
        ("motor2", "motor"),
        ("motor-fl", "motor"),
        ("limitSwitch", "switch"),
        ("limit-switch-1", "switch"),
        ("limit-switches", "switch"),
        ("camera-module", "camera"),
        ("battery-pack", "battery"),
        ("carrier-pcb", "pcb"),
        ("wire-harness-rear", "harness"),
        ("motor-wires", "wire"),
    ] {
        match classify(&part(name, Some("aluminum-6061"), [30.0, 20.0, 5.0], Some(2.0)), name.into(), 1, vec![]) {
            Fab::Unclassified(u) => assert!(u.reason.contains(expected), "{name}: {}", u.reason),
            other => panic!("{name}: expected unclassified, got {other:?}"),
        }
    }
}

#[test]
fn densities_come_from_std_materials_first() {
    let (d, src) = material_density("aluminum-6061").unwrap();
    assert!((d - 2.70).abs() < 0.05 && src.contains("std/materials.ink"), "{d} {src}");
    let (d, src) = material_density("cf-nylon").unwrap();
    assert!((d - 1.15).abs() < 1e-9 && src.contains("typical"), "{d} {src}");
    assert!(material_density("unobtainium").is_none());
    assert_eq!(next_standard_thickness(3.0), 3.0);
    assert_eq!(next_standard_thickness(3.1), 3.175);
    assert_eq!(next_standard_thickness(6.2), 6.35);
}

#[test]
fn explicit_cnc_and_blind_pockets_and_polycarbonate_sheets_route_honestly() {
    // Explicit `(attr process "cnc")` on a thin plate must not be overridden into LaserCut.
    let mut base = part("baseplate", Some("aluminum-6061"), [270.0, 270.0, 6.35], Some(260.0));
    base.process = Some("cnc");
    assert_eq!(machined(classify(&base, "b".into(), 1, vec![])).process, FabProcess::CncMill);

    // Explicit `(attr process "cnc router")` on a polycarbonate hood sheet must not become SheetMetal.
    let mut hood = part("hood-sheet", Some("polycarbonate"), [180.0, 140.0, 48.0], Some(120.0));
    hood.process = Some("cnc router");
    assert_eq!(machined(classify(&hood, "h".into(), 1, vec![])).process, FabProcess::CncMill);

    // Even without an explicit process, polycarbonate named `hood-sheet` is never SheetMetal.
    let hood_no_proc = part("hood-sheet", Some("polycarbonate"), [180.0, 140.0, 48.0], Some(120.0));
    assert_eq!(machined(classify(&hood_no_proc, "h2".into(), 1, vec![])).process, FabProcess::CncMill);

    // Even without an explicit process, a thin metal plate with blind pockets routes to CncMill.
    let mut pocketed = part("bearing-plate", Some("aluminum-6061"), [270.0, 270.0, 6.35], Some(260.0));
    pocketed.has_blind_features = true;
    assert_eq!(machined(classify(&pocketed, "bp".into(), 1, vec![])).process, FabProcess::CncMill);

    // Swept chain loops and Dyneema ropes must never be misclassified as CNC-milled steel.
    let mut chain = part("chain-loop", None, [1048.0, 44.0, 8.0], Some(176.0));
    chain.material_note = Some("steel roller chain (bought, not machined)");
    assert!(matches!(classify(&chain, "ch".into(), 2, vec![]), Fab::Unclassified(_)));

    let mut rope = part("rope", None, [40.0, 40.0, 1200.0], Some(30.0));
    rope.material_note = Some("UHMWPE (Dyneema SK75), 12-strand");
    assert!(matches!(classify(&rope, "rp".into(), 1, vec![]), Fab::Unclassified(_)));
}

#[test]
fn inch_gauges_are_standard_sheet() {
    for (t, want) in [(2.032, 2.032), (2.0, 2.0), (2.01, 2.032), (1.016, 1.016), (1.27, 1.27), (2.286, 2.286), (2.54, 2.54), (3.1, 3.175), (6.2, 6.35)] {
        assert_eq!(next_standard_thickness(t), want, "{t}");
    }
    let mut p = part("panel", Some("5052-H32 aluminum"), [150.0, 120.0, 2.032], Some(36.6));
    p.process = Some("laser");
    let m = machined(classify(&p, "p".into(), 1, vec![]));
    assert_eq!(m.raw_stock_mm, [155.0, 125.0, 2.032]);
    assert!(m.stock_form.starts_with("2.032 mm sheet"), "{}", m.stock_form);
    assert_eq!(crate::types::markdown::dimensions(m.raw_stock_mm), "155.00 × 125.00 × 2.032");

    let mut leaf = part("leaf", Some("stainless-304"), [65.0, 35.0, 0.3], Some(0.3));
    leaf.process = Some("laser");
    leaf.material_note = Some("301 half-hard shim, 304 for density");
    let m = machined(classify(&leaf, "leaf".into(), 8, vec![]));
    assert_eq!(m.raw_stock_mm, [70.0, 40.0, 0.3]);
    assert_eq!(m.material_note.as_deref(), leaf.material_note);
}

#[test]
fn stock_notes_declare_sheet_bar_and_billet_sizes() {
    use Declared::*;
    for (note, want) in [
        ("3.2 mm 5052-H32 aluminum sheet, laser profile then drill/tap", Some(Sheet(3.2))),
        ("2.0 mm 5052-H32 aluminum sheet", Some(Sheet(2.0))),
        ("0.080 in 5052-H32 sheet", Some(Sheet(2.032))),
        ("0.080in 5052-H32 sheet", Some(Sheet(2.032))),
        ("1/2 in 7075-T6 plate, waterjet + 2 edge taps", Some(Sheet(12.7))),
        ("14 × 14 mm finished 6061-T6 bar", Some(Bar([14.0, 14.0]))),
        ("14x14mm 6061 square bar", Some(Bar([14.0, 14.0]))),
        ("6061-T6 bar, 70.5 × 12.5 × 8 mm", Some(Billet([70.5, 12.5, 8.0]))),
        ("6 x 20 x 150 mm strip", Some(Billet([6.0, 20.0, 150.0]))),
        // Profiles, cut lengths, and sizes with no stock form declare nothing.
        ("1.5 x 1.5 x 1/8 in 6061-T6 angle, cut 2.5 in, 6 holes", None),
        ("TTB-0069 1/2 in rounded hex, cut 31.5 mm, ends tapped #10-32", None),
        ("PTFE-2x4-100, 4 mm OD by 2 mm ID; cut twenty 4.4 mm sleeves from one 100 mm length", None),
        ("C932 bearing bronze, reamed to 12 mm", None),
        ("5052-H32 aluminum sheet", None),
    ] {
        assert_eq!(declared_stock(Some(note), None), want, "{note}");
    }
    assert_eq!(declared_stock(Some("6061 bar, 14 x 14 mm"), Some(2.032)), Some(Sheet(2.032)));
}

#[test]
fn declared_stock_sizes_raw_stock_only_when_it_holds_the_part() {
    // A milled tray from declared 3.2 mm sheet: no +6 mm billet allowance on its thickness.
    let mut tray = part("tray", Some("5052-H32 aluminum"), [484.0, 363.47, 3.2], Some(500.0));
    tray.process = Some("cnc");
    tray.stock = Some("3.2 mm 5052-H32 aluminum sheet, laser profile then drill/tap");
    let m = machined(classify(&tray, "t".into(), 1, vec![]));
    assert_eq!((m.process, m.raw_stock_mm), (FabProcess::CncMill, [490.0, 369.47, 3.2]));
    assert!(m.stock_form.starts_with("3.2 mm sheet (declared stock)"), "{}", m.stock_form);
    // `attr thickness` on a laser panel sizes the sheet too, and a nominal 1/8 in holds a 3.2 mm part.
    let mut panel = part("panel", Some("5052-H32 aluminum"), [150.0, 120.0, 2.032], Some(36.6));
    panel.process = Some("laser");
    panel.thickness_mm = Some(2.032);
    assert_eq!(machined(classify(&panel, "p".into(), 1, vec![])).raw_stock_mm, [155.0, 125.0, 2.032]);
    tray.stock = Some("1/8 in 5052 sheet");
    assert_eq!(machined(classify(&tray, "t".into(), 1, vec![])).raw_stock_mm, [490.0, 369.47, 3.175]);
    // A finished-size bar is cut to length; a billet is taken as given.
    let mut bar = part("guide", Some("6061-T6"), [14.0, 90.0, 14.0], Some(17.6));
    bar.process = Some("cnc");
    bar.stock = Some("14 × 14 mm finished 6061-T6 bar");
    let m = machined(classify(&bar, "b".into(), 1, vec![]));
    assert_eq!(m.raw_stock_mm, [14.0, 95.0, 14.0]);
    assert!(m.stock_form.contains("14 × 14 mm bar (declared stock), cut to length +5"), "{}", m.stock_form);
    let mut block = part("block", Some("6061-T6"), [8.0, 70.5, 12.5], Some(7.0));
    block.process = Some("cnc");
    block.stock = Some("6061-T6 bar, 70.5 × 12.5 × 8 mm");
    assert_eq!(machined(classify(&block, "b".into(), 1, vec![])).raw_stock_mm, [8.0, 70.5, 12.5]);
    // A slab is cut off a wide bar across its shortest side.
    bar.envelope_mm = [40.0, 10.0, 45.0];
    bar.stock = Some("50 x 50 mm 6061 square bar");
    assert_eq!(machined(classify(&bar, "b".into(), 1, vec![])).raw_stock_mm, [50.0, 15.0, 50.0]);
    // Declared stock smaller than the part is said and set aside: generic stock, never undersized.
    for (stock, envelope) in [("3.0 mm 5052 sheet", [484.0, 363.47, 3.2]), ("12 x 12 mm 6061 bar", [14.0, 90.0, 14.0]), ("6061 bar, 70 x 12.5 x 8 mm", [8.0, 70.5, 12.5])] {
        let mut p = part("thing", Some("6061-T6"), envelope, Some(10.0));
        p.process = Some("cnc");
        p.stock = Some(stock);
        let m = machined(classify(&p, "x".into(), 1, vec![]));
        assert_eq!(m.raw_stock_mm, envelope.map(|d| d + 6.0), "{stock}");
        assert!(m.classification_reason.contains("smaller than the measured part"), "{stock}: {}", m.classification_reason);
    }
}

#[test]
fn thick_waterjet_plate_is_a_plate_not_a_formed_part() {
    let mut p = part("hook", Some("aluminum-7075"), [130.0, 12.7, 88.0], Some(100.0));
    p.process = Some("waterjet");
    let m = machined(classify(&p, "h".into(), 1, vec![]));
    assert_eq!((m.process, m.raw_stock_mm), (FabProcess::LaserCut, [135.0, 12.7, 93.0]));
    assert!(m.raw_stock_mass_g.is_some(), "{m:?}");
}

#[test]
fn a_process_the_model_does_not_name_is_marked_assumed_and_says_how_to_settle_it() {
    // Material alone: still estimated as machined, but the process is an assumption with fixes.
    let wheel = part("wheel", Some("aluminum-6061"), [630.0, 630.0, 148.0], Some(498.0));
    let assumed = machined(classify(&wheel, "w".into(), 1, vec![]));
    assert!(assumed.process_inferred && assumed.process == FabProcess::CncMill);
    assert_eq!(assumed.fixes.iter().map(|f| f.route.as_str()).collect::<Vec<_>>(), ["make", "buy"]);
    assert!(assumed.fixes[0].add[0].starts_with("(attr process ") && assumed.fixes[1].add.iter().any(|a| a.starts_with("(attr sku ")));
    assert!(!assumed.fixes[0].add[0].contains("fdm"));
    for tag in ["cnc", "machining"] {
        let mut generic = wheel.clone();
        generic.fabrication = Some(tag);
        let m = machined(classify(&generic, "w".into(), 1, vec![]));
        assert!(m.process_inferred && m.process == FabProcess::CncMill && m.raw_stock_mm == assumed.raw_stock_mm);
    }
    // Density, a name hint, and a shape-chosen process are no statement of process either.
    let mut dense = part("thing", None, [30.0, 30.0, 30.0], Some(10.0));
    dense.density_g_cm3 = Some(7.8);
    let plate = part("side-plate", None, [200.0, 100.0, 3.0], None);
    let shaft = part("drive-shaft", Some("stainless-304"), [12.0, 12.0, 60.0], None);
    for p in [&dense, &plate, &shaft] {
        assert!(machined(classify(p, "p".into(), 1, vec![])).process_inferred, "{}", p.name);
    }

    // Naming the process keeps the same estimate and clears the mark.
    let mut stated = wheel.clone();
    stated.process = Some("cnc-mill");
    let stated = machined(classify(&stated, "w".into(), 1, vec![]));
    assert!(!stated.process_inferred && stated.fixes.is_empty());
    assert_eq!(
        (stated.process, stated.raw_stock_mm, stated.raw_stock_mass_g, stated.unit_mass_g),
        (assumed.process, assumed.raw_stock_mm, assumed.raw_stock_mass_g, assumed.unit_mass_g)
    );
    // So does `fabrication`, and a native folded sheet is its own statement.
    let mut fabricated = wheel.clone();
    fabricated.fabrication = Some("waterjet");
    let mut folded = part("tray", Some("aluminum-5052"), [200.0, 100.0, 30.0], None);
    (folded.sheet_flat_blank_mm, folded.thickness_mm, folded.sheet_bends) = (Some([260.0, 160.0]), Some(1.5), Some(4));
    let mut unmeasured = folded.clone();
    unmeasured.sheet_flat_blank_mm = None;
    for p in [&fabricated, &folded, &unmeasured] {
        let m = machined(classify(p, "p".into(), 1, vec![]));
        assert!(!m.process_inferred && m.fixes.is_empty(), "{}", p.name);
    }
}

#[test]
fn carbon_steel_uses_steel_density_and_sheet_metal_classification_not_carbon_fiber() {
    for mat in ["carbon steel", "black-oxide 1215 carbon steel", "low-carbon alloy steel"] {
        let (rho, _) = material_density(mat).unwrap_or_else(|| panic!("expected steel density for {mat}"));
        assert!(rho > 7.5 && rho < 8.1, "{mat} resolved to {rho} g/cm³ instead of steel");
    }
    let (cf_rho, _) = material_density("carbon-fiber").unwrap();
    assert!((cf_rho - 1.55).abs() < 0.05);

    let mut bracket = part("bracket-sheet", Some("carbon steel"), [100.0, 60.0, 1.5], Some(9.0));
    bracket.material_note = Some("bent 1.5 mm sheet");
    let m = machined(classify(&bracket, "cs".into(), 1, vec![]));
    assert_eq!(m.process, FabProcess::SheetMetal);
}

#[test]
fn a_polypropylene_sheet_is_not_sheet_metal() {
    let p = part("sheet", Some("polypropylene"), [50.0, 50.0, 2.0], Some(5.0));
    let line = machined(classify(&p, "p".into(), 1, vec![]));
    assert_eq!(line.material_class.as_deref(), Some("plastic"));
    assert_eq!(line.process, FabProcess::LaserCut);
}

#[test]
fn stock_is_read_from_supplier_descriptions() {
    for (description, class) in [
        ("1018 carbon steel", Some("metal")),
        ("Lexan polycarbonate 1/8in", Some("plastic")),
        ("birch plywood", Some("wood")),
        ("6061 plate", Some("metal")),
        ("steel and acrylic", None),
    ] {
        let mut p = part("sheet", Some(description), [50.0, 50.0, 2.0], Some(5.0));
        p.process = Some("laser-cut");
        let line = machined(classify(&p, "p".into(), 1, vec![]));
        assert_eq!(line.material_class.as_deref(), class, "{description}");
    }
}
