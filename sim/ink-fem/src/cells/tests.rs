use super::numbering::grow;
use super::*;
use crate::eval::Ctx;

fn bits(at: &[[usize; 3]]) -> u64 {
    at.iter().fold(0, |m, p| m | 1 << (p[0] + K * p[1] + K * K * p[2]))
}

#[test]
fn pieces_are_the_touching_samples() {
    let layer = |c: usize| bits(&(0..16).map(|i| [i % 4, i / 4, c]).collect::<Vec<_>>());
    assert_eq!(pieces(layer(0) | layer(2)), vec![layer(0), layer(2)]);
    assert_eq!(pieces(layer(1) | layer(2)).len(), 1);
    assert_eq!(pieces(bits(&[[0, 0, 0], [1, 1, 1], [2, 2, 2], [3, 3, 3]])).len(), 1);
    assert_eq!(pieces(bits(&[[3, 0, 0], [0, 1, 0]])).len(), 2);
    assert_eq!(pieces(bits(&[[0, 3, 0], [0, 0, 1]])).len(), 2);
    assert_eq!(grow(bits(&[[0, 0, 0]])), bits(&[[0, 0, 0], [1, 0, 0], [0, 1, 0], [1, 1, 0], [0, 0, 1], [1, 0, 1], [0, 1, 1], [1, 1, 1]]));
}

#[test]
fn neighbours_touch_where_their_samples_do() {
    let (a, b) = (bits(&[[3, 1, 1]]), bits(&[[0, 2, 2]]));
    assert!(touch(a, b, [1, 0, 0]) && touch(b, a, [-1, 0, 0]));
    assert!(!touch(a, bits(&[[0, 3, 1]]), [1, 0, 0]));
    assert!(!touch(a, bits(&[[1, 1, 1]]), [1, 0, 0]));
    assert!(touch(bits(&[[3, 3, 2]]), bits(&[[0, 0, 1]]), [1, 1, 0]));
    assert!(!touch(bits(&[[3, 2, 2]]), bits(&[[0, 0, 1]]), [1, 1, 0]));
    assert!(touch(bits(&[[3, 3, 3]]), bits(&[[0, 0, 0]]), [1, 1, 1]));
    assert!(touch(ALL, ALL, [-1, 1, 0]));
}

struct At([i64; 3], u8, [u16; 3], u64);

impl Placed for At {
    fn idx(&self) -> [i64; 3] {
        self.0
    }
    fn level(&self) -> u8 {
        self.1
    }
    fn sub(&self) -> [u16; 3] {
        self.2
    }
    fn mask(&self) -> u64 {
        self.3
    }
}

fn masks() -> Vec<u64> {
    let mut next = xorshift(0x9E37_79B9_7F4A_7C15);
    let layer = |a: usize, c: usize| bits(&(0..64).map(|i| [i % 4, (i / 4) % 4, i / 16]).filter(|p| p[a] == c).collect::<Vec<_>>());
    let mut out = vec![ALL, 1, 1 << 63, layer(0, 0), layer(0, 3), layer(1, 1), layer(2, 2)];
    out.extend((0..12).map(|i| match i % 3 {
        0 => next() & next() & next(),
        1 => next(),
        _ => next() | next(),
    }));
    out
}

#[test]
fn cells_of_one_size_touch_as_neighbours_do() {
    let masks = masks();
    for level in [0u8, 2, 3] {
        let n = 1i64 << level;
        let at = |g: [i64; 3], m: u64| At(g.map(|v| v.div_euclid(n)), level, g.map(|v| v.rem_euclid(n) as u16), m);
        for d in 0..125i64 {
            let off = [d % 5 - 2, (d / 5) % 5 - 2, d / 25 - 2];
            for (i, &a) in masks.iter().enumerate() {
                for &b in &masks[i..] {
                    let (ca, cb) = (at([0; 3], a), at(off, b));
                    let want = match off {
                        [0, 0, 0] => pieces(a | b).len() < pieces(a).len() + pieces(b).len() || a & b != 0,
                        o if o.iter().all(|v| v.abs() <= 1) => touch(a, b, o),
                        _ => false,
                    };
                    assert_eq!(touching(&ca, &cb), want, "level {level}, offset {off:?}, {a:#x} against {b:#x}");
                    assert_eq!(touching(&cb, &ca), want, "level {level}, offset {off:?}, {b:#x} against {a:#x}");
                }
            }
        }
    }
    let (low, high) = (bits(&[[0, 0, 0], [1, 0, 0]]), bits(&[[3, 0, 0]]));
    assert!(!touching(&At([4, 5, 6], 2, [1, 3, 0], low), &At([4, 5, 6], 2, [1, 3, 0], high)));
}

#[test]
fn cells_of_two_sizes_touch_where_the_smaller_ones_samples_meet_the_larger_ones() {
    let masks = masks();
    let k = K as i64;
    for level in [1u8, 2, 3] {
        let (n, side) = (1i64 << level, 1i64 << (MAX_DEPTH - level));
        let whole = 1i64 << MAX_DEPTH;
        let mut seen = [0usize; 2];
        for d in 0..(n + 2).pow(3) {
            let g = [d % (n + 2) - 1, (d / (n + 2)) % (n + 2) - 1, d / (n + 2).pow(2) - 1];
            if g.iter().all(|&v| (0..n).contains(&v)) {
                continue;
            }
            for (i, &a) in masks.iter().enumerate() {
                let b = masks[(i * 7 + d as usize) % masks.len()];
                let child = At(g.map(|v| v.div_euclid(n)), level, g.map(|v| v.rem_euclid(n) as u16), a);
                let cell = At([0; 3], 0, [0; 3], b);
                let want = (0..27i64).map(|o| [o % 3 - 1, (o / 3) % 3 - 1, o / 9 - 1]).filter(|o| *o != [0; 3]).any(|o| {
                    let place: [i64; 3] = std::array::from_fn(|x| (g[x] + o[x]) * side);
                    place.iter().all(|&v| (0..whole).contains(&v)) && touch(a, window(b, [0; 3], whole, place.map(|v| v * k), side), o)
                });
                assert_eq!(touching(&child, &cell), want, "level {level}, child {g:?}, {a:#x} against {b:#x}");
                assert_eq!(touching(&cell, &child), want, "level {level}, child {g:?}, {b:#x} against {a:#x}");
                seen[usize::from(want)] += 1;
            }
        }
        assert!(seen[0] > 100 && seen[1] > 100, "level {level}: {seen:?}");
    }
    let child = |y: u16, m: u64| At([1, 0, 0], 2, [0, y, 0], m);
    let layer = bits(&(0..16).map(|i| [3, i % 4, i / 4]).collect::<Vec<_>>());
    assert!(touching(&child(0, ALL), &At([0; 3], 0, [0; 3], layer)));
    assert!(!touching(&child(0, ALL), &At([0; 3], 0, [0; 3], bits(&[[2, 0, 0]]))));
    let far = bits(&[[3, 2, 0]]);
    assert!(touching(&child(1, ALL), &At([0; 3], 0, [0; 3], far)) && !touching(&child(0, ALL), &At([0; 3], 0, [0; 3], far)));
}

fn cell(g: [i64; 3], side: i64, mask: u64) -> Classified {
    let n = 1i64 << MAX_DEPTH;
    Classified {
        idx: g.map(|v| v.div_euclid(n)),
        frac: if mask == ALL { 1.0 } else { 0.5 },
        coef: 1.0,
        nu: 0.3,
        moments: (mask != ALL).then_some([0.0; 27]),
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

#[test]
fn locating_refined_cells_keeps_plane_and_piece_tie_breaks() {
    let grid = Grid::new([0.0; 3], 1.0);
    let n = 1 << MAX_DEPTH;
    let mut cells = vec![cell([0; 3], n / 2, ALL), cell([n / 2, 0, 0], 1, 1), cell([n / 2, 0, 0], 1, 1 << 63)];
    cells.push(cell([n, 0, 0], n, ALL));
    let at = |x| in_cell(&cells, [3, 1, 1], [x, 0, 0]);
    assert_eq!(at(0), 0..3);
    assert_eq!(at(1), 3..4);
    assert!(at(2).is_empty());
    let hit = |q| locate(&cells, at(0), &grid, q).map(|(i, _)| i);
    assert_eq!(hit([0.5, 0.01, 0.01]), Some(0));
    assert_eq!(hit([0.51, 0.01, 0.01]), Some(1));
    assert_eq!(hit([0.61, 0.11, 0.11]), Some(2));
    assert_eq!(hit([0.75; 3]), None);
}

fn numbered(mut cells: Vec<Classified>, dims: [i64; 3]) -> Numbering {
    cells.sort_by_key(|c| {
        let at = |a: usize| u32::from(c.sub[a]) << (MAX_DEPTH - c.level);
        (grid::index(c.idx.map(|v| v as usize), dims.map(|v| v as usize)), at(2), at(1), at(0))
    });
    let n = number(&cells, dims, MAX_DEPTH, &[], false);
    for (c, nodes) in cells.iter().zip(&n.cell_nodes) {
        let (lo, side) = lattice(c, MAX_DEPTH);
        for (j, &node) in nodes.iter().enumerate() {
            let at: [i64; 3] = std::array::from_fn(|a| lo[a] + (j >> a & 1) as i64 * side);
            assert_eq!(n.node_idx[node as usize], at, "a node of the cell at {lo:?}, {side} a side");
        }
    }
    let hangs: std::collections::HashSet<u32> = n.hang.iter().map(|h| h.0).collect();
    assert_eq!(hangs.len(), n.hang.len(), "a node hangs once");
    for (node, on) in &n.hang {
        let at = n.node_idx[*node as usize];
        assert!(on.iter().all(|m| m.1 > 0.0 && !hangs.contains(&m.0)), "the node at {at:?} hangs on {on:?}");
        assert!((on.iter().map(|m| m.1).sum::<f64>() - 1.0).abs() < 1e-12, "the node at {at:?} hangs on {on:?}");
        for a in 0..3 {
            let placed: f64 = on.iter().map(|m| m.1 * n.node_idx[m.0 as usize][a] as f64).sum();
            assert!((placed - at[a] as f64).abs() < 1e-9, "the node at {at:?} is placed at {placed} along {a} by {on:?}");
        }
    }
    n
}

#[test]
fn two_pieces_joined_at_a_smaller_cells_corner_hang_on_the_larger_of_their_cells() {
    let cells = vec![
        cell([0, 0, 8], 8, ALL),
        cell([8, 4, 8], 4, ALL),
        cell([8, 5, 12], 1, ALL),
        cell([10, 6, 12], 2, ALL),
        cell([8, 6, 12], 2, 0x0000_0000_0000_cccc),
        cell([8, 6, 12], 2, 0xffff_ffff_0000_0000),
    ];
    let n = numbered(cells, [8, 4, 2]);
    let at = |p: [i64; 3]| n.node_idx.iter().position(|q| *q == p).expect("a node there") as u32;
    let corner: Vec<&(u32, Vec<(u32, f64)>)> = n.hang.iter().filter(|h| n.node_idx[h.0 as usize] == [8, 6, 12]).collect();
    let mut face = vec![(at([8, 0, 8]), 0.125), (at([8, 8, 8]), 0.375), (at([8, 0, 16]), 0.125), (at([8, 8, 16]), 0.375)];
    face.sort_unstable_by_key(|m| m.0);
    assert!(!corner.is_empty() && corner.iter().all(|h| h.1 == face), "{corner:?} for {face:?}");
}

#[test]
fn cells_of_any_sizes_and_pieces_are_numbered() {
    let mut next = xorshift(0x2545_F491_4F6C_DD1D);
    fn fill(lo: [i64; 3], side: i64, next: &mut impl FnMut() -> u64, out: &mut Vec<Classified>) {
        match next() % 16 {
            0..6 if side > 1 => {
                let half = side / 2;
                (0..8).for_each(|j| fill(std::array::from_fn(|a| lo[a] + (j >> a & 1) * half), half, next, out));
            }
            0..3 => {}
            3..9 => out.push(cell(lo, side, ALL)),
            r => {
                let mask = match r % 3 {
                    0 => next() & next() & next(),
                    1 => next(),
                    _ => next() | next(),
                };
                out.extend(pieces(mask).into_iter().map(|piece| cell(lo, side, piece)));
            }
        }
    }
    let (dims, whole) = ([3, 2, 2], 1i64 << MAX_DEPTH);
    let (mut hung, mut in_pieces) = (0, 0);
    for _ in 0..300 {
        let mut cells = Vec::new();
        for g in 0..dims[0] * dims[1] * dims[2] {
            fill([g % dims[0], (g / dims[0]) % dims[1], g / (dims[0] * dims[1])].map(|v| v * whole), whole, &mut next, &mut cells);
        }
        in_pieces += cells.windows(2).filter(|w| lattice(&w[0], MAX_DEPTH) == lattice(&w[1], MAX_DEPTH)).count();
        hung += numbered(cells, dims).hang.len();
    }
    assert!(hung > 10_000 && in_pieces > 1000, "{hung} hanging nodes, {in_pieces} cells in pieces");
}

#[test]
fn a_window_sees_a_cell_on_finer_samples() {
    let half = bits(&(0..64).map(|i| [i % 4, (i / 4) % 4, i / 16]).filter(|p| p[0] < 2).collect::<Vec<_>>());
    assert_eq!(window(half, [0; 3], 2, [0; 3], 1), ALL);
    assert_eq!(window(half, [0; 3], 2, [4, 0, 0], 1), 0);
    assert_eq!(window(ALL, [0; 3], 2, [-2, 0, 0], 1), bits(&(0..64).map(|i| [i % 4, (i / 4) % 4, i / 16]).filter(|p| p[0] >= 2).collect::<Vec<_>>()));
}

#[test]
fn a_line_recast_by_the_binary_search_is_not_recast_again() {
    // Convex: max of four planes. At the origin the field rises along x (every plane does), so
    // the search finds x + z - 3/2 and recasts along its normal n1 = (1, 0, 1)/sqrt 2. That
    // line meets the steep 0.3x - 2z - 1.2 nearest the centre; recasting it again would
    // measure the chord along that plane's normal (1.31) instead of n1's (1.90).
    let mut g = ink_core::graph::Graph::new();
    let (x, z) = (g.var(ink_core::graph::Var::X), g.var(ink_core::graph::Var::Z));
    let planes: Vec<_> = [[0.5, 0.0, -1.0], [1.0, 1.0, -1.5], [0.2, 2.0, -1.4], [0.3, -2.0, -1.2]]
        .iter()
        .map(|&[a, c, d]| {
            let (a, c, d) = (g.constant(a), g.constant(c), g.constant(d));
            let (ax, cz) = (g.mul(a, x), g.mul(c, z));
            let sum = g.add(ax, cz);
            g.add(sum, d)
        })
        .collect();
    let root = planes[1..].iter().fold(planes[0], |m, p| g.max(m, *p));
    let shape = Arc::new(Tape::new(&g, root));
    let chords = sample_chords(&shape, None, None, &Ctx::new(0.0, Vec::new()), &[[0.0; 3]], 1.0, 4.5);
    let along = 0.9 + 1.2 / 1.7 * 2f64.sqrt();
    let got = chords[0][0].expect("a material chord");
    assert!(got >= along && got <= along + 0.25, "chord {got}, n1's {along}");
}

/// Whole cells that meet by an edge or a corner alone are paired whatever their sizes, once, and not where a third
/// joins them face to face.
#[test]
fn whole_cells_that_meet_by_an_edge_alone_are_paired() {
    let a = ([8, 8, 8], 8);
    for (why, others, paired) in [
        ("by an edge", vec![([16, 8, 16], 8)], true),
        ("by a corner", vec![([0, 16, 0], 8)], true),
        ("by a face", vec![([16, 8, 8], 8)], false),
        ("a third between them", vec![([16, 8, 16], 8), ([16, 8, 8], 8)], false),
        ("a child on its edge", vec![([6, 12, 16], 2)], true),
        ("a child on its edge, another between them", vec![([6, 12, 16], 2), ([4, 12, 12], 4)], false),
        ("two about a corner join it", vec![([16, 16, 16], 8), ([16, 8, 8], 8), ([16, 16, 8], 8)], false),
        ("one about a corner does not", vec![([16, 16, 16], 8), ([16, 8, 8], 8)], true),
    ] {
        let cells: Vec<Classified> = std::iter::once(a).chain(others).map(|(g, side)| cell(g, side, ALL)).collect();
        let pairs = meet_by_an_edge(&cells, [4; 3]);
        assert_eq!(pairs.iter().any(|&(i, j)| (i.min(j), i.max(j)) == (0, 1)), paired, "{why}: {pairs:?}");
        assert!(pairs.iter().all(|&(i, j)| i != j && !pairs.contains(&(j, i))), "{why}: {pairs:?}");
    }
}

/// A sample as far from its part's hidden end, where the next part goes on flush, as from the face beside it read the
/// mean of the two ways, and a solid joint as 0.2 mm thin along it.
#[test]
fn a_sample_between_two_faces_reads_its_chord_square_to_each() {
    let mut g = ink_core::graph::Graph::new();
    let (x, z) = (g.var(ink_core::graph::Var::X), g.var(ink_core::graph::Var::Z));
    let from = g.constant(-0.15);
    let start = g.sub(from, x);
    let end = g.max(x, z);
    let near = g.max(end, start);
    let back = g.neg(x);
    let next = g.max(back, z);
    let root = g.min(near, next);
    let ctx = Ctx::new(0.0, Vec::new());
    let read = |shape| sample_chords(&Arc::new(Tape::new(&g, shape)), None, None, &ctx, &[[-0.03125, 0.0, -0.03125]], 0.25, 0.5)[0][0];
    assert_eq!(read(root), Some(f64::INFINITY), "the two parts are one");
    assert!(read(near).is_some_and(|c| (0.15..0.25).contains(&c)), "the first alone is 0.15 thick");
}
