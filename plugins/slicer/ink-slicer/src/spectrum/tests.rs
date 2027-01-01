use super::*;
use serde_json::json;

// Deliberately synthetic. The display RGB values are misleading on purpose
// so using them in place of measured Lab breaks the test.
fn database() -> serde_json::Value {
    let row = |ratios, l, hex: &str| {
        json!({
            "mode": "CMYKW", "material": "PLA Palette", "source": "measured",
            "components": [{"key":"Black","rgb":"#000000"},{"key":"White","rgb":"#FFFFFF"}],
            "ratios": ratios, "measured_lab": [l,0,0], "measured_rgb": hex
        })
    };
    json!({"entries":[
        row([80,20], 20, "#CCCCCC"),
        row([20,80], 80, "#222222"),
        {"mode":"CMYKW","material":"PLA Basic","source":"measured"},
        {"mode":"CMYKW","material":"PLA Palette","source":"interpolated"},
        {"mode":"CMYW","material":"PLA Palette","source":"measured"}
    ]})
}

fn palette() -> Palette {
    Palette::parse(database().to_string().as_bytes()).unwrap()
}

#[test]
fn exact_spools_measured_lab_and_loaded_slot_order() {
    let mut loaded = BTreeMap::new();
    for (i, (_, hex)) in CMYKW.iter().enumerate() {
        let mut profile = SlotMaterialConfig::pla();
        profile.tray_info_idx = Some("GFA20".into());
        profile.color_hex = Some(hex.to_ascii_lowercase());
        loaded.insert(7 - i, profile);
    }
    let p = palette().with_loaded(&loaded).unwrap();
    for (i, (_, hex)) in CMYKW.iter().enumerate() {
        let hit = p.match_hex(hex).unwrap();
        assert_eq!(hit.recipe, [(7 - i, 100)]);
        assert_eq!(hit.delta_e, 0.0);
    }
    let dark = p.match_hex("#222222").unwrap();
    assert_eq!(dark.recipe, [(4, 80), (3, 20)]);
    assert_eq!(dark.rgb, [204; 3]);
    assert_eq!(p.match_hex("#CCCCCC").unwrap().recipe, [(4, 20), (3, 80)]);
    for s in ["#é1234", "#+10000", "#ffff", "ffffff"] {
        assert!(p.match_hex(s).is_err());
    }
    loaded.insert(9, loaded[&3].clone());
    assert!(palette().with_loaded(&loaded).is_err());
    loaded.remove(&9);
    loaded.get_mut(&3).unwrap().tray_info_idx = Some("GFA00".into());
    assert!(palette().with_loaded(&loaded).is_err());
}

#[test]
fn corrupt_recipes_are_not_printable() {
    for (key, bad) in [
        ("ratios", json!([20, 70])),
        ("ratios", json!([100, 0])),
        ("ratios", json!([30, 30, 40])),
        ("ratios", json!([20, 80])), // duplicate recipe
        (
            "components",
            json!([{"key":"Black","rgb":"#000000"},{"key":"Black","rgb":"#000000"}]),
        ),
        ("measured_lab", json!([101, 0, 0])),
    ] {
        let mut db = database();
        db["entries"][0][key] = bad;
        assert!(Palette::parse(db.to_string().as_bytes()).is_err());
    }
}

#[test]
fn placed_gradient_and_explicit_paint_have_exact_region_ownership() {
    let src = r#"
        (import "std")
        (def t1 (+ 0.5 (/ x 20)))
        (body tile (shape (box 20 6 2))
          (attr color (select y (vec t1 t1 t1) (vec 1 1 1))))
        (assembly root (instance sample tile (at (move 35 0 10))))
    "#;
    let s = palette()
        .quantize_str(src, "test", Path::new("."), None, 2)
        .unwrap();
    assert_eq!(s.part.zones.len(), 3);
    assert_eq!(s.recipes.len(), 3);
    for (i, zone) in s.part.zones.iter().enumerate() {
        assert_eq!(zone.slot, i);
    }
    for (x, y, expected) in [
        (26., -1., vec![(3, 80), (4, 20)]),
        (35., -1., vec![(3, 20), (4, 80)]),
        (43., -1., vec![(3, 20), (4, 80)]),
        (31., 0., vec![(4, 100)]),
        (31., 1., vec![(4, 100)]),
    ] {
        let recipes: Vec<_> = s
            .part
            .zones
            .iter()
            .zip(&s.recipes)
            .filter(|(zone, _)| zone.field.eval([x, y, 1.]) <= 0.)
            .map(|(_, recipe)| recipe)
            .collect();
        assert_eq!(recipes, [&expected], "x={x}, y={y}");
    }
    assert!(
        s.part
            .zones
            .iter()
            .all(|z| z.field.eval([24., 1., 1.]) > 0.)
    );
    assert!(MultiMaterialPart::from_ink_str(src, "test", Path::new("."), None).is_err());
}

#[test]
fn repeated_recipe_has_no_internal_seam() {
    let src = r#"(import "std")
        (def gray (+ 0.15 (/ z 100)))
        (body tile (shape (box 5 5 10)) (attr color (vec gray gray gray)))"#;
    let s = palette()
        .quantize_str(src, "tile", Path::new("."), None, 4)
        .unwrap();
    assert_eq!(s.recipes, [vec![(3, 80), (4, 20)]]);
    assert_eq!(s.part.zones.len(), 1);
    assert!(s.part.zones[0].field.eval([0., 0., 5.]) < 0.);
}

#[test]
fn spectrum_requires_paint_and_respects_material_constraints() {
    for attr in [
        "",
        "(attr color (vec 1 1 1)) (attr extruder 1)",
        r#"(attr color (vec 0 0 0)) (attr material "tpu")"#,
    ] {
        let src = format!(r#"(import "std") (body part (shape (box 1 1 1)) {attr})"#);
        assert!(matches!(
            palette().quantize_str(&src, "part", Path::new("."), None, 3),
            Err(SlicerError::InvalidConfig(_))
        ));
    }
}

#[test]
#[ignore = "set INK_PALETTE_RECIPES to the external Bambu Studio v02.09.02.65 JSON"]
fn published_palette_and_turbo_gradient() {
    let path = std::env::var_os("INK_PALETTE_RECIPES").unwrap();
    let palette = Palette::load(Path::new(&path)).unwrap();
    // Independent reference matcher over all published sRGB targets. Three
    // rounded display colors are closer to another sample's measured Lab.
    let mut changed = Vec::new();
    for s in &palette.swatches[CMYKW.len()..] {
        let [r, g, b] = s.rgb;
        let target = format!("#{r:02X}{g:02X}{b:02X}");
        let hit = palette.match_hex(&target).unwrap();
        if hit.rgb != s.rgb {
            let [r, g, b] = hit.rgb;
            changed.push(format!("{target} -> #{r:02X}{g:02X}{b:02X}"));
        } else {
            assert_eq!(hit.recipe, s.components);
        }
    }
    assert_eq!(
        changed,
        [
            "#0099C9 -> #009CCB",
            "#0095C7 -> #0099C9",
            "#F4D200 -> #F4D300"
        ]
    );
    let hit = palette.match_hex("#B1932F").unwrap();
    assert_eq!(hit.recipe, [(0, 15), (1, 15), (2, 70)]);
    assert!((hit.delta_e - 0.4214284843463462).abs() < 1e-9);
    assert_eq!(
        palette.match_hex("#FF0000").unwrap().recipe,
        [(1, 40), (2, 45), (4, 15)]
    );
    assert_eq!(
        palette.match_hex("#7F7F7F").unwrap().recipe,
        [(3, 40), (4, 60)]
    );
    let src = r#"(import "std")
        (body tile (shape (box 32 10 2)) (attr color (color-map x -16 16)))"#;
    let s = palette
        .quantize_str(src, "tile", Path::new("."), None, 8)
        .unwrap();
    assert!((2..=8).contains(&s.recipes.len()));
    let mut area = 0.;
    for zone in &s.part.zones {
        let field = &zone.field;
        let slice =
            crate::contour::SliceField2D::from_slice(field, field.focus_slice(1., 3.), 1., 0.1);
        assert!(!slice.is_empty(), "empty {}", zone.name);
        area += slice.c0_loops.iter().map(|c| c.signed_area).sum::<f64>();
    }
    assert!((area - 320.).abs() < 0.01, "combined area {area}");
    for i in -159..160 {
        let p = [i as f64 / 10., 0., 1.];
        assert_eq!(
            s.part
                .zones
                .iter()
                .filter(|z| z.field.eval(p) <= 0.)
                .count(),
            1,
            "{p:?}"
        );
    }
}

#[test]
fn disconnected_heights_balance_the_same_mix_independently() {
    let src = r##"(import "std")
        (body tile (shape (move (box 6 6 0.8) -6 0 0.4)) (attr color "#222222"))
        (body hill (shape (move (box 6 6 2.4) 6 0 1.2)) (attr color "#222222"))
        (body edge (shape (move (box 2 6 0.8) -2 0 0.4)) (attr color "#222222"))"##;
    let s = palette()
        .quantize_str(src, "test", Path::new("."), None, 2)
        .unwrap();
    assert_eq!(s.recipes, vec![vec![(3, 80), (4, 20)]; 2]);
    assert!(
        s.part
            .zones
            .iter()
            .any(|zone| zone.field.eval([-6., 0., 0.4]) < 0.
                && zone.field.eval([-2., 0., 0.4]) < 0.
                && zone.field.eval([6., 0., 0.4]) > 0.)
    );
}

#[test]
fn exact_paints_do_not_round_trip_through_lab() {
    let p = Palette::explicit_mixes(
        br##"[["#0099C9",[75,0,0,0,25]],["#0095C7",[80,0,0,0,20]],["#C9C5BC",[10,10,10,10,60]]]"##,
    )
    .unwrap();
    assert_eq!(p.match_hex("#0099C9").unwrap().recipe, [(0, 75), (4, 25)]);
    assert_eq!(p.match_hex("#0095c7").unwrap().recipe, [(0, 80), (4, 20)]);
    assert_eq!(p.match_hex("#C9C5BC").unwrap().recipe.len(), 5);
    assert!(p.match_hex("#0099C8").is_err());
    for bad in [
        r##"[["#FFFFFF",[5,5,5,5,80]]]"##,
        r##"[["#121212",[5,5,5,5,81]]]"##,
        r##"[["#111111",[1,2,3,4,90]],["#111111",[2,1,3,4,90]]]"##,
    ] {
        assert!(Palette::explicit_mixes(bad.as_bytes()).is_err());
    }
}

#[test]
fn optical_programs_follow_paint_and_sparse_tools() {
    let parse = |s: &str| {
        Palette::explicit_mixes(
            json!([["#123456", [0, 0, 50, 0, 50], s]])
                .to_string()
                .as_bytes(),
        )
    };
    for s in ["", "YY", "YKW", "YW*", "YW?", "yw"] {
        assert!(parse(s).is_err(), "{s}");
    }
    let p = parse("*WY").unwrap();
    let source = r##"(import "std")
        (body patch (shape (box 8 8 1)) (attr color "#123456"))"##;
    let mut m = p
        .quantize_str(source, "patch", Path::new("."), None, 2)
        .unwrap();
    let trays = crate::bambu_3mf::assign_palette_tools(&mut m.recipes).unwrap();
    assert_eq!(trays, [2, 4]);
    assert_eq!(m.optical_stacks[&0], [None, Some(1), Some(0)]);
    assert!(
        p.quantize_str(
            &source.replace("#123456", "#FFFFFF"),
            "patch",
            Path::new("."),
            None,
            2
        )
        .is_err()
    );
}

#[test]
fn solid_calibration_paint_still_gets_its_program() {
    let parse = |s: &str| {
        Palette::explicit_mixes(
            json!([["#5A0001", [0, 0, 0, 0, 100], s]])
                .to_string()
                .as_bytes(),
        )
    };
    let p = parse("WWWWWWWW").unwrap();
    let m = p
        .quantize_str(
            r##"(import "std")
        (body patch (shape (box 8 8 0.64)) (attr color "#5A0001"))"##,
            "white",
            Path::new("."),
            None,
            8,
        )
        .unwrap();
    assert_eq!(m.recipes, [vec![(4, 100)]]);
    assert_eq!(m.optical_stacks[&0], [Some(0); 8]);
    for s in ["", "*W", "WC", "W*"] {
        assert!(parse(s).is_err(), "{s}");
    }
}
