use super::intervals::READ;
use super::survey::{Part, SURVEYED, loose, samples};
use super::thickness::{crossing_distance, extrusion_samples, ray_length, ray_reach, thickness_samples, thinnest};
use super::*;
use crate::octree::Local;
use crate::query::{Side, crossing_bracket, ray_candidate_within};
use ink_core::eval::eval_interval;
use ink_core::graph::UnOp;
use ink_core::interval::{I, sub_o};
use ink_core::tape::Tape;
use rayon::prelude::*;

#[test]
fn bounds_over_many_boxes_read_the_field_simplified_near_each() {
    use ink_core::graph::{BinOp, UnOp, Var};
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let mut balls = Vec::new();
    for i in 0..200 {
        let c = b.c(3.0 * i as f64);
        let dx = b.bin(BinOp::Sub, x, c);
        let (dx, dy, dz) = (b.un(UnOp::Square, dx), b.un(UnOp::Square, y), b.un(UnOp::Square, z));
        let r = b.bin(BinOp::Add, dx, dy);
        let r = b.bin(BinOp::Add, r, dz);
        let r = b.un(UnOp::Sqrt, r);
        let one = b.c(1.0);
        balls.push(b.bin(BinOp::Sub, r, one));
    }
    let f = balls.into_iter().reduce(|p, q| b.bin(BinOp::Min, p, q)).unwrap();
    let tape = Arc::new(b.tape(f));
    let ctx = Ctx::new(0.0, vec![]);
    let boxes: Vec<[I; 3]> = (0..2000).map(|k| [0.3 * k as f64, 0.9, -0.2].map(|c| I::new(c - 0.01, c + 0.01))).collect();
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let (got, read) = pool.install(|| {
        READ.with(|r| r.set(0));
        (intervals_over(&tape, &ctx, &boxes), READ.with(|r| r.get()))
    });
    for (bx, v) in boxes.iter().zip(&got) {
        let w = eval_interval(&tape, &ctx, *bx, None);
        assert_eq!((v.lo.to_bits(), v.hi.to_bits()), (w.lo.to_bits(), w.hi.to_bits()), "over {bx:?}");
    }
    assert!(read < 400 * tape.len(), "{read} instructions read, the field {} long, over {} boxes", tape.len(), boxes.len());
}

#[test]
fn instances_of_one_part_are_surveyed_once_each_in_its_own_names() {
    use ink_core::graph::{BinOp, Var};
    let mut b = crate::test_fields::B::new();
    let zero = b.c(0.0);
    b.0.tag("first", zero);
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let mut two_tag_box = |tx: &str, tz: &str, cx: f64, hz: f64| {
        let sx_raw = b.slab(x, cx, 0.5);
        let sx = b.0.tag(tx, sx_raw);
        let sy = b.slab(y, 0.0, 0.5);
        let sz_raw = b.slab(z, 0.0, hz);
        let sz = b.0.tag(tz, sz_raw);
        let bx = b.max3(sx, sy, sz);
        Arc::new(b.tape(bx))
    };
    let one = two_tag_box("one.x", "one.z", 0.0, 0.5);
    let two = two_tag_box("two.x", "two.z", 0.0, 0.5);
    let swapped = two_tag_box("one.z", "one.x", 0.0, 0.5);
    let aliased = two_tag_box("alias", "alias", 0.0, 0.5);
    let moved = two_tag_box("moved.x", "moved.z", 0.4, 0.5);
    let other = two_tag_box("other.x", "other.z", 0.0, 0.3);
    let tag = |n: &str| b.0.tag_names.iter().position(|t| t == n).unwrap() as u32;
    let ctx = Ctx::new(0.0, vec![]);
    let (lo, hi) = ([-1.5; 3], [1.5; 3]);
    let (lo2, hi2) = ([-2.0; 3], [2.0; 3]);
    // `one`, `two`, and `swapped` share the same part key (same geometry & bounds, distinct
    // two-tag topology); `aliased`, `moved`, `other`, and different bounds each get their own.
    let asks =
        [(&one, lo, hi, true), (&two, lo, hi, true), (&swapped, lo, hi, true), (&aliased, lo, hi, true), (&moved, lo, hi, true), (&other, lo, hi, true), (&one, lo2, hi2, true)];
    crate::cache::COMPUTED.with(|p| p.set(0));
    let got = surveys(&asks, &ctx, 16.0);
    assert_eq!(crate::cache::COMPUTED.with(|p| p.get()), 5, "one/two/swapped share one key; aliased/moved/other/bounds each compute separately");
    let mut want_one = vec![tag("one.x"), tag("one.z")];
    want_one.sort_unstable();
    let mut want_two = vec![tag("two.x"), tag("two.z")];
    want_two.sort_unstable();
    assert_eq!((got[0].formed.clone(), got[1].formed.clone(), got[2].formed.clone()), (want_one.clone(), want_two, want_one));
    assert_eq!(got[3].formed, vec![tag("alias")]);
    for (i, &(t, blo, bhi, names)) in asks.iter().enumerate() {
        let direct = Part::of(t, &ctx, blo, bhi, 16.0, names).compute(16.0);
        assert_eq!(format!("{:?}", got[i]), format!("{:?}", direct), "ask {i} must match direct uncached compute");
    }
    // Different parameter values must not share a survey key.
    let p = b.v(Var::Param(0));
    let (sx, sy) = (b.slab(x, 0.0, 1.0), b.slab(y, 0.0, 1.0));
    let sub_zp = b.bin(BinOp::Sub, z, p);
    let top_p = b.0.tag("param.top", sub_zp);
    let bot_p = b.bin(BinOp::Sub, zero, z);
    let top_bot = b.bin(BinOp::Max, bot_p, top_p);
    let p_root = b.max3(sx, sy, top_bot);
    let p_box = Arc::new(b.tape(p_root));
    let ctx_a = Ctx::new(0.0, vec![1.0]);
    let ctx_b = Ctx::new(0.0, vec![0.4]);
    let sa = survey(&p_box, &ctx_a, lo, hi, 16.0, true);
    let sb = survey(&p_box, &ctx_b, lo, hi, 16.0, true);
    assert_eq!(format!("{sa:?}"), format!("{:?}", Part::of(&p_box, &ctx_a, lo, hi, 16.0, true).compute(16.0)));
    assert_eq!(format!("{sb:?}"), format!("{:?}", Part::of(&p_box, &ctx_b, lo, hi, 16.0, true).compute(16.0)));
    assert_ne!(sa.points, 0);
    assert_ne!(format!("{sa:?}"), format!("{sb:?}"), "different param values must yield distinct surveys");

    // Zero-volume check: include real zero-volume regions (identical copies with distinct tags,
    // a moved copy at a disjoint world position, and a normal non-zero box) and verify exact
    // world-space witness coordinates and result order against direct `zero_volume`.
    let mut zv_box = |name: &str, cx: f64, hx: f64| {
        let sx_raw = b.slab(x, cx, hx);
        let sx = b.0.tag(name, sx_raw);
        let sy = b.slab(y, 0.0, 0.5);
        let sz = b.slab(z, 0.0, 0.5);
        let bx = b.max3(sx, sy, sz);
        let clamped = b.bin(BinOp::Max, zero, bx);
        Arc::new(b.tape(clamped))
    };
    let zv_a = zv_box("zv.a", 0.0, 0.5);
    let zv_b = zv_box("zv.b", 0.0, 0.5);
    let zv_moved = zv_box("zv.moved", 0.9, 0.3);
    let zv_shapes = [zv_a.clone(), one.clone(), zv_moved.clone(), zv_b.clone()];
    crate::cache::COMPUTED.with(|p| p.set(0));
    let got_zv = zero_volumes(&zv_shapes, &ctx, lo, hi, 100_000);
    assert_eq!(crate::cache::COMPUTED.with(|p| p.get()), 3, "zv_a and zv_b share one key; one and zv_moved compute separately");
    let want_zv: Vec<_> = zv_shapes.iter().map(|t| zero_volume(t, &ctx, lo, hi, 100_000)).collect();
    assert_eq!(got_zv, want_zv, "batch zero_volumes must match direct zero_volume in exact order and coordinates");
    let wa = got_zv[0].expect("zv_a has a zero-volume region in [-0.5, 0.5]^3");
    let wm = got_zv[2].expect("zv_moved has a zero-volume region in [0.6, 1.2] x [-0.5, 0.5]^2");
    assert_eq!(got_zv[1], None, "ordinary box has no zero-volume region");
    assert_eq!(got_zv[3], Some(wa), "identical copy shares witness coordinates");
    assert!((-0.5..=0.5).contains(&wa[0]) && (-0.5..=0.5).contains(&wa[1]) && (-0.5..=0.5).contains(&wa[2]), "wa={wa:?}");
    assert!((0.6..=1.2).contains(&wm[0]) && (-0.5..=0.5).contains(&wm[1]) && (-0.5..=0.5).contains(&wm[2]), "wm={wm:?}");
    assert_ne!(wa, wm, "moved copy must report world-space coordinates in its own zero region");
}

#[test]
fn a_surface_sample_has_a_normal() {
    use ink_core::graph::{BinOp, Graph, Var};
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let (quarter, third) = (g.constant(0.25), g.constant(1.0 / 3.0));
    // cbrt(x - 1/4): an infinite gradient on its zero set through cell centres gives a NaN normal.
    let d = g.sub(x, quarter);
    let nd = g.neg(d);
    let below = g.bin(BinOp::Pow, nd, third);
    let below = g.neg(below);
    let above = g.bin(BinOp::Pow, d, third);
    let f = g.select(d, below, above);
    let (pts, _) = surface(&Arc::new(Tape::new(&g, f)), &Ctx::new(0.0, vec![]), [-1.0; 3], [1.0; 3], 4.0);
    assert!(pts.iter().all(|(_, n, w)| (norm(*n) - 1.0).abs() < 1e-12 && w.is_finite()));
}

#[test]
fn grazing_ray_brackets_enclose_tilted_wall_crossings() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, Var};

    let ctx = Ctx::new(0.0, vec![]);
    let mut seed = 197u64;
    for i in 0..1024 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let x_dir = ((seed >> 54) as f64 - 512.0) / 512.0;
        let speed = 2.0f64.powi(-((seed >> 48) as i32 & 15));
        let tilt = speed - x_dir;
        let half = 2.0f64.powi(-1 - ((seed >> 44) as i32 & 7));
        let centre = [0.0, 5.0 / 524288.0, 1e5][i % 3];
        let k = 2.0f64.powi(((seed >> 36) as i32 & 255) - 128);
        let mut b = B::new();
        let (x, y) = (b.v(Var::X), b.v(Var::Y));
        let (c, m) = (b.c(centre), b.c(tilt));
        let u = b.bin(BinOp::Sub, x, c);
        let v = b.bin(BinOp::Mul, y, m);
        let across = b.bin(BinOp::Add, u, v);
        let wall = b.slab(across, 0.0, half);
        let wall = if i % 2 == 0 {
            let sq = b.un(UnOp::Square, wall);
            b.bin(BinOp::Mul, sq, wall)
        } else {
            wall
        };
        let k = b.c(k);
        let wall = b.bin(BinOp::Mul, k, wall);
        let tape = Arc::new(b.tape(wall));
        let local = Local::whole(&tape, &ctx);

        // Dyadic coefficients make the field rise by exactly `speed` per ray parameter, even at a graze.
        let offset = if seed & 1 == 0 { -half / 4096.0 } else { half / 4096.0 };
        let origin = [centre - half + offset, 0.0, 0.0];
        let dir = [x_dir, 1.0, 0.0];
        let a = (-half - (origin[0] - centre)) / speed;
        let b = (half - (origin[0] - centre)) / speed;
        let step = half / speed;
        let t = ray_candidate_within(&local, origin, dir, (step / 2.0, b + step), Side::Outside, step / 10.0, f64::INFINITY).unwrap();
        let entry = crossing_bracket(&local, origin, dir, 0.0, I::new(-step / 2.0, step / 2.0), Side::Inside).unwrap();
        let exit = crossing_bracket(&local, origin, dir, t, I::new(t - step / 10.0, t + step / 10.0), Side::Outside).unwrap();
        assert!(entry.contains(a) && exit.contains(b), "case {i}: {entry:?} {a}, {exit:?} {b}");
        let params = crossing_distance(entry, exit, I::point(1.0));
        let span = crossing_distance(entry, exit, ray_length(dir));
        let expected = (2.0 * half / speed) * (1.0 + x_dir * x_dir).sqrt();
        assert!(span.contains(expected), "case {i}: {span:?} misses {expected}");
        for a in [entry.lo, entry.hi] {
            for b in [exit.lo, exit.hi] {
                let d = sub_o(I::point(b), I::point(a));
                assert!(params.lo <= d.lo && d.hi <= params.hi, "case {i}: {params:?} misses {d:?}");
            }
        }
    }
}

#[test]
fn sharing_a_thickness_ray_checks_behind_the_sample() {
    use ink_core::graph::{Graph, Var};

    let extra = 1.0 / (1u64 << 35) as f64;
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let (start, one, negative) = (g.constant(-extra), g.constant(1.0), g.constant(-1.0));
    let extended = g.sub(start, x);
    let extended = g.max(extended, y);
    let entry = g.select(x, extended, negative);
    let exit = g.sub(x, one);
    let wall = g.max(entry, exit);
    let tape = Arc::new(Tape::new(&g, wall));
    let ctx = Ctx::new(0.0, vec![]);
    let local = Local::whole(&tape, &ctx);
    let start = extra / 16.0;
    let long = ([start, -1.0, 0.0], [-1.0, 0.0, 0.0], 0.0);
    let short = ([start, 1.0, 0.0], [-1.0, 0.0, 0.0], 0.0);
    let read = |pts: &[(V3, V3, f64)]| thinnest(&local, pts, 0.5, 3.0).unwrap().unwrap();
    let measured = read(&[short]);
    assert!(1.0 <= measured.1 && measured.1 < 1.0 + extra);
    assert!(read(&[long]).1 >= 1.0 + extra);
    assert_eq!(read(&[long, short]), measured);
}

#[test]
fn a_ray_is_traced_only_as_far_as_the_thinnest_wall_so_far() {
    use crate::test_fields::B;
    let mut b = B::new();
    let block = b.cuboid([0.0; 3], [20.0; 3]);
    let fin = b.cuboid([10.0, 0.0, 25.0], [0.4, 10.0, 5.0]);
    let f = b.bin(ink_core::graph::BinOp::Min, block, fin);
    let (t, ctx) = (Arc::new(b.tape(f)), Ctx::new(0.0, vec![]));
    let (lo, hi) = ([-21.0, -21.0, -21.0], [21.0, 21.0, 31.0]);
    let (pts, h) = surface(&t, &ctx, lo, hi, 64.0);
    let diag = ray_reach(lo, hi, h);
    let local = || Local::new(&t, &ctx, sub(lo, [h; 3]), 4.0 * h);
    let one = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let ordered = |by: f64| {
        let mut order = pts.clone();
        order.sort_by(|a, b| (by * a.0[2]).total_cmp(&(by * b.0[2])));
        order
    };
    let counts: Vec<((V3, f64), usize)> = [pts.clone(), ordered(-1.0), ordered(1.0)]
        .iter()
        .map(|order| {
            one.install(|| {
                let measured = local();
                (thinnest(&measured, order, h, diag).unwrap().unwrap(), measured.ray_evals())
            })
        })
        .collect();
    for &((at, thinnest), _) in &counts {
        assert!((thinnest - 0.8).abs() < 1e-9 && (at[0] - 10.0).abs() <= 0.4 + 1e-9, "{thinnest} at {at:?}");
    }
    assert_eq!(thickness(&t, &ctx, lo, hi, 64.0), Ok(Some(counts[0].0)));
    let (least, most) = counts.iter().fold((usize::MAX, 0), |(l, m), c| (l.min(c.1), m.max(c.1)));
    assert!(2 * least > most, "{counts:?}: the order decides how soon the fin is found");
    let through = local();
    pts.par_iter().for_each(|&(p, n, _)| _ = crate::query::ray_to(&through, p, scale(n, -1.0), (1e-3 * h, diag), Side::Outside, 0.05 * h));
    let full = through.ray_evals();
    assert!(3 * most < full, "{most} evaluations, {full} tracing every ray through");
}

#[test]
fn an_extrusions_rays_cost_what_its_profiles_do() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, Var};
    let build = |solid: bool| {
        let mut b = B::new();
        let (x, y) = (b.v(Var::X), b.v(Var::Y));
        let k = b.c(std::f64::consts::FRAC_1_SQRT_2);
        let (u, v) = (b.bin(BinOp::Add, x, y), b.bin(BinOp::Sub, x, y));
        let (u, v) = (b.bin(BinOp::Mul, u, k), b.bin(BinOp::Mul, v, k));
        let (across, along) = (b.slab(u, 0.0, 0.4), b.slab(v, 0.0, 5.0));
        let mut f = b.bin(BinOp::Max, across, along);
        if solid {
            let z = b.v(Var::Z);
            let span = b.slab(z, 1.0, 1.0);
            f = b.bin(BinOp::Emax, f, span);
        }
        let (t, ctx) = (Arc::new(b.tape(f)), Ctx::new(0.0, vec![]));
        let (lo, hi) = ([-4.0, -4.0, 0.0], [4.0, 4.0, if solid { 2.0 } else { 0.0 }]);
        let cells = crate::query::max_extent(lo, hi) / 0.05;
        (t, ctx, lo, hi, cells)
    };
    let measure = |solid: bool, spatial: bool| {
        let (t, ctx, lo, hi, cells) = build(solid);
        let (pts, h) = if spatial { surface(&t, &ctx, lo, hi, cells) } else { thickness_samples(&t, &ctx, lo, hi, cells) };
        let local = Local::new(&t, &ctx, sub(lo, [h; 3]), 4.0 * h);
        let got = thinnest(&local, &pts, h, ray_reach(lo, hi, h)).unwrap().unwrap();
        (got.1, pts.len(), local.ray_evals())
    };
    let (solid, solid_pts, rays) = measure(true, false);
    let (plane, plane_pts, plane_rays) = measure(false, false);
    let (spatial, spatial_pts, _) = measure(true, true);
    assert!((solid - 0.8).abs() < 1e-9 && (plane - 0.8).abs() < 1e-9, "{solid} {plane}");
    assert!((solid - spatial).abs() < 1e-12, "extrusion {solid} != spatial {spatial}");
    assert!(rays <= 2 * plane_rays, "extruded: {rays} evaluations, the profile {plane_rays}");
    assert!(solid_pts <= plane_pts + 4, "extruded: {solid_pts} samples, the profile {plane_pts}");
    assert!(solid_pts * 20 < spatial_pts, "extruded: {solid_pts} samples, spatial {spatial_pts}");
}

#[test]
fn extrusion_thickness_matches_full_spatial_path() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, NodeId, UnOp, Var};
    let ctx = Ctx::new(0.0, vec![]);
    let spatial_thickness = |t: &Arc<Tape>, lo: V3, hi: V3, cells: f64| {
        let (pts, h) = surface(t, &ctx, lo, hi, cells);
        let local = Local::new(t, &ctx, sub(lo, [h; 3]), 4.0 * h);
        thinnest(&local, &pts, h, ray_reach(lo, hi, h)).unwrap().map(|(_, d)| d)
    };
    let check = |name: &str, t: Arc<Tape>, lo: V3, hi: V3, cells: f64, expect_fast: bool| {
        let ext = crate::query::max_extent(lo, hi);
        let h = ext / cells;
        let diag = ray_reach(lo, hi, h);
        let fast = extrusion_samples(&t, &ctx, lo, hi, ext, h, diag);
        assert_eq!(fast.is_some(), expect_fast, "{name}: fast={}", fast.is_some());
        let got = thickness(&t, &ctx, lo, hi, cells).unwrap().map(|(_, d)| d);
        let full = spatial_thickness(&t, lo, hi, cells);
        match (got, full) {
            (Some(a), Some(b)) => assert!((a - b).abs() < 1e-9, "{name}: fast {a} != spatial {b}"),
            (None, None) => {}
            _ => panic!("{name}: fast {got:?} != spatial {full:?}"),
        }
        if let Some(pts) = fast {
            let (spatial_pts, _) = surface(&t, &ctx, lo, hi, cells);
            assert!(pts.len() < spatial_pts.len(), "{name}: fast {} >= spatial {}", pts.len(), spatial_pts.len());
        }
    };

    let circle = |b: &mut B, u: NodeId, v: NodeId, cx: f64, cy: f64, r: f64| {
        let (cx, cy, r) = (b.c(cx), b.c(cy), b.c(r));
        let (du, dv) = (b.bin(BinOp::Sub, u, cx), b.bin(BinOp::Sub, v, cy));
        let (uu, vv) = (b.un(UnOp::Square, du), b.un(UnOp::Square, dv));
        let s = b.bin(BinOp::Add, uu, vv);
        let d = b.un(UnOp::Sqrt, s);
        b.bin(BinOp::Sub, d, r)
    };

    for (axis, lo, hi, span_half) in [
        (0, [0.0, -3.0, -3.0], [4.0, 3.0, 3.0], 2.0),
        (1, [-3.0, 0.0, -3.0], [3.0, 4.0, 3.0], 2.0),
        (2, [-3.0, -3.0, 0.0], [3.0, 3.0, 4.0], 2.0),
        (2, [-3.0, -3.0, 0.0], [3.0, 3.0, 0.6], 0.3),
    ] {
        let mut b = B::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let (u, v, w) = match axis {
            0 => (y, z, x),
            1 => (x, z, y),
            _ => (x, y, z),
        };
        let outer = circle(&mut b, u, v, 0.0, 0.0, 2.5);
        let inner = circle(&mut b, u, v, 0.0, 0.0, 1.5);
        let neg_inner = b.un(UnOp::Neg, inner);
        let ring = b.bin(BinOp::Max, outer, neg_inner);
        let span = b.slab(w, span_half, span_half);
        let f = b.bin(BinOp::Emax, ring, span);
        check(&format!("ring-axis-{axis}-h-{}", 2.0 * span_half), Arc::new(b.tape(f)), lo, hi, 48.0, true);
    }

    {
        let mut b = B::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let outer = circle(&mut b, x, y, 100.0, -50.0, 3.0);
        let inner = circle(&mut b, x, y, 100.5, -50.0, 1.7);
        let neg_inner = b.un(UnOp::Neg, inner);
        let prof = b.bin(BinOp::Max, outer, neg_inner);
        let span = b.slab(z, 27.0, 2.0);
        let f = b.bin(BinOp::Emax, prof, span);
        check("offset-eccentric-ring", Arc::new(b.tape(f)), [97.0, -53.0, 25.0], [103.0, -47.0, 29.0], 48.0, true);
    }

    {
        let mut b = B::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let (sx1, sy1) = (b.slab(x, 0.0, 4.0), b.slab(y, -3.0, 1.0));
        let leg_a = b.bin(BinOp::Max, sx1, sy1);
        let (sx2, sy2) = (b.slab(x, -3.0, 1.0), b.slab(y, 0.0, 4.0));
        let leg_b = b.bin(BinOp::Max, sx2, sy2);
        let l_prof = b.bin(BinOp::Min, leg_a, leg_b);
        let sz_body = b.slab(z, 2.0, 2.0);
        let body = b.bin(BinOp::Emax, l_prof, sz_body);
        let hole_prof = circle(&mut b, x, y, -3.0, 2.0, 0.45);
        let sz_hole = b.slab(z, 2.0, 3.0);
        let hole = b.bin(BinOp::Emax, hole_prof, sz_hole);
        let neg_hole = b.un(UnOp::Neg, hole);
        let f = b.bin(BinOp::Max, body, neg_hole);
        check("l-bracket-through-hole", Arc::new(b.tape(f)), [-4.0, -4.0, 0.0], [4.0, 4.0, 4.0], 48.0, true);
    }

    {
        let mut b = B::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let (c, s) = (b.c(0.5_f64.cos()), b.c(0.5_f64.sin()));
        let cy = b.bin(BinOp::Mul, c, y);
        let sz = b.bin(BinOp::Mul, s, z);
        let yp = b.bin(BinOp::Add, cy, sz);
        let cz = b.bin(BinOp::Mul, c, z);
        let sy = b.bin(BinOp::Mul, s, y);
        let zp = b.bin(BinOp::Sub, cz, sy);
        let (sx, syp, szp) = (b.slab(x, 0.0, 2.0), b.slab(yp, 0.0, 1.5), b.slab(zp, 0.0, 0.5));
        let f = b.max3(sx, syp, szp);
        check("box-tilted-about-x", Arc::new(b.tape(f)), [-2.0, -2.5, -2.5], [2.0, 2.5, 2.5], 40.0, true);
    }

    {
        let mut b = B::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let (c1, s1) = (b.c(0.4_f64.cos()), b.c(0.4_f64.sin()));
        let (c2, s2) = (b.c(0.6_f64.cos()), b.c(0.6_f64.sin()));
        let (c1y, s1z) = (b.bin(BinOp::Mul, c1, y), b.bin(BinOp::Mul, s1, z));
        let y1 = b.bin(BinOp::Add, c1y, s1z);
        let (c1z, s1y) = (b.bin(BinOp::Mul, c1, z), b.bin(BinOp::Mul, s1, y));
        let z1 = b.bin(BinOp::Sub, c1z, s1y);
        let (c2x, s2z1) = (b.bin(BinOp::Mul, c2, x), b.bin(BinOp::Mul, s2, z1));
        let x2 = b.bin(BinOp::Add, c2x, s2z1);
        let (c2z1, s2x) = (b.bin(BinOp::Mul, c2, z1), b.bin(BinOp::Mul, s2, x));
        let z2 = b.bin(BinOp::Sub, c2z1, s2x);
        let prof = circle(&mut b, x2, y1, 0.0, 0.0, 1.5);
        let span = b.slab(z2, 0.0, 2.0);
        let f = b.bin(BinOp::Emax, prof, span);
        check("cylinder-tilted-xy", Arc::new(b.tape(f)), [-3.0; 3], [3.0; 3], 32.0, true);
    }

    {
        let mut b = B::new();
        let f = b.cuboid([0.0; 3], [10.0, 10.0, 0.01]);
        check("subcell-wafer", Arc::new(b.tape(f)), [-10.0, -10.0, -0.01], [10.0, 10.0, 0.01], 128.0, false);
    }
}

#[test]
fn non_constant_extrusions_fall_back_to_spatial_sampling() {
    use crate::test_fields::B;
    use ink_core::eval::ParamSpans;
    use ink_core::graph::{BinOp, NodeId, UnOp, Var};
    let circle = |b: &mut B, u: NodeId, v: NodeId, r: f64| {
        let (uu, vv) = (b.un(UnOp::Square, u), b.un(UnOp::Square, v));
        let s = b.bin(BinOp::Add, uu, vv);
        let d = b.un(UnOp::Sqrt, s);
        let rc = b.c(r);
        b.bin(BinOp::Sub, d, rc)
    };
    let check_fallback = |name: &str, t: Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, cells: f64| {
        let ext = crate::query::max_extent(lo, hi);
        let h = ext / cells;
        let diag = ray_reach(lo, hi, h);
        assert!(extrusion_samples(&t, ctx, lo, hi, ext, h, diag).is_none(), "{name} should fall back");
        let got = thickness(&t, ctx, lo, hi, cells).unwrap().map(|(_, d)| d);
        let (pts, sh) = surface(&t, ctx, lo, hi, cells);
        let local = Local::new(&t, ctx, sub(lo, [sh; 3]), 4.0 * sh);
        let full = thinnest(&local, &pts, sh, ray_reach(lo, hi, sh)).unwrap().map(|(_, d)| d);
        assert_eq!(got, full, "{name}: {got:?} != {full:?}");
    };
    let ctx = Ctx::new(0.0, vec![]);

    {
        let mut b = B::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let (sx, sy) = (b.slab(x, 0.0, 2.0), b.slab(y, 0.0, 2.0));
        let prof = b.bin(BinOp::Max, sx, sy);
        let sz = b.slab(z, 1.5, 1.5);
        let ext = b.bin(BinOp::Emax, prof, sz);
        let z_off = b.c(2.2);
        let dz = b.bin(BinOp::Sub, z, z_off);
        let sum = b.bin(BinOp::Add, prof, dz);
        let s = b.c(std::f64::consts::FRAC_1_SQRT_2);
        let bevel = b.bin(BinOp::Mul, s, sum);
        let f = b.bin(BinOp::Max, ext, bevel);
        check_fallback("chamfered-end", Arc::new(b.tape(f)), &ctx, [-2.0, -2.0, 0.0], [2.0, 2.0, 3.0], 24.0);
    }

    {
        let mut b = B::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let (sx, sy) = (b.slab(x, 0.0, 2.0), b.slab(y, 0.0, 2.0));
        let prof = b.bin(BinOp::Max, sx, sy);
        let (r, zero, z_top) = (b.c(0.5), b.c(0.0), b.c(2.5));
        let a = b.bin(BinOp::Add, prof, r);
        let zb = b.bin(BinOp::Sub, z, z_top);
        let (pa, pb) = (b.bin(BinOp::Max, a, zero), b.bin(BinOp::Max, zb, zero));
        let (pa2, pb2) = (b.un(UnOp::Square, pa), b.un(UnOp::Square, pb));
        let len_sq = b.bin(BinOp::Add, pa2, pb2);
        let len = b.un(UnOp::Sqrt, len_sq);
        let max_ab = b.bin(BinOp::Max, a, zb);
        let inner = b.bin(BinOp::Min, max_ab, zero);
        let li = b.bin(BinOp::Add, len, inner);
        let round = b.bin(BinOp::Sub, li, r);
        let bot = b.bin(BinOp::Sub, zero, z);
        let f = b.bin(BinOp::Max, bot, round);
        check_fallback("rounded-end", Arc::new(b.tape(f)), &ctx, [-2.0, -2.0, 0.0], [2.0, 2.0, 3.0], 24.0);
    }

    {
        let mut b = B::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let k = b.c(0.2);
        let taper = b.bin(BinOp::Mul, k, z);
        let (sx, sy) = (b.slab(x, 0.0, 2.0), b.slab(y, 0.0, 2.0));
        let base = b.bin(BinOp::Max, sx, sy);
        let prof = b.bin(BinOp::Add, base, taper);
        let sz = b.slab(z, 1.5, 1.5);
        let f = b.bin(BinOp::Emax, prof, sz);
        check_fallback("tapered", Arc::new(b.tape(f)), &ctx, [-2.0, -2.0, 0.0], [2.0, 2.0, 3.0], 24.0);
    }

    {
        let mut b = B::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let rate = b.c(0.3);
        let a = b.bin(BinOp::Mul, rate, z);
        let (ca, sa) = (b.un(UnOp::Cos, a), b.un(UnOp::Sin, a));
        let (cx, sy) = (b.bin(BinOp::Mul, ca, x), b.bin(BinOp::Mul, sa, y));
        let xr = b.bin(BinOp::Add, cx, sy);
        let (cy, sx) = (b.bin(BinOp::Mul, ca, y), b.bin(BinOp::Mul, sa, x));
        let yr = b.bin(BinOp::Sub, cy, sx);
        let (sxr, syr) = (b.slab(xr, 0.0, 2.0), b.slab(yr, 0.0, 0.8));
        let prof = b.bin(BinOp::Max, sxr, syr);
        let sz = b.slab(z, 1.5, 1.5);
        let f = b.bin(BinOp::Emax, prof, sz);
        check_fallback("twisted", Arc::new(b.tape(f)), &ctx, [-2.5, -2.5, 0.0], [2.5, 2.5, 3.0], 24.0);
    }

    {
        let mut b = B::new();
        let e1 = b.cuboid([0.0, 0.0, 1.5], [2.0, 2.0, 1.5]);
        let e2 = b.cuboid([1.5, 0.0, 3.0], [0.4, 1.5, 1.0]);
        let f = b.bin(BinOp::Min, e1, e2);
        check_fallback("csg-union", Arc::new(b.tape(f)), &ctx, [-2.0, -2.0, 0.0], [2.0, 2.0, 4.0], 24.0);
    }

    {
        let mut b = B::new();
        let body = b.cuboid([0.0, 0.0, 2.0], [2.0, 2.0, 2.0]);
        let pocket = b.cuboid([0.0, 0.0, 2.0], [1.0, 1.0, 1.0]);
        let neg_pocket = b.un(UnOp::Neg, pocket);
        let f = b.bin(BinOp::Max, body, neg_pocket);
        check_fallback("csg-blind-difference", Arc::new(b.tape(f)), &ctx, [-2.0, -2.0, 0.0], [2.0, 2.0, 4.0], 24.0);
    }

    {
        let mut b = B::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let prof = circle(&mut b, x, y, 2.0);
        let s1 = b.slab(z, -2.0, 0.5);
        let s2 = b.slab(z, 0.0, 0.25);
        let s3 = b.slab(z, 2.0, 0.5);
        let s23 = b.bin(BinOp::Min, s2, s3);
        let span = b.bin(BinOp::Min, s1, s23);
        let f = b.bin(BinOp::Emax, prof, span);
        let t = Arc::new(b.tape(f));
        check_fallback("multi-slab-span", t.clone(), &ctx, [-2.0, -2.0, -3.0], [2.0, 2.0, 3.0], 32.0);
        let measured = thickness(&t, &ctx, [-2.0, -2.0, -3.0], [2.0, 2.0, 3.0], 32.0).unwrap().unwrap().1;
        assert!((measured - 0.5).abs() < 1e-9, "multi-slab-span measured {measured}");
    }

    {
        let mut b = B::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let p0 = b.v(Var::Param(0));
        let prof = circle(&mut b, x, y, 2.0);
        let az = b.un(UnOp::Abs, z);
        let span = b.bin(BinOp::Sub, az, p0);
        let f = b.bin(BinOp::Emax, prof, span);
        let rctx = Ctx { p_spans: ParamSpans::new([(0, (0.8, 1.2))]), ..Ctx::new(0.0, vec![1.0]) };
        check_fallback("ranged-span", Arc::new(b.tape(f)), &rctx, [-2.0, -2.0, -1.5], [2.0, 2.0, 1.5], 24.0);
    }

    {
        let mut b = B::new();
        let [x, y, z, tv] = [Var::X, Var::Y, Var::Z, Var::T].map(|v| b.v(v));
        let prof = circle(&mut b, x, y, 2.0);
        let az = b.un(UnOp::Abs, z);
        let span = b.bin(BinOp::Sub, az, tv);
        let f = b.bin(BinOp::Emax, prof, span);
        let tctx = Ctx { t_span: Some((0.8, 1.2)), ..Ctx::new(1.0, vec![]) };
        check_fallback("ranged-time-span", Arc::new(b.tape(f)), &tctx, [-2.0, -2.0, -1.5], [2.0, 2.0, 1.5], 24.0);
    }

    {
        let mut b = B::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let prof = circle(&mut b, x, y, 2.0);
        let one = b.c(1.0);
        let zm = b.bin(BinOp::Sub, z, one);
        let azm = b.un(UnOp::Abs, zm);
        let s = b.bin(BinOp::Sub, azm, one);
        let s2 = b.bin(BinOp::Mul, s, s);
        let c48 = b.c(48.0);
        let c20 = b.c(20.0);
        let c320 = b.c(320.0);
        let t48 = b.bin(BinOp::Mul, c48, s2);
        let inner = b.bin(BinOp::Sub, t48, c20);
        let sq = b.bin(BinOp::Mul, inner, inner);
        let mult = b.bin(BinOp::Add, sq, c320);
        let span = b.bin(BinOp::Mul, s, mult);
        let f = b.bin(BinOp::Emax, prof, span);
        check_fallback("stationary-derivative-span", Arc::new(b.tape(f)), &ctx, [-2.0, -2.0, 0.0], [2.0, 2.0, 2.0], 4.0);
    }
}

#[test]
fn a_profile_is_sampled_in_the_box_asked() {
    use ink_core::graph::{Graph, UnOp, Var};
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let (xx, yy) = (g.mul(x, x), g.mul(y, y));
    let s = g.add(xx, yy);
    let d = g.un(UnOp::Sqrt, s);
    let r = g.constant(10.0);
    let f = g.sub(d, r);
    let (pts, h) = surface(&Arc::new(Tape::new(&g, f)), &Ctx::new(0.0, vec![]), [-10.0, -10.0, 0.0], [10.0, 10.0, 0.0], 64.0);
    let per_layer = 2.0 * std::f64::consts::PI * 10.0 / h;
    assert!((pts.len() as f64) < 4.0 * 1.5 * per_layer, "{} samples, {per_layer} a layer", pts.len());
}

#[test]
fn a_crease_is_as_loose_as_its_variation() {
    use ink_core::graph::{Graph, Var};
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let nx = g.neg(x);
    let f = g.max(x, nx);
    let pts: Vec<V3> = (0..100).map(|k| [0.0, 0.1 * k as f64, 0.0]).collect();
    assert!(loose(&Arc::new(Tape::new(&g, f)), &Ctx::new(0.0, vec![]), &pts, 0.1).is_none());
}

#[test]
fn a_survey_samples_what_it_reads() {
    let mut b = crate::test_fields::B::new();
    let f = b.cuboid([0.0; 3], [50.0; 3]);
    let ctx = Ctx::new(0.0, vec![]);
    let n: usize = samples(&Arc::new(b.tape(f)), &ctx, [-50.0; 3], [50.0; 3], 128.0).0.iter().map(|b| b.0.len()).sum();
    assert!((SURVEYED / 2..2 * SURVEYED).contains(&n), "{n}");
    let f = b.ball(0.5);
    let n: usize = samples(&Arc::new(b.tape(f)), &ctx, [-50.0; 3], [50.0; 3], 128.0).0.iter().map(|b| b.0.len()).sum();
    assert!(n > 4, "{n}");
}
