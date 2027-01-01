use super::product_tests::lines;
use super::*;

fn labels(l: &[&str]) -> Vec<String> {
    l.iter().map(|s| s.to_string()).collect()
}

#[test]
fn nested_paths_make_subsystems() {
    let a = from_labels(Path::new("bots/ridge.ink"), &labels(&["root.arm.beam", "root/arm/claw", "root.intake.roller-1", "root.intake.roller-2", "root.pin"]), Some((0.0, 3.0)));
    assert_eq!(a.name, "ridge");
    let subs: Vec<_> = a.subsystems.iter().map(|s| (s.id.as_str(), s.name.as_str())).collect();
    assert_eq!(subs, [("arm", "Arm"), ("intake", "Intake"), (WHOLE, "Other parts")]);
    assert_eq!(a.part("root/arm/claw").unwrap().subsystem, "arm", "the kernel's paths use /");
    let beam = a.part("root.arm.beam").unwrap();
    assert_eq!((beam.name.as_str(), beam.subsystem.as_str()), ("beam", "arm"));
    assert_eq!(a.part("root.pin").unwrap().subsystem, WHOLE);
    assert_eq!(a.part("root.intake.roller-1").unwrap().sku, a.part("root.intake.roller-2").unwrap().sku);
    assert_eq!(a.time_span, (0.0, 3.0));
}

#[test]
fn flat_names_are_one_assembly() {
    let a = from_labels(Path::new("assembly.ink"), &labels(&["left", "right", "pin", "lens"]), None);
    assert_eq!(a.subsystems.len(), 1);
    assert_eq!((a.subsystems[0].id.as_str(), a.subsystems[0].name.as_str()), (WHOLE, "assembly"));
    assert_eq!(a.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["left", "right", "pin", "lens"]);
    assert_eq!(a.time_span, (0.0, 0.0));
    let one = from_labels(Path::new("block.ink"), &labels(&["block"]), None);
    assert_eq!(one.parts[0].name, "block");
}

#[test]
fn same_paths_stay_unique_and_empty_paths_are_named() {
    let a = from_labels(Path::new("x.ink"), &labels(&["plate", "plate", ""]), None);
    let ids: Vec<_> = a.parts.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["plate", "plate#2", "part 2"]);
}

fn placed(path: &str, body: u32) -> PlacedPart {
    PlacedPart { path: path.into(), body, lo: [0.0; 3], hi: [10.0, 20.0, 5.0], color: [1.0, 0.5, 0.0], ..Default::default() }
}

#[test]
fn a_printer_reads_as_sections_of_counted_parts() {
    let parts = [
        placed("root/xy/fixed/frame/side-1", 1),
        placed("root/xy/fixed/frame/side1", 1),
        placed("root/xy/fixed/frame/corner-LR", 2),
        placed("root/xy/fixed/frame/corner-RF", 2),
        placed("root/xy/fixed/frame/corner-foot-washer-LR", 3),
        placed("root/xy/fixed/frame/corner-foot-washer-RR", 3),
        placed("root/xy/fixed/frame/corner-foot-washer-RF", 3),
        placed("root/xy/fixed/frame/corner-foot-washer-LF", 3),
        placed("root/xy/fixed/frame/corner-upright-washer-LF", 3),
        placed("root/xy/fixed/rail-screw-190-0", 4),
        placed("root/xy/fixed/rail-screw190-1", 4),
        placed("root/xy/toolhead/base-A-start-0", 4),
        placed("root/xy/motorA/housing", 10),
        PlacedPart { path: "root/xy/fixed/rail-190".into(), body: 11, lo: [0.0; 3], hi: [12.0, 400.0, 8.0], color: [0.7; 3], ..Default::default() },
        PlacedPart { path: "root/xy/gantry/rail".into(), body: 12, lo: [0.0; 3], hi: [350.0, 12.0, 8.0], color: [0.7; 3], ..Default::default() },
        placed("root/xy/beltA", 5),
        placed("root/xy/beltB", 6),
        placed("root/xy/frontA/bearing-low", 7),
        placed("root/xy/frontB/bearing-high", 7),
        placed("root/xy/gantry/beam", 8),
        placed("root/hotend/fan", 9),
    ];
    let a = from_placed_parts(Path::new("demo.ink"), parts.to_vec(), Some((0.0, 12.0)));
    let lines: Vec<(String, String, usize)> = lines(&a).into_iter().map(|l| (l.part.group.clone(), l.part.name.clone(), l.qty)).collect();
    let want = [
        ("Frame", "Side", 2),
        ("Frame", "Corner", 2),
        ("Fasteners", "Corner washer", 5),
        ("Fasteners", "Screw", 3),
        ("Motors", "Housing", 1),
        ("Rails", "Rail · 400 mm", 1),
        ("Rails", "Rail · 350 mm", 1),
        ("Belts", "Belt", 2),
        ("Idlers", "Bearing", 2),
        ("Gantry", "Beam", 1),
        ("Hotend", "Fan", 1),
    ];
    let want: Vec<(String, String, usize)> = want.iter().map(|(g, n, q)| (g.to_string(), n.to_string(), *q)).collect();
    assert_eq!(lines, want);
    let side = a.part("root/xy/fixed/frame/side-1").unwrap();
    assert_eq!(side.size_mm, Some([10.0, 20.0, 5.0]));
    assert_eq!(side.color, [1.0, 0.5, 0.0]);
    assert_eq!(a.subsystems.iter().map(|s| (s.id.as_str(), s.name.as_str())).collect::<Vec<_>>(), [("xy", "XY"), ("hotend", "Hotend")]);
}

#[test]
fn copies_of_one_name_are_one_line() {
    let corner = |s: &str| placed(&format!("root/xy/fixed/frame/corner-foot-washer-{s}"), 3);
    let a = from_placed_parts(Path::new("x.ink"), vec![corner("LR"), corner("RR"), corner("RF"), corner("LF")], None);
    let list = lines(&a);
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].part.name.as_str(), list[0].qty), ("Corner foot washer", 4));
    let a = from_placed_parts(Path::new("x.ink"), vec![placed("root/left", 1), placed("root/right", 1)], None);
    assert_eq!(lines(&a)[0].part.name, "Left / right");
}

#[test]
fn kinds_drop_numbers() {
    assert_eq!(unnumbered("roller-2"), "roller");
    assert_eq!(unnumbered("wheel_13"), "wheel");
    assert_eq!(unnumbered("pin4"), "pin");
    assert_eq!(unnumbered("beam"), "beam");
    assert_eq!(unnumbered("42"), "42");
    assert_eq!(title_case("drive_train"), "Drive train");
}
