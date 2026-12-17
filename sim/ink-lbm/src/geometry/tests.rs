use super::*;
use ink_core::graph::{Graph, Var};

/// Every link's code reads back as the link (the kernels and the hosts'
/// passes find a link's source from its code: `Link::source`).
#[test]
fn a_links_code_reads_back() {
    let mut links = vec![Link::Pull, Link::Bounce, Link::Wall(0.25), Link::Wall(1.0), Link::Port(1), Link::Port(37)];
    links.extend((0..6).map(Link::Face));
    links.extend((1..8).map(Link::Slip));
    for l in links {
        assert_eq!(Link::from_code(l.code()), l, "{l:?}");
    }
}

/// A sheet 0.2 thick between two nodes is a wall on both sides, at the
/// first solid point from each.
#[test]
fn a_sheet_between_nodes_is_a_wall() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let c = g.constant(4.0);
    let d = g.sub(x, c);
    let a = g.un(ink_core::graph::UnOp::Abs, d);
    let t = g.constant(0.1);
    let s = g.sub(t, a);
    let tape = Tape::new(&g, s);
    let ctx = Ctx::new(0.0, vec![]);
    let faces = [[Face::Periodic; 2]; 3];
    let v = voxelize(&tape, &[], [0.0; 3], 1.0, [8, 2, 2], faces, [[true; 2]; 3], &[], false, &ctx).unwrap();
    assert_eq!(v.fluid_cells, 32);
    // the node at x = 3.5, its link toward +x (incoming direction 2)
    let id = 3;
    let r = (v.kind[id] >> 2) as usize;
    assert_eq!(v.kind[id] & 3, BOUNDARY);
    assert!((v.rec.q[2][r] - 0.4).abs() < 1e-4, "{}", v.rec.q[2][r]);
    assert_eq!(v.bodies.cells.len(), 1); // joined across the periodic x face
    assert!(!v.warnings.is_empty());
}

/// A block's tape is the field on the whole box its nodes' links reach,
/// across a periodic seam too, with the parts away from it dropped: a
/// row of 64 spheres (`reduce min`'s balanced tree, as a catalog
/// heatsink's pins) keeps a few near each block (but at the seam, whose
/// two sides keep opposite ends of the row). Each node and link
/// evaluated the whole row: a 121-pin heatsink's lattice took 92 s to
/// build on 6 CPUs, 12.5 s with block tapes.
#[test]
fn a_blocks_tape_is_the_field_near_it() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let mut f = vec![];
    for k in 0..64 {
        let c = g.constant(2.0 * k as f64);
        let dx = g.sub(x, c);
        let s = [dx, y, z].map(|v| g.un(ink_core::graph::UnOp::Square, v));
        let r2 = g.add(s[0], s[1]);
        let r2 = g.add(r2, s[2]);
        let r = g.un(ink_core::graph::UnOp::Sqrt, r2);
        let rad = g.constant(0.8);
        f.push(g.sub(r, rad));
    }
    while f.len() > 1 {
        f = f.chunks(2).map(|p| if let [a, b] = p { g.min(*a, *b) } else { p[0] }).collect();
    }
    let tape = Tape::new(&g, f[0]);
    let ctx = Ctx::new(0.0, vec![]);
    let (lo, h, dims) = ([0.0, -2.0, -2.0], 0.25, [512, 16, 16]);
    let dom = Domain { lo, size: std::array::from_fn(|a| dims[a] as f64 * h), periodic: [true, false, false] };
    let blocks = Blocks::classify(&tape, &ctx, dom, h, dims);
    let full = |p: V3| ink_core::eval::eval_point(&tape, &ctx, p);
    let mut longest = 0;
    for b in 0..blocks.class.len() {
        let c = [b % blocks.nb[0], (b / blocks.nb[0]) % blocks.nb[1], b / (blocks.nb[0] * blocks.nb[1])];
        if blocks.class[b] != Class::Mixed {
            continue;
        }
        let seam = c[0] == 0 || c[0] == blocks.nb[0] - 1;
        let near = blocks.near[b].as_ref().unwrap_or(&tape);
        if !seam {
            longest = longest.max(near.len());
        }
        // over the box its nodes' links reach, wrapped into the domain
        for i in 0..=20 {
            let p: V3 = std::array::from_fn(|a| {
                let (u, v) = (lo[a] + ((c[a] * BLOCK) as f64 - 0.5) * h, lo[a] + (((c[a] + 1) * BLOCK).min(dims[a]) as f64 + 0.5) * h);
                u + (v - u) * [i as f64 / 20.0, (i * 7 % 21) as f64 / 20.0, (i * 13 % 21) as f64 / 20.0][a]
            });
            let w: V3 = std::array::from_fn(|a| p[a] + dom.shift(p)[a]);
            assert_eq!(ink_core::eval::eval_point(near, &ctx, w), full(w), "block {c:?} at {w:?}");
        }
    }
    eprintln!("the row's tape: {} instructions; a block's at most {longest}", tape.len());
    assert!(longest * 8 < tape.len(), "{longest} of {}", tape.len());
    // the nodes, by their blocks' tapes
    let inside = blocks.inside(&ctx, lo, h, dims);
    for (id, i) in inside.iter().enumerate() {
        let p = node(lo, h, ijk(id, dims));
        assert_eq!(*i, full(p) < 0.0, "{p:?}");
    }
}

fn x_tape(build: impl FnOnce(&mut Graph, ink_core::graph::NodeId) -> ink_core::graph::NodeId) -> Tape {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let r = build(&mut g, x);
    Tape::new(&g, r)
}

/// A box off the origin, periodic: a link's crossing of a seam, found
/// from rounded points, fell on its own end (an interval (0.49999999999999994,
/// 0.5) cut again at 0.5), and the search recursed until the stack
/// overflowed.
#[test]
fn a_link_across_a_periodic_seam_is_cut_once() {
    let tape = x_tape(|g, x| {
        let c = g.constant(4.2);
        g.sub(x, c)
    });
    let ctx = Ctx::new(0.0, vec![]);
    let v = voxelize(&tape, &[], [0.1, 0.2, 0.0], 1.0, [8, 8, 1], [[Face::Periodic; 2]; 3], [[true; 2]; 3], &[], false, &ctx).unwrap();
    // fluid from x = 0.1 to 4.2: nodes 0.6 .. 3.6, walled at 4.2 and,
    // across the seam, at 8.1 (where the field is 3.9: solid)
    assert_eq!(v.fluid_cells, 4 * 8);
    assert_eq!(v.bodies.cells.len(), 1);
}

/// 100000 x - (100000 x + 1) is -1 everywhere, but its interval bound
/// over a piece spans 2 x 10^5 its width: no bound decided it, and every
/// undecided piece was taken as a wall: 320 wall links, 8 bodies, and
/// warnings of thin solids and moved walls that do not exist. Its slope
/// bound is exactly 0, so the centred form shows it fluid at once.
#[test]
fn loose_bounds_invent_no_walls() {
    let tape = x_tape(|g, x| {
        let k = g.constant(100000.0);
        let a = g.mul(k, x);
        let one = g.constant(1.0);
        let b = g.add(a, one);
        g.sub(a, b)
    });
    let ctx = Ctx::new(0.0, vec![]);
    let v = voxelize(&tape, &[], [0.0; 3], 1.0, [8, 2, 2], [[Face::Periodic; 2]; 3], [[true; 2]; 3], &[], false, &ctx).unwrap();
    assert_eq!(v.fluid_cells, 32);
    assert_eq!(v.rec.len(), 0, "{} boundary cells", v.rec.len());
    assert_eq!(v.bodies.cells.len(), 1);
    assert!(v.warnings.is_empty(), "{:?}", v.warnings);
}

/// A bore's wall, met by every link that crosses it: the piece of the
/// link just before its crossing is within the bounds' slack of zero,
/// and no bound decides it. Taken as undecided, `ink flow` warned of
/// thousands of links on every round passage (2736 on the quick
/// start's pipe; 3840 here at 0.25 mm), all of them that piece. At any
/// cell size and placement, none is left undecided; a sheet the search
/// cannot resolve still is (`a_sheet_the_search_cannot_resolve_is_reported`).
#[test]
fn a_bores_wall_leaves_no_link_undecided() {
    use ink_core::graph::UnOp;
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let y2 = g.un(UnOp::Square, y);
    let z2 = g.un(UnOp::Square, z);
    let r2 = g.add(y2, z2);
    let r = g.un(UnOp::Sqrt, r2);
    let two = g.constant(2.0);
    let a = g.sub(r, two);
    let ax = g.un(UnOp::Abs, x);
    let ten = g.constant(10.0);
    let b = g.sub(ax, ten);
    let f = g.max(a, b);
    let tape = Tape::new(&g, f);
    let ctx = Ctx::new(0.0, vec![]);
    for (h, off) in [(0.25, 0.0), (0.25, 0.1), (0.4, 0.0), (0.5, 0.17), (0.13, 0.0)] {
        let lo = [-10.0, -2.0 - off, -2.0 - off];
        let dims = [(20.0 / h) as usize, (4.5 / h) as usize, (4.5 / h) as usize];
        let v = voxelize(&tape, &[], lo, h, dims, [[Face::Wall; 2]; 3], [[true; 2]; 3], &[], false, &ctx).unwrap();
        let walls = (0..v.rec.len()).filter(|&r| (1..Q).any(|j| v.rec.q[j][r] > 0.0)).count();
        assert!(walls > 100 && !v.warnings.iter().any(|w| w.contains("could not decide")), "{h} mm, off {off}: {} wall nodes, {:?}", walls, v.warnings);
    }
}
