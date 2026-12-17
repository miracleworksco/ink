use super::*;

#[test]
fn surface_cell_prefers_inward_cell_and_sliver_on_grid_plane() {
    struct Stub {
        idx: [i64; 3],
        level: u8,
        sub: [u16; 3],
        mask: u64,
    }
    impl Placed for Stub {
        fn idx(&self) -> [i64; 3] {
            self.idx
        }
        fn level(&self) -> u8 {
            self.level
        }
        fn sub(&self) -> [u16; 3] {
            self.sub
        }
        fn mask(&self) -> u64 {
            self.mask
        }
    }
    let (grid, _) = crate::octree::root_for([0.0, 0.0, 0.0], [2.0, 2.0, 2.0], 1.0, 1);
    let cells_a = vec![Stub { idx: [0, 0, 0], level: 1, sub: [1, 0, 0], mask: ALL }, Stub { idx: [1, 0, 0], level: 0, sub: [0, 0, 0], mask: ALL }];
    let at_a = |i: [i64; 3]| match i {
        [0, 0, 0] => 0..1,
        [1, 0, 0] => 1..2,
        _ => 0..0,
    };
    let (ci, xi) = surface_cell(&cells_a, &at_a, &grid, 1, [1.0, 0.25, 0.25], [1.0, 0.0, 0.0], None).expect("must hit inward refined cell");
    assert_eq!(ci, 0, "must prefer inward refined cell over unrelated outward coarse cell");
    assert!((xi[0] - 1.0).abs() < 1e-12, "expected xi[0] == +1.0 on inward cell's +x wall, got {xi:?}");

    let cells_b = vec![Stub { idx: [0, 0, 0], level: 0, sub: [0, 0, 0], mask: 1 }, Stub { idx: [1, 0, 0], level: 0, sub: [0, 0, 0], mask: ALL }];
    let at_b = |i: [i64; 3]| match i {
        [0, 0, 0] => 0..1,
        [1, 0, 0] => 1..2,
        _ => 0..0,
    };
    let (ci, xi) = surface_cell(&cells_b, &at_b, &grid, 0, [1.0, 0.5, 0.5], [1.0, 0.0, 0.0], None).expect("must hit inward sliver");
    assert_eq!(ci, 0, "must take the inward sliver's own cell rather than the outward cell");
    assert!((xi[0] - 1.0).abs() < 1e-12, "expected xi[0] == 1.0 on the sliver's +x wall, got {xi:?}");

    // At x = 1e8, h = 2^-12, a naive `p - 1e-6 * h * n` rounds back to `p`.
    let h_fine = 2.0f64.powi(-12);
    let x0 = 1e8;
    let grid_far = Grid::new([x0 - 2.0 * h_fine, 0.0, 0.0], h_fine);
    let cells_c = vec![Stub { idx: [1, 0, 0], level: 0, sub: [0, 0, 0], mask: 1 }, Stub { idx: [2, 0, 0], level: 0, sub: [0, 0, 0], mask: ALL }];
    let at_c = |i: [i64; 3]| match i {
        [1, 0, 0] => 0..1,
        [2, 0, 0] => 1..2,
        _ => 0..0,
    };
    let (ci, xi) = surface_cell(&cells_c, &at_c, &grid_far, 0, [x0, 0.5 * h_fine, 0.5 * h_fine], [1.0, 0.0, 0.0], None).expect("must hit the inward sliver at large coordinate");
    assert_eq!(ci, 0, "at x=1e8, h=2^-12 must take the inward sliver rather than the outward cell");
    assert!((xi[0] - 1.0).abs() < 1e-6, "expected xi[0] == 1.0 on the sliver's +x wall, got {xi:?}");

    let cells_d = vec![Stub { idx: [0, 0, 0], level: 0, sub: [0, 0, 0], mask: ALL }, Stub { idx: [0, 1, 0], level: 0, sub: [0, 0, 0], mask: ALL }];
    let at_d = |i: [i64; 3]| match i {
        [0, 0, 0] => 0..1,
        [0, 1, 0] => 1..2,
        _ => 0..0,
    };
    for t in [1e-8, 4e-7] {
        let (ci, xi) = surface_cell(&cells_d, &at_d, &grid, 0, [0.5, 1.0 + t, 0.5], [0.0, 1.0, 0.0], None).expect("the sliver's face");
        assert_eq!(ci, 1, "a face {t} mm above the plane must be its kept sliver's");
        assert!((xi[1] + 1.0 - 2.0 * t).abs() < 1e-12, "{xi:?}");
        for x0 in [1e6, 1e8] {
            let far = Grid::new([x0, 0.0, 0.0], 1.0);
            let (ci, xi) = surface_cell(&cells_d, &at_d, &far, 0, [x0 + 0.5, 1.0 + t, 0.5], [0.0, 1.0, 0.0], None).expect("the sliver's face");
            assert_eq!(ci, 1, "a face {t} mm above the plane at x {x0} must be its kept sliver's");
            assert!((xi[1] + 1.0 - 2.0 * t).abs() < 1e-12, "{xi:?}");
        }
    }
    let (ci, xi) = surface_cell(&cells_d, &at_d, &grid, 0, [0.5, 1.0, 0.5], [0.0, 1.0, 0.0], None).expect("the bulk's face");
    assert_eq!(ci, 0, "a face on the plane must be the cell's beneath it");
    assert!((xi[1] - 1.0).abs() < 1e-12, "{xi:?}");
    let far_oblique = Grid::new([1e8, -1e8, 0.0], 1.0);
    let n_oblique = [std::f64::consts::FRAC_1_SQRT_2, std::f64::consts::FRAC_1_SQRT_2, 0.0];
    let y_plane: f64 = -1e8 + 1.0;
    for y in [y_plane + 4e-7, y_plane.next_up().next_up(), y_plane.next_up()] {
        let (ci, _) = surface_cell(&cells_d, &at_d, &far_oblique, 0, [1e8 + 0.5, y, 0.5], n_oblique, None).expect("oblique sliver face at (1e8, -1e8)");
        assert_eq!(ci, 1, "oblique face at y = {y} above plane at (1e8, -1e8) must stay in kept sliver");
    }
    let (ci, _) = surface_cell(&cells_d, &at_d, &far_oblique, 0, [1e8 + 0.5, y_plane, 0.5], n_oblique, None).expect("oblique bulk face at (1e8, -1e8)");
    assert_eq!(ci, 0, "oblique face on plane at (1e8, -1e8) must route to bulk cell");
    let grid_07 = Grid::new([0.0; 3], 0.7);
    let cells_07 = vec![Stub { idx: [4, 0, 0], level: 0, sub: [0, 0, 0], mask: ALL }, Stub { idx: [5, 0, 0], level: 0, sub: [0, 0, 0], mask: ALL }];
    let at_07 = |i: [i64; 3]| match i {
        [4, 0, 0] => 0..1,
        [5, 0, 0] => 1..2,
        _ => 0..0,
    };
    let (ci, _) = surface_cell(&cells_07, &at_07, &grid_07, 0, [3.5, 0.35, 0.35], [1.0, 0.0, 0.0], None).expect("inward cell on h = 0.7 plane");
    assert_eq!(ci, 0, "face at x = 3.5 on h = 0.7 grid must route to inward cell 4, not outward cell 5");

    let cells_tan = vec![Stub { idx: [0, 0, 0], level: 0, sub: [0, 0, 0], mask: ALL }, Stub { idx: [0, 1, 0], level: 1, sub: [0, 0, 0], mask: ALL }];
    let at_tan = |i: [i64; 3]| match i {
        [0, 0, 0] => 0..1,
        [0, 1, 0] => 1..2,
        _ => 0..0,
    };
    let (ci, _) = surface_cell(&cells_tan, &at_tan, &far_oblique, 1, [1e8 + 0.25, y_plane + 4e-7, 0.5], [0.0, 1.0, 0.0], None).expect("tangential sub-cell boundary sliver");
    assert_eq!(ci, 1, "tangential sub-cell boundary must find lower-z kept sliver");

    let cells_cross_grid = vec![Stub { idx: [0, 0, 0], level: 1, sub: [1, 1, 0], mask: ALL }, Stub { idx: [1, 0, 0], level: 0, sub: [0, 0, 0], mask: ALL }];
    let at_cross_grid = |i: [i64; 3]| match i {
        [0, 0, 0] => 0..1,
        [1, 0, 0] => 1..2,
        _ => 0..0,
    };
    let (ci, _) = surface_cell(&cells_cross_grid, &at_cross_grid, &grid, 1, [1.0, 0.75, 0.25], [0.0, 1.0, 0.0], None).expect("valid coarse cell on grid-cell boundary");
    assert_eq!(ci, 1, "tangential fallback must not cross grid-cell boundary to displace valid coarse cell");

    let cells_empty_primary = vec![Stub { idx: [2, 0, 0], level: 1, sub: [1, 0, 0], mask: ALL }];
    let at_empty_primary = |i: [i64; 3]| if i == [2, 0, 0] { 0..1 } else { 0..0 };
    assert!(
        surface_cell(&cells_empty_primary, &at_empty_primary, &grid_07, 1, [3.0 * 0.7, 0.2, 0.2], [0.0, 1.0, 0.0], None).is_none(),
        "tangential boundary on empty grid cell 3 must not cross into grid cell 2"
    );

    let grid_far_07 = Grid::new([1e8, 0.0, 0.0], 0.7);
    let cells_outward_far = vec![Stub { idx: [1, 0, 0], level: 0, sub: [0, 0, 0], mask: ALL }];
    let at_outward_far = |i: [i64; 3]| if i == [1, 0, 0] { 0..1 } else { 0..0 };
    assert!(
        surface_cell(&cells_outward_far, &at_outward_far, &grid_far_07, 0, [1e8 + 0.7, 0.35, 0.35], [1.0, 0.0, 0.0], None).is_none(),
        "raw-p fallback must reject outward cell on lower x face at 1e8, h=0.7"
    );

    let cells_only_child = vec![Stub { idx: [0, 0, 0], level: 1, sub: [1, 0, 0], mask: ALL }];
    let at_only_child = |i: [i64; 3]| if i == [0, 0, 0] { 0..1 } else { 0..0 };
    let (ci, _) = surface_cell(&cells_only_child, &at_only_child, &grid, 1, [0.65, 0.6, 0.25], [0.6, 0.8, 0.0], None)
        .expect("step_inward probe landing on x = 0.5 must hit kept child [1, 0, 0]");
    assert_eq!(ci, 0);
    let (ci, _) = surface_cell(&cells_only_child, &at_only_child, &grid, 1, [0.5000004, 0.50000015, 0.25], [0.8, 0.6, 0.0], None)
        .expect("eps probe landing on x = 0.5 must hit kept child [1, 0, 0]");
    assert_eq!(ci, 0);

    let grid_far_fine = Grid::new([1e8, 0.0, 0.0], h_fine);
    let n_steep = [1e-5, (1.0 - 1e-10f64).sqrt(), 0.0];
    for y in [0.75 * h_fine, 1.25 * h_fine] {
        assert!(
            surface_cell(&cells_outward_far, &at_outward_far, &grid_far_fine, 0, [1e8 + h_fine, y, 0.5 * h_fine], n_steep, None).is_none(),
            "probe rounding back to wall at y = {y} must not select outward cell [1, 0, 0]"
        );
    }

    let cells_mixed_level = vec![Stub { idx: [0, 0, 0], level: 2, sub: [1, 0, 0], mask: ALL }, Stub { idx: [0, 0, 0], level: 1, sub: [1, 0, 0], mask: ALL }];
    let at_mixed_level = |i: [i64; 3]| if i == [0, 0, 0] { 0..2 } else { 0..0 };
    let (ci, _) = surface_cell(&cells_mixed_level, &at_mixed_level, &grid, 2, [0.5, 0.125, 0.125], [0.0, 1.0, 0.0], None).expect("valid coarser child on internal sub-cell plane");
    assert_eq!(ci, 1, "tangential fallback must not displace valid coarser child on primary side");

    let bit = |ix: usize, iy: usize, iz: usize| 1u64 << (ix + 4 * (iy + 4 * iz));
    let mut mask_in = 0u64;
    for iz in 1..4 {
        for iy in 1..4 {
            mask_in |= bit(0, iy, iz) | bit(1, iy, iz);
        }
    }
    let mut mask_far = 0u64;
    for iz in 0..4 {
        for iy in 0..4 {
            mask_far |= bit(3, iy, iz);
        }
    }
    let cells_mp = vec![Stub { idx: [0; 3], level: 0, sub: [0; 3], mask: mask_far }, Stub { idx: [0; 3], level: 0, sub: [0; 3], mask: mask_in }];
    let at_mp = |i: [i64; 3]| if i == [0; 3] { 0..2 } else { 0..0 };
    let (ci, _) = surface_cell(&cells_mp, &at_mp, &grid, 0, [0.5, 0.375, 0.375], [1.0, 0.0, 0.0], None).expect("inward piece");
    assert_eq!(ci, 1, "multi-piece tie at sample midline must route to inward piece along -n");

    let cells_mp_far = vec![Stub { idx: [0; 3], level: 1, sub: [1, 0, 0], mask: mask_far }, Stub { idx: [0; 3], level: 1, sub: [1, 0, 0], mask: mask_in }];
    let mid = place(&grid_far_07, &cells_mp_far[0]).0;
    let (ci, _) = surface_cell(&cells_mp_far, &at_mp, &grid_far_07, 1, mid, [1.0, 0.0, 0.0], None).expect("inward piece at 1e8 child midpoint");
    assert_eq!(ci, 1, "multi-piece tie at 1e8 h=0.7 child midpoint must route to inward piece");

    let mut mask_col0 = 0u64;
    let mut mask_col2 = 0u64;
    for iz in 0..4 {
        for iy in 0..4 {
            mask_col0 |= bit(0, iy, iz);
            mask_col2 |= bit(2, iy, iz);
        }
    }
    let cells_mp2 = vec![Stub { idx: [0; 3], level: 0, sub: [0; 3], mask: mask_col0 }, Stub { idx: [0; 3], level: 0, sub: [0; 3], mask: mask_col2 }];
    for x in [0.50000025, 0.5f64.next_up()] {
        let (ci, _) = surface_cell(&cells_mp2, &at_mp, &grid, 0, [x, 0.375, 0.375], [1.0, 0.0, 0.0], None).expect("unambiguous column-2 piece");
        assert_eq!(ci, 1, "strictly interior x = {x} must stay in column 2 rather than tying with column 0");
    }
}
