use super::*;
use crate::cells::{ALL, MAX_DEPTH, cell_box, lattice, touch, touching};
use crate::eval::Ctx;
use crate::slivers;
use crate::tape::Tape;
use crate::{Boundary, RegionSel};
use ink_core::grid;

use super::absorb::{absorb_slivers, bridges, face_to_face};
use super::ties::{Deferred, PIECES, apart, follow_deferred, held_apart, held_apart_through, sorted_apart};
use crate::solve::classify::{LOST_FLOOR, pieces_in};

const DIMS: [i64; 3] = [8, 4, 2];

fn bits(keep: impl Fn([usize; 3]) -> bool) -> u64 {
    (0..64).filter(|&i| keep([i % K, (i / K) % K, i / (K * K)])).fold(0, |m, i| m | 1 << i)
}

fn cell(g: [i64; 3], side: i64, mask: u64) -> Classified {
    let n = 1i64 << MAX_DEPTH;
    Classified {
        idx: g.map(|v| v.div_euclid(n)),
        frac: if mask == ALL { 1.0 } else { 0.01 },
        coef: 1.0,
        nu: 0.3,
        moments: (mask != ALL).then_some([0.01; 27]),
        tape: None,
        mask,
        partial: 0,
        thin: 0,
        resolved: 0,
        unconfirmed_material: false,
        level: MAX_DEPTH - side.trailing_zeros() as u8,
        sub: g.map(|v| (v.rem_euclid(n) / side) as u16),
        thinnest: None,
        lam: None,
        gap: None,
    }
}

fn sorted(mut cells: Vec<Classified>) -> Vec<Classified> {
    cells.sort_by_key(|c| {
        let at = |a: usize| u32::from(c.sub[a]) << (MAX_DEPTH - c.level);
        (grid::index(c.idx.map(|v| v as usize), DIMS.map(|v| v as usize)), at(2), at(1), at(0))
    });
    cells
}

fn sort(kept: &[Classified], left: &[Classified], taken: &[Classified]) -> Option<String> {
    let (kept, left) = (sorted(kept.to_vec()), sorted(left.to_vec()));
    let Numbering { cell_nodes, hung_on, .. } = number(&kept, DIMS, kept.iter().map(|c| c.level).max().unwrap_or(0), &[], false);
    let left: Vec<&Classified> = left.iter().collect();
    let taken: Vec<&Classified> = taken.iter().collect();
    apart(&kept, &left, &taken, DIMS, &cell_nodes, &hung_on).err().map(|a| a.1)
}

fn on_the_grid(kept: &[Classified], left: &[Classified]) -> Option<String> {
    let found = left.iter().map(|c| (c.idx, [0.0; 3])).collect();
    slivers::joins(found, &|i| kept.iter().any(|c| c.idx == i), &|_| true).map(|j| j.2)
}

/// A fork one finest cell thick: tine a at y `a`, tine b at y 15, joined by a root at x 7.
fn fork(a: i64) -> Vec<Classified> {
    let tines = (8..16).flat_map(|x| [cell([x, a, 8], 1, ALL), cell([x, 15, 8], 1, ALL)]);
    tines.chain((15..=a).map(|y| cell([7, y, 8], 1, ALL))).collect()
}

fn foil() -> u64 {
    bits(|p| p[2] == 0)
}

#[test]
fn a_tie_of_slivers_across_a_slot_within_a_grid_cell_joins_its_sides() {
    for long in 1..=4 {
        let tie: Vec<Classified> = (11..11 + long).flat_map(|x| [cell([x, 16, 8], 1, foil()), cell([x, 17, 8], 1, foil())]).collect();
        assert!(on_the_grid(&fork(18), &tie).is_none());
        let said = sort(&fork(18), &tie, &[]);
        assert!(said.as_ref().is_some_and(|w| w.contains("2 places apart")), "{long} long: {said:?}");
    }
    let tie = [cell([12, 16, 8], 1, foil())];
    assert!(on_the_grid(&fork(17), &tie).is_none());
    assert!(sort(&fork(17), &tie, &[]).is_some_and(|w| w.contains("2 places apart")));
    let tie: Vec<Classified> = (16..19).map(|y| cell([12, y, 8], 1, foil())).collect();
    assert!(sort(&fork(19), &tie, &[]).is_some_and(|w| w.contains("2 places apart")));
    let tie = [cell([8, 16, 8], 1, foil()), cell([8, 17, 8], 1, foil())];
    assert_eq!(sort(&fork(18), &tie, &[]), None);
}

#[test]
fn a_tie_across_a_slot_joins_tines_of_cells_of_other_sizes() {
    let tines: Vec<Classified> = (0..4).map(|i| cell([8 + 2 * i, 18, 8], 2, ALL)).chain([cell([8, 8, 8], 8, ALL)]).collect();
    let tie = [cell([12, 16, 8], 1, foil()), cell([12, 17, 8], 1, foil())];
    assert!(on_the_grid(&tines, &tie).is_none());
    assert!(sort(&tines, &tie, &[]).is_some_and(|w| w.contains("2 places apart")));
    assert_eq!(sort(&tines, &tie[..1], &[]), None);
    assert_eq!(sort(&tines, &tie[1..], &[]), None);
    let joined: Vec<Classified> = tines.iter().cloned().chain([cell([0, 16, 8], 8, ALL)]).collect();
    let tie = [cell([8, 16, 8], 1, foil()), cell([8, 17, 8], 1, foil())];
    assert_eq!(sort(&joined, &tie, &[]), None);
}

#[test]
fn a_sliver_on_one_side_of_a_slot_is_that_sides_skin() {
    let near_a = bits(|p| p[1] >= 2 && p[2] == 0);
    assert_eq!(sort(&fork(17), &[cell([12, 16, 8], 1, near_a)], &[]), None);
    assert_eq!(sort(&fork(18), &[cell([12, 17, 8], 1, foil()), cell([12, 16, 8], 1, near_a)], &[]), None);
    let (on_a, on_b) = (bits(|p| p[1] == 3), bits(|p| p[1] == 0));
    let skins = |a: i64| -> Vec<Classified> { (8..16).flat_map(|x| [cell([x, a - 1, 8], 1, on_a), cell([x, 16, 8], 1, on_b)]).collect() };
    assert_eq!(sort(&fork(17), &skins(17), &[]), None);
    assert_eq!(sort(&fork(18), &skins(18), &[]), None);
    let face: Vec<Classified> = (0..8).map(|x| cell([8 * x, 0, 0], 8, ALL)).collect();
    let sheet: Vec<Classified> = (0..8).map(|x| cell([8 * x, 8, 0], 8, on_b)).collect();
    assert_eq!(sort(&face, &sheet, &[]), None);
}

#[test]
fn a_tie_is_sorted_apart_from_the_skin_round_its_slot() {
    let (on_a, on_b, on_root) = (bits(|p| p[1] == 3), bits(|p| p[1] == 0), bits(|p| p[0] == 0));
    let skin = |tie: Option<i64>| -> Vec<Classified> {
        (8..16)
            .flat_map(|x| {
                let more = if x == 8 {
                    on_root
                } else if tie == Some(x) {
                    foil()
                } else {
                    0
                };
                [cell([x, 17, 8], 1, on_a | more), cell([x, 16, 8], 1, on_b | more)]
            })
            .collect()
    };
    assert_eq!(sort(&fork(18), &skin(None), &[]), None);
    assert!(sort(&fork(18), &skin(Some(14)), &[]).is_some_and(|w| w.contains("2 places apart")));
}

fn part(boxes: &[(V3, V3)]) -> std::sync::Arc<Tape> {
    use ink_core::graph::{Graph, Var};
    let mut g = Graph::new();
    let at = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let mut all = None;
    for (lo, hi) in boxes {
        let mut b = None;
        for a in 0..3 {
            let (l, h) = (g.constant(lo[a]), g.constant(hi[a]));
            let (under, over) = (g.sub(l, at[a]), g.sub(at[a], h));
            let m = g.max(under, over);
            b = Some(b.map_or(m, |b| g.max(b, m)));
        }
        let b = b.expect("three axes");
        all = Some(all.map_or(b, |a| g.min(a, b)));
    }
    std::sync::Arc::new(Tape::new(&g, all.expect("a box")))
}

/// `fork(a)`'s shape, with `more` boxes of material.
fn forked(a: i64, more: &[(V3, V3)]) -> std::sync::Arc<Tape> {
    let top = (a + 1) as f64;
    let boxes: Vec<(V3, V3)> =
        [([8.0, a as f64, 8.0], [16.0, top, 9.0]), ([8.0, 15.0, 8.0], [16.0, 16.0, 9.0]), ([7.0, 15.0, 8.0], [8.0, top, 9.0])].into_iter().chain(more.iter().copied()).collect();
    part(&boxes)
}

fn follow(a: i64, more: &[(V3, V3)], taken: &[V3]) -> Option<String> {
    let kept = sorted(fork(a));
    let Numbering { cell_nodes, hung_on, .. } = number(&kept, DIMS, MAX_DEPTH, &[], false);
    tied(&kept, DIMS, ([0.0; 3], 8.0), (&forked(a, more), None, &Ctx::new(0.0, Vec::new())), (&cell_nodes, &hung_on), (taken, &[], &[])).map(|t| t.1)
}

/// `left` slivers in `fork(a)` with `more` material, sorted and followed as `settle` does: from
/// their cells' boxes, not from points given.
fn settled(a: i64, left: &[Classified], more: &[(V3, V3)]) -> Option<String> {
    let (kept, left) = (sorted(fork(a)), sorted(left.to_vec()));
    let Numbering { cell_nodes, hung_on, .. } = number(&kept, DIMS, MAX_DEPTH, &[], false);
    let (shape, ctx) = (forked(a, more), Ctx::new(0.0, Vec::new()));
    let left: Vec<&Classified> = left.iter().collect();
    let place = |c: &Classified| -> (V3, f64) {
        let (lo, side) = lattice(c, MAX_DEPTH);
        (lo.map(|v| v as f64 + 0.5 * side as f64), side as f64)
    };
    let (told, points, deferred) = sorted_apart(&kept, (&left, &[]), DIMS, (&cell_nodes, &hung_on), &place, (&shape, &ctx));
    told.or_else(|| tied(&kept, DIMS, ([0.0; 3], 8.0), (&shape, None, &ctx), (&cell_nodes, &hung_on), (&points, &[], &deferred))).map(|t| t.1)
}

#[test]
fn a_foil_no_cell_sees_across_a_slot_joins_its_sides() {
    let foil = |x: [f64; 2], y: [f64; 2]| ([x[0], y[0], 8.4], [x[1], y[1], 8.41]);
    let across = [foil([11.0, 13.0], [15.5, 18.5])];
    for at in [[12.0, 17.0, 8.405], [11.2, 16.1, 8.401], [12.9, 17.9, 8.409]] {
        let said = follow(18, &across, &[at]);
        assert!(said.as_ref().is_some_and(|w| w.contains("2 places apart")), "from {at:?}: {said:?}");
    }
    assert!(follow(20, &[foil([11.0, 13.0], [15.5, 20.5])], &[[12.0, 18.0, 8.405]]).is_some());
    assert!(follow(18, &[foil([12.0, 12.05], [15.5, 18.5])], &[[12.02, 17.0, 8.405]]).is_some());
    for from in [16.1, 17.0] {
        assert_eq!(follow(18, &[foil([11.0, 13.0], [from, 18.5])], &[[12.0, 17.5, 8.405]]), None, "from {from}");
    }
    assert_eq!(follow(18, &[foil([7.5, 8.5], [15.5, 18.5])], &[[8.3, 17.0, 8.405]]), None);
    assert_eq!(follow(18, &[foil([8.1, 8.6], [15.5, 18.5])], &[[8.3, 17.0, 8.405]]), None);
    for to in [13.0, 16.0] {
        for at in [[8.3, 17.0, 8.405], [12.5, 17.2, 8.405]] {
            let said = follow(18, &[foil([7.5, to], [15.5, 18.5])], &[at]);
            assert!(said.as_ref().is_some_and(|w| w.contains("2 places apart")), "to {to}, from {at:?}: {said:?}");
        }
    }
    assert_eq!(follow(18, &across, &[[12.0, 17.0, 8.7], [12.0, 18.5, 8.5]]), None);
}

#[test]
fn material_followed_from_many_points_is_sorted_as_one_whatever_their_order() {
    let runs = [([11.0, 15.5, 8.2], [13.0, 17.01, 8.21]), ([11.0, 17.0, 8.2], [13.0, 17.01, 8.81]), ([11.0, 17.0, 8.8], [13.0, 18.5, 8.81])];
    let starts = [[12.0, 16.5, 8.205], [12.0, 17.005, 8.5], [12.0, 17.6, 8.805]];
    for order in [[0, 1, 2], [2, 1, 0], [1, 0, 2], [1, 2, 0]] {
        let taken: Vec<V3> = order.iter().map(|&i| starts[i]).collect();
        let said = follow(18, &runs, &taken);
        assert!(said.as_ref().is_some_and(|w| w.contains("2 places apart")), "from {order:?}: {said:?}");
    }
    let short = ([11.0, 15.5, 8.4], [13.0, 17.9, 8.41]);
    let across = ([11.0, 15.5, 8.433], [13.0, 18.5, 8.443]);
    assert_eq!(follow(18, &[short], &[[12.0, 17.0, 8.405]]), None);
    for taken in [[[12.0, 17.0, 8.405], [12.0, 17.0, 8.438]], [[12.0, 17.0, 8.438], [12.0, 17.0, 8.405]]] {
        let said = follow(18, &[short, across], &taken);
        assert!(said.as_ref().is_some_and(|w| w.contains("2 places apart")), "from {taken:?}: {said:?}");
    }
}

#[test]
fn cells_apart_are_one_piece_through_a_cell_that_shares_nodes_with_both() {
    let row: Vec<Classified> = sorted((8..11).map(|x| cell([x, 8, 8], 1, ALL)).collect());
    let Numbering { cell_nodes, hung_on, .. } = number(&row, DIMS, MAX_DEPTH, &[], false);
    assert_eq!(held_apart(&[0, 2], &cell_nodes, &hung_on), 2);
    assert_eq!(held_apart_through(&[0, 2], &[1], &cell_nodes, &hung_on), 1);
    assert_eq!(held_apart_through(&[0, 2], &[], &cell_nodes, &hung_on), 2);
    assert_eq!(held_apart_through(&[0], &[1, 2], &cell_nodes, &hung_on), 1);
}

#[test]
fn a_sliver_a_cell_took_is_sorted_by_what_it_touches() {
    let kept = fork(18);
    let tie = [cell([12, 17, 8], 1, foil()), cell([12, 16, 8], 1, foil())];
    assert!(sort(&kept, &tie[1..], &tie[..1]).is_some_and(|w| w.contains("2 places apart")));
    assert!(sort(&kept, &[], &tie).is_some_and(|w| w.contains("2 places apart")));
    assert_eq!(sort(&kept, &[], &tie[..1]), None);
    let skin: Vec<Classified> = (8..16).map(|x| cell([x, 19, 8], 1, bits(|p| p[1] == 0))).collect();
    assert_eq!(sort(&kept, &[], &skin), None);
}

#[test]
fn slivers_no_kept_cell_holds_are_sorted_on_the_grid() {
    let face: Vec<Classified> = (0..8).map(|x| cell([8 * x, 0, 0], 8, ALL)).collect();
    let off = bits(|p| p[1] == 2);
    let run = |n: i64, y: i64| -> Vec<Classified> { (1..=n).map(|x| cell([8 * x, y, 0], 8, off)).collect() };
    assert!(sort(&face, &run(6, 8), &[]).is_some_and(|w| w.contains("more than a tip's")));
    assert_eq!(sort(&face, &run(2, 8), &[]), None);
    assert!(sort(&face, &run(1, 24), &[]).is_some_and(|w| w.contains("joins no material")));
    let broken: Vec<Classified> = (0..48i64).filter(|&i| i % 8 != 4).map(|i| cell([8 + i, 8, 0], 1, off)).collect();
    assert!(sort(&face, &broken, &[]).is_some_and(|w| w.contains("more than a tip's")));
    // A sliver no sample touches, whose box lies between pieces the mesh holds apart, is deferred
    // to Follow (`tied`) rather than told from the boxes alone: the material may stop short.
    let mid = bits(|p| (p[1] == 1 || p[1] == 2) && p[2] == 0);
    assert_eq!(sort(&fork(17), &[cell([12, 16, 8], 1, mid)], &[]), None);
    let mid_run = [cell([12, 16, 8], 1, bits(|p| p[1] >= 1 && p[2] == 0)), cell([12, 17, 8], 1, bits(|p| p[1] <= 2 && p[2] == 0))];
    assert_eq!(sort(&fork(18), &mid_run, &[]), None);
}

#[test]
fn a_one_sided_foil_stopping_short_of_the_far_face_is_cleared_by_follow() {
    let foil = |x: [f64; 2], y: [f64; 2], z: [f64; 2]| ([x[0], y[0], z[0]], [x[1], y[1], z[1]]);
    // A foil attached to the lower tine (y = 15..16), extending into the slot but ending short
    // of the upper tine (y = 18): a one-sided foil in the slot.
    for far in [17.9, 17.5, 17.0, 16.5] {
        let one = foil([11.0, 13.0], [15.5, far], [8.4, 8.41]);
        for seed in [[12.0, 16.5, 8.405], [12.0, 17.0, 8.405], [12.0, 15.6, 8.405]] {
            assert_eq!(follow(18, &[one], &[seed]), None, "far {far}, seed {seed:?}");
        }
    }
    // Reversed: attached to the upper tine, ending short of the lower tine.
    for near in [16.1, 16.5, 17.0, 17.5] {
        let one = foil([11.0, 13.0], [near, 18.5], [8.4, 8.41]);
        for seed in [[12.0, 17.0, 8.405], [12.0, 17.5, 8.405], [12.0, 18.4, 8.405]] {
            assert_eq!(follow(18, &[one], &[seed]), None, "near {near}, seed {seed:?}");
        }
    }
}

#[test]
fn a_truly_tying_foil_is_still_refused_however_crooked() {
    let foil = |x: [f64; 2], y: [f64; 2], z: [f64; 2]| ([x[0], y[0], z[0]], [x[1], y[1], z[1]]);
    // Two opposing foils that overlap across the slot: material from both tines meets.
    let from_lower = foil([11.0, 13.0], [15.5, 16.7], [8.4, 8.41]);
    let from_upper = foil([11.0, 13.0], [16.3, 18.5], [8.4, 8.41]);
    for seed in [[12.0, 16.5, 8.405], [12.0, 16.4, 8.405], [12.0, 16.6, 8.405]] {
        let said = follow(18, &[from_lower, from_upper], &[seed]);
        assert!(said.as_ref().is_some_and(|w| w.contains("2 places apart")), "overlapping foils, seed {seed:?}: {said:?}");
    }
    // A bent foil with its middle offset in z (stair up, across, stair down): the path is
    // non-straight but the material is one piece, so still a tie. A seed in each limb proves
    // Follow reaches both tines through the bend.
    let a = foil([11.0, 13.0], [15.5, 17.01], [8.2, 8.21]);
    let b = foil([11.0, 13.0], [17.0, 17.01], [8.2, 8.81]);
    let c = foil([11.0, 13.0], [17.0, 18.5], [8.8, 8.81]);
    let seeds = [[12.0, 16.5, 8.205], [12.0, 17.005, 8.5], [12.0, 17.6, 8.805]];
    let said = follow(18, &[a, b, c], &seeds);
    assert!(said.as_ref().is_some_and(|w| w.contains("2 places apart")), "bent tie: {said:?}");
}

/// Cell [12, 16, 8] of `fork(17)`'s slot, its samples seeing material only in its middle.
fn in_the_slot() -> Classified {
    cell([12, 16, 8], 1, bits(|p| (p[1] == 1 || p[1] == 2) && p[2] == 0))
}

#[test]
fn every_piece_in_a_deferred_cell_is_followed_not_one_point_of_it() {
    // A lump at the cell's middle, where one point of its material is found first, and a bridge
    // no sample sees across the slot beside it: the bridge ties the tines, however lone the lump.
    let lump = ([12.45, 16.45, 8.45], [12.55, 16.55, 8.55]);
    let bridge = ([12.05, 15.5, 8.10], [12.15, 17.5, 8.11]);
    assert_eq!(settled(17, &[in_the_slot()], &[lump]), None);
    let said = settled(17, &[in_the_slot()], &[lump, bridge]);
    assert!(said.as_ref().is_some_and(|w| w.contains("2 places apart")), "lump and bridge: {said:?}");
    // Two slivers of the one cell: both are its box's, followed whole.
    let twice = [in_the_slot(), Classified { coef: 2.0, ..in_the_slot() }];
    let said = settled(17, &twice, &[lump, bridge]);
    assert!(said.as_ref().is_some_and(|w| w.contains("2 places apart")), "two slivers: {said:?}");
}

#[test]
fn a_lone_lump_beside_a_foil_on_one_tine_is_cleared() {
    // A foil on one tine stopping 0.1 short of the other, with a lump at the cell's middle.
    let lump = ([12.45, 16.45, 8.45], [12.55, 16.55, 8.55]);
    for foil in [([11.0, 15.5, 8.2], [13.0, 16.9, 8.21]), ([11.0, 16.1, 8.2], [13.0, 17.5, 8.21])] {
        assert_eq!(settled(17, &[in_the_slot()], &[lump, foil]), None, "{foil:?}");
    }
}

#[test]
fn a_deferred_cell_not_followed_whole_is_told_as_a_tie() {
    // Material whose field no bound shows one convex piece: the cell's parts at the floor are
    // not shown one piece each, so no point is sure to be given each piece.
    let shape = {
        use ink_core::graph::{Graph, UnOp, Var};
        let mut g = Graph::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let at = |g: &mut Graph, v, c: f64| {
            let c = g.constant(c);
            g.sub(v, c)
        };
        let (dx, dy, dz) = (at(&mut g, x, 12.5), at(&mut g, y, 16.5), at(&mut g, z, 8.5));
        let saddle = g.mul(dx, dy);
        let flat = g.un(UnOp::Abs, dz);
        let thin = g.constant(0.01);
        let thin = g.sub(flat, thin);
        let lump = g.max(saddle, thin);
        std::sync::Arc::new(Tape::new(&g, lump))
    };
    let ctx = Ctx::new(0.0, Vec::new());
    let b = cell_box([12.5, 16.5, 8.5], 1.0);
    assert!(pieces_in(&shape, &ctx, b, 1.0 / K as f64 / LOST_FLOOR, PIECES).is_none());
    // Too many parts.
    let bridge = forked(17, &[([12.05, 15.5, 8.10], [12.15, 17.5, 8.11]), ([12.45, 16.45, 8.45], [12.55, 16.55, 8.55])]);
    assert!(pieces_in(&bridge, &ctx, b, 1.0 / K as f64 / LOST_FLOOR, 2).is_none());
    // A walk that runs out of steps, or a point of air, leaves the cell told.
    let foil = part(&[([11.0, 16.2, 8.2], [13.0, 16.8, 8.21])]);
    let deferred = |seeds: Vec<V3>| [Deferred { at: [12.5, 16.5, 8.5], places: 2, seeds }];
    let told = |follow: &mut slivers::Follow, seeds| follow_deferred(follow, &deferred(seeds), &|_| false).map(|t| t.1);
    let (seed, s) = (vec![[12.0, 16.5, 8.205]], 8.0 / K as f64);
    assert_eq!(told(&mut slivers::Follow::new(&foil, &ctx, s), seed.clone()), None);
    assert!(told(&mut slivers::Follow::new(&foil, &ctx, s).at_most(1), seed).is_some_and(|w| w.contains("2 places apart")));
    assert!(told(&mut slivers::Follow::new(&foil, &ctx, s), vec![[12.5, 16.5, 8.5]]).is_some_and(|w| w.contains("2 places apart")));
}

#[test]
fn a_deferred_cell_given_no_point_of_its_material_is_told_as_a_tie() {
    // A sheet where the field is zero and nowhere below it: no part of the cell shows a piece
    // of material, and a cell with no point to follow it from is not cleared for that.
    let sheet = {
        use ink_core::graph::{Graph, UnOp, Var};
        let mut g = Graph::new();
        let z = g.var(Var::Z);
        let mid = g.constant(8.5);
        let dz = g.sub(z, mid);
        let flat = g.un(UnOp::Abs, dz);
        std::sync::Arc::new(Tape::new(&g, flat))
    };
    let ctx = Ctx::new(0.0, Vec::new());
    assert!(pieces_in(&sheet, &ctx, cell_box([12.5, 16.5, 8.5], 1.0), 1.0 / K as f64 / LOST_FLOOR, PIECES).is_none());
    let none = [Deferred { at: [12.5, 16.5, 8.5], places: 2, seeds: Vec::new() }];
    let told = follow_deferred(&mut slivers::Follow::new(&sheet, &ctx, 8.0 / K as f64), &none, &|_| false);
    assert!(told.as_ref().is_some_and(|t| t.1.contains("2 places apart")), "{told:?}");
}

/// `fork(17)` with `more` material, cell [12, 16, 8] of its slot deferred, its material followed
/// from `seed` alone, after material at `taken` is followed as a study's is.
fn deferred(more: &[(V3, V3)], seed: V3, taken: &[V3]) -> Option<String> {
    let kept = sorted(fork(17));
    let Numbering { cell_nodes, hung_on, .. } = number(&kept, DIMS, MAX_DEPTH, &[], false);
    let cell = [Deferred { at: [12.5, 16.5, 8.5], places: 2, seeds: vec![seed] }];
    tied(&kept, DIMS, ([0.0; 3], 8.0), (&forked(17, more), None, &Ctx::new(0.0, Vec::new())), (&cell_nodes, &hung_on), (taken, &[], &cell)).map(|t| t.1)
}

#[test]
fn a_rod_off_a_foils_edge_no_probe_finds_is_not_cleared() {
    // A foil on the lower tine, its edge in the slot, and beside a point of that edge a rod
    // thinner than the shortest probe, off every way probed, across to the upper tine. Steps
    // lead on from the point along the edge, so only its box shows the rod leaving it: a
    // deferred cell's material, followed whole from that point, is followed along the rod.
    let foil = ([11.0, 15.5, 8.4], [13.0, 16.22, 8.41]);
    let rod = ([12.003, 16.2, 8.4], [12.005, 17.5, 8.41]);
    let at = [12.0, 16.21, 8.405];
    assert_eq!(follow(17, &[foil], &[at]), None);
    assert_eq!(deferred(&[foil], at, &[]), None);
    let said = deferred(&[foil, rod], at, &[]);
    assert!(said.as_ref().is_some_and(|w| w.contains("2 places apart")), "deferred foil and rod: {said:?}");
    // Nor is it cleared where the foil is followed by probes alone too, from that point or one
    // beside it: the cell's material is followed whole first, not joined to what the probes took.
    for taken in [at, [12.3, 16.1, 8.405]] {
        let said = deferred(&[foil, rod], at, &[taken]);
        assert!(said.as_ref().is_some_and(|w| w.contains("2 places apart")), "foil followed from {taken:?} too: {said:?}");
    }
}

// Not yet so: followed by probes alone, the rod is not found.
#[test]
#[ignore]
fn a_rod_off_a_foils_edge_no_probe_finds_is_followed_from_a_point_of_the_foil() {
    let foil = ([11.0, 15.5, 8.4], [13.0, 16.22, 8.41]);
    let rod = ([12.003, 16.2, 8.4], [12.005, 17.5, 8.41]);
    let said = follow(17, &[foil, rod], &[[12.0, 16.21, 8.405]]);
    assert!(said.as_ref().is_some_and(|w| w.contains("2 places apart")), "foil and rod: {said:?}");
}

#[test]
fn a_wire_off_a_foils_edge_too_thin_to_find_is_followed_or_refused_never_cleared() {
    // As the rod above, but 1e-7 across: thinner than the search for a piece crossing a part of a
    // box's faces halves to, so that search cannot say whether the part holds it. A deferred
    // cell's material is either followed across the slot or the walk refused, never taken as
    // no material.
    let foil = ([11.0, 15.5, 8.4], [13.0, 16.22, 8.41]);
    let at = [12.0, 16.21, 8.405];
    assert_eq!(deferred(&[foil], at, &[]), None);
    for x in [12.00313, 12.0041] {
        let wire = ([x, 16.2, 8.40513], [x + 1e-7, 17.5, 8.4051301]);
        assert!(deferred(&[foil, wire], at, &[]).is_some(), "foil and wire at x {x}: cleared");
    }
}

mod study;
mod surface;
