use super::normals::{creased_at, onto};
use super::*;
use ink_core::graph::{Graph, Var};
use ink_core::v3::{norm, normal, sub};

fn cube(half: f64) -> Arc<Tape> {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let [ax, ay, az] = [x, y, z].map(|v| {
        let n = g.neg(v);
        g.max(v, n)
    });
    let m = g.max(ax, ay);
    let m = g.max(m, az);
    let half = g.constant(half);
    let f = g.sub(m, half);
    Arc::new(Tape::new(&g, f))
}

#[test]
fn a_vertex_where_no_branch_can_turn_is_smooth_without_its_gradients() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let [sx, sy, sz] = [x, y, z].map(|v| g.un(ink_core::graph::UnOp::Sin, v));
    let [cx, cy, cz] = [x, y, z].map(|v| g.un(ink_core::graph::UnOp::Cos, v));
    let (a, b, c) = (g.mul(sx, cy), g.mul(sy, cz), g.mul(sz, cx));
    let ab = g.add(a, b);
    let gy = g.add(ab, c);
    let wall = g.un(ink_core::graph::UnOp::Abs, gy);
    let t = g.constant(0.3);
    let wall = g.sub(wall, t);
    let (nz, one) = (g.neg(z), g.constant(1.0));
    let slab = g.max(z, nz);
    let slab = g.sub(slab, one);
    let f = g.max(wall, slab);
    let tape = Tape::new(&g, f);
    let ctx = Ctx::new(0.0, vec![]);
    let reads = std::cell::Cell::new(0);
    let at = |p: V3| {
        let tape = &tape;
        let ctx = &ctx;
        let reads = &reads;
        move |ch: &[u8], live: &[bool]| {
            reads.set(reads.get() + 1);
            ink_core::eval::eval_interval_grad_live(tape, ctx, p.map(I::point), ch, live)
        }
    };
    let around = |p: V3, r: f64| -> [I; 3] { std::array::from_fn(|a| I::new(p[a] - r, p[a] + r)) };
    let on = [0.3f64.asin(), 0.0, 0.0];
    assert!(!creased_at(&tape, &ctx, around(on, 1e-3), at(on)), "the wall is smooth");
    assert_eq!(reads.get(), 0, "its gradients were read");
    let s1 = 1f64.sin();
    let edge = [(0.3 / (1.0 + s1 * s1).sqrt()).asin() - s1.atan2(1.0), 0.0, 1.0];
    assert!(creased_at(&tape, &ctx, around(edge, 1e-3), at(edge)), "the wall meets the slab's face in a crease");
}

/// Cubes in a row, each overlapping the next: a block's tape holds hundreds of instructions, and vertices
/// crowd its finer blocks. Each is found creased or smooth on a finer block's tape as on its block's own.
#[test]
fn a_crease_is_found_on_a_finer_blocks_tape_as_on_its_blocks() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let side = |g: &mut Graph, v, half: f64| {
        let n = g.neg(v);
        let a = g.max(v, n);
        let half = g.constant(half);
        g.sub(a, half)
    };
    let (sy, sz) = (side(&mut g, y, 0.5), side(&mut g, z, 0.5));
    let across = g.max(sy, sz);
    let mut f = None;
    for i in 0..180 {
        let c = g.constant(0.25 * i as f64);
        let dx = g.sub(x, c);
        let sx = side(&mut g, dx, 0.2);
        let cube = g.max(sx, across);
        f = Some(f.map_or(cube, |m| g.min(m, cube)));
    }
    let (tape, ctx) = (Arc::new(Tape::new(&g, f.unwrap())), Ctx::new(0.0, vec![]));
    let local = Local::new(&tape, &ctx, [-1.0; 3], 8.0);
    // On the top face, and along its edge with the front.
    let pts: Vec<V3> = (0..600).flat_map(|k| [[0.07 * k as f64, 0.5 * ((k % 7) as f64 / 7.0 - 0.4), 0.5], [0.07 * k as f64, 0.5, 0.5]]).collect();
    let r = 1e-3;
    let found = normals::creased(&local, &ctx, &pts, r);
    let own: Vec<bool> = pts
        .iter()
        .map(|p| {
            let b: [I; 3] = std::array::from_fn(|a| I::new(p[a] - r, p[a] + r));
            let tape = local.tape_over(&b);
            creased_at(&tape, &ctx, b, |ch, live| ink_core::eval::eval_interval_grad_live(&tape, &ctx, p.map(I::point), ch, live))
        })
        .collect();
    assert_eq!(found, own);
    let creased = found.iter().filter(|&&c| c).count();
    assert!(creased >= 600 && creased < pts.len(), "the edge's vertices and not the face's: {creased} of {}", pts.len());
    let boxes: Vec<[I; 3]> = pts.iter().map(|p| std::array::from_fn(|a| I::new(p[a] - r, p[a] + r))).collect();
    let finer = local.tapes_in(&boxes, 2).iter().zip(&boxes).filter(|(t, b)| 2 * t.len() < local.tape_over(b).len()).count();
    assert!(2 * finer > pts.len(), "{finer} of {} read a finer block's tape", pts.len());
}

#[test]
fn a_creased_corner_samples_its_triangles_centre_only_where_its_quarter_point_finds_no_surface() {
    let how = How { res: 0.2, limit: Limit::GRID, tol: None, tol_per_res: 0.25, bend: None, export: false };
    let (tape, ctx) = (cube(1.0), Ctx::new(0.0, vec![]));
    let v = make(&tape, &[], &ctx, [-1.2; 3], [1.2; 3], how);
    let m = Mesh { verts: v.verts.clone(), tris: v.tris.clone() };
    let samples = std::cell::Cell::new(0);
    let values = |p: &[V3]| {
        samples.set(samples.get() + p.len());
        ink_core::eval::eval_points_par(&tape, &ctx, p)
    };
    let grads = |p: &[V3]| ink_core::eval::eval_grads(&tape, &ctx, p);
    let normals = corner_normals(&m, &values, &grads, &|_| {}, &vec![true; m.verts.len()], v.res);
    assert_eq!(normals, v.normals[..], "the normals as made");
    let starts = 3 * m.tris.len();
    let per = samples.get() as f64 / starts as f64;
    assert!(per <= 7.0, "{per} samples a corner");
}

#[test]
fn a_point_is_moved_onto_the_surface_in_a_few_samples() {
    let samples = std::cell::Cell::new(0);
    let ball = |p: &[V3]| -> Vec<f64> {
        samples.set(samples.get() + p.len());
        p.iter().map(|q| norm(*q) - 1.0).collect()
    };
    let (mut pts, mut dirs) = (Vec::new(), Vec::new());
    for k in 0..200 {
        let a = 0.37 * k as f64;
        let n = [a.cos() * (0.3 * a).cos(), a.sin() * (0.3 * a).cos(), (0.3 * a).sin()];
        let off = 0.2 * ((k % 41) as f64 / 20.0 - 1.0);
        pts.push(n.map(|x| x * (1.0 + off)));
        let t = [-n[1], n[0], 0.0];
        dirs.push(ink_core::v3::unit(std::array::from_fn(|i| n[i] + 0.4 * t[i])));
    }
    let reach = 0.5;
    let on = onto(&ball, &pts, &dirs, reach);
    let per = samples.get() as f64 / pts.len() as f64;
    assert!(per <= 24.0, "{per} samples a point");
    for (k, p) in on.iter().enumerate() {
        let p = p.unwrap_or_else(|| panic!("point {k} found no surface"));
        let (start, end) = (norm(pts[k]) - 1.0, norm(p) - 1.0);
        assert!(end == 0.0 || (end > 0.0) != (start > 0.0), "point {k} stops short of the surface");
        assert!(end.abs() <= reach * 2f64.powi(-46), "point {k} is {end:e} from the surface");
    }
}

#[test]
fn a_cube_is_shaded_flat_to_its_edges() {
    let how = How { res: 0.2, limit: Limit::GRID, tol: None, tol_per_res: 0.25, bend: None, export: false };
    let v = make(&cube(1.0), &[], &Ctx::new(0.0, vec![]), [-1.2; 3], [1.2; 3], how);
    assert_eq!(v.normals.len(), 3 * v.tris.len());
    for (f, t) in v.tris.iter().enumerate() {
        let c: V3 = std::array::from_fn(|k| t.iter().map(|&i| v.verts[i as usize][k]).sum::<f64>() / 3.0);
        let axis = (0..3).max_by(|&a, &b| c[a].abs().total_cmp(&c[b].abs())).unwrap();
        for n in &v.normals[3 * f..3 * f + 3] {
            let want = c[axis].signum() as f32;
            assert!((n[axis] - want).abs() < 1e-5 && n.iter().map(|x| x * x).sum::<f32>() > 0.999, "{n:?} at {c:?}");
        }
    }
}

#[test]
fn shading_turns_at_every_crease_however_shallow_and_nowhere_else() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let step = std::f64::consts::TAU / 24.0;
    let sides: Vec<_> = (0..24)
        .map(|k| {
            let a = (k as f64 + 0.5) * step;
            let (c, s) = (g.constant(a.cos()), g.constant(a.sin()));
            let (cx, sy) = (g.mul(c, x), g.mul(s, y));
            g.add(cx, sy)
        })
        .collect();
    let r = sides.into_iter().reduce(|a, b| g.max(a, b)).unwrap();
    let nz = g.neg(z);
    let az = g.max(z, nz);
    let (one, half) = (g.constant(1.0), g.constant(0.5));
    let (r, az) = (g.sub(r, one), g.sub(az, half));
    let f = g.max(r, az);
    let how = How { res: 0.05, limit: Limit::GRID, tol: None, tol_per_res: 0.25, bend: None, export: false };
    let v = make(&Arc::new(Tape::new(&g, f)), &[], &Ctx::new(0.0, vec![]), [-1.2; 3], [1.2; 3], how);
    let side = |p: V3| {
        let s = p[1].atan2(p[0]) / step;
        (s.floor() as i64, (s - s.round()).abs() < 1e-6)
    };
    let mut checked = 0;
    for (f, t) in v.tris.iter().enumerate() {
        let p = t.map(|i| v.verts[i as usize]);
        let c: V3 = std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
        if c[2].abs() > 0.45 {
            continue;
        }
        for (n, q) in v.normals[3 * f..3 * f + 3].iter().zip(p) {
            let inner = side(std::array::from_fn(|a| q[a] + 0.25 * (c[a] - q[a]))).0;
            let on = |k: i64| {
                let a = (k as f64 + 0.5) * step;
                n[0] as f64 * a.cos() + n[1] as f64 * a.sin() > 0.99999
            };
            let ok = match side(q) {
                (k, false) => on(k) || on(inner),
                _ => on(inner),
            };
            assert!(ok, "{n:?} at {q:?}, its triangle on side {inner}");
            checked += 1;
        }
    }
    assert!(checked > 100, "{checked}");
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (xx, yy, zz) = (g.mul(x, x), g.mul(y, y), g.mul(z, z));
    let (s, one) = (g.add(xx, yy), g.constant(1.0));
    let s = g.add(s, zz);
    let s = g.un(ink_core::graph::UnOp::Sqrt, s);
    let f = g.sub(s, one);
    let v = make(&Arc::new(Tape::new(&g, f)), &[], &Ctx::new(0.0, vec![]), [-1.2; 3], [1.2; 3], how);
    let mut at: std::collections::HashMap<u32, [f32; 3]> = Default::default();
    for (f, t) in v.tris.iter().enumerate() {
        for (c, &i) in t.iter().enumerate() {
            assert_eq!(*at.entry(i).or_insert(v.normals[3 * f + c]), v.normals[3 * f + c], "vertex {i}");
        }
    }
}

#[test]
fn an_abs_creases_shading_and_a_min_of_one_surface_twice_does_not() {
    let mut g = Graph::new();
    let axes = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let a = axes.map(|a| g.un(ink_core::graph::UnOp::Abs, a));
    let (xy, one) = (g.add(a[0], a[1]), g.constant(1.0));
    let xyz = g.add(xy, a[2]);
    let f = g.sub(xyz, one);
    let how = How { res: 0.1, limit: Limit::GRID, tol: None, tol_per_res: 0.25, bend: None, export: false };
    let v = make(&Arc::new(Tape::new(&g, f)), &[], &Ctx::new(0.0, vec![]), [-1.2; 3], [1.2; 3], how);
    for (fi, t) in v.tris.iter().enumerate() {
        let p = t.map(|i| v.verts[i as usize]);
        let c: V3 = std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
        if c.iter().any(|x| x.abs() < 0.04) {
            continue;
        }
        for (n, q) in v.normals[3 * fi..3 * fi + 3].iter().zip(p) {
            let inner: V3 = std::array::from_fn(|k| q[k] + 0.25 * (c[k] - q[k]));
            let dot: f64 = n.iter().zip(inner).map(|(n, x)| *n as f64 * x.signum() / 3f64.sqrt()).sum();
            assert!(dot > 0.99, "{n:?} at {q:?}");
        }
    }
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (xx, yy, zz) = (g.mul(x, x), g.mul(y, y), g.mul(z, z));
    let (s, one, two) = (g.add(xx, yy), g.constant(1.0), g.constant(2.0));
    let s = g.add(s, zz);
    let s = g.un(ink_core::graph::UnOp::Sqrt, s);
    let f = g.sub(s, one);
    let twice = g.mul(f, two);
    let f = g.min(f, twice);
    let v = make(&Arc::new(Tape::new(&g, f)), &[], &Ctx::new(0.0, vec![]), [-1.2; 3], [1.2; 3], how);
    let mut at: std::collections::HashMap<u32, [f32; 3]> = Default::default();
    for (f, t) in v.tris.iter().enumerate() {
        for (c, &i) in t.iter().enumerate() {
            assert_eq!(*at.entry(i).or_insert(v.normals[3 * f + c]), v.normals[3 * f + c], "vertex {i}");
        }
    }
}

#[test]
fn a_pocket_and_its_rim_are_shaded_flat_to_their_edges() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let abs = |g: &mut Graph, v, half: f64| {
        let n = g.neg(v);
        let a = g.max(v, n);
        let h = g.constant(half);
        g.sub(a, h)
    };
    let top = 0.5137;
    let centre = g.constant((top - 0.5) / 2.0);
    let zc = g.sub(z, centre);
    let (bx, by, bz) = (abs(&mut g, x, 1.0), abs(&mut g, y, 0.31), abs(&mut g, zc, (top + 0.5) / 2.0));
    let block = g.max(bx, by);
    let block = g.max(block, bz);
    let (qx, qy) = (abs(&mut g, x, 0.6), abs(&mut g, y, 0.05));
    let outline = g.bin(ink_core::graph::BinOp::Emax, qx, qy);
    let r = g.constant(0.2);
    let outline = g.sub(outline, r);
    let at = 0.0137;
    let mid = g.constant(1.0 + at);
    let lifted = g.sub(z, mid);
    let slab = abs(&mut g, lifted, 1.0);
    let pocket = g.bin(ink_core::graph::BinOp::Emax, outline, slab);
    let cut = g.neg(pocket);
    let f = g.max(block, cut);
    let how = How { res: 0.05, limit: Limit::GRID, tol: None, tol_per_res: 0.25, bend: None, export: false };
    let v = make(&Arc::new(Tape::new(&g, f)), &[], &Ctx::new(0.0, vec![]), [-1.2; 3], [1.2; 3], how);
    for (face, least) in [(at, 10), (top, 4)] {
        let mut on = 0;
        for (f, t) in v.tris.iter().enumerate() {
            let p = t.map(|i| v.verts[i as usize]);
            if p.iter().any(|q| (q[2] - face).abs() > v.tol + 1e-9) {
                continue;
            }
            on += 1;
            for (n, q) in v.normals[3 * f..3 * f + 3].iter().zip(p) {
                assert!(n[2] > 0.99999, "{n:?} at {q:?} on the face at z = {face} ({p:?})");
            }
        }
        assert!(on > least, "{on} triangles at z = {face}");
    }
}

#[test]
fn a_flared_foot_is_shaded_flat_on_its_bottom() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let abs = |g: &mut Graph, v, half: f64| {
        let n = g.neg(v);
        let a = g.max(v, n);
        let h = g.constant(half);
        g.sub(a, h)
    };
    let at = 0.0137;
    let (qx, qy) = (abs(&mut g, x, 0.6), abs(&mut g, y, 0.4));
    let outline = g.bin(ink_core::graph::BinOp::Emax, qx, qy);
    let r = g.constant(0.2);
    let outline = g.sub(outline, r);
    let (lift, zero, rise) = (g.constant(at), g.constant(0.0), g.constant(0.5));
    let up = g.sub(z, lift);
    let grown = g.max(up, zero);
    let grown = g.min(grown, rise);
    let side = g.sub(outline, grown);
    let slab = {
        let mid = g.constant(0.5);
        let c = g.sub(up, mid);
        abs(&mut g, c, 0.5)
    };
    let f = g.max(side, slab);
    let how = How { res: 0.05, limit: Limit::GRID, tol: None, tol_per_res: 0.25, bend: None, export: false };
    let v = make(&Arc::new(Tape::new(&g, f)), &[], &Ctx::new(0.0, vec![]), [-1.2; 3], [1.2; 3], how);
    let mut bottoms = 0;
    for (f, t) in v.tris.iter().enumerate() {
        let p = t.map(|i| v.verts[i as usize]);
        if p.iter().any(|q| (q[2] - at).abs() > v.tol + 1e-9) {
            continue;
        }
        bottoms += 1;
        for (n, q) in v.normals[3 * f..3 * f + 3].iter().zip(p) {
            assert!(n[2] < -0.99999, "{n:?} at {q:?} on the bottom ({p:?})");
        }
    }
    assert!(bottoms > 4, "{bottoms}");
}

/// A triangle's corners where each reads its paint, then its centre.
fn read_at(v: &Viewed, f: usize) -> [V3; 4] {
    let (c, at) = (v.tris[f].map(|i| v.verts[i as usize]), v.paint_of(f).map(|i| v.paint_at[i as usize]));
    for k in 0..3 {
        assert!(norm(sub(at[k], c[k])) < 0.05 * v.res, "a corner at {:?} reads its paint at {:?}", c[k], at[k]);
    }
    [at[0], at[1], at[2], std::array::from_fn(|k| (c[0][k] + c[1][k] + c[2][k]) / 3.0)]
}

/// Edges not shared by exactly two triangles.
fn open_edges(v: &Viewed) -> usize {
    let mut edges: std::collections::HashMap<(u32, u32), usize> = std::collections::HashMap::new();
    for t in &v.tris {
        for e in 0..3 {
            *edges.entry((t[e].min(t[(e + 1) % 3]), t[e].max(t[(e + 1) % 3]))).or_default() += 1;
        }
    }
    edges.values().filter(|&&n| n != 2).count()
}

#[test]
fn a_change_of_paint_is_cut_where_it_steps() {
    let tape = cube(1.0);
    let mut g = Graph::new();
    let (y, z) = (g.var(Var::Y), g.var(Var::Z));
    let (yy, zz) = (g.mul(y, y), g.mul(z, z));
    let r2 = g.add(yy, zz);
    let (quarter, k, one, zero) = (g.constant(0.25), g.constant(1e12), g.constant(1.0), g.constant(0.0));
    let d = g.sub(quarter, r2);
    let s = g.mul(d, k);
    let s = g.max(s, zero);
    let s = g.min(s, one);
    let paint = vec![Arc::new(Tape::new(&g, s))];
    let how = How { res: 0.1, limit: Limit::GRID, tol: None, tol_per_res: 0.25, bend: None, export: false };
    let ctx = Ctx::new(0.0, vec![]);
    let v = make(&tape, &paint, &ctx, [-1.2; 3], [1.2; 3], how);
    let p = |q: V3| ink_core::eval::eval_point(&paint[0], &ctx, q);
    for (f, t) in v.tris.iter().enumerate() {
        let c = t.map(|i| v.verts[i as usize]);
        let at = read_at(&v, f).map(p);
        assert!(at.iter().all(|&q| (q - at[0]).abs() <= PAINT_STEP), "a triangle spans the label's edge: {at:?} at {c:?}");
    }
    assert_eq!(open_edges(&v), 0, "open along the label's edge");
    // The label's edge is cut all round on both faces, its vertices no further apart than tol allows (each
    // edge sampled at res, a sample within res / 2 of its chord's middle).
    let widest = 2.0 * (1.0 - (v.tol + v.res * v.res / 8.0 / 0.5) / 0.5f64).acos();
    for side in [-1.0, 1.0] {
        let on = v.verts.iter().filter(|q| q[0] * side > 0.99 && (q[1] * q[1] + q[2] * q[2] - 0.25).abs() < 1e-5);
        let mut a: Vec<f64> = on.map(|q| q[2].atan2(q[1])).collect();
        a.sort_by(f64::total_cmp);
        let gap = a.windows(2).map(|w| w[1] - w[0]).fold(a.first().map_or(std::f64::consts::TAU, |f| f + std::f64::consts::TAU - a[a.len() - 1]), f64::max);
        assert!(a.len() > 4 && gap <= widest + 1e-9, "{} vertices on the label's edge at x = {side}, {gap} apart (tol allows {widest})", a.len());
    }
    let long = |t: &[u32; 3]| (0..3).map(|e| norm(sub(v.verts[t[e] as usize], v.verts[t[(e + 1) % 3] as usize]))).fold(0.0, f64::max);
    assert!(v.tris.iter().any(|t| long(t) > 1.0), "simplified");
    // The label costs triangles by the chords its edge needs, not by its length over res.
    let (plain, chords) = (make(&tape, &[], &ctx, [-1.2; 3], [1.2; 3], how).tris.len(), 2.0 * std::f64::consts::TAU / widest);
    assert!(plain < v.tris.len() && ((v.tris.len() - plain) as f64) < 8.0 * chords, "{} triangles, {plain} unpainted, {chords:.0} chords", v.tris.len());
}

#[test]
fn a_change_of_paint_costs_triangles_by_its_bend_not_its_length() {
    // A disk of radius 20 painted on the ends of a cylinder of radius 30.
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (xx, yy) = (g.mul(x, x), g.mul(y, y));
    let r2 = g.add(xx, yy);
    let r = g.un(ink_core::graph::UnOp::Sqrt, r2);
    let (thirty, ten) = (g.constant(30.0), g.constant(10.0));
    let side = g.sub(r, thirty);
    let nz = g.neg(z);
    let az = g.max(z, nz);
    let ends = g.sub(az, ten);
    let f = g.max(side, ends);
    let (disk, k, one, zero) = (g.constant(400.0), g.constant(1e12), g.constant(1.0), g.constant(0.0));
    let d = g.sub(disk, r2);
    let s = g.mul(d, k);
    let s = g.max(s, zero);
    let s = g.min(s, one);
    let (tape, paint) = (Arc::new(Tape::new(&g, f)), vec![Arc::new(Tape::new(&g, s))]);
    let how = How { res: 0.5, limit: Limit::GRID, tol: None, tol_per_res: 0.25, bend: None, export: false };
    let ctx = Ctx::new(0.0, vec![]);
    let (lo, hi) = ([-30.5, -30.5, -10.5], [30.5, 30.5, 10.5]);
    let (v, plain) = (make(&tape, &paint, &ctx, lo, hi, how), make(&tape, &[], &ctx, lo, hi, how));
    let p = |q: V3| ink_core::eval::eval_point(&paint[0], &ctx, q);
    let mut edges: std::collections::HashMap<(u32, u32), Vec<f64>> = std::collections::HashMap::new();
    for (f, t) in v.tris.iter().enumerate() {
        let c = t.map(|i| v.verts[i as usize]);
        let at = read_at(&v, f).map(p);
        assert!(at.iter().all(|&q| (q - at[0]).abs() <= PAINT_STEP), "a triangle spans the disk's edge: {at:?} at {c:?}");
        for e in 0..3 {
            edges.entry((t[e].min(t[(e + 1) % 3]), t[e].max(t[(e + 1) % 3]))).or_default().push(at[3]);
        }
    }
    // The disk's edge (the edges between two paints, each shared by a triangle of each): within tol of the
    // circle, chords as long as that allows.
    let mut seam = 0;
    for (&(a, b), paints) in &edges {
        let (a, b) = (v.verts[a as usize], v.verts[b as usize]);
        assert_eq!(paints.len(), 2, "an edge of {} triangles, {a:?} to {b:?}", paints.len());
        if (paints[0] - paints[1]).abs() <= PAINT_STEP {
            continue;
        }
        let on = |q: V3| (q[0].hypot(q[1]) - 20.0).abs() < 1e-3 && q[2].abs() > 9.9;
        assert!(on(a) && on(b), "paint changes off the disk's edge, {a:?} to {b:?}");
        let m = lerp(a, b, 0.5);
        assert!(m[0].hypot(m[1]) >= 20.0 - v.tol - 1e-9, "the edge strays inside by {}", 20.0 - m[0].hypot(m[1]));
        seam += 1;
    }
    let chords = 2.0 * 2.0 * std::f64::consts::PI * 20.0 / (8.0 * 20.0 * v.tol).sqrt();
    assert!(seam > 0 && (seam as f64) < 2.0 * chords, "{seam} edges along the disks' edges, {chords:.0} chords of tol");
    let more = v.tris.len() - plain.tris.len();
    assert!((more as f64) < 8.0 * chords, "{more} triangles more than unpainted ({}), {chords:.0} chords of tol", plain.tris.len());
}

#[test]
fn a_stroke_finer_than_res_is_drawn() {
    let tape = cube(1.0);
    let mut g = Graph::new();
    let y = g.var(Var::Y);
    let (c, w, k, one, zero) = (g.constant(0.065), g.constant(0.035), g.constant(1e12), g.constant(1.0), g.constant(0.0));
    let d = g.sub(y, c);
    let n = g.neg(d);
    let d = g.max(d, n);
    let d = g.sub(w, d);
    let s = g.mul(d, k);
    let s = g.max(s, zero);
    let s = g.min(s, one);
    let paint = vec![Arc::new(Tape::new(&g, s))];
    let how = How { res: 0.2, limit: Limit::GRID, tol: None, tol_per_res: 0.25, bend: None, export: false };
    let ctx = Ctx::new(0.0, vec![]);
    let v = make(&tape, &paint, &ctx, [-1.2; 3], [1.2; 3], how);
    let p = |q: V3| ink_core::eval::eval_point(&paint[0], &ctx, q);
    let mut area = 0.0;
    for (f, t) in v.tris.iter().enumerate() {
        let c = t.map(|i| v.verts[i as usize]);
        let centre: V3 = std::array::from_fn(|k| (c[0][k] + c[1][k] + c[2][k]) / 3.0);
        let at = read_at(&v, f).map(p);
        assert!(at.iter().all(|&q| (q - at[0]).abs() <= PAINT_STEP), "a triangle spans the stripe's edge: {at:?} at {c:?}");
        if centre[0] > 0.99 && at[3] > 0.5 {
            area += 0.5 * norm(normal(c));
        }
    }
    assert!((area - 0.14).abs() < 0.01, "the stripe's area on +x {area}, not 0.14");
}

#[test]
fn a_stroke_across_a_face_drawn_whole_is_drawn() {
    let tape = cube(10.0);
    let mut g = Graph::new();
    let y = g.var(Var::Y);
    let (c, w, k, one, zero) = (g.constant(0.065), g.constant(0.035), g.constant(1e12), g.constant(1.0), g.constant(0.0));
    let d = g.sub(y, c);
    let n = g.neg(d);
    let d = g.max(d, n);
    let d = g.sub(w, d);
    let s = g.mul(d, k);
    let s = g.max(s, zero);
    let s = g.min(s, one);
    let paint = vec![Arc::new(Tape::new(&g, s))];
    let how = How { res: 0.2, limit: Limit::GRID, tol: None, tol_per_res: 0.25, bend: None, export: false };
    let ctx = Ctx::new(0.0, vec![]);
    let v = make(&tape, &paint, &ctx, [-10.2; 3], [10.2; 3], how);
    let p = |q: V3| ink_core::eval::eval_point(&paint[0], &ctx, q);
    let mut area = 0.0;
    for (f, t) in v.tris.iter().enumerate() {
        let c = t.map(|i| v.verts[i as usize]);
        let centre: V3 = std::array::from_fn(|k| (c[0][k] + c[1][k] + c[2][k]) / 3.0);
        let at = read_at(&v, f).map(p);
        assert!(at.iter().all(|&q| (q - at[0]).abs() <= PAINT_STEP), "a triangle spans the stripe's edge: {at:?} at {c:?}");
        if centre[0] > 9.99 && at[3] > 0.5 {
            area += 0.5 * norm(normal(c));
        }
    }
    assert!(v.unresolved.whole > 0 && (area - 1.4).abs() < 0.01, "{} regions drawn whole; the stripe's area on +x {area}, not 1.4", v.unresolved.whole);
}

#[test]
fn paint_among_many_parts_is_read_near_each_part_only() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let ball = |g: &mut Graph, k: usize| {
        let a = k as f64 * std::f64::consts::TAU / 16.0;
        let d = [(x, 6.0 * a.cos()), (y, 6.0 * a.sin()), (z, 0.0)].map(|(v, c)| {
            let c = g.constant(c);
            let d = g.sub(v, c);
            g.mul(d, d)
        });
        let r2 = g.add(d[0], d[1]);
        let r2 = g.add(r2, d[2]);
        let r = g.un(ink_core::graph::UnOp::Sqrt, r2);
        let radius = g.constant(0.6);
        g.sub(r, radius)
    };
    let balls: Vec<_> = (0..16).map(|k| ball(&mut g, k)).collect();
    let colour = |k: usize, c: usize| ((k * 7 + c * 3) % 16) as f64 / 15.0;
    let mut channels: Vec<_> = (0..5).map(|c| g.constant(colour(0, c))).collect();
    let mut near = balls[0];
    for (k, &f) in balls.iter().enumerate().skip(1) {
        let d = g.sub(f, near);
        for (c, ch) in channels.iter_mut().enumerate() {
            let v = g.constant(colour(k, c));
            *ch = g.select(d, v, *ch);
        }
        near = g.select(d, f, near);
    }
    let shape = balls.iter().copied().reduce(|a, b| g.min(a, b)).unwrap();
    let tape = Arc::new(Tape::new(&g, shape));
    let paint: Vec<Arc<Tape>> = channels.iter().map(|&c| Arc::new(Tape::new(&g, c))).collect();
    let how = How { res: 0.1, limit: Limit::GRID, tol: None, tol_per_res: 0.25, bend: None, export: false };
    let (v, [read, work, _]) = made(&tape, &paint, &Ctx::new(0.0, vec![]), [-6.8, -6.8, -0.8], [6.8, 6.8, 0.8], how);
    let per_value = work as f64 / read as f64;
    let whole = paint[0].work(ink_core::tape::Pass::Point) as f64;
    assert!(per_value < whole / 4.0, "{per_value} instructions a paint value, of the paint's {whole}");
    let per_triangle = read as f64 / (paint.len() * v.uniform_triangles) as f64;
    assert!(per_triangle < 6.0, "{per_triangle} points read a triangle sampled");
}

#[test]
fn a_surface_has_the_paint_beneath_it() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let abs = |g: &mut Graph, v| {
        let n = g.neg(v);
        g.max(v, n)
    };
    let (one, half, k, zero) = (g.constant(1.0), g.constant(0.5), g.constant(1e12), g.constant(0.0));
    let [ax, ay, az] = [x, y, z].map(|v| abs(&mut g, v));
    let m = g.max(ax, ay);
    let m = g.max(m, az);
    let cube = g.sub(m, one);
    let bx = g.sub(x, one);
    let bx = abs(&mut g, bx);
    let m = g.max(bx, ay);
    let m = g.max(m, az);
    let block = g.sub(m, half);
    let body = g.min(cube, block);
    let s = g.neg(block);
    let s = g.mul(s, k);
    let s = g.max(s, zero);
    let s = g.min(s, one);
    let (tape, block, paint) = (Arc::new(Tape::new(&g, body)), Tape::new(&g, block), vec![Arc::new(Tape::new(&g, s))]);
    let how = How { res: 0.1, limit: Limit::GRID, tol: None, tol_per_res: 0.0, bend: None, export: false };
    let ctx = Ctx::new(0.0, vec![]);
    let v = make(&tape, &paint, &ctx, [-1.2, -1.2, -1.2], [1.7, 1.2, 1.2], how);
    let on_block = v.verts.iter().zip(&v.paint_at).filter(|(q, _)| ink_core::eval::eval_point(&block, &ctx, **q).abs() < 0.02 && q[0] > 1.05);
    let mut n = 0;
    for (q, at) in on_block {
        assert_eq!(ink_core::eval::eval_point(&paint[0], &ctx, *at), 1.0, "the block's surface at {q:?}");
        n += 1;
    }
    assert!(n > 50, "{n} vertices on the block");
    for (q, at) in v.verts.iter().zip(&v.paint_at) {
        assert!(ink_core::eval::eval_point(&tape, &ctx, *at) < 0.0, "{q:?} read outside, at {at:?}");
    }
    for (q, at) in v.verts.iter().zip(&v.paint_at).filter(|(q, _)| ink_core::eval::eval_point(&block, &ctx, **q) > 0.02) {
        assert_eq!(ink_core::eval::eval_point(&paint[0], &ctx, *at), 0.0, "the cube's surface at {q:?}");
    }
}

/// 40 x 40 plates at res 2 as one body, the first painted 1: face vertices by side, each checked to read 1.
fn a_plate_reads_its_own_paint(plates: &[(f64, f64)]) -> [usize; 2] {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let abs = |g: &mut Graph, v| {
        let n = g.neg(v);
        g.max(v, n)
    };
    let [ax, ay] = [x, y].map(|v| abs(&mut g, v));
    let (twenty, k, zero, one) = (g.constant(20.0), g.constant(1e12), g.constant(0.0), g.constant(1.0));
    let m = g.max(ax, ay);
    let side = g.sub(m, twenty);
    let plates: Vec<_> = plates
        .iter()
        .map(|&(lo, hi)| {
            let (c, r) = (g.constant(0.5 * (lo + hi)), g.constant(0.5 * (hi - lo)));
            let d = g.sub(z, c);
            let d = abs(&mut g, d);
            let d = g.sub(d, r);
            g.max(side, d)
        })
        .collect();
    let body = plates[1..].iter().fold(plates[0], |b, &p| g.min(b, p));
    let s = g.neg(plates[0]);
    let s = g.mul(s, k);
    let s = g.max(s, zero);
    let s = g.min(s, one);
    let (tape, paint) = (Arc::new(Tape::new(&g, body)), vec![Arc::new(Tape::new(&g, s))]);
    let how = How { res: 2.0, limit: Limit::GRID, tol: None, tol_per_res: 0.0, bend: None, export: false };
    let ctx = Ctx::new(0.0, vec![]);
    let v = make(&tape, &paint, &ctx, [-22.0, -22.0, -4.0], [22.0, 22.0, 4.0], how);
    let mut faces = [0, 0];
    for (q, at) in v.verts.iter().zip(&v.paint_at).filter(|(q, _)| q[0].abs().max(q[1].abs()) < 19.0 && q[2].abs() < 0.1) {
        assert_eq!(ink_core::eval::eval_point(&paint[0], &ctx, *at), 1.0, "the plate's surface at {q:?} read at {at:?}");
        faces[(q[2] > 0.0) as usize] += 1;
    }
    faces
}

#[test]
fn a_sheet_thinner_than_the_step_or_beside_another_solid_has_its_own_paint() {
    let faces = a_plate_reads_its_own_paint(&[(-0.05, 0.05)]);
    assert!(faces.iter().all(|&n| n > 100), "{faces:?} vertices on the faces");
    let faces = a_plate_reads_its_own_paint(&[(-0.005, 0.005), (0.16, 2.0)]);
    assert!(faces[0] > 100, "{faces:?} vertices on the faces");
}
