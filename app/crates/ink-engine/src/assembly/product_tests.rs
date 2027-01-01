//! How the parts of a model group into lines and catalog products, and what is said of them.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use super::*;
use crate::answers;
use crate::load::load_ink_exact;
use crate::model_mass::{MassStatus, PartMass, mass_summary};
use crate::viewer_mcp::InspectRequest;

/// A line of the parts list, as a client counts it: the parts of one `sku`, each product once.
pub(super) struct Line<'a> {
    /// Its first part, whose name and group are the line's.
    pub part: &'a Part,
    pub qty: usize,
    pub ids: Vec<&'a str>,
}

impl Line<'_> {
    fn mpn(&self) -> Option<&str> {
        self.part.product.as_ref().map(|pr| &pr.catalog).or(self.part.catalog.as_ref())?.mpn.as_deref()
    }
}

pub(super) fn lines(a: &Assembly) -> Vec<Line<'_>> {
    let mut out: Vec<Line> = Vec::new();
    let mut units = HashSet::new();
    for p in &a.parts {
        let new = usize::from(units.insert((p.sku.as_str(), p.product.as_ref().map_or(p.id.as_str(), |pr| pr.id.as_str()))));
        match out.iter_mut().find(|l| l.part.sku == p.sku) {
            Some(l) => {
                l.qty += new;
                l.ids.push(&p.id);
            }
            None => out.push(Line { part: p, qty: new, ids: vec![&p.id] }),
        }
    }
    out
}

fn opened(file: &Path) -> Assembly {
    let loaded = load_ink_exact(file, None, &ink_viewport::ink_open::BodyCache::new()).unwrap();
    std::sync::Arc::unwrap_or_clone(loaded.assembly)
}

fn written(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ink-engine-products-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (f, src) in files {
        std::fs::write(dir.join(f), src).unwrap();
    }
    dir.join("design.ink")
}

fn products_fixture() -> Assembly {
    opened(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../viewport/tests/ink/products/design.ink"))
}

/// The ids `viewer_inspect` colours for `query`.
fn coloured(a: &Assembly, query: &str) -> Vec<String> {
    let req = InspectRequest { part_colors: Some(BTreeMap::from([(query.into(), [1.0, 0.0, 0.0])])), ..Default::default() };
    answers::inspect_colors(&req, Some(a)).unwrap().unwrap().into_iter().map(|(id, _)| id).collect()
}

fn weighed(a: &Assembly, g: impl Fn(&str) -> Option<f64>) -> HashMap<String, PartMass> {
    a.parts.iter().filter_map(|p| Some((p.id.clone(), PartMass { mass_g: g(&p.id)?, center_mm: Some([0.0; 3]), rough: false }))).collect()
}

/// The whole mass of the parts in `focus`, every part weighing 1 g.
fn total(a: &Assembly, focus: Option<&str>) -> Option<f64> {
    mass_summary(a, focus, &weighed(a, |_| Some(1.0)), &HashSet::new()).total_g()
}

#[test]
fn catalog_parts_are_counted_and_said_by_number() {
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
    let a = from_placed_parts(
        Path::new("a.ink"),
        vec![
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
    let got: Vec<(&str, usize, Option<&str>)> = lines(&a).iter().map(|l| (l.part.name.as_str(), l.qty, l.part.catalog.as_ref().and_then(|c| c.part_number()))).collect();
    let want = [("Motor screw", 3, None), ("Bearing", 2, Some("MR105ZZ")), ("Bearing", 1, Some("MR105-2RS")), ("Bearing", 1, None), ("Caster", 1, Some("McMaster-Carr 2415T21"))];
    assert_eq!(got, want, "the screw named by its place joins the fasteners");

    let said = |id: &str| serde_json::to_value(answers::selected(&a, &HashMap::new(), id)).unwrap();
    let json = said("root/xy/motor-screw-0");
    assert_eq!(json["catalog_name"], "ISO 4762 M3×8 socket head cap screw");
    assert_eq!(json["frames"], serde_json::json!(["seat", "drive"]));
    assert_eq!(json["placed_on"], serde_json::json!(["root/xy/motor/housing"]));
    assert!(json.get("mpn").is_none() && json.get("manufacturer").is_none(), "{json}");
    let json = said("root/xy/front/bearing-low");
    assert_eq!((&json["mpn"], &json["manufacturer"]), (&serde_json::json!("MR105ZZ"), &serde_json::json!("Kitanihon Seiki / EZO")));
    let json = said("root/xy/idler/bearing");
    for k in ["mpn", "manufacturer", "catalog_name", "supplier_part", "frames", "placed_on"] {
        assert!(json.get(k).is_none(), "{k}: {json}");
    }
    let notes = answers::model_notes(&a, 0);
    assert!(notes.iter().any(|n| n.contains("7 of 8 parts are catalog parts")), "{notes:?}");
}

#[test]
fn identical_catalog_copies_are_one_line_whatever_their_name_turn_or_section() {
    let pin = Some(CatalogPart { mpn: Some("PIN-24".into()), manufacturer: Some("Acme".into()), name: Some("Dowel pin".into()), supplier: None });
    let supplier_with_maker = Some(CatalogPart { mpn: None, manufacturer: Some("Bosch".into()), name: Some("Ball transfer".into()), supplier: Some("McMaster-Carr 123".into()) });
    let a = from_placed_parts(
        Path::new("a.ink"),
        vec![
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
    let list = lines(&a);
    assert_eq!(list.iter().map(|l| (l.mpn(), l.qty)).collect::<Vec<_>>(), [(Some("PIN-24"), 3), (None, 1)]);
    assert_eq!(a.part("root/a/screw").unwrap().frames, ["top"]);
    assert_eq!(a.part("root/b/rail").unwrap().frames, ["bottom"]);
}

#[test]
fn materials_densities_and_sizes_tell_lines_apart() {
    type Row = (&'static str, Option<&'static str>, Option<f64>, [f32; 3]);
    let rows: [Row; 16] = [
        ("root/frame/bracket-left", Some("aluminum-6061"), Some(2700.0000000000005), [40.0, 20.0, 5.0]),
        ("root/frame/bracket-right", Some("petg"), Some(1270.0), [40.0, 20.0, 5.0]),
        ("root/gripper/jawA", Some("petg"), Some(1270.0), [25.0, 12.0, 8.0]),
        ("root/gripper/jawB", Some("petg"), Some(1270.0000000000002), [25.0, 12.0, 8.0]),
        ("root/frame/ballast-1", Some("steel"), Some(7800.0), [10.0, 10.0, 10.0]),
        ("root/frame/ballast-2", Some("steel"), Some(7850.0), [10.0, 10.0, 10.0]),
        ("root/gantry/gusset-1", Some("aluminum-6061"), Some(2700.0), [100.0, 20.0, 4.0]),
        ("root/gantry/gusset-2", Some("aluminum-6061"), Some(2700.0), [104.0, 20.0, 8.0]),
        ("root/xy/rail-1", Some("steel"), Some(7800.0), [12.0, 300.0, 8.0]),
        ("root/xy/rail-2", Some("steel"), Some(7850.0), [12.0, 400.0, 8.0]),
        ("root/frame/envelope-1", None, Some(0.0), [20.0, 20.0, 20.0]),
        ("root/frame/envelope-2", None, None, [20.0, 20.0, 20.0]),
        ("root/frame/bag-1", None, Some(1.20), [30.0, 30.0, 30.0]),
        ("root/frame/bag-2", None, Some(1.24), [30.0, 30.0, 30.0]),
        ("root/frame/weight-1", None, Some(7800.0), [15.0, 15.0, 15.0]),
        ("root/frame/weight-2", None, Some(7800.005), [15.0, 15.0, 15.0]),
    ];
    let placed = rows.iter().zip(1..).map(|(&(path, material, density_kg_m3, hi), body)| PlacedPart {
        path: path.into(),
        body,
        body_name: Some(format!("b{body}")),
        material: material.map(Into::into),
        density_kg_m3,
        hi,
        ..Default::default()
    });
    let a = from_placed_parts(Path::new("a.ink"), placed.collect(), None);
    let list = lines(&a);
    assert_eq!(list.len(), 15, "only the jaws, alike to a density's last bits, are one line");
    let of = |name: &str| list.iter().filter(|l| l.part.name.starts_with(name)).map(|l| (l.part.name.as_str(), l.qty, l.part.density_kg_m3)).collect::<Vec<_>>();
    assert_eq!(of("Jaw"), [("Jaw", 2, Some(1270.0))]);
    assert_eq!(of("Bag"), [("Bag", 1, Some(1.2)), ("Bag", 1, Some(1.24))]);
    assert_eq!(of("Weight"), [("Weight", 1, Some(7800.0)), ("Weight", 1, Some(7800.005))]);
    assert_eq!(of("Envelope"), [("Envelope", 1, Some(0.0)), ("Envelope", 1, None)], "0 kg/m³ is a density");
    assert_eq!(of("Gusset").iter().map(|l| l.0).collect::<Vec<_>>(), ["Gusset · 100 mm", "Gusset · 104 mm"], "alike but for their length: told by it");
    assert_eq!(of("Rail").iter().map(|l| l.0).collect::<Vec<_>>(), ["Rail · 300 mm", "Rail · 400 mm"], "their densities differ too");
    let said = answers::selected(&a, &HashMap::new(), "root/frame/envelope-1");
    assert_eq!(said.density_kg_m3, Some(0.0));
    let said = answers::selected(&a, &HashMap::new(), "root/frame/bracket-left");
    assert_eq!((said.material.as_deref(), said.density_kg_m3), (Some("aluminum-6061"), Some(2700.0000000000005)));
    assert!(answers::model_notes(&a, 0).iter().any(|n| n.contains("declared materials and static densities are shown")));
}

#[test]
fn the_parts_list_counts_products_not_bodies() {
    let a = products_fixture();
    let list = lines(&a);
    let mut got: Vec<(Option<&str>, usize, usize)> = list.iter().map(|l| (l.mpn(), l.qty, l.ids.len())).collect();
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
    got.sort();
    want.sort();
    assert_eq!(got, want);
    let motors = list.iter().find(|l| l.mpn() == Some("MOTOR-1") && l.qty == 4).unwrap();
    assert_eq!((motors.part.group.as_str(), motors.part.name.as_str()), ("Motors", "Motor"));
    for frame in ["mount", "tap-0", "shaft"] {
        assert!(motors.ids.iter().any(|id| a.part(id).unwrap().frames.iter().any(|f| f == frame)), "{frame}");
    }
}

#[test]
fn a_product_is_said_weighed_and_coloured_whole() {
    let a = products_fixture();
    let masses = weighed(&a, |id| Some(if id.ends_with("rotor") { 30.0 } else { 250.0 }));
    let said = answers::selected(&a, &masses, "root/motorB/rotor");
    let motor = said.product.unwrap();
    assert_eq!((said.part.as_str(), motor.id.as_str(), motor.mpn.as_deref(), motor.mass_g), ("root/motorB/rotor", "root/motorB", Some("MOTOR-1"), Some(280.0)));
    assert_eq!(motor.parts, ["root/motorB/housing", "root/motorB/rotor"]);
    assert_eq!(answers::products(&a, None, &masses).len(), 10);
    assert!(answers::model_notes(&a, 0).iter().any(|n| n.contains("the parts list counts products")));
    assert_eq!(coloured(&a, "product:root/wheel-l/(hex pin)"), ["root/wheel-l/hex", "root/wheel-l/pin"]);

    let mut some = masses;
    some.remove("root/motorB/rotor");
    assert_eq!(answers::selected(&a, &some, "root/motorB/housing").product.unwrap().mass_g, None, "never its housing's alone");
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
    let list = lines(&a);
    let of = |mpn: &str| list.iter().filter(|l| l.mpn() == Some(mpn)).map(|l| (l.part.group.as_str(), l.part.name.as_str(), l.qty, l.ids.len())).collect::<Vec<_>>();
    assert_eq!(of("STEPPER-1"), [("Motors", "Motor", 2, 4)]);
    assert!(!a.parts.iter().any(|p| p.name.contains("Housing") || p.name.contains("Rotor")));
    assert_eq!(of("SCREW-1").iter().map(|l| l.2).collect::<Vec<_>>(), [8], "the eight screws in the two motors' taps are one line");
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
fn a_product_placed_piece_by_piece_is_found_whole_and_its_id_is_never_a_parts() {
    let design = |name: &str, custom: &str| {
        let src = format!(
            "(import \"std\")\n(import \"motor.ink\" as m)\n(body custom (shape (box 5 5 5)) (attr density 1g/cm3))\n\
             (assembly root (instance housing m.housing) (instance rotor m.uniquely-named-rotor (at (move 100 0 0)))\n{custom})"
        );
        opened(&written(name, &[LOOSE_MOTOR[0], LOOSE_MOTOR[1], ("design.ink", &src)]))
    };
    // A body a loop names as the product's id was once named: the id is still the product's alone.
    let shadow = "(for id (vec \"(housing rotor)\") (instance $id custom (at (move 300 0 0))))";
    for (name, custom, other) in [("loose", "(instance housing+rotor custom (at (move 250 0 0)))", "root/housing+rotor"), ("shadow", shadow, "root/(housing rotor)")] {
        let a = design(name, custom);
        let products = answers::products(&a, None, &HashMap::new());
        assert_eq!(products.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["product:root/(housing rotor)"], "{name}");
        let id = &products[0].id;
        assert!(a.parts.iter().all(|p| p.id != *id && p.path != *id), "{name}");
        assert_eq!(coloured(&a, id), ["root/housing", "root/rotor"], "{name}");
        assert_eq!(answers::selected(&a, &HashMap::new(), "root/rotor").product.unwrap().parts, ["root/housing", "root/rotor"], "{name}");
        assert_eq!((coloured(&a, other), answers::selected(&a, &HashMap::new(), other).product), (vec![other.to_owned()], None), "{name}");
    }
}

#[test]
fn exact_part_and_product_ids_with_trailing_space_win_over_trimmed_ids() {
    let design = |name: &str, spaced: &str| {
        let src = format!(
            "(import \"std\")\n(import \"motor.ink\" as m)\n(body custom (shape (box 5 5 5)))\n\
             (assembly root (instance motor m.root)\n(for id (vec \"motor \") (instance $id {spaced} (at (move 300 0 0)))))"
        );
        opened(&written(name, &[LOOSE_MOTOR[0], LOOSE_MOTOR[1], ("design.ink", &src)]))
    };
    let a = design("trailing-space-part", "custom");
    assert_eq!(a.find("root/motor").unwrap(), ["root/motor/shell", "root/motor/core"]);
    assert_eq!(coloured(&a, "root/motor "), ["root/motor "]);

    let a = design("trailing-space-product", "m.root");
    assert_eq!(answers::selected(&a, &HashMap::new(), "root/motor /shell").product.unwrap().id, "root/motor ");
    assert_eq!(coloured(&a, "root/motor "), ["root/motor /shell", "root/motor /core"]);
}

const HIDDEN: &str = "(import \"std\")\n(body block (shape (box 10 10 10)))\n(body hidden (shape (max (box 4 4 4) (neg (box 20 20 20)))) (attr mass 7g))\n";

#[test]
fn a_body_not_drawn_leaves_its_own_subsystems_mass_unknown_and_no_others() {
    let sub = |extra: &str| {
        format!(
            "(assembly deep (instance hidden hidden))\n(assembly a (instance deep deep))\n(assembly b (instance block block))\n(assembly sub (instance a a) (instance b b (at (move 20 0 0))) {extra})\n"
        )
    };
    let root = "(assembly root (instance sub sub) (instance hidden hidden (at (move 50 0 0))))";
    let beside =
        "(assembly a (instance block block) (instance hidden hidden))\n(assembly b (instance block block))\n(assembly sub (instance a a) (instance b b (at (move 20 0 0))))\n";
    let deeper = "(assembly deep (instance hidden hidden))\n(assembly inner (instance block block))\n(assembly a (instance deep deep))\n\
                  (assembly b (instance block block) (instance inner inner (at (move 20 0 0))))\n(assembly sub (instance a a) (instance b b (at (move 20 0 0))))\n";
    for (name, design, b_g) in
        [("beside-a-drawn-one", beside, 1.0), ("alone-in-a", &sub("(instance c b (at (move 40 0 0)))"), 1.0), ("b-the-only-drawn", &sub(""), 1.0), ("b-drawn-deeper", deeper, 2.0)]
    {
        let a = opened(&written(name, &[("design.ink", &format!("{HIDDEN}{design}{root}"))]));
        assert_eq!(a.undrawn.len(), 2, "{name}");
        let ids: Vec<&str> = a.subsystems.iter().map(|s| s.id.as_str()).collect();
        assert!(ids.contains(&"a") && ids.contains(&"b"), "{name}: {ids:?}");
        assert_eq!((total(&a, None), total(&a, Some("a")), total(&a, Some("b"))), (None, None, Some(b_g)), "{name}");
    }
    let a = opened(&written("undrawn-own", &[("design.ink", &format!("{HIDDEN}(assembly root (instance block block) (instance hidden hidden (at (move 50 0 0))))"))]));
    assert_eq!(a.undrawn.iter().map(|u| u.path.as_str()).collect::<Vec<_>>(), ["root/hidden"]);
    let sum = mass_summary(&a, None, &weighed(&a, |_| Some(1.0)), &HashSet::new());
    assert_eq!((sum.parts, sum.weighed, sum.total_g()), (2, 1, None));
}

#[test]
fn a_mass_says_what_it_leaves_out() {
    let a = test_robot();
    let drive = |id: &str| if id.contains("rail") { 100.0 } else { 25.0 };
    let masses = weighed(&a, |id| (id != "root/arm/claw-roller").then(|| if id.contains("drivetrain") { drive(id) } else { 5.0 }));
    let done = MassStatus::Done(Some(0.0));
    let say = |status: &MassStatus, focus, unbounded: &HashSet<String>| answers::mass_answer(status, mass_summary(&a, focus, &masses, unbounded), &a);

    let (mass, note) = say(&done, None, &HashSet::new());
    let mass = mass.unwrap();
    assert_eq!((mass.status.as_str(), mass.parts, mass.weighed_parts, mass.total_g, mass.weighed_g, mass.center_of_mass_mm), ("done", 11, 10, None, Some(320.0), None));
    let note = note.unwrap();
    assert!(note.starts_with("1 of 11 parts in focus have no density") && note.ends_with("The parts weighed were weighed at t = 0 s."), "{note}");
    let (mass, note) = say(&done, Some("drivetrain"), &HashSet::new());
    let mass = mass.unwrap();
    assert_eq!((mass.total_g, mass.weighed_g, mass.center_of_mass_mm), (Some(300.0), None, Some([0.0; 3])));
    assert!(note.unwrap().contains("at t = 0 s"));
    let note = say(&done, None, &HashSet::from(["root/arm/claw-roller".to_owned()])).1.unwrap();
    assert!(note.contains("unbounded") && !note.contains("no density"), "{note}");

    for (status, label, words) in [
        (MassStatus::Weighing, Some("weighing"), "in the background"),
        (MassStatus::Failed("no bodies\nat line 3".into()), Some("failed"), "ink mass could not weigh the parts: no bodies"),
        (MassStatus::NoCli, None, "ink CLI, which was not found"),
    ] {
        let (mass, note) = say(&status, None, &HashSet::new());
        assert_eq!(mass.map(|m| m.status).as_deref(), label);
        assert!(note.as_ref().unwrap().contains(words) && !note.as_ref().unwrap().contains("line 3"), "{note:?}");
    }

    let sum = crate::model_mass::MassSummary { parts: 5, weighed: 2, unbounded: 1, undrawn: 1, ..Default::default() };
    let still = Assembly { time_span: (0.0, 0.0), ..a.clone() };
    let every = "3 of 5 parts in focus were not weighed (1 have no density, listed by `ink mass` under without_mass; 1 are unbounded; 1 are not drawn, so not counted), so mass.total_g is null and mass.weighed_g is the other 2 alone.";
    assert_eq!(answers::mass_answer(&MassStatus::Done(None), sum, &still).1.as_deref(), Some(every));
}
