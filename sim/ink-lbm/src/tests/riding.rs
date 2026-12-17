//! Walls riding the free stream, and the force on each piece of the wall.

use super::*;

/// The band (`Setup::band`): a block 40 x 20 x 20 mm in a stream along
/// +x, three levels of 1 mm finest cells: the finest is the block's hull
/// with `refine::BAND` cells round it and its length downstream (in
/// whole cells of the level outside), the next as the finest would be
/// without the band (a quarter of the block's length round it, two
/// lengths downstream).
#[test]
fn the_band_wraps_the_walls() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let ax = g.un(UnOp::Abs, x);
    let ay = g.un(UnOp::Abs, y);
    let az = g.un(UnOp::Abs, z);
    let (c20, c10) = (g.constant(20.0), g.constant(10.0));
    let ex = g.sub(ax, c20);
    let ey = g.sub(ay, c10);
    let ez = g.sub(az, c10);
    let exy = g.max(ex, ey);
    let block = g.max(exy, ez);
    let f = g.neg(block);
    let mut st = Setup::new(Tape::new(&g, f), [-128.0, -64.0, -64.0], [256.0, 64.0, 64.0], 1.0, 1.8e-5, 1.2);
    st.faces = [[Face::Free([1000.0, 0.0, 0.0]); 2]; 3];
    st.levels = 3;
    st.band = true;
    let p = refine::places(&st, &ctx).unwrap();
    // finest cells from the box's corner: the block's hull [108, 148) in x
    let (fin, next) = (&p[2], &p[1]);
    assert_eq!(fin.size, 1);
    // (the hull from bounds on blocks of cells: up to a block wider)
    assert!((92..=100).contains(&fin.region[0][0]) && (188..=212).contains(&fin.region[1][0]), "{fin:?}");
    assert!((38..=46).contains(&fin.region[0][1]) && (82..=90).contains(&fin.region[1][1]), "{fin:?}");
    // the next: a quarter of the block's length round the band, two
    // lengths downstream of the block (one past the band's)
    assert!(next.region[0][0] + 10 <= fin.region[0][0] && next.region[1][0] >= fin.region[1][0] + 40, "{next:?}");
}

/// Walls riding the free stream (`rides`): the band test's block over a
/// strip 4 mm under it running the box's length (a guide rail under a
/// car), moving with the stream. The finest level wraps the block alone,
/// as without the strip, and the strip's length is not the boundary
/// layer's (laminar, the block's 40 mm, where the box's 256 would be
/// past the transition); held still, or spun, the strip is refined round
/// and takes the law.
#[test]
fn walls_riding_the_stream_are_not_refined_round() {
    let ctx = Ctx::new(0.0, vec![]);
    let u = [100_000.0, 0.0, 0.0];
    let setup = |motion: Option<(V3, V3)>, h: f64, levels: usize| {
        let mut g = Graph::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let ax = g.un(UnOp::Abs, x);
        let ay = g.un(UnOp::Abs, y);
        let az = g.un(UnOp::Abs, z);
        let (c20, c10, c4, c14, half) = (g.constant(20.0), g.constant(10.0), g.constant(4.0), g.constant(14.0), g.constant(0.5));
        let ex = g.sub(ax, c20);
        let ey = g.sub(ay, c10);
        let ez = g.sub(az, c10);
        let exy = g.max(ex, ey);
        let block = g.max(exy, ez);
        // the strip: |y| < 4, z < -14, along all of x
        let sy = g.sub(ay, c4);
        let sz = g.add(z, c14);
        let strip = g.max(sy, sz);
        let solid = g.min(block, strip);
        let f = g.neg(solid);
        let region = g.sub(strip, half);
        let mut st = Setup::new(Tape::new(&g, f), [-128.0, -64.0, -64.0], [256.0, 64.0, 64.0], h, 1.8e-5, 1.2);
        st.faces = [[Face::Free(u); 2]; 3];
        st.levels = levels;
        st.band = levels > 1;
        if let Some((velocity, spin)) = motion {
            st.wall_motion = vec![WallMotion { region: Tape::new(&g, region), velocity, spin, about: [0.0; 3] }];
        }
        st
    };
    let riding = Some((u, [0.0; 3]));
    let fin = |m| refine::places(&setup(m, 1.0, 3), &ctx).unwrap()[2].region;
    let r = fin(riding);
    assert!((92..=100).contains(&r[0][0]) && (188..=212).contains(&r[1][0]), "{r:?}");
    for m in [None, Some(([0.0; 3], [0.0; 3])), Some((u, [0.0, 1.0, 0.0]))] {
        assert!(fin(m)[0][0] < 40, "{:?}", fin(m));
    }
    // the law, on one level of 2 mm cells: the block's Reynolds number
    // 2.7e5, the box's 1.7e6
    let law = |m| {
        let st = setup(m, 2.0, 1);
        Domain::new(&st, &ctx).unwrap().law
    };
    assert!(law(riding).iter().all(|w| !w.law), "{:?}", law(riding));
    assert!(law(Some(([0.0; 3], [0.0; 3]))).iter().any(|w| w.law));
    // its walls' force is not the body's (`geometry::RIDES`): the
    // strip's nodes (under z -12) ride, the block's (over -12) do not
    let dm = Domain::new(&setup(riding, 2.0, 1), &ctx).unwrap();
    let rec = &dm.vox.rec;
    let [nx, ny, _] = dm.vox.dims;
    let (mut strip, mut block) = (0, 0);
    for r in (0..rec.len()).filter(|&r| rec.wall_reach[r] != 0.0) {
        let id = rec.cell[r] as usize;
        let z = geometry::node([-128.0, -64.0, -64.0], 2.0, [id % nx, (id / nx) % ny, id / (nx * ny)])[2];
        assert_eq!(!rec.still_wall(r), z < -12.0, "record {r} at z {z}");
        if z < -12.0 { strip += 1 } else { block += 1 }
    }
    assert!(strip > 0 && block > 0);
    // at a turbulent speed (the block's Reynolds number 8e5) the block
    // takes the wall law and the strip, as a moving floor, does not
    let u = [300_000.0, 0.0, 0.0];
    let mut st = setup(Some((u, [0.0; 3])), 2.0, 1);
    st.faces = [[Face::Free(u); 2]; 3];
    let dm = Domain::new(&st, &ctx).unwrap();
    assert!(dm.law.iter().any(|w| w.law), "{:?}", dm.law);
    let rec = &dm.vox.rec;
    let (mut strip, mut block) = (0, 0);
    for r in (0..rec.len()).filter(|&r| rec.wall_reach[r] != 0.0) {
        let id = rec.cell[r] as usize;
        let z = geometry::node([-128.0, -64.0, -64.0], 2.0, [id % nx, (id / nx) % ny, id / (nx * ny)])[2];
        let law = rec.law.get(r).is_some_and(|l| l.is_some());
        if z < -12.0 {
            assert!(!law, "record {r} at z {z}: a riding wall took the law");
        } else if law {
            block += 1;
        }
        strip += (z < -12.0) as usize;
    }
    assert!(strip > 0 && block > 0, "{strip} {block}");
}

/// Walls riding the free stream next to a body's own, a node between
/// them with links to both (a strip along the block's side, its top 0.5
/// mm under the nodes there, 2 mm cells, as a guide rail beside a
/// wheel): the links to the strip ride, those to the block do not, so
/// the block's force has the node's links to it alone (`geometry::RIDES`,
/// `Records::shares`); and a
/// motion that does not ride, given first, takes precedence over a
/// riding region holding the whole box (`motion_of`): the block, in the
/// first region, is refined round (`geometry::solid_bounds`), and its
/// walls' links do not ride.
#[test]
fn riding_walls_are_told_apart_per_link_and_by_precedence() {
    let ctx = Ctx::new(0.0, vec![]);
    let u = [100_000.0, 0.0, 0.0];
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let ax = g.un(UnOp::Abs, x);
    let ay = g.un(UnOp::Abs, y);
    let az = g.un(UnOp::Abs, z);
    let k = |g: &mut Graph, v: f64| g.constant(v);
    let (c20, c10) = (k(&mut g, 20.0), k(&mut g, 10.0));
    let ex = g.sub(ax, c20);
    let ey = g.sub(ay, c10);
    let ez = g.sub(az, c10);
    let exy = g.max(ex, ey);
    let block = g.max(exy, ez);
    // the strip: 10.5 < y < 18, z < -8.5, along all of x
    let (c14, c375, c85, quarter, half) = (k(&mut g, 14.25), k(&mut g, 3.75), k(&mut g, 8.5), k(&mut g, 0.25), k(&mut g, 0.5));
    let yc = g.sub(y, c14);
    let ayc = g.un(UnOp::Abs, yc);
    let sy = g.sub(ayc, c375);
    let sz = g.add(z, c85);
    let strip = g.max(sy, sz);
    let solid = g.min(block, strip);
    let f = g.neg(solid);
    let near_strip = g.sub(strip, quarter);
    let near_block = g.sub(block, half);
    let everywhere = k(&mut g, -1.0);
    let lo = [-128.0, -64.0, -64.0];
    let setup = |motions: Vec<(ink_core::graph::NodeId, V3)>, h: f64, levels: usize| {
        let mut st = Setup::new(Tape::new(&g, f), lo, [256.0, 64.0, 64.0], h, 1.8e-5, 1.2);
        st.faces = [[Face::Free(u); 2]; 3];
        st.levels = levels;
        st.band = levels > 1;
        st.wall_motion = motions.into_iter().map(|(r, velocity)| WallMotion { region: Tape::new(&g, r), velocity, spin: [0.0; 3], about: [0.0; 3] }).collect();
        st
    };
    // per link, by where it meets a wall: the block's (y < 10.25) never
    // ride, the strip's always (a link takes its own wall's motion:
    // `motion_of`)
    let check = |dm: &Domain| {
        let rec = &dm.vox.rec;
        let (mut mixed, mut rode) = (0, 0);
        for r in (0..rec.len()).filter(|&r| rec.wall_reach[r] != 0.0) {
            let links: Vec<usize> = (1..d3q27::Q).filter(|&j| rec.q[j][r] > 0.0).collect();
            for &j in &links {
                let p = dm.vox.crossing(r, j, lo, 2.0);
                let strip = p[1] > 10.25;
                assert_eq!(rec.rides(r, j), strip, "record {r} link {j} meets a wall at {p:?}");
                rode += rec.rides(r, j) as usize;
            }
            mixed += (rec.still_wall(r) && links.iter().any(|&j| rec.rides(r, j))) as usize;
        }
        assert!(rode > 0);
        mixed
    };
    assert!(check(&Domain::new(&setup(vec![(near_strip, u)], 2.0, 1), &ctx).unwrap()) > 0);
    // by precedence: the block still first, then all the box riding
    let first = vec![(near_block, [0.0; 3]), (everywhere, u)];
    let r = refine::places(&setup(first.clone(), 1.0, 3), &ctx).unwrap()[2].region;
    assert!((92..=100).contains(&r[0][0]) && (188..=212).contains(&r[1][0]), "{r:?}");
    check(&Domain::new(&setup(first, 2.0, 1), &ctx).unwrap());
    // the whole box riding alone: nothing to refine round
    let e = refine::places(&setup(vec![(everywhere, u)], 1.0, 3), &ctx).err().map(|e| e.to_string()).unwrap_or_default();
    assert!(e.contains("ride the free stream"), "{e}");
    // stepped (needs an adapter; 200 steps): the force kernel sums a
    // node's links to the strip apart from its links to the block
    // (`geometry::Records::shares`). A node whose walls all ride, or of
    // which none does, has its own sum alone; a node by both has one of
    // each, neither empty (it put 21% or more of its force on the strip,
    // Radeon 8060S), and the two together are the node's force as one
    // sum reads it (the same flow with no shares: the sums feed nothing
    // back) to rounding.
    let mut st = setup(vec![(near_strip, u)], 2.0, 1);
    st.initial_velocity = u;
    let run = |shared: bool| {
        let mut d = Domain::new(&st, &ctx).unwrap();
        if !shared {
            d.vox.rec.shares.clear();
            d.pieces.clear();
        }
        let mut lb = Lbm::on(&st, d, None, None).unwrap();
        for _ in 0..4 {
            lb.run(50);
            lb.sample();
        }
        lb.finish();
        lb
    };
    let lb = run(true);
    let rec = &lb.vox.rec;
    let (means, whole) = (lb.gpu.records(), run(false).gpu.records());
    assert_eq!((means.len(), whole.len()), (rec.sums(), rec.len()));
    let size = |v: [f64; 3]| v.iter().map(|c| c * c).sum::<f64>().sqrt();
    let (mut parts, mut strip) = (0, 0.0);
    for r in (0..rec.len()).filter(|&r| rec.wall_reach[r] != 0.0) {
        let sums: Vec<usize> = [r].into_iter().chain(rec.shares_of(r).map(|k| rec.len() + k)).collect();
        let (mut links, mut all) = (0, [0.0; 3]);
        for &a in &sums {
            let (of, own) = rec.sum(a);
            let f = means[a].force.map(|v| v as f64);
            assert!(of == r && own != 0 && links & own == 0, "record {r}: sum {a} of {of}, links {own:b} with {links:b}");
            assert!((1..d3q27::Q).filter(|j| own >> j & 1 != 0).all(|j| rec.rides(r, j) == rec.sum_rides(a)), "record {r}: sum {a} is of two kinds");
            assert!(size(f) > 0.0, "record {r}: sum {a} has no force");
            (links, all) = (links | own, ink_core::v3::add(all, f));
            if rec.sum_rides(a) {
                strip += f[0];
            }
        }
        let rides = sums.iter().map(|&a| rec.sum_rides(a)).collect::<Vec<_>>();
        let mixed = rec.still_wall(r) && (1..d3q27::Q).any(|j| rec.rides(r, j));
        assert_eq!(rides.len(), 1 + mixed as usize, "record {r}: {rides:?}");
        assert!(!mixed || rides[0] != rides[1], "record {r}: {rides:?}");
        assert_eq!(links, (1..d3q27::Q).filter(|&j| rec.q[j][r] > 0.0).fold(0, |m, j| m | 1u32 << j), "record {r}: its sums' links");
        let one = whole[r].force.map(|v| v as f64);
        assert!(size(ink_core::v3::sub(all, one)) <= 1e-6 * size(one), "record {r}: its sums {all:?}, as one {one:?}");
        parts += mixed as usize;
    }
    assert!(parts > 0);
    // the force's series (its rms, `Spread`) is the body's too: its
    // mean over the samples is the walls' force, not the strip's with it
    let series = lb.series();
    let (f, all) = (lb.means().force[0], series[0].0);
    let strip = strip * lb.density * (lb.lattice.dx * 1e-3).powi(4) / (lb.lattice.dt * lb.lattice.dt);
    assert!(strip.abs() > 1e-3 * f.abs(), "the strip's force {strip} on {f}");
    assert!((all - f).abs() <= 1e-4 * f.abs().max(strip.abs()), "series {all}, walls' force {f}, the strip's {strip}");
}

/// Refinement takes a point's motion by the regions' order where a
/// region holds only part of a cell (`geometry::solid_bounds`): a plate
/// 0.4 of a cell thick, held by a still region 0.6 thick given before a
/// riding region holding the box, is refined round; so is a plate half
/// in a riding region given first (its upper half takes no motion); a
/// plate wholly in the riding region is not.
#[test]
fn refinement_takes_motions_in_order_in_part_held_cells() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let k = |g: &mut Graph, v: f64| g.constant(v);
    let slab = |g: &mut Graph, v: Var2, half: f64| {
        let a = g.un(UnOp::Abs, v.0);
        let c = g.constant(half);
        g.sub(a, c)
    };
    struct Var2(ink_core::graph::NodeId);
    let (px, py, pz) = (slab(&mut g, Var2(x), 10.0), slab(&mut g, Var2(y), 10.0), slab(&mut g, Var2(z), 0.2));
    let pxy = g.max(px, py);
    let plate = g.max(pxy, pz);
    let f = g.neg(plate);
    let held = slab(&mut g, Var2(z), 0.3);
    let below = z;
    let lifted = {
        let c = k(&mut g, 5.0);
        g.add(z, c)
    };
    let everywhere = k(&mut g, -1.0);
    let fluid = Tape::new(&g, f);
    let bounds = |m: &[(ink_core::graph::NodeId, bool)]| {
        let tapes: Vec<Tape> = m.iter().map(|(r, _)| Tape::new(&g, *r)).collect();
        let ms: Vec<(&Tape, bool)> = tapes.iter().zip(m).map(|(t, (_, r))| (t, *r)).collect();
        geometry::solid_bounds(&fluid, &ms, [-32.0, -32.0, -32.5], 1.0, [64; 3], [[Face::Wall; 2]; 3], &ctx)
    };
    let wraps = |b: Option<(V3, V3)>| b.is_some_and(|(a, b)| a[0] <= -10.0 && b[0] >= 10.0 && a[2] <= -0.2 && b[2] >= 0.2);
    assert!(wraps(bounds(&[(held, false), (everywhere, true)])), "{:?}", bounds(&[(held, false), (everywhere, true)]));
    assert!(wraps(bounds(&[(below, true)])), "{:?}", bounds(&[(below, true)]));
    assert!(bounds(&[(lifted, false), (everywhere, true)]).is_none());
}

/// A derby car's layout (`ink flow`'s derby case): a plank on four
/// wheels touching a rolling road, the wheels spinning in regions given
/// first, over a guide rail riding the stream the box's length (two
/// strips 12.7-20.64 mm out, 6.35 mm tall, from 1 mm under the floor),
/// 2 mm cells on 3 levels: the levels are the car's alone, as with no
/// rail (the rail took a 4 mm level over the whole box, 1376 mm, when a
/// cell a spinning region could hold part of decided before the
/// rail's).
#[test]
fn a_rail_under_a_rolling_car_is_not_refined_round() {
    let ctx = Ctx::new(0.0, vec![]);
    let v = 3800.0;
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|a| g.var(a));
    let k = |g: &mut Graph, c: f64| g.constant(c);
    // a box centred at c, half sizes e (|x - c| - e, max over axes)
    let cuboid = |g: &mut Graph, c: V3, e: V3| {
        let d: Vec<ink_core::graph::NodeId> = [x, y, z]
            .iter()
            .enumerate()
            .map(|(a, v)| {
                let cc = g.constant(c[a]);
                let t = g.sub(*v, cc);
                let t = g.un(UnOp::Abs, t);
                let ee = g.constant(e[a]);
                g.sub(t, ee)
            })
            .collect();
        let m = g.max(d[0], d[1]);
        g.max(m, d[2])
    };
    let plank = cuboid(&mut g, [85.0, 0.0, 16.1], [85.0, 21.7, 6.6]);
    let mut solid = plank;
    let mut motions = vec![];
    for (cx, cy) in [(25.0, 27.5), (25.0, -27.5), (145.0, 27.5), (145.0, -27.5)] {
        // a disc: radius 16 about (cx, cy, 16) along y, 9 wide
        let (a, b, c) = (k(&mut g, cx), k(&mut g, cy), k(&mut g, 16.0));
        let dx = g.sub(x, a);
        let dz = g.sub(z, c);
        let dx2 = g.un(UnOp::Square, dx);
        let dz2 = g.un(UnOp::Square, dz);
        let r2 = g.add(dx2, dz2);
        let r = g.un(UnOp::Sqrt, r2);
        let r0 = k(&mut g, 16.0);
        let round = g.sub(r, r0);
        let dy = g.sub(y, b);
        let ady = g.un(UnOp::Abs, dy);
        let hw = k(&mut g, 4.5);
        let side = g.sub(ady, hw);
        let wheel = g.max(round, side);
        solid = g.min(solid, wheel);
        let m = k(&mut g, 0.5);
        let region = g.sub(wheel, m);
        motions.push((region, [0.0; 3], [0.0, -v / 16.0, 0.0], [cx, cy, 16.0]));
    }
    let car = solid;
    let left = cuboid(&mut g, [-215.0, 16.67, 2.675], [800.0, 3.97, 3.675]);
    let right = cuboid(&mut g, [-215.0, -16.67, 2.675], [800.0, 3.97, 3.675]);
    let rail = g.min(left, right);
    let with_rail = g.min(car, rail);
    let m = k(&mut g, 0.5);
    let rail_region = g.sub(rail, m);
    let mut levels = |solid: ink_core::graph::NodeId, rail: bool| {
        let f = g.neg(solid);
        let mut st = Setup::new(Tape::new(&g, f), [-900.2, -300.0, 0.0], [470.4, 300.0, 400.0], 2.0, 1.81e-5, 1.204);
        let stream = Face::Free([-v, 0.0, 0.0]);
        st.faces = [[stream; 2], [stream; 2], [Face::Moving([-v, 0.0, 0.0]), stream]];
        st.levels = 3;
        st.band = true;
        let mut ms = motions.clone();
        if rail {
            ms.push((rail_region, [-v, 0.0, 0.0], [0.0; 3], [0.0; 3]));
        }
        st.wall_motion = ms.into_iter().map(|(r, velocity, spin, about)| WallMotion { region: Tape::new(&g, r), velocity, spin, about }).collect();
        refine::places(&st, &ctx).unwrap().iter().map(|p| p.region).collect::<Vec<_>>()
    };
    let (car, rode) = (levels(car, false), levels(with_rail, true));
    assert_eq!(car, rode, "the levels with the riding rail are not the car's alone");
}

/// A rail riding the stream along a moving floor, the box's length, under
/// a block (1 mm cells, 3 levels): its walls lie on every level, and its
/// force carries each level's end (`RIDING_CUT`: measured +0.44 mN over
/// its length against -0.08 on 1 mm cells throughout, Radeon 8060S,
/// 16,000 steps and 4,000 averaged). The answer says the rail's force
/// is not settled, and leaves the block's, and on one level the rail's.
#[test]
fn a_riding_walls_force_across_levels_is_not_settled() {
    let u = 5000.0;
    let mut g = Graph::new();
    let p = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let car = box_d(&mut g, p, [-24.0, -12.0, 6.0], [24.0, 12.0, 22.0]);
    let car = g.tag("car", car);
    let rail = box_d(&mut g, p, [-200.0, -2.0, -10.0], [300.0, 2.0, 3.0]);
    let rail = g.tag("rail", rail);
    let solid = g.min(car, rail);
    let f = g.neg(solid);
    let c = g.constant(1.0);
    let near_rail = g.sub(rail, c);
    let fluid = Tape::new(&g, f);
    let cut = |levels: usize| {
        let mut st = Setup::new(fluid.clone(), [-96.0, -48.0, 0.0], [192.0, 48.0, 64.0], 1.0, 1.8e-5, 1.2);
        st.faces = [[Face::Free([u, 0.0, 0.0]); 2], [Face::Free([u, 0.0, 0.0]); 2], [Face::Moving([u, 0.0, 0.0]), Face::Free([u, 0.0, 0.0])]];
        st.initial_velocity = [u, 0.0, 0.0];
        st.levels = levels;
        st.band = levels > 1;
        st.wall_motion = vec![WallMotion { region: Tape::new(&g, near_rail), velocity: [u, 0.0, 0.0], spin: [0.0; 3], about: [0.0; 3] }];
        let lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
        let named = |k: usize| ["car", "rail"][lb.pieces[k].0 as usize].to_string();
        let cut: Vec<String> = (0..lb.pieces.len()).filter(|&k| lb.levels.as_ref().is_some_and(|l| l.cut[k])).map(named).collect();
        let all: Vec<String> = (0..lb.pieces.len()).map(named).collect();
        (cut, all, lb.warnings.iter().any(|w| w.contains("is not settled")))
    };
    let (refined, all, said) = cut(3);
    assert!(all.contains(&"car".to_string()) && all.contains(&"rail".to_string()), "{all:?}");
    assert_eq!(refined, ["rail"], "{all:?}");
    assert!(said);
    let (one, _, said) = cut(1);
    assert!(one.is_empty() && !said, "{one:?}");
}

/// Two still plates 2.6 mm apart in a stream along them, a node of the 4
/// mm cells midway between them: each of its wall links meets one plate,
/// and each plate's force is its own links' (`pieces`, `Records::shares`).
/// The two are mirror images, so they read alike (drag and lift to 1e-4
/// of the drag, the side forces opposite), and together they are the
/// walls' force to a rounding of the sum: 13.607 nN of drag each, 1.702
/// nN apart from each other. A node's whole force to the piece of its
/// nearest crossing, those 20 nodes' went to the plate whose link came
/// first: 14.454 and 12.759 nN, 12.5% apart (RTX 3080, 2026-11-29).
#[test]
fn two_pieces_a_node_apart_each_take_their_own_links_force() {
    let mut g = Graph::new();
    let p = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let left = box_d(&mut g, p, [-5.0, -5.3, -5.0], [5.0, -1.3, 5.0]);
    let left = g.tag("left", left);
    let right = box_d(&mut g, p, [-5.0, 1.3, -5.0], [5.0, 5.3, 5.0]);
    let right = g.tag("right", right);
    let solid = g.min(left, right);
    let f = g.neg(solid);
    let mut st = Setup::new(Tape::new(&g, f), [-18.0, -18.0, -16.0], [30.0, 18.0, 16.0], 4.0, 1.8e-5, 1.2);
    st.faces = [[Face::Free([5.0, 0.0, 0.0]); 2]; 3];
    st.initial_velocity = [5.0, 0.0, 0.0];
    let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    for _ in 0..8 {
        lb.run(50);
        lb.sample();
    }
    lb.finish();
    let rec = &lb.vox.rec;
    // the nodes between: a share each, of the links to the other plate
    let between = (0..rec.len()).filter(|&r| !rec.shares_of(r).is_empty()).count();
    assert!(between >= 6, "{between} nodes with links to both plates");
    let m = lb.means();
    let (l, r) = (m.piece_force[0], m.piece_force[1]);
    eprintln!("left {l:?}, right {r:?}, the walls' {:?}; {between} nodes between", m.force);
    let tol = 1e-4 * l[0];
    assert!(l[0] > 0.0 && (l[0] - r[0]).abs() < tol && (l[1] + r[1]).abs() < tol && (l[2] - r[2]).abs() < tol, "left {l:?}, right {r:?}");
    // Side force pushes the left plate toward -y (~-1.70 nN; swapping a
    // node's links with its share reverses the inner-face contribution to
    // ~-0.21 nN).
    assert!(l[1] < -1.0e-9 && r[1] > 1.0e-9, "side force off: left {l:?}, right {r:?}");
    assert!((0..3).all(|a| (l[a] + r[a] - m.force[a]).abs() < 1e-9 * l[0]), "left {l:?} and right {r:?}, the walls' {:?}", m.force);
}

/// Two still blocks 1.3 mm apart over a rail riding the stream along a
/// moving floor, the rail two named bars side by side, on levels of 4,
/// 2 and 1 mm cells (none finer in the gap: `LevelAs::Left`): a node
/// between the blocks has links to both, and so has one over the bars'
/// seam, on every level the rail crosses. Each piece's force is its own
/// links' on every level (`pieces`, `Records::shares`): the blocks'
/// together are the walls' force (the bars', riding, are no body's), the
/// four together every wall link's on the cells each level owns, and
/// the bars' alone are not settled (`RIDING_CUT`).
#[test]
fn pieces_a_node_apart_on_three_levels_each_take_their_own_links_force() {
    let u = 50.0;
    let mut g = Graph::new();
    let p = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let car = box_d(&mut g, p, [-24.0, -12.0, 6.0], [24.0, 12.0, 22.0]);
    let car = g.tag("car", car);
    let tail = box_d(&mut g, p, [25.3, -12.0, 6.0], [40.0, 12.0, 22.0]);
    let tail = g.tag("tail", tail);
    let rail = box_d(&mut g, p, [-200.0, -2.0, -10.0], [300.0, 0.3, 3.0]);
    let rail = g.tag("rail", rail);
    let strip = box_d(&mut g, p, [-200.0, 0.3, -10.0], [300.0, 2.0, 3.0]);
    let strip = g.tag("strip", strip);
    let bars = g.min(rail, strip);
    let cars = g.min(car, tail);
    let solid = g.min(cars, bars);
    let f = g.neg(solid);
    let c = g.constant(1.0);
    let near = g.sub(bars, c);
    let mut st = Setup::new(Tape::new(&g, f), [-96.0, -48.0, 0.0], [192.0, 48.0, 64.0], 1.0, 1.8e-5, 1.2);
    st.faces = [[Face::Free([u, 0.0, 0.0]); 2], [Face::Free([u, 0.0, 0.0]); 2], [Face::Moving([u, 0.0, 0.0]), Face::Free([u, 0.0, 0.0])]];
    st.initial_velocity = [u, 0.0, 0.0];
    (st.levels, st.band, st.level_as) = (3, true, Some(LevelAs::Left));
    st.wall_motion = vec![WallMotion { region: Tape::new(&g, near), velocity: [u, 0.0, 0.0], spin: [0.0; 3], about: [0.0; 3] }];
    let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    for _ in 0..4 {
        lb.run(50);
        lb.sample();
    }
    lb.finish();
    let lv = lb.levels.as_ref().unwrap();
    // every wall link's force on the cells each level owns, and the
    // nodes with a share there
    let kf = |l: &Lattice| lb.density * (l.dx * 1e-3).powi(4) / (l.dt * l.dt);
    let level = |rec: &geometry::Records, owned: &[bool], means: Vec<gpu::RecordMeans>, k: f64| {
        let own = |a: usize| owned[rec.cell[rec.sum(a).0] as usize];
        let all = (0..rec.sums()).filter(|&a| own(a)).fold([0.0; 3], |f, a| std::array::from_fn(|i| f[i] + means[a].force[i] as f64 * k));
        (all, (rec.len()..rec.sums()).filter(|&a| own(a)).count())
    };
    let fine = level(&lb.vox.rec, &lv.owned, lb.gpu.records(), kf(&lb.lattice));
    let coarse: Vec<(V3, usize)> = lv.coarse.iter().map(|c| level(&c.vox.rec, &c.owned, c.gpu.records(), kf(&c.lattice))).collect();
    assert!(fine.1 > 0 && coarse.iter().all(|c| c.1 > 0), "a level with no node by two pieces: {} shares on the finest, {coarse:?} coarser", fine.1);
    let all = coarse.iter().fold(fine.0, |f, c| ink_core::v3::add(f, c.0));
    let m = lb.means();
    let names = ["car", "tail", "rail", "strip"];
    let [car, tail, rail, strip] = names.map(|n| m.piece_force[lb.pieces.iter().position(|p| names[p.0 as usize] == n).unwrap()]);
    eprintln!("car {car:?}, tail {tail:?}, rail {rail:?}, strip {strip:?}; the walls' {:?}, every link's {all:?}", m.force);
    let size = car[0].abs().max(rail[0].abs());
    assert!((0..3).all(|a| (car[a] + tail[a] - m.force[a]).abs() < 1e-9 * size), "car {car:?}, tail {tail:?}, the walls' {:?}", m.force);
    assert!(
        (0..3).all(|a| (car[a] + tail[a] + rail[a] + strip[a] - all[a]).abs() < 1e-9 * size),
        "car {car:?}, tail {tail:?}, rail {rail:?}, strip {strip:?}: every link's {all:?}"
    );
    assert!(rail[0] != 0.0 && strip[0] != 0.0, "rail {rail:?}, strip {strip:?}");
    let cut: Vec<&str> = (0..lb.pieces.len()).filter(|&k| lv.cut[k]).map(|k| names[lb.pieces[k].0 as usize]).collect();
    assert_eq!(cut, ["rail", "strip"]);
}

/// A uniform stream over a floor moving with it (a box face, or a wall of
/// the field riding it: solid under 8 mm, the box's floor free-slip),
/// between free faces up and downstream, is an exact state, and a
/// disturbance dies away in it as over a floor at rest under fluid at
/// rest: air at 3.8 m/s on 8 mm cells (tau 0.50007), 10 mm/s more along
/// the stream at the floor's first nodes within 5 mm of x 0, 5000 steps.
/// Bounced back in the lattice's frame with Ladd's term the floor grew it, in the wall's frame (`shader::WALL_FRAME`)
/// not.
#[test]
fn a_stream_over_a_floor_moving_with_it_stays_uniform() {
    let ctx = Ctx::new(0.0, vec![]);
    let v = 3800.0;
    for field in [false, true] {
        let mut g = Graph::new();
        let z = g.var(Var::Z);
        let top = g.constant(8.0);
        let f = if field { g.sub(top, z) } else { g.constant(-1.0) };
        let m = g.constant(8.5);
        let region = g.sub(z, m);
        let mut st = Setup::new(Tape::new(&g, f), [-256.0, -64.0, 0.0], [256.0, 96.0, 96.0], 8.0, 1.81e-5, 1.204);
        let stream = Face::Free([-v, 0.0, 0.0]);
        let floor = if field { Face::Slip } else { Face::Moving([-v, 0.0, 0.0]) };
        st.faces = [[stream; 2], [Face::Periodic; 2], [floor, Face::Slip]];
        st.initial_velocity = [-v, 0.0, 0.0];
        if field {
            st.wall_motion = vec![WallMotion { region: Tape::new(&g, region), velocity: [-v, 0.0, 0.0], spin: [0.0; 3], about: [0.0; 3] }];
        }
        let mut lb = Lbm::new(&st, &ctx).unwrap();
        let p0 = lb.p_ref;
        let z0 = if field { 8.0 } else { 0.0 };
        lb.init(|x| (p0, [-v + if x[2] > z0 && x[2] < z0 + 8.0 && x[0].abs() < 5.0 { 10.0 } else { 0.0 }, 0.0, 0.0]));
        lb.run(5000);
        let (u, _) = lb.fields(false);
        lb.finish();
        let fluid: Vec<_> = u.iter().zip(&lb.vox.kind).filter(|(_, k)| *k & 3 != geometry::SOLID).map(|(w, _)| w).collect();
        assert!(fluid.iter().all(|w| w.iter().all(|c| c.is_finite())), "a field is not finite");
        let worst = fluid.iter().map(|w| (w[0] as f64 + v).abs().max((w[1] as f64).abs()).max((w[2] as f64).abs())).fold(0.0, f64::max);
        eprintln!("a stream over a {} floor moving with it: |u - U| up to {worst:.2} mm/s after 5000 steps, from 10", if field { "field" } else { "box" });
        assert!(worst < 1.0, "|u - U| up to {worst:.2} mm/s, from a disturbance of 10");
    }
}
