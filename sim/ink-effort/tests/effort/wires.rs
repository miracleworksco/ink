//! What a bearing's load says of a wire that hangs across the joint it holds: the load has neither the wire's pull in it nor its weight.

use crate::{REGISTRY, deep_groove};
use ink_claims::*;
use ink_effort::Effort;
use ink_lang::view::ModelView;
use std::path::Path;

/// The radial load on one of two bearings that hold a bar over a post, with these wires, and what it says it leaves out.
fn load(name: &str, moves: bool, wires: &str) -> (f64, String) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let record = format!("deep-groove-{name}.json");
    deep_groove(dir, &record);
    let (span, a) = if moves { ("(t-span 0 1s)", "(* 20 (sin (* 180deg/s t)))") } else { ("", "5") };
    let src = format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) {span}
        (body bar (shape (min (box-bounds 0 200 -5 5 -5 5) (box-bounds 40 45 -5 5 4 25) (box-bounds 60 65 -5 5 4 25))) (attr density 2.7g/cm3)
          (port near (at (rot-y -90) (move 40 0 20)) (pins 1) (lead 4)))
        (body post (shape (box-bounds -50 -40 -5 5 -5 25)) (attr density 2.7g/cm3) (port p (at (rot-y 90) (move -40 0 20)) (pins 1) (lead 4)))
        (body bearing (shape (subtract (cylinder-z 11 7) (cylinder-z 4 8))) (attr mass 12g) (attr spec (read-json "{record}")) (frame load (at)))
        (assembly (rig (a 0)) (instance post post) (instance bar bar (at) (turn z a) (limits -20 20) (effort-limits -5000N*mm 5000N*mm)) (instance b1 bearing (at (move 0 0 -20))) (instance b2 bearing (at (move 0 0 -40)))
          (supports bar b1 b2) {wires})
        (assembly root (instance r (rig {a})))"#
    );
    let file = dir.join(format!("{name}.ink"));
    std::fs::write(&file, src).unwrap();
    let view = std::cell::RefCell::new(ModelView::load_in(&REGISTRY, &file, &[], 0.0).unwrap_or_else(|e| panic!("{}", e.message)));
    let effort = Effort::new(&view, "root").unwrap();
    let moment = effort.at(0).unwrap();
    let fact = Claims::new(&Design { facts: vec![], rules: vec![] }, &[&moment as &dyn Tool]).answer(&about("radial-load", "root/r/b1"));
    (fact.value.unwrap_or_else(|| panic!("{fact:?}")), fact.left_out.join("; "))
}

#[test]
fn a_bearings_load_says_what_of_a_wire_across_its_joint_it_leaves_out() {
    for moves in [true, false] {
        let of = |what: &str, wires: &str| load(&format!("wires-{what}-{moves}"), moves, wires);
        let (bare, nothing) = of("none", "");
        assert!(!nothing.contains("wires"), "{nothing}");
        for (what, long) in [("hangs", 100), ("short", 70)] {
            let (with, said) = of(what, &format!("(wiring loom (wire w post/p bar/near (fep-wire 24) (length {long})))"));
            // (Were its weight in the load, it would not be said to be missing.)
            assert_eq!(with, bare, "{what}");
            for part in ["how hard these wires pull or push", "what these wires weigh"] {
                assert!(said.contains(part) && said.contains("root/r/loom/w"), "{what} {moves}: {said}");
            }
        }
    }
}
