use super::*;

#[test]
fn the_parts_list_and_the_selected_parts_commands() {
    let (mut c, seen) = core("parts");
    open(&mut c, "a.ink").unwrap();
    let wheels = c.state.bom().iter().position(|l| l.sku == "wheel").unwrap();
    let mut got = Vec::new();
    for _ in 0..5 {
        c.choose_line(wheels);
        got.push(c.state.selection.as_ref().unwrap().part_id.clone());
    }
    assert_eq!(got, ["root/drivetrain/wheel-1", "root/drivetrain/wheel-2", "root/drivetrain/wheel-3", "root/drivetrain/wheel-4", "root/drivetrain/wheel-1"]);
    c.choose_line(999);
    c.toggle_solo_selected();
    assert_eq!(c.solo.as_ref().map(Vec::len), Some(4));
    c.toggle_solo_selected();
    assert!(c.solo.is_none() && seen.borrow().solo.is_none());
    c.view_preset(VpViewPreset::Top);
    assert_eq!(c.view, Some(VpViewPreset::Top));
    c.frame_selected();
    assert_eq!(c.view, None, "framed: off the standard view");
    c.toggle_solo_selected();
    c.drop_selection();
    assert!(c.solo.is_none() && c.state.selection.is_none());
}

#[test]
fn catalog_parts_are_counted_searched_and_said_by_number() {
    use crate::assembly::{CatalogPart, PlacedPart, catalog_label};
    use crate::state::filter_bom;

    let (mut c, seen) = core("catalog-parts");
    open(&mut c, "a.ink").unwrap();
    let file = c.state.assembly.file.clone();
    let cat = |mpn: Option<&str>, maker: Option<&str>, name: &str, supplier: Option<&str>| {
        Some(CatalogPart { mpn: mpn.map(Into::into), manufacturer: maker.map(Into::into), name: Some(name.into()), supplier: supplier.map(Into::into) })
    };
    let m3x8 = cat(None, None, "ISO 4762 M3×8 socket head cap screw", None);
    let bearing = cat(Some("MR105ZZ"), Some("Kitanihon Seiki / EZO"), "MR105ZZ deep-groove ball bearing, 5×10×4 mm", None);
    let other = cat(Some("MR105-2RS"), Some("Acme"), "MR105-2RS sealed bearing, 5×10×4 mm", None);
    let caster = cat(None, None, "McMaster-Carr 2415T21 ball transfer unit", Some("McMaster-Carr 2415T21"));
    let frames = |f: &[&str]| f.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let part = |path: &str, body: u32, body_name: &str, hi: [f32; 3], catalog: &Option<CatalogPart>, f: &[&str]| PlacedPart {
        path: path.into(),
        body,
        body_name: Some(body_name.into()),
        hi,
        color: [0.5; 3],
        catalog: catalog.clone(),
        frames: frames(f),
        ..Default::default()
    };
    let mut screw_on = part("root/xy/motor-screw-0", 1, "s3.part", [3.0, 3.0, 8.0], &m3x8, &["seat", "drive"]);
    screw_on.placed_on = vec!["root/xy/motor/housing".into()];
    let asm = assembly::from_parts(
        &file,
        &[
            screw_on,
            part("root/xy/motor-screw-1", 1, "s3.part", [3.0, 3.0, 8.0], &m3x8, &["seat", "drive"]),
            part("root/xy/toolhead/base-A-start-0", 7, "bolt.part", [3.0, 3.0, 8.0], &m3x8, &["seat", "drive"]),
            part("root/xy/front/bearing-low", 2, "b5.bearing", [10.0, 10.0, 4.0], &bearing, &["load"]),
            part("root/xy/front/bearing-high", 2, "b5.bearing", [10.0, 10.0, 4.0], &bearing, &["load"]),
            part("root/xy/rear/bearing", 3, "b6.bearing", [10.0, 10.0, 4.0], &other, &["load"]),
            part("root/xy/idler/bearing", 4, "bearing", [10.0, 10.0, 4.0], &None, &[]),
            part("root/base/caster", 5, "c.unit", [17.0, 17.0, 20.0], &caster, &["mount", "tap-0", "tap-1", "tap-2", "tap-3"]),
        ],
        None,
    );
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(asm));
    c.tick(0.016);

    let bom = c.state.bom();
    let lines: Vec<(&str, usize, Option<&str>)> = bom.iter().map(|l| (l.name.as_str(), l.qty, l.catalog.as_ref().and_then(|c| c.part_number()))).collect();
    assert_eq!(
        lines,
        [("Bearing", 2, Some("MR105ZZ")), ("Bearing", 1, Some("MR105-2RS")), ("Bearing", 1, None), ("Caster", 1, Some("McMaster-Carr 2415T21")), ("Motor screw", 3, None)],
        "{bom:#?}"
    );
    let screws = bom.iter().find(|l| l.name == "Motor screw").unwrap();
    assert_eq!((screws.catalog.as_ref(), &screws.frames), (m3x8.as_ref(), &frames(&["seat", "drive"])), "the copy named by its place joins the fasteners");
    assert_eq!(bom[2].catalog, None);

    let found = |q: &str| filter_bom(bom, q).iter().map(|(_, l)| l.catalog.as_ref().and_then(|c| c.part_number()).unwrap_or(&l.name).to_owned()).collect::<Vec<_>>();
    assert_eq!(found("mr105zz"), ["MR105ZZ"]);
    assert_eq!(found("EZO"), ["MR105ZZ"]);
    assert_eq!(found("2415T21"), ["McMaster-Carr 2415T21"]);
    assert_eq!(found("socket head"), ["Motor screw"], "catalog words");
    assert_eq!(found("tap-2"), ["McMaster-Carr 2415T21"], "a frame's name");
    assert_eq!(found("load acme"), ["MR105-2RS"], "every word, across frames and maker");

    assert_eq!(catalog_label(bearing.as_ref().unwrap()).as_deref(), Some("MR105ZZ · Kitanihon Seiki / EZO"));
    assert_eq!(catalog_label(caster.as_ref().unwrap()).as_deref(), Some("McMaster-Carr 2415T21"), "a supplier's number says no maker");
    assert_eq!(catalog_label(m3x8.as_ref().unwrap()), None, "a standard part has no number");

    c.select(Some("root/xy/motor-screw-0"));
    let st = ask(&mut c, ViewerCall::State);
    let json = serde_json::to_value(st.selection.as_ref().unwrap()).unwrap();
    assert_eq!(json["catalog_name"], "ISO 4762 M3×8 socket head cap screw");
    assert_eq!(json["frames"], serde_json::json!(["seat", "drive"]));
    assert_eq!(json["placed_on"], serde_json::json!(["root/xy/motor/housing"]));
    assert!(json.get("mpn").is_none() && json.get("manufacturer").is_none(), "{json}");
    assert!(st.notes.iter().any(|n| n.contains("7 of 8 parts are catalog parts")), "{:?}", st.notes);
    c.select(Some("root/xy/front/bearing-low"));
    let json = serde_json::to_value(ask(&mut c, ViewerCall::State).selection.unwrap()).unwrap();
    assert_eq!((&json["mpn"], &json["manufacturer"]), (&serde_json::json!("MR105ZZ"), &serde_json::json!("Kitanihon Seiki / EZO")));
    c.select(Some("root/xy/idler/bearing"));
    let json = serde_json::to_value(ask(&mut c, ViewerCall::State).selection.unwrap()).unwrap();
    for k in ["mpn", "manufacturer", "catalog_name", "supplier_part", "frames", "placed_on"] {
        assert!(json.get(k).is_none(), "{k}: {json}");
    }
}

#[test]
fn many_frames_are_said_in_short() {
    use crate::assembly::summarize_frames;
    let f = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(summarize_frames(&f(&["mount", "tap-0", "tap-1", "tap-2", "tap-3", "shaft"]), 6), "mount, tap-0…3, shaft");
    assert_eq!(summarize_frames(&f(&["tap-0", "bottom-tap-0", "tap-1", "bottom-tap-1"]), 6), "tap-0, tap-1, bottom-tap-0, bottom-tap-1");
    assert_eq!(summarize_frames(&f(&["hole-0", "hole-2", "hole-7"]), 6), "hole-* ×3", "not a run");
    assert_eq!(summarize_frames(&f(&["rear-pin-a", "front-pin-a", "tap-10", "tap-11", "tap-12"]), 6), "rear-pin-a, front-pin-a, tap-10…12");
    assert_eq!(summarize_frames(&f(&["load"]), 6), "load");
    assert_eq!(summarize_frames(&f(&["a", "b", "c", "d"]), 2), "a, b, +2 more");
    assert_eq!(summarize_frames(&f(&["m3", "m5"]), 6), "m3, m5");
    let forty: Vec<String> = (0..40).map(|i| format!("slot-{i}")).collect();
    assert_eq!(summarize_frames(&forty, 6), "slot-0…39");
    assert_eq!(summarize_frames(&[], 6), "");
    assert_eq!(summarize_frames(&f(&["t0", "t1", "t18446744073709551615"]), 6), "t* ×3");
    assert_eq!(summarize_frames(&f(&["tap-01", "tap-02", "tap-03"]), 6), "tap-01…03");
    assert_eq!(summarize_frames(&f(&["tap-01", "tap-02"]), 6), "tap-01, tap-02");
    assert_eq!(summarize_frames(&f(&["tap-01", "tap-2", "tap-03"]), 6), "tap-* ×3");
    assert_eq!(summarize_frames(&f(&["tap-9", "tap-10", "tap-11"]), 6), "tap-9…11");
}

#[test]
fn identical_catalog_copies_merge_across_aliases_rotation_sections_and_keep_frames_searchable() {
    use crate::assembly::{CatalogPart, PlacedPart};
    use crate::state::filter_bom;

    let (mut c, seen) = core("catalog-merge");
    open(&mut c, "a.ink").unwrap();
    let file = c.state.assembly.file.clone();
    let pin = Some(CatalogPart { mpn: Some("PIN-24".into()), manufacturer: Some("Acme".into()), name: Some("Dowel pin".into()), supplier: None });
    let supplier_with_maker = Some(CatalogPart { mpn: None, manufacturer: Some("Bosch".into()), name: Some("Ball transfer".into()), supplier: Some("McMaster-Carr 123".into()) });
    let asm = assembly::from_parts(
        &file,
        &[
            PlacedPart {
                path: "root/a/screw".into(),
                body: 1,
                body_name: Some("root/a/screw".into()),
                def_key: Some("pin(len=24)".into()),
                local_size: [6.0, 6.0, 24.0],
                hi: [6.0, 6.0, 24.0],
                color: [0.5; 3],
                catalog: pin.clone(),
                frames: vec!["top".into()],
                ..Default::default()
            },
            PlacedPart {
                path: "root/b/rail".into(),
                body: 2,
                body_name: Some("root/b/rail".into()),
                def_key: Some("pin(len=24)".into()),
                local_size: [6.0, 6.0, 24.0],
                hi: [21.2, 21.2, 6.0],
                color: [0.5; 3],
                catalog: pin.clone(),
                frames: vec!["bottom".into()],
                ..Default::default()
            },
            PlacedPart {
                path: "root/c/dowel".into(),
                body: 3,
                body_name: Some("root/c/dowel".into()),
                def_key: Some("pin(len=24)".into()),
                local_size: [6.0, 6.0, 24.0],
                hi: [6.0, 6.0, 24.0],
                color: [0.5; 3],
                catalog: pin.clone(),
                frames: vec!["top".into()],
                ..Default::default()
            },
            PlacedPart {
                path: "root/base/ball".into(),
                body: 4,
                body_name: Some("m.ball".into()),
                def_key: Some("ball".into()),
                local_size: [10.0, 10.0, 10.0],
                hi: [10.0, 10.0, 10.0],
                color: [0.5; 3],
                catalog: supplier_with_maker.clone(),
                ..Default::default()
            },
        ],
        None,
    );
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(asm));
    c.tick(0.016);

    let bom = c.state.bom();
    assert_eq!(bom.len(), 2, "all three PIN-24 copies must collapse into one BOM row: {bom:#?}");
    let pin_line = bom.iter().find(|l| l.catalog == pin).unwrap();
    assert_eq!(pin_line.qty, 3);
    assert_eq!(pin_line.frames, ["top", "bottom"], "grouped line keeps union of frames for search");
    assert_eq!(filter_bom(bom, "top").len(), 1);
    assert_eq!(filter_bom(bom, "bottom").len(), 1);
    assert_eq!(c.state.assembly.part("root/a/screw").unwrap().frames, ["top"]);
    assert_eq!(c.state.assembly.part("root/b/rail").unwrap().frames, ["bottom"]);
    assert_eq!(filter_bom(bom, "Bosch").len(), 1);
    assert_eq!(filter_bom(bom, "McMaster-Carr 123").len(), 1);
}

fn opened(file: &Path) -> assembly::Assembly {
    let o = ink_viewport::ink_open::open(file, &ink_viewport::ink_open::Options { seconds: 0.0, boxes: 0, grid: 60.0, fit: false, ..Default::default() }).unwrap();
    let placed: Vec<assembly::PlacedPart> = o
        .labels
        .iter()
        .enumerate()
        .map(|(i, label)| {
            let body = o.dump.instances[i].body;
            let (info, b) = (&o.body_info[body as usize], &o.dump.bodies[body as usize]);
            assembly::PlacedPart {
                path: label.clone(),
                body,
                body_name: Some(info.name.clone()),
                def_key: Some(info.def_key.clone()),
                local_size: std::array::from_fn(|k| b.hi[k] - b.lo[k]),
                material: info.material.clone(),
                density_kg_m3: info.density_kg_m3,
                catalog: info.catalog.clone(),
                frames: info.frames.clone(),
                placed_on: o.placed_on[i].clone(),
                product: o.products[i].clone(),
                ..Default::default()
            }
        })
        .collect();
    let mut a = assembly::from_parts(file, &placed, None);
    a.what = o.what.clone();
    a.set_undrawn(&o.undrawn);
    a
}

fn products_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../viewport/tests/ink/products/design.ink")
}

#[test]
fn the_parts_list_counts_products_not_bodies() {
    let a = opened(&products_fixture());
    let s = crate::state::AppState::new(a);
    let lines: Vec<(Option<&str>, usize, usize)> = s.bom().iter().map(|l| (l.catalog.as_ref().and_then(|c| c.mpn.as_deref()), l.qty, l.part_ids.len())).collect();
    let mut want = vec![
        (Some("MOTOR-1"), 4, 8),
        (Some("MOTOR-1"), 3, 3),
        (Some("MOTOR-1"), 1, 1),
        (Some("HEX-1"), 4, 8),
        (Some("BOX-1"), 1, 4),
        (Some("GEARBOX-1"), 1, 2),
        (Some("GEARBOX-1"), 1, 1),
        (Some("BEARING-1"), 1, 1),
        (None, 1, 1),
    ];
    let mut got = lines.clone();
    got.sort();
    want.sort();
    assert_eq!(got, want, "{:#?}", s.bom().iter().map(|l| (&l.group, &l.name, l.qty, &l.units)).collect::<Vec<_>>());
    let motors = s.bom().iter().find(|l| l.qty == 4 && l.part_ids.len() == 8 && l.catalog.as_ref().and_then(|c| c.mpn.as_deref()) == Some("MOTOR-1")).unwrap();
    assert_eq!((motors.group.as_str(), motors.name.as_str()), ("Motors", "Motor"));
    assert_eq!(motors.units[1], ["root/motorB/housing", "root/motorB/rotor"]);
    assert!(["mount", "tap-0", "shaft"].iter().all(|f| motors.frames.iter().any(|g| g == f)), "{:?}", motors.frames);
    for q in ["MOTOR-1", "acme motor", "rotor", "shaft", "tap-0"] {
        assert!(crate::state::filter_bom(s.bom(), q).iter().any(|(_, l)| l.sku == motors.sku), "{q}");
    }
    let hex = crate::state::filter_bom(s.bom(), "HEX-1");
    assert_eq!(hex.len(), 1);
    assert_eq!(hex[0].1.units[3], ["root/pair/hex-2", "root/pair/pin-2"]);
    let n: usize = s.bom().iter().map(|l| l.part_ids.len()).sum();
    assert_eq!(n, s.assembly.parts.len());
}

#[test]
fn a_products_mass_is_all_its_bodies_or_none() {
    use crate::state::{MassStatus, PartMass, mass_label};
    let a = opened(&products_fixture());
    let mut s = crate::state::AppState::new(a);
    let ids: Vec<String> = s.assembly.parts.iter().map(|p| p.id.clone()).collect();
    let pm = |g: f64| PartMass { mass_g: g, center_mm: Some([0.0; 3]), rough: false };
    let mass = |id: &str| {
        if id.ends_with("housing") {
            250.0
        } else if id.ends_with("rotor") {
            30.0
        } else {
            10.0
        }
    };
    let all: std::collections::HashMap<String, PartMass> = ids.iter().map(|id| (id.clone(), pm(mass(id)))).collect();
    s.set_masses(MassStatus::Done(None), all.clone(), Default::default());
    let total: f64 = ids.iter().map(|id| mass(id)).sum();
    let motors = |s: &crate::state::AppState| s.bom().iter().find(|l| l.name == "Motor").unwrap().clone();
    let m = motors(&s);
    assert_eq!((m.mass_g, m.total_mass_g()), (Some(280.0), Some(4.0 * 280.0)));
    assert_eq!(m.mass_text(), Some((Some("280 g each".into()), "1.12 kg".into())));
    assert_eq!(s.mass_of(&s.assembly.unit("root/motorB/rotor")), Some(280.0));
    let summed: f64 = s.bom().iter().map(|l| l.weighed_g).sum();
    assert!((summed - total).abs() < 1e-9 && (s.mass_summary().total_g().unwrap() - total).abs() < 1e-9, "no body twice, none dropped");
    assert_eq!(mass_label(&s.mass_status, s.bom(), 0), crate::assembly::format_mass(total));

    let mut some = all;
    some.remove("root/motorB/rotor");
    s.set_masses(MassStatus::Done(None), some, Default::default());
    let m = motors(&s);
    assert_eq!((m.qty, m.weighed, m.weighed_g, m.mass_g, m.mass_text()), (4, 3, 3.0 * 280.0, None, None));
    assert_eq!(s.mass_of(&s.assembly.unit("root/motorB/housing")), None, "never its housing's alone");
    let units: usize = s.bom().iter().map(|l| l.qty).sum();
    assert_eq!(mass_label(&s.mass_status, s.bom(), 0), crate::assembly::format_mass(total - 280.0).map(|g| format!("{g} ({}/{units} parts)", units - 1)));
    assert_eq!(s.mass_summary().total_g(), None);
}

#[test]
fn a_product_is_selected_framed_and_shown_whole() {
    use ink_agent::viewer_mcp::ViewerState;
    let (mut c, seen) = core("products");
    let mut a = opened(&products_fixture());
    a.file = c.project.join("a.ink");
    seen.borrow_mut().file = Some(a.file.clone());
    seen.borrow_mut().events.push_back(ViewEvent::Loaded(a));
    c.tick(0.016);
    let pm = |g: f64| crate::state::PartMass { mass_g: g, center_mm: Some([0.0; 3]), rough: false };
    let masses = c.state.assembly.parts.iter().map(|p| (p.id.clone(), pm(if p.id.ends_with("rotor") { 30.0 } else { 250.0 }))).collect();
    c.state.set_masses(crate::state::MassStatus::Done(None), masses, Default::default());

    c.select(Some("root/motorB/rotor"));
    assert_eq!(seen.borrow().selected.last().unwrap(), &["root/motorB/housing", "root/motorB/rotor"]);
    assert_eq!(c.state.selected_unit(), ["root/motorB/housing", "root/motorB/rotor"]);
    c.frame_selected();
    assert_eq!(seen.borrow().framed.last().map(String::as_str), Some("root/motorB"), "the motor, not its rotor");
    let line = c.state.bom().iter().position(|l| l.name == "Motor").unwrap();
    let mut got = Vec::new();
    for _ in 0..4 {
        c.choose_line(line);
        got.push(c.state.selection.as_ref().unwrap().part_id.clone());
    }
    assert_eq!(got, ["root/motor-0/housing", "root/motor-1/housing", "root/motorA/housing", "root/motorB/housing"]);
    c.toggle_solo_selected();
    assert_eq!(c.solo.as_ref().map(Vec::len), Some(8), "every motor's housing and rotor");
    c.toggle_solo_selected();

    c.select(Some("root/motorB/rotor"));
    let st: ViewerState = ask(&mut c, ViewerCall::State);
    let p = st.selection.as_ref().and_then(|s| s.product.as_ref()).unwrap();
    assert_eq!(
        (p.id.as_str(), p.parts.as_slice(), p.mpn.as_deref(), p.mass_g),
        ("root/motorB", &["root/motorB/housing".to_string(), "root/motorB/rotor".to_string()][..], Some("MOTOR-1"), Some(280.0))
    );
    assert_eq!(st.selection.as_ref().unwrap().part, "root/motorB/rotor");
    assert_eq!(st.products.len(), 10, "{:?}", st.products.iter().map(|p| &p.id).collect::<Vec<_>>());
    assert!(st.notes.iter().any(|n| n.contains("the parts list counts products")));
    let req = c.state.send("this").unwrap();
    assert_eq!(req.selection_product.as_deref(), Some("root/motorB"));

    let st = ask(&mut c, |tx| {
        ViewerCall::Inspect(
            InspectRequest { part_colors: Some(std::collections::BTreeMap::from([("product:root/wheel-l/(hex pin)".into(), [1.0, 0.0, 0.0])])), ..Default::default() },
            tx,
        )
    })
    .unwrap();
    assert_eq!(st.colored_parts, 2);
    c.select(Some("root/wheel-l/pin"));
    assert_eq!(c.state.selected_unit(), ["root/wheel-l/hex", "root/wheel-l/pin"]);
}

/// Two steppers as a gantry places them (each the catalog's two-body `drive`, a housing and a
/// rotor its angle turns, at an angle the motion works out), with screws in their taps and a
/// pulley on each shaft: one line of two motors, never a line of housings and one of rotors.
/// (A rotor a supply voltage parameterises, as a catalog stepper's is, is still the one rotor.)
const GANTRY: [(&str, &str); 5] = [
    (
        "STEPPER-1.ink",
        "(import \"std\")\n(def spec (read-json \"STEPPER-1.json\"))\n\
         (body motor (shape (box 42 42 40)) (attr spec spec) (frame mount (at)) (frame shaft (at (move 0 0 24))))\n\
         (assembly root (attr mass (* 1g (get spec \"mass-g\"))) (instance motor motor))\n\
         (body housing (shape (box 42 42 34)) (frame mount (at)) (frame tap-0 (at (move -15.5 -15.5 0))) (frame tap-1 (at (move 15.5 -15.5 0)))\
         (frame tap-2 (at (move -15.5 15.5 0))) (frame tap-3 (at (move 15.5 15.5 0))))\n\
         (body (rotor (volts 24)) (shape (cylinder-z 2.5 24)) (attr supply-V volts) (attr spec spec) (frame shaft (at (move 0 0 24))))\n\
         (assembly (drive (angle 0) (volts 24)) (attr mass (* 1g (get spec \"mass-g\")))\n\
           (instance housing housing)\n\
           (instance rotor (rotor volts) (frame-of housing) (turn z angle))\n\
           (frame mount (frame-of housing mount))\n\
           (for i (range 4) (frame tap-$i (frame-of housing tap-$i)))\n\
           (frame shaft (frame-of rotor shaft)))",
    ),
    ("STEPPER-1.json", r#"{"name": "STEPPER-1 Acme NEMA 17 stepper motor, 40 mm body", "manufacturer": "Acme", "mpn": "STEPPER-1", "family": "nema-stepper", "mass-g": 280}"#),
    ("SCREW-1.ink", "(import \"std\")\n(def spec (read-json \"SCREW-1.json\"))\n(body part (shape (cylinder-z 1.5 8)) (attr spec spec))"),
    ("SCREW-1.json", r#"{"name": "SCREW-1 M3x8 socket head cap screw", "manufacturer": "Acme", "mpn": "SCREW-1", "family": "iso4762", "mass-g": 1}"#),
    (
        "design.ink",
        "(import \"std\")\n(import \"STEPPER-1.ink\" as motor)\n(import \"SCREW-1.ink\" as s3)\n(param R 6.4)\n\
         (body pulley (shape (cylinder-z 6 16)) (attr density 2.7g/cm3))\n\
         (body plate (shape (box 400 400 5)) (attr density 1.2g/cm3))\n\
         (assembly root (instance plate plate)\n\
           (instance motorB (motor.drive (+ (rad->deg (/ 10 R)) 30)) (at (rot-z -90) (move -175 255 30)))\n\
           (for i (range 4) (instance motor-screwB-$i s3.part (at (frame-of motorB tap-$i))))\n\
           (instance pulleyB pulley (at (move 0 0 -7) (frame-of motorB shaft)))\n\
           (instance motorA (motor.drive (- (rad->deg (/ 20 R)) 180)) (at (rot-z 90) (move 175 305 50)))\n\
           (for i (range 4) (instance motor-screwA-$i s3.part (at (frame-of motorA tap-$i))))\n\
           (instance pulleyA pulley (at (move 0 0 -7) (frame-of motorA shaft))))",
    ),
];

#[test]
fn a_gantrys_steppers_are_two_motors() {
    let a = opened(&written("gantry", &GANTRY));
    let s = crate::state::AppState::new(a);
    let steppers: Vec<_> = s.bom().iter().filter(|l| l.catalog.as_ref().and_then(|c| c.mpn.as_deref()) == Some("STEPPER-1")).collect();
    assert_eq!(steppers.len(), 1, "{:#?}", s.bom().iter().map(|l| (&l.group, &l.name, l.qty, &l.part_ids)).collect::<Vec<_>>());
    assert_eq!((steppers[0].group.as_str(), steppers[0].name.as_str(), steppers[0].qty, steppers[0].part_ids.len()), ("Motors", "Motor", 2, 4));
    assert!(!s.bom().iter().any(|l| l.name.contains("Housing") || l.name.contains("Rotor")));
    let screws: Vec<_> = s.bom().iter().filter(|l| l.catalog.as_ref().and_then(|c| c.mpn.as_deref()) == Some("SCREW-1")).collect();
    assert_eq!((screws.len(), screws.first().map(|l| l.qty)), (1, Some(8)), "the eight screws in the two motors' taps are one line");
}

fn written(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ink-app-products-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (f, src) in files {
        std::fs::write(dir.join(f), src).unwrap();
    }
    dir.join("design.ink")
}

fn shown(c: &mut AppCore, seen: &Rc<RefCell<Seen>>, a: assembly::Assembly, mass: impl Fn(&str) -> Option<f64>, unbounded: &[&str]) {
    seen.borrow_mut().file = Some(a.file.clone());
    seen.borrow_mut().events.push_back(ViewEvent::Loaded(a));
    c.tick(0.016);
    let masses =
        c.state.assembly.parts.iter().filter_map(|p| Some((p.id.clone(), crate::state::PartMass { mass_g: mass(&p.id)?, center_mm: Some([0.0; 3]), rough: false }))).collect();
    c.state.set_masses(crate::state::MassStatus::Done(None), masses, unbounded.iter().map(|u| u.to_string()).collect());
}

const LOOSE_MOTOR: [(&str, &str); 2] = [
    (
        "motor.ink",
        "(import \"std\")\n(def spec (read-json \"motor.json\"))\n(body housing (shape (box 12 12 8)) (attr density 1g/cm3) (frame bolt (at)))\n\
         (body uniquely-named-rotor (shape (cylinder-x 1.2 10)) (attr density 1g/cm3) (frame spindle (at)))\n\
         (assembly root (instance shell housing) (instance core uniquely-named-rotor (at (move 0 0 20))))",
    ),
    ("motor.json", r#"{"mpn": "MOTOR", "manufacturer": "Workshop"}"#),
];

#[test]
fn a_product_placed_piece_by_piece_is_framed_found_and_coloured_whole() {
    let design = written(
        "loose",
        &[
            LOOSE_MOTOR[0],
            LOOSE_MOTOR[1],
            (
                "design.ink",
                "(import \"std\")\n(import \"motor.ink\" as m)\n(body custom (shape (box 5 5 5)) (attr density 1g/cm3))\n\
                 (assembly root (instance housing m.housing) (instance rotor m.uniquely-named-rotor (at (move 100 0 0)))\n\
                   (instance housing+rotor custom (at (move 250 0 0))))",
            ),
        ],
    );
    let (mut c, seen) = core("products-loose");
    shown(&mut c, &seen, opened(&design), |_| Some(1.0), &[]);
    c.select(Some("root/rotor"));
    assert_eq!(seen.borrow().selected.last().unwrap(), &["root/housing", "root/rotor"]);
    c.frame_selected();
    assert_eq!(seen.borrow().framed_box.last().unwrap(), &["root/housing", "root/rotor"], "both bodies' box, not the housing alone");
    assert!(seen.borrow().framed.is_empty(), "{:?}", seen.borrow().framed);

    let line = |q: &str| crate::state::filter_bom(c.state.bom(), q).into_iter().map(|(_, l)| l.part_ids.clone()).collect::<Vec<_>>();
    assert_eq!(line("uniquely-named-rotor"), [["root/housing", "root/rotor"]]);

    let st = c.viewer_state();
    assert_eq!(st.products.len(), 1);
    let id = st.products[0].id.clone();
    assert_eq!(id, "product:root/(housing rotor)");
    assert!(c.state.assembly.part(&id).is_none(), "no part's id is the product's");
    let st =
        ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { part_colors: Some(std::collections::BTreeMap::from([(id.clone(), [1.0, 0.0, 0.0])])), ..Default::default() }, tx))
            .unwrap();
    assert_eq!(st.colored_parts, 2);
    let coloured: Vec<String> = seen.borrow().part_colors.iter().map(|(p, _)| p.clone()).collect();
    assert_eq!(coloured, ["root/housing", "root/rotor"]);
    assert!(c.show_part(&id));
    assert_eq!(seen.borrow().framed_box.last().unwrap(), &["root/housing", "root/rotor"]);
}

#[test]
fn a_product_is_counted_whole_whatever_the_focus() {
    let (mut c, seen) = core("products-scope");
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../viewport/tests/ink/products/BOX-1.ink");
    shown(&mut c, &seen, opened(&file), |id| (id != "root/cover").then_some(2.5), &["root/cover"]);
    c.focus(Some("internals"));
    let all = ["root/internals/housing", "root/internals/slipper", "root/internals/left-yoke", "root/internals/right-yoke", "root/cover"];
    let line = c.state.bom()[0].clone();
    assert_eq!(c.state.bom().len(), 1);
    assert_eq!((line.qty, line.part_ids.as_slice(), line.total_mass_g(), line.unbounded), (1, &all.map(String::from)[..], None, 1));
    let st = c.viewer_state();
    assert_eq!((st.products[0].parts.as_slice(), st.products[0].mass_g), (&all.map(String::from)[..], None));
    assert_eq!(st.mass.as_ref().and_then(|m| m.total_g), None);
    c.select(Some("root/internals/housing"));
    c.toggle_solo_selected();
    assert_eq!(seen.borrow().solo.as_deref(), Some(&all.map(String::from)[..]));
    shown(&mut c, &seen, opened(&file), |_| Some(2.5), &[]);
    c.focus(Some("internals"));
    assert_eq!(c.state.bom()[0].total_mass_g(), Some(12.5));
}

#[test]
fn a_product_or_model_with_a_body_not_drawn_has_no_whole_mass() {
    let hidden = "(body hidden (shape (max (box 4 4 4) (neg (box 20 20 20)))) (attr mass 7g))";
    let design = written(
        "undrawn",
        &[
            ("design.json", r#"{"mpn": "MOTOR"}"#),
            (
                "design.ink",
                &format!(
                    "(import \"std\")\n(def spec (read-json \"design.json\"))\n(body shell (shape (box 10 10 10)) (attr density 1g/cm3))\n\
                     (body rotor (shape (box 5 5 5)) (attr density 1g/cm3))\n{hidden}\n\
                     (assembly root (instance shell shell) (instance rotor rotor (at (move 20 0 0))) (instance hidden hidden))"
                ),
            ),
        ],
    );
    let (mut c, seen) = core("products-undrawn");
    shown(&mut c, &seen, opened(&design), |id| Some(if id.ends_with("shell") { 1.0 } else { 0.125 }), &[]);
    let st = c.viewer_state();
    assert_eq!(st.products.len(), 1);
    let p = &st.products[0];
    assert_eq!((p.parts.len(), p.undrawn.as_slice(), p.mass_g), (2, &["root/hidden".to_string()][..], None));
    assert_eq!(st.mass.as_ref().and_then(|m| m.total_g), None, "never 1.125 g as the whole");
    let note = "1 of 3 parts in focus are not drawn by the view, so their masses are not counted and mass.total_g is null and mass.weighed_g is the other 2 alone.";
    assert_eq!(st.notes.last().map(String::as_str), Some(note), "the hidden body declares its mass: it is undrawn, not without density");
    let sum = crate::state::MassSummary { parts: 5, weighed: 2, unbounded: 1, undrawn: 1, ..c.state.mass_summary() };
    let note = crate::answers::mass_answer(&c.state.mass_status, sum, &c.state.assembly).1.unwrap();
    assert_eq!(
        note,
        "3 of 5 parts in focus were not weighed (1 have no density, listed by `ink mass` under without_mass; 1 are unbounded; 1 are not drawn, so not counted), so mass.total_g is null and mass.weighed_g is the other 2 alone."
    );
    // A subtotal of a moving model says the moment its parts were weighed at, which the playhead need not be.
    let moving = crate::assembly::Assembly { time_span: (0.0, 1.0), ..c.state.assembly.clone() };
    let note = crate::answers::mass_answer(&crate::state::MassStatus::Done(Some(1.0)), sum, &moving).1.unwrap();
    assert!(note.ends_with("and mass.weighed_g is the other 2 alone. The parts weighed were weighed at t = 1 s."), "{note}");
    assert!(!crate::answers::mass_answer(&crate::state::MassStatus::Done(None), sum, &c.state.assembly).1.unwrap().contains("t ="));
    assert_eq!(c.state.bom()[0].total_mass_g(), None);
    let label = crate::state::mass_label(&c.state.mass_status, c.state.bom(), c.state.undrawn_alone());
    assert!(label.as_deref().is_none_or(|l| !l.ends_with(" g")), "{label:?}");

    let design = written(
        "undrawn-own",
        &[(
            "design.ink",
            &format!(
                "(import \"std\")\n(body block (shape (box 10 10 10)) (attr density 1g/cm3))\n{hidden}\n(assembly root (instance block block) (instance hidden hidden (at (move 50 0 0))))"
            ),
        )],
    );
    let (mut c, seen) = core("products-undrawn-own");
    shown(&mut c, &seen, opened(&design), |_| Some(1.0), &[]);
    assert_eq!(c.state.assembly.undrawn.iter().map(|u| u.path.as_str()).collect::<Vec<_>>(), ["root/hidden"]);
    let sum = c.state.mass_summary();
    assert_eq!((sum.parts, sum.weighed, sum.total_g()), (2, 1, None));
    let g = crate::assembly::format_mass(1.0).unwrap();
    assert_eq!(crate::state::mass_label(&c.state.mass_status, c.state.bom(), c.state.undrawn_alone()), Some(format!("{g} (1/2 parts)")));
}

#[test]
fn a_body_not_drawn_leaves_its_own_subsystems_mass_unknown_and_no_others() {
    let design = written(
        "scope-undrawn",
        &[(
            "design.ink",
            "(import \"std\")\n(body block (shape (box 10 10 10)))\n(body hidden (shape (max (box 4 4 4) (neg (box 20 20 20)))))\n\
             (assembly a (instance block block) (instance hidden hidden))\n(assembly b (instance block block))\n\
             (assembly sub (instance a a) (instance b b (at (move 20 0 0))))\n(assembly root (instance sub sub) (instance hidden hidden (at (move 50 0 0))))",
        )],
    );
    let (mut c, seen) = core("scope-undrawn");
    shown(&mut c, &seen, opened(&design), |_| Some(1.0), &[]);
    assert_eq!(c.state.assembly.undrawn.len(), 2);
    let total = |c: &AppCore| c.viewer_state().mass.and_then(|m| m.total_g);
    let label = |c: &AppCore| crate::state::mass_label(&c.state.mass_status, c.state.bom(), c.state.undrawn_alone());
    let one = crate::assembly::format_mass(1.0);
    assert_eq!(total(&c), None);
    c.focus(Some("a"));
    assert_eq!(c.viewer_state().focus.as_deref(), Some("a"));
    assert_eq!(total(&c), None, "never a's block alone as all of a");
    assert_ne!(label(&c), one);
    c.focus(Some("b"));
    assert_eq!(total(&c), Some(1.0));
    assert_eq!(label(&c), one);
}

#[test]
fn a_products_id_is_never_a_body_a_loop_names() {
    let design = written(
        "shadow",
        &[
            LOOSE_MOTOR[0],
            LOOSE_MOTOR[1],
            (
                "design.ink",
                "(import \"std\")\n(import \"motor.ink\" as m)\n(body custom (shape (box 5 5 5)) (attr density 1g/cm3))\n\
                 (assembly root (instance housing m.housing) (instance rotor m.uniquely-named-rotor (at (move 100 0 0)))\n\
                   (for id (vec \"(housing rotor)\") (instance $id custom (at (move 300 0 0)))))",
            ),
        ],
    );
    let (mut c, seen) = core("products-shadow");
    shown(&mut c, &seen, opened(&design), |_| Some(1.0), &[]);
    let custom = "root/(housing rotor)";
    assert!(c.state.assembly.part(custom).is_some());
    let st = c.viewer_state();
    assert_eq!(st.products.len(), 1);
    let id = st.products[0].id.clone();
    assert_ne!(id, custom);
    assert!(c.state.assembly.parts.iter().all(|p| p.id != id && p.path != id), "{id} is a part's too");
    let st =
        ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { part_colors: Some(std::collections::BTreeMap::from([(id.clone(), [1.0, 0.0, 0.0])])), ..Default::default() }, tx))
            .unwrap();
    assert_eq!(st.colored_parts, 2);
    let coloured: Vec<String> = seen.borrow().part_colors.iter().map(|(p, _)| p.clone()).collect();
    assert_eq!(coloured, ["root/housing", "root/rotor"]);
    c.select(Some("root/housing"));
    let st = c.viewer_state();
    let p = st.selection.as_ref().and_then(|s| s.product.as_ref()).unwrap();
    assert_eq!((p.id.as_str(), p.parts.as_slice()), (id.as_str(), &["root/housing".to_string(), "root/rotor".to_string()][..]));
    c.select(Some(custom));
    let st = c.viewer_state();
    let s = st.selection.as_ref().unwrap();
    assert_eq!((s.part.as_str(), s.product.as_ref()), (custom, None));
}

#[test]
fn undrawn_only_subsystems_stay_focusable_and_single_drawn_sibling_keeps_its_mass() {
    let model = |name: &str, extra_sibling: &str| {
        written(
            name,
            &[(
                "design.ink",
                &format!(
                    "(import \"std\")\n(body block (shape (box 10 10 10)))\n(body hidden (shape (max (box 4 4 4) (neg (box 20 20 20)))))\n\
                     (assembly deep (instance hidden hidden))\n(assembly a (instance deep deep))\n(assembly b (instance block block))\n\
                     (assembly sub (instance a a) (instance b b (at (move 20 0 0))) {extra_sibling})\n\
                     (assembly root (instance sub sub) (instance hidden hidden (at (move 50 0 0))))"
                ),
            )],
        )
    };
    let total = |c: &AppCore| c.viewer_state().mass.and_then(|m| m.total_g);
    let label = |c: &AppCore| crate::state::mass_label(&c.state.mass_status, c.state.bom(), c.state.undrawn_alone());

    let (mut c, seen) = core("undrawn-only-a");
    shown(&mut c, &seen, opened(&model("undrawn-only-a", "(instance c b (at (move 40 0 0)))")), |_| Some(1.0), &[]);
    assert_eq!(total(&c), None);
    c.focus(Some("b"));
    assert_eq!((c.viewer_state().focus.as_deref(), total(&c)), (Some("b"), Some(1.0)));
    c.focus(Some("a"));
    assert_eq!((c.viewer_state().focus.as_deref(), total(&c)), (Some("a"), None));
    assert_eq!(label(&c).as_deref(), Some("Mass unknown"));

    let (mut c, seen) = core("single-drawn-b");
    shown(&mut c, &seen, opened(&model("single-drawn-b", "")), |_| Some(1.0), &[]);
    assert_eq!(total(&c), None);
    c.focus(Some("b"));
    assert_eq!((c.viewer_state().focus.as_deref(), total(&c)), (Some("b"), Some(1.0)));
    c.focus(Some("a"));
    assert_eq!((c.viewer_state().focus.as_deref(), total(&c)), (Some("a"), None));

    let deeper = written(
        "deeper-drawn-b",
        &[(
            "design.ink",
            "(import \"std\")\n(body block (shape (box 10 10 10)))\n(body hidden (shape (max (box 4 4 4) (neg (box 20 20 20)))))\n\
             (assembly deep (instance hidden hidden))\n(assembly inner (instance block block))\n\
             (assembly a (instance deep deep))\n(assembly b (instance block block) (instance inner inner (at (move 20 0 0))))\n\
             (assembly sub (instance a a) (instance b b (at (move 20 0 0))))\n\
             (assembly root (instance sub sub) (instance hidden hidden (at (move 100 0 0))))",
        )],
    );
    let (mut c, seen) = core("deeper-drawn-b");
    shown(&mut c, &seen, opened(&deeper), |_| Some(1.0), &[]);
    assert_eq!(total(&c), None);
    c.focus(Some("b"));
    assert_eq!((c.viewer_state().focus.as_deref(), total(&c)), (Some("b"), Some(2.0)));
    c.focus(Some("a"));
    assert_eq!((c.viewer_state().focus.as_deref(), total(&c)), (Some("a"), None));
    assert_eq!(label(&c).as_deref(), Some("Mass unknown"));
}

#[test]
fn exact_part_and_product_ids_with_trailing_space_win_over_trimmed_ids() {
    let design = written(
        "trailing-space-part",
        &[
            LOOSE_MOTOR[0],
            LOOSE_MOTOR[1],
            (
                "design.ink",
                "(import \"std\")\n(import \"motor.ink\" as m)\n(body custom (shape (box 5 5 5)))\n\
                 (assembly root (instance motor m.root)\n\
                   (for id (vec \"motor \") (instance $id custom (at (move 300 0 0)))))",
            ),
        ],
    );
    let (mut c, seen) = core("trailing-space-part");
    shown(&mut c, &seen, opened(&design), |_| Some(1.0), &[]);
    assert_eq!(c.state.assembly.find("root/motor").unwrap().ids, ["root/motor/shell", "root/motor/core"]);
    ask(&mut c, |tx| {
        ViewerCall::Inspect(InspectRequest { part_colors: Some(std::collections::BTreeMap::from([("root/motor ".into(), [1.0, 0.0, 0.0])])), ..Default::default() }, tx)
    })
    .unwrap();
    assert_eq!(seen.borrow().part_colors.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), ["root/motor "]);

    let design = written(
        "trailing-space-product",
        &[
            LOOSE_MOTOR[0],
            LOOSE_MOTOR[1],
            (
                "design.ink",
                "(import \"std\")\n(import \"motor.ink\" as m)\n\
                 (assembly root (instance motor m.root)\n\
                   (for id (vec \"motor \") (instance $id m.root (at (move 300 0 0)))))",
            ),
        ],
    );
    let (mut c, seen) = core("trailing-space-product");
    shown(&mut c, &seen, opened(&design), |_| Some(1.0), &[]);
    c.select(Some("root/motor /shell"));
    let selected = c.viewer_state().selection.unwrap().product.unwrap();
    assert_eq!(selected.id, "root/motor ");
    ask(&mut c, |tx| {
        ViewerCall::Inspect(InspectRequest { part_colors: Some(std::collections::BTreeMap::from([(selected.id.clone(), [1.0, 0.0, 0.0])])), ..Default::default() }, tx)
    })
    .unwrap();
    assert_eq!(seen.borrow().part_colors.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), ["root/motor /shell", "root/motor /core"]);
}
