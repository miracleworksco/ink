use super::*;

#[test]
fn sharp_features_are_preserved() {
    let mut d = doc("(body b (shape (rotate-z (rotate-x (box 20 30 10) 30) 20)))");
    let (tape, ctx) = clipped(&mut d, "b");
    let h = 0.5;
    let m = mesh::mesh(&tape, &ctx, [-20.0; 3], [20.0; 3], h);
    let mut fv = Vec::new();
    eval_points(&tape, &ctx, &m.verts, &mut fv);
    let max = fv.iter().fold(0.0f64, |a, v| a.max(v.abs()));
    assert!(max < 0.05 * h, "vertices drift {max} off the surface");
    let a = mesh::analyze(&m);
    assert_eq!(a.boundary_edges, 0);
    assert!((a.volume - 6000.0).abs() < 1.0, "volume {}", a.volume);
    assert!((a.area - 2200.0).abs() < 2.2, "area {}", a.area);
}

fn simplified(src: &str, h: f64, tol: f64, field: bool) -> (mesh::Mesh, ink::simplify::Simplified, Arc<Tape>, Ctx) {
    let mut d = doc(&format!("(body b (shape {src}))"));
    let (tape, ctx) = clipped(&mut d, "b");
    let (lo, hi) = d.domain();
    let (blo, bhi, _) = query::bounds(&tape, &ctx, lo, hi).unwrap();
    let fine = mesh::mesh(&tape, &ctx, blo, bhi, h);
    let local = ink::octree::Local::new(&tape, &ctx, blo, 8.0 * h);
    let f = |p: &[[f64; 3]]| local.eval(p);
    let s = ink::simplify::simplify(&fine, tol, if field { Some(&f) } else { None }, None, &[], None);
    (fine, s, tape, ctx)
}

fn deviation(m: &mesh::Mesh, tape: &Arc<Tape>, ctx: &Ctx, h: f64, step: f64) -> ink::simplify::Deviation {
    let local = ink::octree::Local::new(tape, ctx, [-1e3; 3], 8.0 * h);
    ink::simplify::deviation(&|p: &[[f64; 3]]| local.eval(p), &|p: &[[f64; 3]]| local.grads(p), &|b| local.eval_box(b), m, h, step, 2.0 * h)
}

fn point_triangle(p: [f64; 3], t: [[f64; 3]; 3]) -> f64 {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let seg = |a: [f64; 3], b: [f64; 3]| {
        let (ab, ap) = (sub(b, a), sub(p, a));
        let s = (dot(ap, ab) / dot(ab, ab)).clamp(0.0, 1.0);
        let q = sub(ap, ab.map(|c| c * s));
        dot(q, q).sqrt()
    };
    let mut d = seg(t[0], t[1]).min(seg(t[1], t[2])).min(seg(t[2], t[0]));
    let (u, v) = (sub(t[1], t[0]), sub(t[2], t[0]));
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let nn = dot(n, n).sqrt();
    if nn > 0.0 {
        let h = dot(sub(p, t[0]), n) / nn;
        let q = sub(p, n.map(|c| c * h / nn));
        let side = |a: [f64; 3], b: [f64; 3]| {
            let (e, w) = (sub(b, a), sub(q, a));
            dot([e[1] * w[2] - e[2] * w[1], e[2] * w[0] - e[0] * w[2], e[0] * w[1] - e[1] * w[0]], n) >= 0.0
        };
        if side(t[0], t[1]) && side(t[1], t[2]) && side(t[2], t[0]) {
            d = d.min(h.abs());
        }
    }
    d
}

fn farthest_from(m: &mesh::Mesh, pts: &[[f64; 3]]) -> f64 {
    let nearest = |p: [f64; 3]| m.tris.iter().map(|t| point_triangle(p, t.map(|i| m.verts[i as usize]))).fold(f64::INFINITY, f64::min);
    let parts = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|s| {
        let jobs: Vec<_> = pts.chunks(pts.len().div_ceil(parts).max(1)).map(|c| s.spawn(move || c.iter().map(|&p| nearest(p)).fold(0.0, f64::max))).collect();
        jobs.into_iter().map(|j| j.join().unwrap()).fold(0.0, f64::max)
    })
}

#[test]
fn simplified_mesh_stays_closed_and_within_tolerance() {
    let (h, tol) = (0.25, 0.01);
    let (fine, s, tape, ctx) = simplified("(subtract (box 20 30 10) (cylinder-z 5 20))", h, tol, true);
    let m = &s.mesh;
    let a = mesh::analyze(m);
    assert_eq!((a.boundary_edges, a.nonmanifold_edges, a.shells.len()), (0, 0, 1), "closed 2-manifold, one shell");
    assert!(m.tris.len() * 100 < fine.tris.len(), "{} of {} triangles", m.tris.len(), fine.tris.len());
    assert!(s.moved.iter().all(|&d| d <= tol));
    let far = farthest_from(m, &fine.verts);
    assert!(far <= tol * (1.0 + 1e-9), "a vertex at res lies {far} from the simplified mesh");
    let step = tol / 4.0;
    let (dev, dev0) = (deviation(m, &tape, &ctx, h, step), deviation(&fine, &tape, &ctx, h, step));
    assert_eq!(dev.beyond, 0);
    assert!(dev.max <= dev0.max + tol, "deviation {} (uniform {})", dev.max, dev0.max);
    let nearest =
        |m: &mesh::Mesh, c: [f64; 3]| m.verts.iter().map(|v| ((v[0] - c[0]).powi(2) + (v[1] - c[1]).powi(2) + (v[2] - c[2]).powi(2)).sqrt()).fold(f64::INFINITY, f64::min);
    for k in 0..8 {
        let corner = [10.0, 15.0, 5.0];
        let corner = std::array::from_fn(|a| if k >> a & 1 == 0 { -corner[a] } else { corner[a] });
        let (now, was) = (nearest(m, corner), nearest(&fine, corner));
        assert!(now <= was && was < 2.0 * tol, "corner {corner:?}: nearest vertex {now} away, {was} at res");
    }
    let exact = 6000.0 - PI * 25.0 * 10.0;
    assert!((a.volume - exact).abs() / exact < 2e-3, "volume {} vs {exact}", a.volume);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to tape simplification or thin walls")]
fn simplified_thin_walls_stay_apart() {
    let (h, tol) = (0.25, 0.01);
    let (fine, s, _, _) = simplified("(shell (sphere 10) 0.4)", h, tol, true);
    let a = mesh::analyze(&s.mesh);
    assert_eq!((a.boundary_edges, a.nonmanifold_edges, a.shells.len()), (0, 0, 2));
    assert!(s.mesh.tris.len() * 3 < fine.tris.len(), "{} of {} triangles", s.mesh.tris.len(), fine.tris.len());
    let exact = 4.0 / 3.0 * PI * (10.2f64.powi(3) - 9.8f64.powi(3));
    assert!((a.volume - exact).abs() / exact < 5e-3, "volume {} vs {exact}", a.volume);
    let sample: Vec<[f64; 3]> = fine.verts.iter().step_by(7).copied().collect();
    assert!(farthest_from(&s.mesh, &sample) <= tol * (1.0 + 1e-9));
}

#[test]
fn a_lattice_mesh_crosses_itself_nowhere() {
    let (h, tol) = (0.45, 0.45 / 30.0);
    let (fine, _, tape, ctx) = simplified("(lattice-fill (box 15 15 15) (gyroid 5) 0.6)", h, 0.0, true);
    let local = ink::octree::Local::new(&tape, &ctx, [-1e3; 3], 8.0 * h);
    let s = ink::simplify::simplify_uncrossed(&fine, tol, Some(&|p: &[[f64; 3]]| local.eval(p)), None, &[], None);
    for m in [&fine, &s.mesh] {
        let a = mesh::analyze(m);
        assert_eq!((a.boundary_edges, a.nonmanifold_edges), (0, 0));
        assert_eq!(mesh::crossing(&m.verts, &m.tris, 2.0 * h), Vec::<u32>::new());
    }
}

#[test]
fn the_field_keeps_simplified_triangles_on_the_surface() {
    let (h, tol) = (1.0, 0.04);
    let (fine, with, tape, ctx) = simplified("(sphere 20)", h, tol, true);
    let (_, without, _, _) = simplified("(sphere 20)", h, tol, false);
    let step = tol / 16.0;
    let dev0 = deviation(&fine, &tape, &ctx, h, step).max;
    let (a, b) = (deviation(&with.mesh, &tape, &ctx, h, step).max, deviation(&without.mesh, &tape, &ctx, h, step).max);
    assert!(a <= tol + dev0 + step, "with the field: {a} (uniform {dev0})");
    assert!(b > tol + dev0, "without the field: {b}, with: {a}");
}

#[test]
fn mesh_reports_features_thinner_than_res() {
    let mut d = doc("(body b (shape (move (box 20 20 0.4) 0 0 0.3)))");
    let (tape, ctx) = clipped(&mut d, "b");
    let (lo, hi) = ([-10.0, -10.0, -0.2], [10.0, 10.0, 0.6]);
    let (m, u) = mesh::mesh_checked(&tape, &ctx, lo, hi, 1.0, SEARCHED, 0.0).unwrap();
    assert!(u.cells > 0, "{} triangles, no gap reported", m.tris.len());
    let at = u.at.unwrap();
    assert!(eval_point(&tape, &ctx, at) < 0.0, "{at:?} is not in the plate");
    let (_, u) = mesh::mesh_checked(&tape, &ctx, lo, hi, 0.1, SEARCHED, 0.0).unwrap();
    assert_eq!(u.cells, 0);
}

const SEARCHED: mesh::Limit = mesh::Limit { bricks: usize::MAX, search: 1e7 };

#[test]
fn every_part_a_mesh_leaves_out_is_reported_however_thick_or_near_what_is_drawn() {
    let mesh_of = |model: &str, lo: [f64; 3], hi: [f64; 3]| {
        let mut d = doc(model);
        let (tape, ctx) = clipped(&mut d, "b");
        mesh::mesh_checked(&tape, &ctx, lo, hi, 1.0, SEARCHED, 0.0).unwrap()
    };
    let (m, u) = mesh_of("(body b (shape (move (sphere 0.7) 0.5 0.5 0.5)))", [0.0; 3], [1.0; 3]);
    assert!(m.tris.is_empty() && u.cells > 0 && u.material > 0, "{u:?}");
    let (_, alone) = mesh_of("(body b (shape (box 2 2 2)))", [-2.0; 3], [2.0; 3]);
    let (m, u) = mesh_of("(body b (shape (min (box 2 2 2) (move (sphere 0.02) 1.3 0.3 0.3))))", [-2.0; 3], [2.0; 3]);
    assert!(m.verts.iter().all(|v| v[0] <= 1.001) && u.cells > alone.cells && u.beside > alone.beside, "{alone:?} alone, {u:?} with the ball");
}

fn body_field(src: &str) -> (Arc<Tape>, Ctx) {
    let mut d = ink::load_str(&format!("(import \"std\")\n{src}"), "test", Path::new(".")).unwrap();
    let it = d.items("b").unwrap().remove(0);
    let f = d.placed_field(&it);
    (Arc::new(Tape::new(&d.g, f)), d.ctx(&[], 0.0).unwrap())
}

#[test]
fn a_spike_between_samples_is_reported_though_its_surface_is_one_sheet() {
    let (t, c) = body_field("(body b (shape (max (box 20 20 20) (- -8 z) (min z (+ (- z 3) (* 150 (+ (square (- x 0.5)) (square (- y 0.5)))))))))");
    assert!(eval_point(&t, &c, [0.5, 0.5, 2.0]) < 0.0);
    for search in [0.0, 1e7] {
        let (m, u) = mesh::mesh_checked(&t, &c, [-10.0, -10.0, -8.0], [10.0, 10.0, 3.0], 1.0, mesh::Limit { bricks: 100000, search }, 0.0).unwrap();
        assert!(m.verts.iter().all(|p| p[2] <= 0.001), "the spike is drawn");
        let r = u.regions.iter().find(|r| r.lo[2] <= 2.0 && r.hi[2] >= 2.0 && r.lo[0] <= 0.5 && r.hi[0] >= 0.5);
        assert!(u.cells > 0 && r.is_some(), "search {search}: {u:?}");
    }
}

#[test]
fn unresolved_regions_keep_every_cell_and_a_point_in_each() {
    let (t, c) = body_field("(body b (shape (min (move (sphere 0.02) 0.3 0.3 0.3) (move (sphere 0.02) 30.3 0.3 0.3) (move (box 1 1 1) 15 0 0))))");
    let (_, u) = mesh::mesh_checked(&t, &c, [-1.0; 3], [31.0, 1.0, 1.0], 1.0, mesh::Limit { bricks: 100000, search: 0.0 }, 0.0).unwrap();
    assert_eq!(u.regions.iter().map(|r| r.cells).sum::<usize>(), u.cells, "{u:?}");
    for ball in [[0.3, 0.3, 0.3], [30.3, 0.3, 0.3]] {
        assert!(u.regions.iter().any(|r| (0..3).all(|a| r.lo[a] <= ball[a] && ball[a] <= r.hi[a])), "{ball:?} in no region: {:?}", u.regions);
    }
    assert!(u.regions.iter().all(|r| (0..3).all(|a| r.lo[a] <= r.at[a] && r.at[a] <= r.hi[a])), "{:?}", u.regions);
}

#[test]
fn points_read_alike_in_any_lanes() {
    let (t, c) = body_field("(body b (shape (sweep (rounded-rect-2d 6 3 0.8) (helix-points 25 15 1 6) (vec 0 0 1))))");
    let pts: Vec<[f64; 3]> = (0..100).map(|k| [25.0 * (0.1 * k as f64).cos(), 25.0 * (0.1 * k as f64).sin(), 0.15 * k as f64]).collect();
    let mut all = Vec::new();
    eval_points(&t, &c, &pts, &mut all);
    let grads = eval_grads(&t, &c, &pts);
    for (k, p) in pts.iter().enumerate() {
        let mut few = Vec::new();
        eval_points(&t, &c, &pts[k / 5 * 5..(k / 5 * 5 + 5)], &mut few);
        assert_eq!([all[k].to_bits(), few[k % 5].to_bits()], [eval_point(&t, &c, *p).to_bits(); 2], "{p:?}");
        assert_eq!(eval_grads(&t, &c, &[*p])[0].map(f64::to_bits), grads[k].map(f64::to_bits), "{p:?}");
        assert_eq!(eval_grads(&t, &c, &pts[k / 5 * 5..(k / 5 * 5 + 5)])[k % 5].map(f64::to_bits), grads[k].map(f64::to_bits), "{p:?}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the mesher's proofs (a cost regression, not an answer)")]
fn a_meshs_proofs_make_a_tape_per_block_and_none_per_cell() {
    let (t, c) = body_field("(body b (shape (sweep (rounded-rect-2d 6 3 0.8) (helix-points 25 15 1 60) (vec 0 0 1))))");
    let limit = mesh::Limit { bricks: usize::MAX, search: 1e7 };
    let (m, u) = mesh::mesh_checked(&t, &c, [-30.0, -30.0, -3.0], [30.0, 30.0, 18.0], 0.5, limit, 0.125).unwrap();
    assert!(u.tapes < m.verts.len(), "{} tapes, {} cells drawn", u.tapes, m.verts.len());
    assert!(u.seams > 0 && u.material == 0, "{u:?}");
}

#[test]
fn a_crossed_cell_no_proof_can_change_the_report_of_is_left_untried() {
    let (t, c) = body_field("(body b (shape (max (- (abs (+ (* 0.6 x) (* 0.8 z))) 0.4) (- (abs x) 10) (- (abs y) 10) (- (abs z) 10))))");
    for search in [0.0, 1e7] {
        let (m, u) = mesh::mesh_checked(&t, &c, [-11.0; 3], [11.0; 3], 0.5, mesh::Limit { bricks: usize::MAX, search }, 0.125).unwrap();
        let per = u.read as f64 / m.verts.len() as f64 / t.work(ink::tape::Pass::Box) as f64;
        assert!(u.untried > u.undecided && (search > 0.0 || per < 5.0), "{per} times the field a cell drawn: {u:?}");
        assert!(u.thinner_than == 1.0 && u.material == 0 && u.seams == 0, "{u:?}");
        assert_eq!(u.regions.iter().map(|r| r.cells).sum::<usize>(), u.cells);
        assert_eq!(u.regions.iter().map(|r| r.untried).sum::<usize>(), u.untried);
    }
}

#[test]
fn a_seam_no_proof_can_change_the_report_of_is_left_untried() {
    let (t, c) = body_field("(body b (shape (sweep (rounded-rect-2d 6 3 0.8) (helix-points 25 15 1 60) (vec 0 0 1))))");
    let (m, u) = mesh::mesh_checked(&t, &c, [-30.0, -30.0, -3.0], [30.0, 30.0, 18.0], 0.5, mesh::Limit { bricks: usize::MAX, search: 0.0 }, 0.125).unwrap();
    let per = u.read as f64 / m.verts.len() as f64 / t.work(ink::tape::Pass::Box) as f64;
    assert!(per < 1.3 && u.untried > u.seams, "{per} times the field a cell drawn: {u:?}");
    assert!(u.thinner_than == 1.0 && u.material == 0, "{u:?}");
    assert_eq!(u.regions.iter().map(|r| r.cells).sum::<usize>(), u.cells);
}

#[test]
fn a_cells_proof_reads_only_the_field_that_reaches_it() {
    let (t, c) = body_field("(body b (shape (sweep (rounded-rect-2d 6 3 0.8) (helix-points 25 15 1 60) (vec 0 0 1))))");
    let (m, u) = mesh::mesh_checked(&t, &c, [-30.0, -30.0, -3.0], [30.0, 30.0, 18.0], 0.5, mesh::Limit { bricks: usize::MAX, search: 0.0 }, 0.0).unwrap();
    let per = u.read as f64 / m.verts.len() as f64 / t.work(ink::tape::Pass::Box) as f64;
    assert!(!m.tris.is_empty() && per < 2.0, "{per} times the whole field a cell drawn ({} instructions, {} cells): {u:?}", t.len(), m.verts.len());
}

#[test]
fn a_sweeps_seams_hide_no_material_its_mesh_draws() {
    let (t, c) = body_field("(body b (shape (sweep (rounded-rect-2d 6 3 0.8) (helix-points 25 15 1 60) (vec 0 0 1))))");
    let limit = mesh::Limit { bricks: usize::MAX, search: 1e9 };
    let (m, u) = mesh::mesh_checked(&t, &c, [-30.0, -30.0, -3.0], [30.0, 30.0, 18.0], 0.42, limit, 0.25 * 0.42).unwrap();
    assert!(!m.tris.is_empty() && u.material == 0 && u.undecided > 0, "{} cells of material left out: {:?}", u.material, u.regions);
}

fn strays(t: &Tape, c: &Ctx, m: &mesh::Mesh, pick: impl Fn([[f64; 3]; 3]) -> bool) -> f64 {
    let mid = |a: [f64; 3], b: [f64; 3], s: f64| -> [f64; 3] { std::array::from_fn(|k| a[k] + s * (b[k] - a[k])) };
    let pts: Vec<[f64; 3]> = m
        .tris
        .iter()
        .map(|tr| tr.map(|i| m.verts[i as usize]))
        .filter(|p| pick(*p))
        .flat_map(|[a, b, q]| [a, mid(a, b, 0.5), mid(b, q, 0.5), mid(q, a, 0.5), mid(mid(a, b, 0.5), q, 1.0 / 3.0)])
        .collect();
    let mut v = Vec::new();
    eval_points(t, c, &pts, &mut v);
    v.iter().fold(0.0f64, |m, x| m.max(x.abs()))
}

#[test]
fn a_flat_face_is_sampled_at_its_rim_only() {
    let (t, c) = body_field("(body b (shape (box 60 40 30)))");
    let (lo, hi) = ([-30.0, -20.0, -15.0], [30.0, 20.0, 15.0]);
    let (uniform, v) = mesh::mesh_checked(&t, &c, lo, hi, 0.25, mesh::Limit::GRID, 0.0).unwrap();
    let (m, u) = mesh::mesh_checked(&t, &c, lo, hi, 0.25, mesh::Limit::GRID, 0.25 / 4.0).unwrap();
    let a = mesh::analyze(&m);
    let ran = |u: &mesh::Unresolved| u.read + u.sampled;
    assert!(m.tris.len() * 4 < uniform.tris.len() && ran(&u) < ran(&v), "{} triangles, uniform {}; ran {}, uniform {}", m.tris.len(), uniform.tris.len(), ran(&u), ran(&v));
    let volume = mesh::analyze(&uniform).volume;
    assert!(a.boundary_edges == 0 && a.nonmanifold_edges == 0 && (a.volume - volume).abs() < 1e-9 * volume, "{} {} {} {volume}", a.boundary_edges, a.nonmanifold_edges, a.volume);
    assert!(u.whole > 0 && strays(&t, &c, &m, |_| true) <= strays(&t, &c, &uniform, |_| true) + 1e-12);
}

#[test]
fn a_curved_face_drawn_whole_is_within_its_stated_bound() {
    let (t, c) = body_field("(body b (shape (max (box 60 60 40) (- (sqrt (+ (square x) (square y) (square (+ z 1985)))) 2000))))");
    let (lo, hi) = ([-30.0, -30.0, -20.0], [30.0, 30.0, 15.01]);
    let (m, u) = mesh::mesh_checked(&t, &c, lo, hi, 0.5, mesh::Limit::GRID, 0.5).unwrap();
    let a = mesh::analyze(&m);
    assert!(u.whole > 0 && u.whole_within > 0.0 && u.whole_within <= 0.25, "{} blocks, within {}", u.whole, u.whole_within);
    assert!(a.boundary_edges == 0 && a.nonmanifold_edges == 0);
    let cap = strays(&t, &c, &m, |p| p.iter().all(|q| q[2] > 10.0 && q[0].abs() < 28.0 && q[1].abs() < 28.0));
    assert!(cap > 0.0 && cap <= u.whole_within + 1e-3, "the cap strays {cap}, stated {}", u.whole_within);
}

#[test]
fn a_cylinders_side_bent_one_way_is_drawn_whole_within_its_stated_bound() {
    let (t, c) = body_field("(body b (shape (max (- (sqrt (+ (square x) (square y))) 30) (- (abs z) 20))))");
    let (lo, hi) = ([-30.0, -30.0, -20.0], [30.0, 30.0, 20.0]);
    let (uniform, _) = mesh::mesh_checked(&t, &c, lo, hi, 0.5, mesh::Limit::GRID, 0.0).unwrap();
    let (m, u) = mesh::mesh_checked(&t, &c, lo, hi, 0.5, mesh::Limit::GRID, 0.5 / 30.0).unwrap();
    let a = mesh::analyze(&m);
    let on_side = |m: &mesh::Mesh| m.tris.iter().filter(|t| t.iter().all(|&i| m.verts[i as usize][2].abs() < 19.0)).count();
    let (side_tris, uniform_side) = (on_side(&m), on_side(&uniform));
    assert!(a.boundary_edges == 0 && a.nonmanifold_edges == 0 && side_tris * 5 < uniform_side * 4, "{side_tris} triangles on the side, uniform {uniform_side}");
    assert!(u.whole > 0 && u.whole_within > 0.0 && u.whole_within <= 0.25 / 30.0, "{} regions, within {}", u.whole, u.whole_within);
    let side = |p: [[f64; 3]; 3]| p.iter().all(|q| q[2].abs() < 19.0);
    let (strays, uniform) = (strays(&t, &c, &m, side), strays(&t, &c, &uniform, side));
    assert!(strays <= uniform.max(u.whole_within) + 1e-9, "the side strays {strays}, stated {}, uniform {uniform}", u.whole_within);
}

#[test]
fn a_wall_thinner_than_two_cells_has_both_faces_drawn_whole() {
    let (t, c) = body_field("(body b (shape (box 200 200 2.588)))");
    let (lo, hi) = ([-100.0, -100.0, -1.294], [100.0, 100.0, 1.294]);
    let (uniform, _) = mesh::mesh_checked(&t, &c, lo, hi, 2.0, mesh::Limit::GRID, 0.0).unwrap();
    let (m, u) = mesh::mesh_checked(&t, &c, lo, hi, 2.0, mesh::Limit::GRID, 0.5).unwrap();
    let a = mesh::analyze(&m);
    assert!(u.whole >= 2 && m.tris.len() * 3 < uniform.tris.len(), "{} regions, {} triangles, uniform {}", u.whole, m.tris.len(), uniform.tris.len());
    assert!(a.boundary_edges == 0 && a.nonmanifold_edges == 0 && strays(&t, &c, &m, |_| true) <= strays(&t, &c, &uniform, |_| true) + 1e-12);
}

#[test]
fn a_cell_beside_a_face_drawn_whole_is_reported_beside_it() {
    let (t, c) = body_field("(body b (shape (min (box 40 40 10.6) (move (box 40 40 0.05) 0 0 6.2))))");
    let (lo, hi) = ([-20.0, -20.0, -5.3], [20.0, 20.0, 6.225]);
    let limit = mesh::Limit { bricks: usize::MAX, search: 0.0 };
    let (_, uniform) = mesh::mesh_checked(&t, &c, lo, hi, 1.0, limit, 0.0).unwrap();
    let (_, u) = mesh::mesh_checked(&t, &c, lo, hi, 1.0, limit, 0.25).unwrap();
    assert!(
        u.whole > 0 && u.undecided > 0 && uniform.away == 0 && u.away == 0,
        "{} regions; away {} of {} undecided (uniform: {} of {})",
        u.whole,
        u.away,
        u.undecided,
        uniform.away,
        uniform.undecided
    );
}

#[test]
fn a_face_just_under_a_blocks_plane_is_drawn_once() {
    let bump = "(* 0.06 (max 0 (- 1 (/ (+ (square (- x 1.2734)) (square (- y 1.2734))) 9))))";
    let sag = |r: f64| format!("(/ (+ (square (- x 1.2734)) (square (- y 1.2734))) {})", 2.0 * r);
    let cases = [
        (format!("(max (- (abs x) 32) (- (abs y) 32) (- z (+ 3.1863 {bump})) (- -20 z))"), 3.54, 1.0),
        (
            format!("(min (max (- (abs x) 32) (- (abs y) 32) (- (- 3.2863 {bump}) z) (- z (+ 3.2863 20))) (max (- (abs (+ x 30)) 1) (- (abs (+ y 30)) 1) (- -20 z) (- z 4)))"),
            23.32,
            1.0,
        ),
        (format!("(max (- (abs x) 32) (- (abs y) 32) (- z (- 3.2369 {})) (- -20 z))", sag(1000.0)), 3.54, 0.5 / 4.0),
        (format!("(max (- (abs x) 32) (- (abs y) 32) (- z (- 3.23636 {})) (- -20 z))", sag(10000.0)), 3.54, 0.5 / 30.0),
    ];
    for (shape, top, within) in cases {
        let (t, c) = body_field(&format!("(body b (shape {shape}))"));
        let (lo, hi) = ([-32.22656249999999, -32.22656249999999, -20.263671874999993], [32.23, 32.23, top]);
        let (m, u) = mesh::mesh_checked(&t, &c, lo, hi, 0.5, mesh::Limit::GRID, within).unwrap();
        let a = mesh::analyze(&m);
        assert!(
            u.whole > 0 && a.boundary_edges == 0 && a.nonmanifold_edges == 0 && a.shells.len() == 1,
            "{shape}: {} open edges, {} shells, {} regions",
            a.boundary_edges,
            a.shells.len(),
            u.whole
        );
    }
}

fn may_crease(src: &str, b: [I; 3]) -> bool {
    let (t, c) = body_field(src);
    let ch = ch_of(&t, &c, b);
    t.may_crease(&ch, &eval_interval_grad_every(&t, &c, b))
}

#[test]
fn creases_are_where_branches_part_at_any_scale_and_not_in_a_hypot() {
    assert!(!may_crease("(body b (shape (- (emax x y) 1)))", [I::new(0.69, 0.72), I::new(0.69, 0.72), I::point(0.0)]));
    let b = [I::new(0.99, 1.01), I::new(0.99, 1.01), I::point(0.0)];
    assert!(may_crease("(body b (shape (- (max x y) 1)))", b));
    assert!(may_crease("(body b (shape (- (max (* 1e-100 x) (* 1e-100 y)) 1e-100)))", b));
}

fn one_change(src: &str, b: [I; 3], d: [f64; 3]) -> bool {
    let (t, c) = body_field(src);
    let ch = ch_of(&t, &c, b);
    t.monotone(&ch, &eval_interval_grad_every(&t, &c, b), d)
}

#[test]
fn a_sign_kept_or_scaled_does_not_hide_a_single_sheet() {
    let b = [I::new(-1.0, 1.0), I::new(-1.0, 1.0), I::new(-1.0, 1.0)];
    assert!(one_change("(body b (shape (max x (- -1.2 x))))", b, [1.0, 0.0, 0.0]));
    assert!(one_change("(body b (shape (* 2 (max x (- -1.2 x)))))", b, [1.0, 0.0, 0.0]));
    assert!(!one_change("(body b (shape (max x (- -0.5 x))))", b, [1.0, 0.0, 0.0]));
}

#[test]
fn a_pocket_lead_in_has_one_sloping_face_in_either_direction() {
    // A box straddling the cone side, clear of both rims. The overhang
    // proof needs the sign here and a definite vertical slope throughout.
    for (radii, up) in [("r (+ r h)", true), ("(+ r h) r", false)] {
        let (t, c) = body_field(&format!("(param r 2) (param h 0.8) (body b (shape (cone-z {radii} 0 1)))"));
        let b = [I::new(2.2, 2.6), I::new(-0.1, 0.1), I::new(0.3, 0.7)];
        let mut ch = ch_of(&t, &c, b);
        assert!(!t.switches(&ch));
        let local = t.simplify(&ch);
        let mut values = Vec::new();
        assert!(eval_interval_clamped(&local, &c, b, &[], &mut values).unwrap().contains(0.0));
        ch.fill(ink::tape::BOTH);
        local.sign_choices(&values, &mut ch);
        let dz = eval_interval_grad(&local.simplify(&ch), &c, b).d[2];
        assert!(if up { dz.hi < 0.0 } else { dz.lo > 0.0 }, "{radii}: {dz:?}");
    }
}

#[test]
fn a_select_switching_between_fields_is_a_seam() {
    let b = [I::new(-1.0, 1.0); 3];
    let seam = |src: &str| {
        let (t, c) = body_field(src);
        let ch = ch_of(&t, &c, b);
        t.switches(&ch)
    };
    assert!(seam("(body b (shape (select x (- y 0.1) (- y 0.2))))"));
    assert!(!seam("(body b (shape (select (- x 5) (- y 0.1) (- y 0.2))))"));
}

#[test]
fn a_select_whose_branches_the_region_makes_one_field_is_no_seam() {
    let b = [I::new(-1.0, 1.0); 3];
    let seam = |src: &str| {
        let (t, c) = body_field(src);
        let ch = ch_of(&t, &c, b);
        (t.switches(&ch), t.simplify(&ch).switches(&ch_of(&t.simplify(&ch), &c, b)))
    };
    let one = "(def a (- y 0.1)) (body b (shape (select x (min a (+ z 100)) (min a (+ z 200)))))";
    assert_eq!(seam(one), (false, false));
    assert!(one_change(one, b, [0.0, 1.0, 0.0]));
    assert_eq!(seam("(def a (- y 0.1)) (body b (shape (select x (min a (+ z 0.5)) (min a (+ z 200)))))"), (true, true));
}

fn ch_of(t: &Tape, c: &Ctx, b: [I; 3]) -> Vec<u8> {
    let mut ch = vec![ink::tape::BOTH; t.len()];
    eval_interval(t, c, b, Some(&mut ch));
    ch
}

#[test]
fn a_select_between_one_expression_of_the_two_it_compares_is_continuous() {
    let src = "(body b (shape (select (- x y) (+ (* 2 x) z) (+ (* 2 y) z))))";
    let b = [I::new(-1.0, 1.0); 3];
    assert!(one_change(src, b, [0.0, 0.0, 1.0]));
    let (t, c) = body_field(src);
    let ch = ch_of(&t, &c, b);
    assert!(!t.switches(&ch));
}

#[test]
fn a_seam_says_how_thin_what_it_may_hide_is() {
    let (t, c) = body_field("(body b (shape (select (- y 0.1) y (+ y 0.02))))");
    let b = [I::new(-0.5, 0.5); 3];
    let ch = ch_of(&t, &c, b);
    let g = eval_interval_grad_every(&t, &c, b);
    let at = eval_interval_grad_every(&t, &c, [I::point(0.0); 3]);
    match t.sheet(&ch, &g, Some((&at, [0.5; 3])), [0.0, 1.0, 0.0]) {
        ink::tape::Sheet::Thin(w) => assert!((0.02..0.021).contains(&w), "{w}"),
        s => panic!("{s:?}"),
    }
}

#[test]
fn a_select_that_may_switch_is_not_monotone() {
    let (t, c) = body_field("(body b (shape (select x (+ x 0.25) (- x 0.25))))");
    let b = [I::new(-1.0, 1.0); 3];
    let ch = ch_of(&t, &c, b);
    assert!(!t.monotone(&ch, &eval_interval_grad_every(&t, &c, b), [1.0, 0.0, 0.0]));
}

#[test]
fn a_mesh_past_its_grid_limit_is_not_made() {
    let mut d = doc("(body b (shape (min (sphere 0.1) (max (box 1 1 1) (+ 0.000001 (- (* 2 x) (+ x x)))))))");
    let (tape, ctx) = clipped(&mut d, "b");
    let limit = mesh::Limit { bricks: 600, search: 0.0 };
    assert!(mesh::mesh_checked(&tape, &ctx, [-0.5; 3], [0.5; 3], 0.01, limit, 0.0).is_none());
    let (m, u) = mesh::mesh_checked(&tape, &ctx, [-0.5; 3], [0.5; 3], 0.02, limit, 0.0).unwrap();
    assert!(!m.tris.is_empty() && u.cost <= 600.0 * mesh::BRICK_TRIANGLES, "{} triangles, {u:?}", m.tris.len());
}

#[test]
fn local_tapes_agree_with_the_whole() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut rng = Lcg(11);
    for src in ZOO {
        let (_d, tape) = tape_of(src);
        let tape = Arc::new(tape);
        let local = ink::octree::Local::new(&tape, &ctx, [-0.3, 0.1, -0.7], 2.5);
        let pts: Vec<[f64; 3]> = (0..4000).map(|_| [rng.range(-15.0, 15.0), rng.range(-15.0, 15.0), rng.range(-15.0, 15.0)]).collect();
        let mut whole = Vec::new();
        eval_points(&tape, &ctx, &pts, &mut whole);
        let near = local.eval(&pts);
        for (k, (a, b)) in whole.iter().zip(&near).enumerate() {
            assert!(a == b || (a.is_nan() && b.is_nan()), "{src} at {:?}: whole {a}, local {b}", pts[k]);
        }
        let (gw, gl) = (eval_grads(&tape, &ctx, &pts), local.grads(&pts));
        assert!(gw.iter().zip(&gl).all(|(a, b)| a.iter().zip(b).all(|(x, y)| x == y || (x - y).abs() <= 1e-12 * x.abs().max(1.0))), "{src}: gradients differ");
        for (p, w) in pts.iter().zip(&whole).take(500) {
            let v = eval_point(&tape, &ctx, *p);
            assert!(v == *w || (v.is_nan() && w.is_nan()), "{src} at {p:?}: point {v}, batch {w}");
        }
    }
}

#[test]
fn a_box_gets_the_tape_of_the_smallest_block_holding_it() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut rng = Lcg(5);
    for src in ZOO {
        let (_d, tape) = tape_of(src);
        let tape = Arc::new(tape);
        let local = ink::octree::Local::new(&tape, &ctx, [-0.3, 0.1, -0.7], 0.5);
        for i in 0..300 {
            let c: [f64; 3] = std::array::from_fn(|_| rng.range(-15.0, 15.0));
            let c = if i % 3 == 0 { [-0.3 + 0.5 * (c[0] / 0.5).round(), c[1], c[2]] } else { c };
            let w = 10f64.powf(rng.range(-6.0, 1.0));
            let b: [I; 3] = std::array::from_fn(|k| I::new(c[k], c[k] + w * rng.next()));
            let t = local.tape_over(&b);
            let r = eval_interval(&t, &ctx, b, None);
            for _ in 0..8 {
                let p: [f64; 3] = std::array::from_fn(|k| b[k].lo + (b[k].hi - b[k].lo) * rng.next());
                let (v, whole) = (eval_point(&t, &ctx, p), eval_point(&tape, &ctx, p));
                assert!(v == whole && r.lo <= v && v <= r.hi, "{src} at {p:?} in {b:?}: {v} (whole {whole}) not in {r:?}");
            }
        }
    }
    let row = (0..400).map(|k| format!("(move (sphere 1) {} 0 0)", 3 * k)).collect::<Vec<_>>().join(" ");
    let (_d, tape) = tape_of(&format!("(min {row})"));
    let tape = Arc::new(tape);
    let local = ink::octree::Local::new(&tape, &ctx, [-2.0; 3], 0.5);
    let one = tape_of("(move (sphere 1) 600 0 0)").1.len();
    let t = local.tape_over(&[I::new(600.1, 600.3), I::new(0.1, 0.3), I::new(0.1, 0.2)]);
    assert!(t.len() <= one, "{} (one sphere {one}, all {})", t.len(), tape.len());
    let t = local.tape_over(&[I::new(599.5, 600.2), I::new(0.1, 0.3), I::new(-0.2, 0.2)]);
    assert!(t.len() <= 3 * one + 4, "{} (one sphere {one}, all {})", t.len(), tape.len());
}

#[test]
fn mesh_deviation_bounds_its_samples() {
    let mut d = doc("(body b (shape (sphere 10)))");
    let (tape, ctx) = clipped(&mut d, "b");
    let h = 1.0;
    let m = mesh::mesh(&tape, &ctx, [-10.0; 3], [10.0; 3], h);
    let step = 1e-3;
    let dev = deviation(&m, &tape, &ctx, h, step);
    let dist = |p: &[f64; 3]| ((p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt() - 10.0).abs();
    let at_vertices = m.verts.iter().map(dist).fold(0.0, f64::max);
    let mut rng = Lcg(7);
    let over_mesh = m
        .tris
        .iter()
        .flat_map(|t| {
            let p = t.map(|i| m.verts[i as usize]);
            let (a, b) = (rng.next(), rng.next());
            let (a, b) = if a + b > 1.0 { (1.0 - a, 1.0 - b) } else { (a, b) };
            [std::array::from_fn::<f64, 3, _>(|c| p[0][c] + a * (p[1][c] - p[0][c]) + b * (p[2][c] - p[0][c]))]
        })
        .map(|p| dist(&p))
        .fold(at_vertices, f64::max);
    assert!(dev.max >= at_vertices, "{} below the vertices' {at_vertices}", dev.max);
    assert!(dev.max <= 1.2 * over_mesh + step, "{} well above the mesh's {over_mesh}", dev.max);
}
