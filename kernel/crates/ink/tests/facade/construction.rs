//! Facade integration tests for `ink::construction` on real benchmark & example designs.

use crate::ROOT;
use ink::construction::{DocConstruction, ShapeNode};
use std::path::Path;

#[test]
fn facade_construction_captures_real_benchmark_and_example_parts() {
    let root = Path::new(ROOT);
    let models = [
        ("benchmarks/01-swept-pipe.ink", false),
        ("benchmarks/04-polygon-plate.ink", false),
        ("benchmarks/10-slider-crank.ink", true), // crank & slider 100% structured; frame/rod use raw SDF math
        ("benchmarks/26-enclosure.ink", true),    // uses custom drafted-core SDF math
        ("examples/phone-stand.ink", false),
        ("examples/two-link-arm.ink", true), // link uses (rounded-box ... 3 3) where r > sz/2; case/spline/base are 100% structured
        ("examples/sliding-drawer.ink", true),
        ("examples/desk-lamp.ink", false),
        ("examples/gyroid-heat-exchanger.ink", true),
    ];
    for (rel, expect_opaque) in models {
        let path = root.join(rel);
        let mut doc = ink::load_file_with_construction(&path).unwrap_or_else(|e| panic!("{rel}: {e:?}"));
        assert!(doc.has_construction());
        let ctx = doc.ctx(&[], 0.0).unwrap_or_else(|e| panic!("{rel} ctx: {e}"));
        let c = doc.construction(&ctx).unwrap_or_else(|e| panic!("{rel} construction: {e}"));
        assert_eq!(c.schema_version, ink::construction::CONSTRUCTION_SCHEMA_VERSION);
        assert_eq!(c.units, "mm");
        assert!(!c.bodies.is_empty(), "{rel}: expected bodies");
        if rel == "benchmarks/10-slider-crank.ink" {
            assert!(!c.body("crank").unwrap().shape.contains_opaque());
            assert!(!c.body("slider").unwrap().shape.contains_opaque());
        }
        if rel == "examples/two-link-arm.ink" {
            assert!(!c.body("case").unwrap().shape.contains_opaque());
            assert!(!c.body("spline").unwrap().shape.contains_opaque());
            assert!(!c.body("base").unwrap().shape.contains_opaque());
        }
        let any_opaque = c.bodies.iter().any(|b| b.shape.contains_opaque());
        if expect_opaque {
            assert!(any_opaque, "{rel}: expected OpaqueField for custom math");
        } else {
            assert!(!any_opaque, "{rel}: unexpected OpaqueField in {:#?}", c.bodies);
        }
        // Round-trip through JSON to verify serde fidelity for Phase 2 STEP consumers.
        let json = c.to_json();
        let roundtrip: DocConstruction = serde_json::from_value(json).unwrap_or_else(|e| panic!("{rel} json: {e}"));
        assert_eq!(roundtrip, c, "{rel}: json round-trip mismatch");
    }
}

#[test]
fn facade_ordinary_load_leaves_construction_off() {
    let mut doc = ink::load_str("(import \"std\")\n(body b (shape (box 10 20 30)))", "plain.ink", Path::new(ROOT)).unwrap();
    assert!(!doc.has_construction());
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let bc = doc.body_construction("b", &ctx).unwrap();
    assert!(matches!(bc.shape, ShapeNode::OpaqueField { .. }));
    let c = doc.construction(&ctx).unwrap();
    assert_eq!(c.schema_version, ink::construction::CONSTRUCTION_SCHEMA_VERSION);
    assert_eq!(c.units, "mm");
    assert_eq!(c.bodies.len(), 1);
}
