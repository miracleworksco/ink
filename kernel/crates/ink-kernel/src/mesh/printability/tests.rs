use super::contour::{Contour, between_segments2};
use super::layers::{Rim, bridged, samples};
use super::*;
use ink_core::v3::{cross, dot};
use std::f64::consts::{PI, TAU};

fn opts() -> PrintCheckOpts {
    PrintCheckOpts::default()
}

fn outward(mut m: Mesh) -> Mesh {
    let v: f64 = m.tris.iter().map(|t| dot(m.verts[t[0] as usize], cross(m.verts[t[1] as usize], m.verts[t[2] as usize]))).sum();
    if v < 0.0 {
        m.tris.iter_mut().for_each(|t| t.swap(1, 2));
    }
    m
}

fn prism(base: &[V3], d: V3) -> Mesh {
    let n = base.len() as u32;
    let mut verts = base.to_vec();
    verts.extend(base.iter().map(|p| [p[0] + d[0], p[1] + d[1], p[2] + d[2]]));
    let mut tris = vec![];
    for i in 1..n - 1 {
        tris.push([0, i + 1, i]);
        tris.push([n, n + i, n + i + 1]);
    }
    for i in 0..n {
        let j = (i + 1) % n;
        tris.push([i, j, n + j]);
        tris.push([i, n + j, n + i]);
    }
    outward(Mesh { verts, tris })
}

fn cuboid(lo: V3, hi: V3) -> Mesh {
    prism(&[[lo[0], lo[1], lo[2]], [hi[0], lo[1], lo[2]], [hi[0], hi[1], lo[2]], [lo[0], hi[1], lo[2]]], [0.0, 0.0, hi[2] - lo[2]])
}

fn disc(r: f64, z0: f64, z1: f64) -> Mesh {
    let base: Vec<V3> = (0..128).map(|i| TAU * i as f64 / 128.0).map(|a| [r * a.cos(), r * a.sin(), z0]).collect();
    prism(&base, [0.0, 0.0, z1 - z0])
}

fn holed(z0: f64, z1: f64, hole: impl Fn(f64) -> f64) -> Mesh {
    let n = 720;
    let mut verts = vec![];
    for i in 0..n {
        let a = TAU * i as f64 / n as f64;
        let (c, s, r) = (a.cos(), a.sin(), hole(a));
        verts.extend([[20.0 * c, 20.0 * s, z0], [20.0 * c, 20.0 * s, z1], [r * c, r * s, z1], [r * c, r * s, z0]]);
    }
    let v = |i: u32, p: u32| (i % n) * 4 + p % 4;
    let mut tris = vec![];
    for i in 0..n {
        for p in 0..4 {
            tris.push([v(i, p), v(i + 1, p), v(i + 1, p + 1)]);
            tris.push([v(i, p), v(i + 1, p + 1), v(i, p + 1)]);
        }
    }
    outward(Mesh { verts, tris })
}

fn rect(w: f64, l: f64) -> impl Fn(f64) -> f64 {
    move |a: f64| (w / a.cos().abs()).min(l / a.sin().abs())
}

fn sphere(c: V3, r: f64) -> Mesh {
    let (nu, nv) = (64u32, 32u32);
    let mut verts = vec![[c[0], c[1], c[2] - r], [c[0], c[1], c[2] + r]];
    for j in 1..nv {
        let t = PI * j as f64 / nv as f64 - PI / 2.0;
        for i in 0..nu {
            let a = TAU * i as f64 / nu as f64;
            verts.push([c[0] + r * t.cos() * a.cos(), c[1] + r * t.cos() * a.sin(), c[2] + r * t.sin()]);
        }
    }
    let v = |j: u32, i: u32| 2 + (j - 1) * nu + i % nu;
    let mut tris = vec![];
    for i in 0..nu {
        tris.push([0, v(1, i + 1), v(1, i)]);
        tris.push([1, v(nv - 1, i), v(nv - 1, i + 1)]);
        for j in 1..nv - 1 {
            tris.push([v(j, i), v(j, i + 1), v(j + 1, i + 1)]);
            tris.push([v(j, i), v(j + 1, i + 1), v(j + 1, i)]);
        }
    }
    outward(Mesh { verts, tris })
}

fn join(ms: impl IntoIterator<Item = Mesh>) -> Mesh {
    let mut out = Mesh::default();
    for m in ms {
        let off = out.verts.len() as u32;
        out.verts.extend(m.verts);
        out.tris.extend(m.tris.iter().map(|t| t.map(|i| i + off)));
    }
    out
}

fn leaning(deg: f64) -> Mesh {
    let top = 10.0 + 10.0 * deg.to_radians().tan();
    prism(&[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [top, 0.0, 10.0], [0.0, 0.0, 10.0]], [0.0, 10.0, 0.0])
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[test]
fn a_cube_and_a_40_degree_lean_print_clean() {
    let r = check(&cuboid([0.0; 3], [20.0; 3]), &opts());
    assert!(!r.has_issues() && r.summary_warnings().is_empty(), "{r:?}");
    assert!(close(r.bed_contact_area, 400.0, 1e-9) && close(r.bed_footprint_area, 400.0, 1e-6), "{r:?}");
    let r = check(&leaning(40.0), &opts());
    assert!(!r.has_issues() && r.overhang_area == 0.0, "{r:?}");
}

#[test]
fn a_60_degree_lean_is_an_overhang() {
    let r = check(&leaning(60.0), &opts());
    let c = &r.overhang_clusters[..];
    assert_eq!(c.len(), 1, "{r:?}");
    let (run, mid) = (10.0 * 60f64.to_radians().tan(), 10.0 + 5.0 * 60f64.to_radians().tan());
    assert!(close(c[0].area, 10.0 * run.hypot(10.0), 1e-9) && close(r.overhang_area, c[0].area, 1e-9), "{r:?}");
    assert!(close(c[0].centroid[0], mid, 1e-9) && close(c[0].centroid[1], 5.0, 1e-9) && close(c[0].centroid[2], 5.0, 1e-9), "{r:?}");
    assert!(close(c[0].steepest_deg, 60.0, 1e-9), "{r:?}");
    assert!(r.floating_islands.is_empty() && r.floating_rings.is_empty() && r.lifted_face.is_none(), "{r:?}");
    assert!(close(r.bed_footprint_area, 10.0 * (10.0 + run), 0.2 * 10.0), "{r:?}");
}

#[test]
fn a_plate_on_a_small_boss_is_lifted() {
    let m = join([disc(2.7, 0.0, 0.6), cuboid([-20.0, -20.0, 0.6], [20.0, 20.0, 3.6])]);
    let r = check(&m, &opts());
    let boss = 0.5 * 128.0 * 2.7f64.powi(2) * (TAU / 128.0).sin();
    assert!(close(r.bed_contact_area, boss, 1e-9) && close(r.bed_footprint_area, 1600.0, 1e-6), "{r:?}");
    let l = r.lifted_face.as_ref().expect("lifted");
    assert!(close(l.area, 1600.0, 1e-9) && close(l.gap, 0.6, 1e-12) && close(l.centroid[0], 0.0, 1e-9), "{l:?}");
    assert!(r.overhang_clusters.len() == 1 && close(r.overhang_clusters[0].area, 1600.0, 1e-9), "{r:?}");
    assert!(r.summary_warnings()[0].starts_with("lifted plate"), "{:?}", r.summary_warnings());
    let r = check(&join([disc(18.0, 0.0, 0.6), cuboid([-20.0, -20.0, 0.6], [20.0, 20.0, 3.6])]), &opts());
    assert!(r.lifted_face.is_none(), "{r:?}");
}

#[test]
fn a_rail_and_a_sphere_in_mid_air_are_islands() {
    let base = cuboid([0.0; 3], [40.0, 20.0, 10.0]);
    let rail = cuboid([45.0, 0.0, 5.0], [50.0, 20.0, 10.0]);
    let ball = sphere([20.0, 40.0, 8.0], 3.0);
    for m in [join([base.clone(), rail.clone(), ball.clone()]), outward_flipped(join([base, rail, ball]))] {
        let r = check(&m, &opts());
        assert_eq!(r.floating_islands.len(), 2, "{r:?}");
        let rail = r.floating_islands.iter().find(|i| i.centroid[0] > 40.0).unwrap();
        let ball = r.floating_islands.iter().find(|i| i.centroid[0] < 40.0).unwrap();
        assert!(close(rail.z, 5.0, 1e-9) && close(rail.area, 100.0, 1e-9) && close(rail.centroid[0], 47.5, 1e-9) && close(rail.centroid[1], 10.0, 1e-9), "{rail:?}");
        assert!(close(ball.z, 5.0, 1e-9) && close(ball.centroid[0], 20.0, 1e-9) && close(ball.centroid[1], 40.0, 1e-9) && ball.area < 2.0, "{ball:?}");
        assert!(r.floating_rings.is_empty() && r.lifted_face.is_none(), "{r:?}");
    }
}

fn outward_flipped(mut m: Mesh) -> Mesh {
    m.tris.iter_mut().for_each(|t| t.swap(0, 1));
    m
}

#[test]
fn a_counterbore_facing_the_bed_is_a_floating_ring() {
    let m = join([holed(0.0, 3.0, |_| 11.3), holed(3.0, 10.0, |_| 3.5)]);
    let r = check(&m, &opts());
    assert_eq!(r.floating_rings.len(), 1, "{r:?}");
    let f = &r.floating_rings[0];
    assert!(close(f.z, 3.0, 1e-9) && close(f.diameter, 7.0, 0.01) && f.center[0].hypot(f.center[1]) < 1e-9 && f.unsupported_pct > 99.0, "{f:?}");
    assert!(r.floating_islands.is_empty(), "{r:?}");
}

#[test]
fn a_counterbore_bridged_in_two_steps_has_no_ring() {
    let m = join([holed(0.0, 3.0, |_| 11.3), holed(3.0, 3.2, rect(3.5, 11.3)), holed(3.2, 3.4, rect(3.5, 3.5)), holed(3.4, 10.0, |_| 3.5)]);
    let r = check(&m, &opts());
    assert!(r.floating_rings.is_empty() && r.floating_islands.is_empty(), "{r:?}");
    assert!(r.overhang_clusters.iter().any(|c| close(c.centroid[2], 3.0, 1e-9)) && r.overhang_clusters.iter().any(|c| close(c.centroid[2], 3.2, 1e-9)), "{r:?}");
}

#[test]
fn a_narrow_slot_is_bridged_only_when_it_reaches_the_wall() {
    let reach = join([holed(0.0, 3.0, |_| 11.3), holed(3.0, 3.2, rect(1.0, 11.3)), disc(20.0, 3.2, 6.0)]);
    let r = check(&reach, &opts());
    assert!(r.floating_rings.is_empty(), "{r:?}");
    let short = join([holed(0.0, 3.0, |_| 11.3), holed(3.0, 3.2, rect(1.0, 8.0)), disc(20.0, 3.2, 6.0)]);
    let r = check(&short, &opts());
    assert!(r.floating_rings.len() == 1 && r.floating_rings[0].unsupported_pct > 99.0, "{r:?}");
}

#[test]
fn a_countersink_facing_the_bed_is_one_ring() {
    let rise = 6.0 / 60f64.to_radians().tan();
    let cone: Vec<Mesh> = (0..17).map(|k| holed(0.2 * k as f64, 0.2 * (k + 1) as f64, move |_| 8.0 - 6.0 * (0.2 * k as f64 / rise).min(1.0))).collect();
    let r = check(&join(cone), &opts());
    assert_eq!(r.floating_rings.len(), 1, "{r:?}");
}

#[test]
fn the_shared_predicate_reads_the_angle_from_vertical() {
    let o = opts();
    assert!(!is_overhang_face([1.0, 0.0, 0.0], 5.0, 0.0, &o));
    assert!(!is_overhang_face([1.0, 0.0, -0.9], 5.0, 0.0, &o));
    assert!(is_overhang_face([1.0, 0.0, -1.1], 5.0, 0.0, &o));
    assert!(is_overhang_face([0.0, 0.0, -3.0], 5.0, 0.0, &o));
    assert!(!is_overhang_face([0.0, 0.0, -1.0], 0.1, 0.0, &o));
    assert!(is_overhang_face([0.0, 0.0, -1.0], 0.2, 0.0, &o));
    assert!(!is_overhang_face([0.0; 3], 5.0, 0.0, &o));
}

#[test]
fn broken_meshes_answer_without_panicking() {
    let tri = Mesh { verts: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 1.0]], tris: vec![[0, 1, 2]] };
    let cases = [
        Mesh::default(),
        Mesh { verts: vec![[0.0; 3]; 3], tris: vec![[0, 1, 2]] },
        Mesh { verts: vec![[0.0; 3], [1.0, 0.0, 0.0], [f64::NAN, 0.0, 0.0]], tris: vec![[0, 1, 2], [0, 1, 7]] },
        Mesh { verts: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], tris: vec![[0, 1, 2]] },
        tri.clone(),
        Mesh { verts: tri.verts.iter().map(|p| [p[0], p[1], p[2] + 9.0]).chain(tri.verts.clone()).collect(), tris: vec![[0, 1, 2], [0, 0, 1]] },
    ];
    for m in cases {
        let r = check(&m, &opts());
        assert!(r.z_min.is_finite() && r.bed_footprint_area.is_finite() && serde_json::to_string(&r).is_ok(), "{r:?}");
    }
    assert!(check(&Mesh::default(), &opts()).summary_warnings().is_empty());
}

#[test]
fn out_of_range_options_are_said_not_read() {
    let cube = cuboid([0.0; 3], [1.0; 3]);
    let bad = [
        PrintCheckOpts { layer_h: 0.0, ..opts() },
        PrintCheckOpts { layer_h: -0.2, ..opts() },
        PrintCheckOpts { layer_h: f64::NAN, ..opts() },
        PrintCheckOpts { layer_h: f64::INFINITY, ..opts() },
        PrintCheckOpts { nozzle_w: 0.0, ..opts() },
        PrintCheckOpts { nozzle_w: f64::NAN, ..opts() },
        PrintCheckOpts { nozzle_w: f64::from_bits(1), ..opts() },
        PrintCheckOpts { layer_h: f64::from_bits(1), ..opts() },
        PrintCheckOpts { max_angle_deg: 0.0, ..opts() },
        PrintCheckOpts { max_angle_deg: 90.0, ..opts() },
        PrintCheckOpts { max_angle_deg: -45.0, ..opts() },
        PrintCheckOpts { max_angle_deg: f64::NAN, ..opts() },
    ];
    for o in bad {
        let r = check(&cube, &o);
        assert!(r.unread.is_some() && r.has_issues() && r.summary_warnings()[0].starts_with("not checked"), "{o:?} {r:?}");
    }
    assert!(check(&cube, &opts()).unread.is_none());
}

#[test]
fn a_part_too_tall_to_slice_says_so() {
    let r = check(&cuboid([0.0; 3], [1.0, 1.0, 1e30]), &opts());
    assert!(r.unread.as_deref().is_some_and(|u| u.contains("islands and rings not read")) && r.has_issues(), "{r:?}");
    assert!(close(r.bed_contact_area, 1.0, 1e-12) && close(r.bed_footprint_area, 1.0, 1e-9), "{r:?}");
    let r = check(&cuboid([0.0; 3], [1.0, 1e30, 1.0]), &opts());
    assert!(r.unread.is_none() && close(r.bed_footprint_area, 1e30, 1e18) && r.floating_islands.is_empty(), "{r:?}");
    let r = check(&cuboid([-1e308; 3], [1e308; 3]), &opts());
    assert!(r.unread.is_some(), "{r:?}");
}

#[test]
fn rows_never_lose_a_centre_on_an_end() {
    for (y0, h) in [(0.0, 0.2), (0.1234, 0.2), (-37.3, 0.12), (1e6 + 0.3, 0.2)] {
        let g = Grid::new(y0, y0 + 300.0, h);
        for j in 0..g.rows as u32 {
            let y = g.y(j);
            for (a, b) in [(y, y), (y, y + 1.0), (y - 1.0, y)] {
                assert!(g.rows(a, b).contains(&j), "y0 {y0} row {j} at {y}: {:?}", g.rows(a, b));
            }
        }
    }
}

#[test]
fn outlines_on_the_scanlines_read_the_same() {
    for i in 0..40 {
        let y = 0.2 * i as f64 + 0.1;
        let diamond = |c: [f64; 2], r: f64, z0: f64, z1: f64| prism(&[[c[0], c[1] - r, z0], [c[0] + r, c[1], z0], [c[0], c[1] + r, z0], [c[0] - r, c[1], z0]], [0.0, 0.0, z1 - z0]);
        let m = join([diamond([0.0, y], 3.0 + 0.1 * i as f64, 0.0, 4.0), diamond([20.0, y + 0.3], 2.1, 2.0, 4.0)]);
        let r = check(&m, &opts());
        assert!(r.floating_islands.len() == 1 && close(r.floating_islands[0].centroid[0], 20.0, 1e-9) && close(r.floating_islands[0].z, 2.0, 1e-9), "{i}: {r:?}");
        assert!(r.floating_rings.is_empty(), "{i}: {r:?}");
    }
}

#[test]
fn a_collar_round_a_grounded_pin_floats() {
    let r = check(&join([disc(1.0, 0.0, 10.0), holed(5.0, 8.0, |_| 5.0)]), &opts());
    assert_eq!(r.floating_islands.len(), 1, "{r:?}");
    let i = &r.floating_islands[0];
    let ring = 0.5 * 720.0 * (TAU / 720.0).sin() * (20.0f64.powi(2) - 5.0f64.powi(2));
    assert!(close(i.z, 5.0, 1e-9) && close(i.area, ring, 1e-6) && i.centroid[0].hypot(i.centroid[1]) < 1e-9, "{i:?}");
    assert!(r.floating_rings.is_empty(), "{r:?}");
    let r = check(&join([disc(5.1, 0.0, 10.0), holed(5.0, 8.0, |_| 5.0)]), &opts());
    assert!(r.floating_islands.is_empty(), "{r:?}");
}

#[test]
fn support_is_a_true_distance_of_half_a_bead() {
    let base = cuboid([0.0; 3], [10.0, 10.0, 5.0]);
    for (lo, floats) in [
        ([10.185, 10.185], true), // 0.262 mm apart
        ([10.13, 10.13], false),  // 0.184 mm
        ([10.25, 0.0], true),     // 0.25 mm
        ([10.15, 0.0], false),    // 0.15 mm
    ] {
        let block = cuboid([lo[0], lo[1], 5.0], [20.0, 20.0, 10.0]);
        let r = check(&join([base.clone(), block]), &opts());
        assert_eq!(r.floating_islands.len(), floats as usize, "{lo:?}: {r:?}");
    }
}

fn tilted_floor(n: usize) -> Mesh {
    let mut m = Mesh::default();
    for i in 0..=n {
        let x = 10.0 * i as f64 / n as f64;
        m.verts.extend([[x, 0.0, 0.05 * x], [x, 10.0, 0.05 * x]]);
    }
    for i in 0..n as u32 {
        let (a, b, c, d) = (2 * i, 2 * i + 2, 2 * i + 3, 2 * i + 1);
        m.tris.extend([[a, c, b], [a, d, c]]);
    }
    m
}

#[test]
fn bed_contact_is_the_first_half_layer_clipped_exactly() {
    let want = 2.0 * 10.0 * 1.0025f64.sqrt();
    for n in [1, 3, 7, 50] {
        let r = check(&tilted_floor(n), &opts());
        assert!(close(r.bed_contact_area, want, 1e-9), "{n}: {r:?}");
    }
    let r = check(&join([disc(1.0, 0.0, 0.2), cuboid([-20.0, -20.0, 0.2], [20.0, 20.0, 3.2])]), &opts());
    let boss = 0.5 * 128.0 * (TAU / 128.0).sin();
    assert!(close(r.bed_contact_area, boss, 1e-9), "{r:?}");
    assert!(r.lifted_face.as_ref().is_some_and(|l| close(l.gap, 0.2, 1e-12) && close(l.area, 1600.0, 1e-9)), "{r:?}");
}

#[test]
fn an_edge_shared_by_four_faces_has_no_material_count() {
    let m = join([cuboid([0.0; 3], [1.0; 3]), cuboid([1.0, 1.0, 0.0], [2.0, 2.0, 1.0])]);
    let r = check(&m, &opts());
    assert!(r.shells.is_none() && r.has_issues(), "{r:?}");
}

#[test]
fn only_closed_shells_are_turned_outward() {
    let s = 10.0;
    let canopy = Mesh { verts: vec![[-s, -s, 10.0], [s, -s, 10.0], [s, s, 10.0], [-s, s, 10.0]], tris: vec![[0, 2, 1], [0, 3, 2]] };
    let r = check(&join([cuboid([0.0; 3], [1.0; 3]), canopy]), &opts());
    assert!(close(r.overhang_area, 400.0, 1e-9) && r.overhang_clusters.len() == 1 && close(r.bed_contact_area, 1.0, 1e-12), "{r:?}");
    let far = outward_flipped(cuboid([1e8; 3], [1e8 + 1.0; 3]));
    let r = check(&far, &opts());
    assert!(close(r.bed_contact_area, 1.0, 1e-6) && r.overhang_area == 0.0 && !r.has_issues(), "{r:?}");
    let sliver = Mesh { verts: vec![[0.0, 0.0, -5.0], [1.0, 0.0, -5.0], [2.0, 0.0, -5.0]], tris: vec![[0, 1, 2]] };
    let r = check(&join([cuboid([0.0; 3], [1.0; 3]), sliver]), &opts());
    assert!(r.z_min == 0.0 && close(r.bed_contact_area, 1.0, 1e-12) && !r.has_issues(), "{r:?}");
}

#[test]
fn a_cavity_inside_a_solid_keeps_its_side() {
    let hollow = join([cuboid([0.0; 3], [10.0; 3]), outward_flipped(cuboid([2.0, 2.0, 0.5], [8.0, 8.0, 8.0]))]);
    for m in [hollow.clone(), outward_flipped(hollow)] {
        let r = check(&m, &opts());
        assert!(matches!(r.shells, Some(PrintShells { outward: 1, inward: 1, example: None })));
        assert!(close(r.bed_contact_area, 100.0, 1e-9) && close(r.overhang_area, 36.0, 1e-9), "{r:?}");
        assert!(r.overhang_clusters.len() == 1 && close(r.overhang_clusters[0].centroid[2], 8.0, 1e-9), "{r:?}");
        assert!(r.floating_islands.is_empty() && r.floating_rings.is_empty(), "{r:?}");
    }
}

#[test]
fn a_sliver_at_a_corner_leaves_a_cube_closed() {
    let mut m = outward_flipped(cuboid([0.0; 3], [1.0; 3]));
    m.verts.extend([[2.0, 0.0, 0.0], [2.0, 1.0, 0.0]]);
    m.tris.push([0, 8, 9]);
    let r = check(&m, &opts());
    assert!(close(r.bed_contact_area, 1.0, 1e-12) && r.overhang_clusters.is_empty(), "{r:?}");
}

fn turned(lo: V3, hi: V3, deg: f64, off: [f64; 2]) -> Mesh {
    let (s, c) = deg.to_radians().sin_cos();
    let mut m = cuboid(lo, hi);
    m.verts.iter_mut().for_each(|p| *p = [off[0] + c * p[0] - s * p[1], off[1] + s * p[0] + c * p[1], p[2]]);
    m
}

fn place(o: usize) -> [f64; 2] {
    [o as f64 * 0.37 - 7.0, o as f64 * 1.3 + 2.1]
}

#[test]
fn a_block_in_line_with_another_but_apart_floats() {
    let post = cuboid([0.0, 5000.0, 0.0], [1.0, 5001.0, 10.0]);
    for (deg, gap, off, dy) in [(2.0, 18.0, place(0), -10.0), (7.0, 18.0, place(17), -10.0), (8.0, 9.0, place(1), 10.0)] {
        let m = join([turned([0.0; 3], [10.0, 10.0, 5.0], deg, off), turned([10.0 + gap, dy, 5.0], [20.0 + gap, 10.0 + dy, 10.0], deg, off), post.clone()]);
        let r = check(&m, &opts());
        assert_eq!(r.floating_islands.len(), 1, "{deg}° {gap} mm at {off:?}: {r:?}");
    }
}

#[test]
fn segments_apart_on_one_line_are_apart() {
    for deg in [15.0f64, 30.0] {
        let (s, c) = deg.to_radians().sin_cos();
        for off in (0..60).map(place) {
            let at = |t: f64| [off[0] + c * t, off[1] + s * t];
            for g in [9.0, 12.5, 18.0] {
                let (a, b, p, q) = (at(0.0), at(10.0), at(10.0 + g), at(20.0 + g));
                for (a, b, p, q) in [(a, b, p, q), (b, a, q, p), (b, a, p, q), (a, b, q, p)] {
                    assert!(close(between_segments2(a, b, p, q), g * g, 1e-9) && close(between_segments2(p, q, a, b), g * g, 1e-9), "{deg}° {g} mm at {off:?}");
                }
            }
        }
    }
    assert_eq!(between_segments2([0.0, 0.0], [2.0, 2.0], [0.0, 2.0], [2.0, 0.0]), 0.0);
}

#[test]
fn a_footprint_too_fine_to_file_is_read_coarser() {
    let s = weld(&join((0..100).map(|i| cuboid([2.0 * i as f64, 0.0, 0.0], [2.0 * i as f64 + 1.0, 1000.0, 1.0]))));
    let g = Grid::new(0.0, 1000.0, 0.2);
    assert!(close(footprint(&s, g, usize::MAX).unwrap(), 1e5, 1e-6));
    assert!(close(footprint(&s, Grid::new(0.0, 1000.0, 0.2), 100_000).unwrap(), 1e5, 1e-6));
    assert!(footprint(&s, Grid::new(0.0, 1000.0, 0.2), 1000).is_none());
}

fn rim(pts: &[([f64; 2], bool)]) -> (Rim, Vec<bool>) {
    let free = pts.iter().map(|p| p.1).collect();
    let pts: Vec<_> = pts.iter().map(|p| p.0).collect();
    let c = Contour::new(pts.clone());
    let mut along = vec![0.0];
    for (p, q) in c.edges() {
        along.push(along.last().unwrap() + (q[0] - p[0]).hypot(q[1] - p[1]));
    }
    let len = along.pop().unwrap();
    (Rim { pts, along, len }, free)
}

#[test]
fn a_bridge_is_read_along_its_path_not_its_chord() {
    let o = opts();
    let mut hairpin = vec![([0.0, 0.0], false)];
    hairpin.extend((1..=15).chain((11..15).rev()).map(|x| ([x as f64, 0.0], true)));
    hairpin.extend([([10.0, 0.0], false), ([10.0, -1.0], false), ([-5.0, -1.0], false), ([-5.0, 0.0], false)]);
    let (r, free) = rim(&hairpin);
    assert!(!bridged(&r, &free, &o));
    let lobe = [
        ([0.0, 0.0], false),
        ([0.1, 0.0], true),
        ([0.1, 5.0], true),
        ([0.2, 5.0], true),
        ([0.2, 0.0], true),
        ([0.3, 0.0], false),
        ([2.0, 0.0], true),
        ([4.0, 0.0], true),
        ([6.0, 0.0], true),
        ([8.0, 0.0], false),
        ([8.0, -1.0], false),
        ([0.0, -1.0], false),
    ];
    let (r, free) = rim(&lobe);
    assert!(!bridged(&r, &free, &o));
    let (r, free) = rim(&lobe[5..]);
    assert!(bridged(&r, &free, &o));
    let pts = vec![[0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [3.0, 0.0], [4.0, 0.0], [5.0, 0.0], [5.0, -1.0], [0.0, -1.0]];
    let free = vec![false, true, true, true, true, false, false, false];
    let zigzag = Rim { pts: pts.clone(), along: vec![0.0, 1.0, 5.0, 6.0, 7.0, 8.0, 9.0, 14.0], len: 15.0 };
    assert!(!bridged(&zigzag, &free, &o));
    let straight = Rim { pts, along: vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 11.0], len: 12.0 };
    assert!(bridged(&straight, &free, &o));
}

#[test]
fn bridges_are_parallel_to_the_first_not_each_to_the_last() {
    let bridges = |turns: &[f64]| {
        let (mut pts, mut p) = (vec![([0.0, 0.0], false)], [0.0, 0.0]);
        for &deg in turns {
            let (s, c) = f64::to_radians(deg).sin_cos();
            for k in 1..=5 {
                pts.push(([p[0] + c * k as f64, p[1] + s * k as f64], k < 5));
            }
            p = pts.last().unwrap().0;
        }
        pts.push(([p[0], -3.0], false));
        pts.push(([0.0, -3.0], false));
        rim(&pts)
    };
    let o = opts();
    let (r, free) = bridges(&[0.0, 5.0, -5.0]);
    assert!(bridged(&r, &free, &o));
    let (r, free) = bridges(&[0.0, 5.0, 10.0]);
    assert!(!bridged(&r, &free, &o));
}

#[test]
fn a_rib_under_a_bridge_splits_it_into_bridges() {
    let c = Contour::new(vec![[-10.0, -1.0], [10.0, -1.0], [10.0, 1.0], [-10.0, 1.0]]);
    let pts = samples(&c, 0.1);
    let free: Vec<bool> = pts.pts.iter().map(|p| p[0].abs() < 9.95 && p[0].abs() > 0.5).collect();
    assert!(bridged(&pts, &free, &opts()));
}

#[test]
fn outlines_far_from_the_origin_measure_true() {
    let c = Contour::new(vec![[1e8, 1e8], [1e8 + 1.0, 1e8], [1e8 + 1.0, 1e8 + 1.0], [1e8, 1e8 + 1.0]]);
    assert!(c.area == 1.0 && c.centroid == [1e8 + 0.5; 2], "{} {:?}", c.area, c.centroid);
}

#[test]
fn inside_is_inside_not_within_the_box() {
    let l = Contour::new(vec![[0.0, 0.0], [10.0, 0.0], [10.0, 2.0], [2.0, 2.0], [2.0, 10.0], [0.0, 10.0]]);
    let sq = |x: f64, y: f64| Contour::new(vec![[x, y], [x, y + 1.0], [x + 1.0, y + 1.0], [x + 1.0, y]]);
    assert!(!sq(5.0, 5.0).inside(&l) && sq(0.5, 5.0).inside(&l) && sq(5.0, 0.5).inside(&l));
}
