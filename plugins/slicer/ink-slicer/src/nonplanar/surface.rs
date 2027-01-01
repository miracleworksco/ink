use super::*;
use crate::program::reader::parse_program;
use height_field::HeightField;
use std::path::Path;

#[test]
fn thinner_layer_preserves_bead_width_when_rebuilding_the_top() {
    // Equal 0.4 mm widths, different filament per millimetre. A nominal 0.2 mm
    // height would leave the edge of the lower bead exposed.
    let area = |h| crate::bead_cross_section_area_mm2(0.4, h);
    let program = parse_program(&format!(
        "G90\nM83\nG0 X0 Y0 Z0.2\nG1 X1 E{} F600\nG0 X0 Z0.3\nG1 X1 E{}\n",
        area(0.2),
        area(0.1)
    ));
    let field = HeightField::from_moves(
        &program.moves,
        [0., 0.],
        [1., 0.3],
        0.,
        &|z| if z > 0.25 { 0.1 } else { 0.2 },
        1.,
        1.,
        0.4,
    )
    .unwrap();
    assert_eq!(field.top[field.nx + 5], 0.3);
    assert!(!field.top[2 * field.nx + 5].is_finite());
}

#[test]
fn a_nearby_rim_does_not_hide_the_base_crossing() {
    let sdf = SdfField::from_ink_str(
        r#"(import "std")
        (def base (move (box 6 6 0.8) 0 0 0.4))
        (def rim (max (- (sqrt (+ (* x x) (* y y))) 1) (- 0.8 z) (- z 2)))
        (body coupon (shape (min base rim)))"#,
        "rim",
        Path::new("."),
        None,
    )
    .unwrap();
    let (top, unresolved) = top_surface_z_checked(&sdf, 1.0001, 0., 4.85);
    assert!((top.unwrap() - sdf.to_bed([0., 0., 0.8])[2]).abs() < 1e-8);
    assert!(unresolved.is_empty(), "{unresolved:?}");
}
