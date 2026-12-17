use super::*;
use crate::Setup;

#[test]
fn laminate_in_one_piece_is_not_vetoed_by_third_material_in_sibling_piece() {
    use ink_core::graph::{BinOp, Graph, Var};
    use std::sync::Arc;
    let shape = part(&[([0.0, 0.0, 0.0], [1.0, 0.2, 1.0]), ([0.0, 0.8, 0.0], [1.0, 1.0, 1.0])]);
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let c05 = g.constant(0.5);
    let c055 = g.constant(0.55);
    let k1 = g.constant(1.0);
    let k100 = g.constant(100.0);
    let k20 = g.constant(20.0);
    let cond_x = g.bin(BinOp::Sub, x, c055);
    let piece1_k = g.select(cond_x, k1, k100);
    let cond_y = g.bin(BinOp::Sub, y, c05);
    let k_root = g.select(cond_y, piece1_k, k20);
    let coef = Arc::new(Tape::new(&g, k_root));
    let setup = Setup::heat(shape.clone(), coef, None, [0.0; 3], [1.0; 3], 1.0);
    let ctx = Ctx::new(0.0, vec![]);
    let st = Study::new(&setup, &ctx).expect("study");
    let idx = std::array::from_fn(|a| ((0.5 - st.lo[a]) / st.h).floor() as i64);
    let ctr = [0.5, 0.5, 0.5];
    let (pts, occ, material) = st.sampled(&shape, ctr, 1.0);
    let mut pieces = st.pieces_of(&shape, idx, 0, [0; 3], 1.0, &pts, &occ, material);
    assert_eq!(pieces.len(), 2, "expected 2 disconnected pieces in the same cut cell");
    laminates(&st, &mut pieces);
    let p1 = pieces.iter().find(|c| c.mask & 1 == 1).expect("piece 1");
    let p2 = pieces.iter().find(|c| c.mask & 1 == 0).expect("piece 2");
    let lam = p1.lam.as_ref().expect("piece 1 laminate vetoed by sibling piece's 3rd material");
    assert!((lam.n[0].abs() - 1.0).abs() < 1e-9, "normal: {:?}", lam.n);
    assert!(p2.lam.is_none(), "single-material sibling piece should not form a laminate");
}

#[test]
fn a_sliver_on_one_cell_touching_another_only_at_an_edge_is_not_kept() {
    let n = 1i64 << MAX_DEPTH;
    let sliver = cell([n, n, 0], n, bits(|p| p[2] == K - 1));
    let above = cell([n, n, n], n, ALL);
    let diagonal = cell([0, 0, 0], n, bits(|p| p[2] < K - 1));
    assert!(face_to_face(&sliver, &above) && !face_to_face(&sliver, &diagonal));
    assert!(touching(&sliver, &above) && touching(&sliver, &diagonal) && !touching(&above, &diagonal));
    let kept = sorted(vec![above.clone(), diagonal]);
    assert_eq!(bridges(&kept, std::slice::from_ref(&sliver), DIMS), vec![0]);
    assert!(bridges(&[above], &[sliver], DIMS).is_empty());
}

#[test]
fn a_sliver_near_a_fix_touching_its_material_only_at_an_edge_is_not_kept() {
    let (setup, ctx) = on_cells(true);
    let st = Study::new(&setup, &ctx).expect("study");
    let (n, at) = (1i64 << MAX_DEPTH, lattice_of(&st));
    let mut sliver = cell(at([1.5, 1.5, 0.5]), n, bits(|p| p[2] == K - 1 && p[0] == 0 && p[1] == 0));
    sliver.moments = Some(std::array::from_fn(|i| match i {
        0 => 1e-3,
        1 | 3 => -0.75e-3,
        9 => 0.75e-3,
        _ => 0.0,
    }));
    let above = Classified { coef: 2.0, ..cell(at([1.5, 1.5, 1.5]), n, ALL) };
    let diagonal = Classified { frac: 0.9, ..cell(at([0.5, 0.5, 0.5]), n, bits(|p| p[2] < K - 1)) };
    assert!(face_to_face(&sliver, &above) && !face_to_face(&sliver, &diagonal) && touch(sliver.mask, diagonal.mask, [-1, -1, 0]));
    assert!(touching(&sliver, &above) && touching(&sliver, &diagonal) && !touching(&above, &diagonal));
    let mut classified = vec![above, diagonal];
    classified.sort_by_key(|c| st.order(c));
    let slivers = absorb_slivers(&st, &mut classified, vec![sliver.clone()]).0;
    assert!(slivers.left.iter().any(|c| key(c) == key(&sliver)), "kept: {:?}", classified.iter().map(|c| c.idx).collect::<Vec<_>>());
    assert_eq!(classified.len(), 2);
}

fn on_cells(fixed: bool) -> (Setup, Ctx) {
    use crate::{Fix, Held};
    use ink_core::graph::{Graph, Var};
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let wall = g.constant(1.5);
    let fix = g.sub(x, wall);
    let fixes = if fixed {
        vec![Fix {
            boundary: Boundary::Support,
            name: "wall".into(),
            region: RegionSel::Field(std::sync::Arc::new(Tape::new(&g, fix))),
            dofs: [true, false, false],
            value: [Held::Number(0.0), Held::Number(0.0), Held::Number(0.0)],
            film: None,
            normal: false,
            free: vec![],
            rigid: false,
        }]
    } else {
        vec![]
    };
    let setup = Setup { fixes, ..Setup::heat(part(&[([0.0; 3], [8.0, 4.0, 2.0])]), std::sync::Arc::new(Tape::new(&g, wall)), Some(1.0), [0.0; 3], [8.0, 4.0, 2.0], 1.0) };
    (setup, Ctx::new(0.0, vec![]))
}

fn lattice_of<'a>(st: &'a Study<'a>) -> impl Fn(V3) -> [i64; 3] + 'a {
    move |c| std::array::from_fn(|a| ((c[a] - st.grid.origin[a]) / st.h).floor() as i64 * (1i64 << MAX_DEPTH))
}

fn at_centroid(c: V3) -> [f64; 27] {
    std::array::from_fn(|i| match i {
        0 => 1e-3,
        1 => 1e-3 * c[0],
        3 => 1e-3 * c[1],
        9 => 1e-3 * c[2],
        _ => 0.0,
    })
}

#[test]
fn a_coat_beside_its_material_across_an_edge_alone_leaves_it_unresolved() {
    for fixed in [false, true] {
        let (setup, ctx) = on_cells(fixed);
        let st = Study::new(&setup, &ctx).expect("study");
        let (n, at) = (1i64 << MAX_DEPTH, lattice_of(&st));
        let mut coat = cell(at([1.5, 1.5, 0.5]), n, bits(|p| p[0] == 0 && p[1] == 0));
        coat.moments = Some(at_centroid([-0.875, -0.875, 0.0]));
        let bulk = Classified { coef: 100.0, ..cell(at([1.5, 0.5, 0.5]), n, ALL) };
        let own = cell(at([0.5, 0.5, 0.5]), n, ALL);
        assert!(face_to_face(&coat, &bulk) && touching(&coat, &bulk) && !face_to_face(&coat, &own) && touch(coat.mask, own.mask, [-1, -1, 0]));
        let mut classified = vec![bulk, own];
        classified.sort_by_key(|c| st.order(c));
        let slivers = absorb_slivers(&st, &mut classified, vec![coat.clone()]).0;
        assert_eq!(slivers.taken.contains_key(&key(&coat)), !fixed, "fixed {fixed}");
        assert_eq!(slivers.unalike.len(), 1, "fixed {fixed}: its material said held");
    }
}

#[test]
fn a_sliver_held_through_one_left_as_a_bridge_is_left() {
    let (setup, ctx) = on_cells(true);
    let st = Study::new(&setup, &ctx).expect("study");
    let (n, at) = (1i64 << MAX_DEPTH, lattice_of(&st));
    let (r0, r1) = (cell(at([1.5, 2.5, 0.5]), n, ALL), cell(at([1.5, 0.5, 0.5]), n, ALL));
    let mut s1 = Classified { coef: 2.0, ..cell(at([1.5, 1.5, 0.5]), n, bits(|p| p[0] == K - 1)) };
    s1.moments = Some(at_centroid([0.875, 0.0, 0.0]));
    let mut s2 = cell(at([2.5, 1.5, 0.5]), n, bits(|p| p[0] == 0 && p[1] == 0));
    s2.moments = Some(at_centroid([-0.875, -0.875, 0.0]));
    assert!(face_to_face(&s1, &s2) && touching(&s1, &s2) && !face_to_face(&s2, &r1) && touch(s2.mask, r1.mask, [-1, -1, 0]));
    let mut classified = vec![r0, r1];
    classified.sort_by_key(|c| st.order(c));
    let slivers = absorb_slivers(&st, &mut classified, vec![s1.clone(), s2.clone()]).0;
    assert_eq!(classified.len(), 2, "kept: {:?}", classified.iter().map(|c| c.idx).collect::<Vec<_>>());
    assert!([&s1, &s2].iter().all(|s| slivers.left.iter().any(|c| key(c) == key(s))), "left: {:?}", slivers.left.iter().map(|c| c.idx).collect::<Vec<_>>());
}

#[test]
fn a_sliver_kept_holding_two_materials_leaves_them_unresolved() {
    for mean_is_the_bars in [false, true] {
        assert_eq!(flank_left(mean_is_the_bars, None), Some(3), "{mean_is_the_bars}");
    }
}

#[test]
fn a_grid_finer_than_its_split_floor_surfaces_material_left_as_the_answering_grid() {
    // A coarser comparison grid (h >= split_as) suppresses material_left, so its difference
    // with the answering grid only widens; a finer grid (h < split_as) IS the answering grid
    // of its ladder — its material_left must be surfaced.
    assert_eq!(flank_left(false, None), Some(3), "no split_as: answers alone, surfaces");
    assert_eq!(flank_left(false, Some(0.5)), None, "comparison grid (h=1 > split_as=0.5): suppress");
    assert_eq!(flank_left(false, Some(1.0)), None, "comparison grid (h=1 == split_as=1): suppress");
    assert_eq!(flank_left(false, Some(2.0)), Some(3), "answering grid (h=1 < split_as=2): surface");
}

fn flank_left(mean_is_the_bars: bool, split_as: Option<f64>) -> Option<usize> {
    use ink_core::graph::{Graph, Var};
    let shape = part(&[([0.0, 0.0, 0.0], [2.0, 2.02, 3.0])]);
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let (one, c055, half) = (g.constant(1.0), g.constant(0.55), g.constant(0.5));
    let (k1, k100, k199) = (g.constant(1.0), g.constant(100.0), g.constant(199.0));
    let flank = if mean_is_the_bars {
        let (first, second) = (g.sub(x, half), g.sub(x, one));
        let beyond = g.select(second, k199, k100);
        g.select(first, k1, beyond)
    } else {
        let across = g.sub(x, c055);
        g.select(across, k1, k100)
    };
    let two = g.add(one, one);
    let up = g.sub(y, two);
    let k = g.select(up, k100, flank);
    let mut setup = Setup::heat(shape.clone(), std::sync::Arc::new(Tape::new(&g, k)), None, [0.0; 3], [2.0, 3.0, 3.0], 1.0);
    setup.split_as = split_as;
    let ctx = Ctx::new(0.0, vec![]);
    let st = Study::new(&setup, &ctx).expect("study");
    let idx = |c: V3| -> [i64; 3] { std::array::from_fn(|a| ((c[a] - st.lo[a]) / st.h).floor() as i64) };
    let mut cur = Vec::new();
    for (gx, gz) in [0.5, 1.5].into_iter().flat_map(|x| [0.5, 1.5, 2.5].map(|z| (x, z))) {
        for gy in [0.5, 1.5] {
            cur.push(Classified { idx: idx([gx, gy, gz]), coef: 100.0, nu: 0.0, ..cell([0; 3], 1i64 << MAX_DEPTH, ALL) });
        }
        let (pts, occ, material) = st.sampled(&shape, [gx, 2.5, gz], 1.0);
        cur.extend(st.pieces_of(&shape, idx([gx, 2.5, gz]), 0, [0; 3], 1.0, &pts, &occ, material));
    }
    cur.sort_by_key(|c| st.order(c));
    let cells = settle(&st, cur, false, true, &[], &[]).expect("settled");
    let first = cells.classified.iter().find(|c| c.idx == idx([0.5, 2.5, 1.5])).expect("the flank's first cell kept");
    assert!(first.frac < MIN_FRACTION && first.lam.is_none(), "{}", first.frac);
    cells.unresolved.material_left.map(|(n, _)| n)
}
