//! A painted mesh is closed where its paint steps: one vertex on the step, each triangle's corner there reading
//! its own side's paint (`Viewed::paint`), in the mesh, a 3MF, a GLB and a render.

mod common;
use common::three_mf;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_point};
use ink_core::graph::{Graph, NodeId, Var};
use ink_core::tape::Tape;
use ink_core::v3::{norm, normal, sub};
use ink_io::seen::{How, Viewed, make};
use ink_io::{export, gltf, render};
use ink_kernel::mesh::{Limit, Mesh, analyze};
use std::collections::HashMap;
use std::sync::Arc;

/// A visible change in a paint value (seen::PAINT_STEP).
const STEP: f64 = 1.0 / 64.0;
const RED: [f32; 3] = [1.0, 0.0, 0.0];
const BLUE: [f32; 3] = [0.0, 0.0, 1.0];

struct Painted {
    tape: Arc<Tape>,
    paint: Vec<Arc<Tape>>,
    lo: V3,
    hi: V3,
    res: f64,
}

fn axes(g: &mut Graph) -> [NodeId; 3] {
    [Var::X, Var::Y, Var::Z].map(|v| g.var(v))
}

fn abs(g: &mut Graph, v: NodeId) -> NodeId {
    let n = g.neg(v);
    g.max(v, n)
}

/// max(|x|, |y|, |z|) - 1.
fn cube(g: &mut Graph) -> NodeId {
    let [ax, ay, az] = axes(g).map(|v| abs(g, v));
    let (m, one) = (g.max(ax, ay), g.constant(1.0));
    let m = g.max(m, az);
    g.sub(m, one)
}

/// 1 where `d` is positive, 0 where it is not.
fn step(g: &mut Graph, d: NodeId) -> NodeId {
    let (k, zero, one) = (g.constant(1e12), g.constant(0.0), g.constant(1.0));
    let s = g.mul(d, k);
    let s = g.max(s, zero);
    g.min(s, one)
}

fn painted(g: &Graph, shape: NodeId, paint: &[NodeId], lo: V3, hi: V3, res: f64) -> Painted {
    Painted { tape: Arc::new(Tape::new(g, shape)), paint: paint.iter().map(|&p| Arc::new(Tape::new(g, p))).collect(), lo, hi, res }
}

/// A unit cube with a round label of radius 0.5 on its faces at x = -1 and 1.
fn label() -> Painted {
    let mut g = Graph::new();
    let [_, y, z] = axes(&mut g);
    let shape = cube(&mut g);
    let (yy, zz, quarter) = (g.mul(y, y), g.mul(z, z), g.constant(0.25));
    let r2 = g.add(yy, zz);
    let d = g.sub(quarter, r2);
    let s = step(&mut g, d);
    painted(&g, shape, &[s], [-1.2; 3], [1.2; 3], 0.1)
}

/// A unit cube painted where x > `at`: at 0.1 the paint steps on a plane of sampled vertices.
fn half(at: f64) -> Painted {
    let mut g = Graph::new();
    let [x, _, _] = axes(&mut g);
    let shape = cube(&mut g);
    let at = g.constant(at);
    let d = g.sub(x, at);
    let s = step(&mut g, d);
    painted(&g, shape, &[s], [-1.2; 3], [1.2; 3], 0.2)
}

/// A block standing out of a unit cube's face at x = 1, painted by its own field: the paint steps in the crease
/// where they meet.
fn block() -> Painted {
    let mut g = Graph::new();
    let [x, y, z] = axes(&mut g);
    let cube = cube(&mut g);
    let (one, half) = (g.constant(1.0), g.constant(0.5));
    let bx = g.sub(x, one);
    let [bx, by, bz] = [bx, y, z].map(|v| abs(&mut g, v));
    let m = g.max(bx, by);
    let m = g.max(m, bz);
    let block = g.sub(m, half);
    let shape = g.min(cube, block);
    let inside = g.neg(block);
    let s = step(&mut g, inside);
    painted(&g, shape, &[s], [-1.2; 3], [1.7, 1.2, 1.2], 0.1)
}

/// A unit cube with two paints stepping across each other, so four meet on its faces at z = -1 and 1.
fn quarters() -> Painted {
    let mut g = Graph::new();
    let [x, y, _] = axes(&mut g);
    let shape = cube(&mut g);
    let (a, b) = (g.constant(0.03), g.constant(0.07));
    let (dx, dy) = (g.sub(x, a), g.sub(y, b));
    let paint = [step(&mut g, dx), step(&mut g, dy)];
    painted(&g, shape, &paint, [-1.2; 3], [1.2; 3], 0.2)
}

/// A unit cube whose paint steps at y = 0.07 by as much as x + 0.5 (0 to 1): the step dies away along x.
fn fading() -> Painted {
    let mut g = Graph::new();
    let [x, y, _] = axes(&mut g);
    let shape = cube(&mut g);
    let (b, half, zero, one) = (g.constant(0.07), g.constant(0.5), g.constant(0.0), g.constant(1.0));
    let dy = g.sub(y, b);
    let across = step(&mut g, dy);
    let along = g.add(x, half);
    let along = g.max(along, zero);
    let along = g.min(along, one);
    let s = g.mul(across, along);
    painted(&g, shape, &[s], [-1.2; 3], [1.2; 3], 0.2)
}

fn mesh(p: &Painted, tol_per_res: f64, export: bool) -> Viewed {
    let how = How { res: p.res, limit: Limit::GRID, tol: None, tol_per_res, bend: None, export };
    make(&p.tape, &p.paint, &Ctx::new(0.0, vec![]), p.lo, p.hi, how)
}

fn paint_at(p: &Painted, q: V3) -> Vec<f64> {
    p.paint.iter().map(|t| eval_point(t, &Ctx::new(0.0, vec![]), q).clamp(0.0, 1.0)).collect()
}

fn centre(v: &Viewed, f: usize) -> V3 {
    let c = v.tris[f].map(|i| v.verts[i as usize]);
    std::array::from_fn(|k| (c[0][k] + c[1][k] + c[2][k]) / 3.0)
}

/// A triangle's paint: just beneath its centre, as a surface has the paint of the material under it.
fn paint_of(p: &Painted, v: &Viewed, f: usize) -> Vec<f64> {
    let n = normal(v.tris[f].map(|i| v.verts[i as usize]));
    let c = centre(v, f);
    paint_at(p, std::array::from_fn(|k| c[k] - 1e-3 * v.res * n[k] / norm(n)))
}

fn apart(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).fold(0.0, |d, (x, y)| d.max((x - y).abs()))
}

/// Closed, in one shell, every corner reading its paint beside its vertex and inside the body.
fn closed(what: &str, p: &Painted, v: &Viewed) {
    let an = analyze(&v.mesh());
    assert!(an.boundary_edges == 0 && an.nonmanifold_edges == 0, "{what}: {} open edges, {} shared by more than two triangles", an.boundary_edges, an.nonmanifold_edges);
    assert_eq!(an.shells.len(), 1, "{what}: shells");
    assert!(v.paint.is_empty() || v.paint.len() == v.tris.len(), "{what}: a paint for each triangle");
    let ctx = Ctx::new(0.0, vec![]);
    for (f, t) in v.tris.iter().enumerate() {
        for (&i, &at) in t.iter().zip(&v.paint_of(f)) {
            let (q, at) = (v.verts[i as usize], v.paint_at[at as usize]);
            assert!(norm(sub(q, at)) < 0.05 * v.res, "{what}: the corner at {q:?} reads its paint at {at:?}");
            assert!(eval_point(&p.tape, &ctx, at) < 0.0, "{what}: the corner at {q:?} reads its paint outside, at {at:?}");
        }
    }
}

/// Each triangle's paint, every corner of it reading that, unless `but` excuses its centre.
/// With the edges where the paint steps, each between one triangle of each paint on the same two vertices.
fn one_paint_a_triangle(what: &str, p: &Painted, v: &Viewed, but: impl Fn(V3) -> bool) -> (Vec<Vec<f64>>, usize) {
    let paints: Vec<Vec<f64>> = (0..v.tris.len()).map(|f| paint_of(p, v, f)).collect();
    for f in (0..v.tris.len()).filter(|&f| !but(centre(v, f))) {
        for (&i, &at) in v.tris[f].iter().zip(&v.paint_of(f)) {
            let read = paint_at(p, v.paint_at[at as usize]);
            assert!(apart(&read, &paints[f]) <= STEP, "{what}: the corner at {:?} of a triangle painted {:?} reads {read:?}", v.verts[i as usize], paints[f]);
        }
    }
    let mut edges: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (f, t) in v.tris.iter().enumerate() {
        for e in 0..3 {
            edges.entry((t[e].min(t[(e + 1) % 3]), t[e].max(t[(e + 1) % 3]))).or_default().push(f);
        }
    }
    let seams = edges.values().filter(|on| on.len() == 2 && apart(&paints[on[0]], &paints[on[1]]) > 0.5).count();
    (paints, seams)
}

/// Red where the first paint is 1, blue where 0.
fn colours(p: &Painted, v: &Viewed) -> Vec<[f32; 3]> {
    v.paint_at.iter().map(|&q| if paint_at(p, q)[0] > 0.5 { RED } else { BLUE }).collect()
}

fn colour_of(paint: &[f64]) -> [f32; 3] {
    if paint[0] > 0.5 { RED } else { BLUE }
}

/// Count edges used by fewer or more than two triangles, keyed by vertex index or serialized position.
fn open_edges<K: std::hash::Hash + Eq + Ord + Copy>(tris: impl IntoIterator<Item = [K; 3]>) -> usize {
    let mut edges: HashMap<(K, K), usize> = HashMap::new();
    for t in tris {
        for e in 0..3 {
            *edges.entry((t[e].min(t[(e + 1) % 3]), t[e].max(t[(e + 1) % 3]))).or_default() += 1;
        }
    }
    edges.values().filter(|&&n| n != 2).count()
}

fn write_3mf(p: &Painted, v: &Viewed) -> Vec<u8> {
    let (m, colors) = (v.mesh(), colours(p, v));
    let object = export::Object { name: "part", mesh: &m, colors: &colors, paint: &v.paint };
    export::three_mf_instanced(&[object], &[export::Placed { object: 0, name: "part", transform: None }], "")
}

fn write_glb(p: &Painted, v: &Viewed) -> Vec<u8> {
    let (m, colors) = (v.mesh(), colours(p, v));
    let looks = vec![[0.0, 0.4, 0.0]; colors.len()];
    let scene = gltf::GlbScene {
        meshes: vec![gltf::GlbMesh { name: "part", mesh: &m, colors: &colors, normals: &v.normals, looks: &looks, paint: &v.paint }],
        nodes: vec![gltf::GlbNode { name: "part", shape: gltf::Shape::Mesh(0), place: None, motion: None, extras: String::new() }],
        times: Vec::new(),
        flip_times: Vec::new(),
        extras: String::new(),
    };
    gltf::glb(&scene)
}

/// A GLB's first mesh: each triangle's corner positions (as written, their f32 bits) and colours.
fn glb(bytes: &[u8]) -> Vec<[([u32; 3], [f32; 3]); 3]> {
    let u = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    assert_eq!(&bytes[..4], b"glTF");
    let json: serde_json::Value = serde_json::from_slice(&bytes[20..20 + u(12)]).unwrap();
    let bin = &bytes[20 + u(12) + 8..];
    let n = |v: &serde_json::Value| v.as_u64().unwrap_or_else(|| panic!("a number, not {v}")) as usize;
    let data = |accessor: &serde_json::Value| {
        let a = &json["accessors"][n(accessor)];
        let view = &json["bufferViews"][n(&a["bufferView"])];
        (&bin[n(&view["byteOffset"])..][..n(&view["byteLength"])], n(&a["count"]))
    };
    let floats = |accessor: &serde_json::Value| -> Vec<[f32; 3]> {
        let (b, count) = data(accessor);
        (0..count).map(|i| std::array::from_fn(|k| f32::from_le_bytes(b[12 * i + 4 * k..][..4].try_into().unwrap()))).collect()
    };
    let mut out = Vec::new();
    for prim in json["meshes"][0]["primitives"].as_array().unwrap() {
        let pos = floats(&prim["attributes"]["POSITION"]);
        let base = &json["materials"][n(&prim["material"])]["pbrMetallicRoughness"]["baseColorFactor"];
        let base: [f32; 3] = std::array::from_fn(|k| base[k].as_f64().unwrap() as f32);
        let colors = match &prim["attributes"]["COLOR_0"] {
            serde_json::Value::Null => vec![base; pos.len()],
            c => floats(c).into_iter().map(|c| std::array::from_fn(|k| c[k] * base[k])).collect(),
        };
        let (ix, count) = data(&prim["indices"]);
        let ix: Vec<usize> = (0..count).map(|i| u32::from_le_bytes(ix[4 * i..][..4].try_into().unwrap()) as usize).collect();
        out.extend(ix.chunks(3).map(|t| [0, 1, 2].map(|k| (pos[t[k]].map(f32::to_bits), colors[t[k]]))));
    }
    out
}

fn hex(c: [f32; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", (c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8)
}

#[test]
fn a_painted_mesh_is_closed_with_each_sides_paint_at_every_seam() {
    for (what, p, tol_per_res, export) in [
        ("a label, to view", label(), 0.25, false),
        ("a label, to export", label(), 1.0 / 30.0, true),
        ("a label, as sampled", label(), 0.0, false),
        ("a half off the grid", half(0.03), 0.25, false),
        ("a half on the grid", half(0.1), 0.25, false),
        ("a half on the grid, to export", half(0.1), 1.0 / 30.0, true),
        ("a half on the grid, as sampled", half(0.1), 0.0, false),
        ("a block", block(), 0.25, false),
        ("a block, to export", block(), 1.0 / 30.0, true),
    ] {
        let v = mesh(&p, tol_per_res, export);
        closed(what, &p, &v);
        let (_, seams) = one_paint_a_triangle(what, &p, &v, |_| false);
        assert!(seams >= 4 && !v.paint.is_empty() && v.paint_at.len() >= v.verts.len() + 4, "{what}: {seams} edges between two paints, {} places paint is read", v.paint_at.len());
    }
}

#[test]
fn a_paint_stepping_at_sampled_vertices_leaves_no_sliver() {
    // The paint steps within 2^-20 of an edge from each vertex at x = 0.1; the mesh has those vertices, not cut
    // ones beside them, each read on both sides.
    let p = half(0.1);
    let v = mesh(&p, 0.0, false);
    closed("a half on the grid", &p, &v);
    let plain = make(&p.tape, &[], &Ctx::new(0.0, vec![]), p.lo, p.hi, How { res: p.res, limit: Limit::GRID, tol: None, tol_per_res: 0.0, bend: None, export: false });
    assert_eq!((v.verts.len(), v.tris.len()), (plain.verts.len(), plain.tris.len()), "vertices and triangles, painted and not");
    let shortest =
        v.tris.iter().flat_map(|t| (0..3).map(move |e| (t[e], t[(e + 1) % 3]))).map(|(a, b)| norm(sub(v.verts[a as usize], v.verts[b as usize]))).fold(f64::INFINITY, f64::min);
    assert!(shortest > 0.1 * v.res, "an edge {shortest} long");
}

#[test]
fn seams_that_cross_or_die_away_stay_closed() {
    let p = quarters();
    for (what, tol_per_res, export) in [("quarters, to view", 0.25, false), ("quarters, to export", 1.0 / 30.0, true), ("quarters, as sampled", 0.0, false)] {
        let v = mesh(&p, tol_per_res, export);
        closed(what, &p, &v);
        // A triangle where three or four paints meet stays whole.
        let (_, seams) = one_paint_a_triangle(what, &p, &v, |c| (c[0] - 0.03).abs() < p.res && (c[1] - 0.07).abs() < p.res);
        assert!(seams >= 8, "{what}: {seams} edges between two paints");
    }
    let p = fading();
    for (what, tol_per_res, export) in [("a fading step, to view", 0.25, false), ("a fading step, to export", 1.0 / 30.0, true), ("a fading step, as sampled", 0.0, false)] {
        let v = mesh(&p, tol_per_res, export);
        closed(what, &p, &v);
        // Where the step is whole it is cut: each side's triangles read their own paint.
        let (_, seams) = one_paint_a_triangle(what, &p, &v, |c| c[0] < 0.75);
        assert!(seams > 0, "{what}: {seams} edges between two paints");
    }
}

#[test]
fn a_3mf_shares_its_vertices_across_a_seam_and_colours_each_corner() {
    for (what, p) in [("a label", label()), ("a half on the grid", half(0.1)), ("a block", block())] {
        let v = mesh(&p, 1.0 / 30.0, true);
        let (paints, seams) = one_paint_a_triangle(what, &p, &v, |_| false);
        let (verts, tris, corner_colours) = three_mf(&write_3mf(&p, &v));
        assert_eq!((verts.len(), tris.len()), (v.verts.len(), v.tris.len()), "{what}: the mesh's vertices and triangles");
        assert_eq!(tris, v.tris, "{what}: the mesh's triangles");
        assert_eq!(open_edges(tris), 0, "{what}: open edges in the 3MF");
        let mut both = [0, 0];
        for (f, c) in corner_colours.iter().enumerate() {
            let want = hex(colour_of(&paints[f]));
            assert!(c.iter().all(|c| *c == want), "{what}: a triangle painted {want} at {:?} has corners {c:?}", centre(&v, f));
            both[(paints[f][0] > 0.5) as usize] += 1;
        }
        assert!(seams >= 4 && both[0] > 8 && both[1] > 8, "{what}: {seams} edges between two paints, {both:?} triangles of each");
    }
}

#[test]
fn a_glb_is_closed_where_equal_positions_are_joined_and_colours_each_corner() {
    for (what, p) in [("a label", label()), ("a half on the grid", half(0.1)), ("a block", block())] {
        let v = mesh(&p, 0.25, false);
        let (paints, seams) = one_paint_a_triangle(what, &p, &v, |_| false);
        let tris = glb(&write_glb(&p, &v));
        assert_eq!(tris.len(), v.tris.len(), "{what}: the mesh's triangles");
        assert_eq!(open_edges(tris.iter().map(|t| t.map(|c| c.0))), 0, "{what}: open edges in the GLB, equal positions joined");
        // The writer keeps the mesh's triangles in order within each material; match them by their corners.
        let mut by_corners: HashMap<[[u32; 3]; 3], [f32; 3]> = HashMap::new();
        for (f, t) in v.tris.iter().enumerate() {
            by_corners.insert(t.map(|i| v.verts[i as usize].map(|x| (x as f32).to_bits())), colour_of(&paints[f]));
        }
        for t in &tris {
            let want = by_corners[&t.map(|c| c.0)];
            assert!(t.iter().all(|c| c.1 == want), "{what}: a triangle painted {want:?} has corners {:?}", t.map(|c| c.1));
        }
        assert!(seams >= 4, "{what}: {seams} edges between two paints");
    }
}

#[test]
fn a_render_paints_each_side_of_a_seam_as_separate_triangles_would() {
    let p = label();
    let v = mesh(&p, 0.25, false);
    let (m, colors) = (v.mesh(), colours(&p, &v));
    let cameras = [render::Camera::named("iso").unwrap(), render::Camera::looking_from([1.0, 0.0, 0.0]).unwrap()];
    let shared = render::render(&[render::Object { normals: &v.normals, paint: &v.paint, ..render::Object::plain(&m, &colors) }], &cameras, 256, None, &[]);
    // Each triangle with three vertices of its own, each with its corner's colour.
    let soup = Mesh { verts: v.tris.iter().flatten().map(|&i| v.verts[i as usize]).collect(), tris: (0..v.tris.len() as u32).map(|f| [3 * f, 3 * f + 1, 3 * f + 2]).collect() };
    let soup_colors: Vec<[f32; 3]> = (0..v.tris.len()).flat_map(|f| v.paint_of(f)).map(|i| colors[i as usize]).collect();
    let apart = render::render(&[render::Object { normals: &v.normals, ..render::Object::plain(&soup, &soup_colors) }], &cameras, 256, None, &[]);
    assert!(shared.0 == apart.0, "the two renders differ");
    let (mut red, mut blue, mut mixed) = (0, 0, 0);
    for px in shared.0.chunks(3) {
        let (r, g, b) = (px[0] as i32, px[1] as i32, px[2] as i32);
        match (r - b, g) {
            (d, g) if d > 60 && g < r / 2 => red += 1,
            (d, g) if d < -60 && g < b / 2 => blue += 1,
            (_, g) if g < 40 && r > 60 && b > 60 => mixed += 1,
            _ => {}
        }
    }
    assert!(red > 2000 && blue > 2000, "{red} red and {blue} blue pixels");
    assert!(mixed * 20 < red, "{mixed} pixels between red and blue, {red} red: the label's edge is a line");
}

#[test]
fn a_paint_step_within_export_rounding_of_a_vertex_exports_without_degenerate_or_nonmanifold_faces() {
    let mut g = Graph::new();
    let [x, y, z] = axes(&mut g);
    let c100 = g.constant(100.0);
    let [dx, dy, dz] = [x, y, z].map(|v| {
        let s = g.sub(v, c100);
        abs(&mut g, s)
    });
    let m = g.max(dx, dy);
    let m = g.max(m, dz);
    let one = g.constant(1.0);
    let shape = g.sub(m, one);
    let at = g.constant(100.000002);
    let d = g.sub(x, at);
    let s = step(&mut g, d);
    let p = painted(&g, shape, &[s], [98.8; 3], [101.2; 3], 0.2);

    let v = mesh(&p, 0.25, false);
    closed("near-grid glb", &p, &v);
    let positions = glb(&write_glb(&p, &v)).into_iter().map(|t| {
        let q = t.map(|c| c.0);
        assert!(q[0] != q[1] && q[1] != q[2] && q[2] != q[0], "GLB has a degenerate triangle in f32 positions");
        q
    });
    assert_eq!(open_edges(positions), 0, "GLB welded by f32 position is non-manifold or open");

    let check_3mf = |what: &str, p: &Painted| {
        let v = mesh(p, 1.0 / 30.0, true);
        closed(what, p, &v);
        let (verts, tris, _) = three_mf(&write_3mf(p, &v));
        let positions = tris.iter().map(|t| {
            let q = t.map(|i| verts[i as usize].map(f64::to_bits));
            assert!(q[0] != q[1] && q[1] != q[2] && q[2] != q[0], "{what}: degenerate triangle in serialized positions");
            q
        });
        assert_eq!(open_edges(positions), 0, "{what}: non-manifold or open after welding by serialized position");
    };
    check_3mf("near-grid 3mf", &p);

    // 3MF-only rounding case: vertex at x = 1.000006 and paint step at x = 1.000014 have distinct f32 values
    // and differ by 8e-6 (> 5e-6), yet both format as "1.00001" under {:.5}.
    let mut g3 = Graph::new();
    let [x, y, z] = axes(&mut g3);
    let cx = g3.constant(1.000006);
    let sx = g3.sub(x, cx);
    let [dx, dy, dz] = [abs(&mut g3, sx), abs(&mut g3, y), abs(&mut g3, z)];
    let m3 = g3.max(dx, dy);
    let m3 = g3.max(m3, dz);
    let one3 = g3.constant(1.0);
    let shape3 = g3.sub(m3, one3);
    let at3 = g3.constant(1.000014);
    let d3 = g3.sub(x, at3);
    let s3 = step(&mut g3, d3);
    // Grid res 0.2 centered at x = 1.000006: lo.x = -0.199994 places a grid plane directly at x = 1.000006.
    let p3 = painted(&g3, shape3, &[s3], [-0.199994, -1.2, -1.2], [2.200006, 1.2, 1.2], 0.2);
    check_3mf("near-grid 3mf-only", &p3);
}

#[test]
fn cutting_paint_on_a_curve_subdivides_the_drawn_surface() {
    // A spherical cap changes colour between grid points. Reprojecting
    // the new vertices bows the chords out and changes the solid.
    let mut g = Graph::new();
    let [x, y, z] = axes(&mut g);
    let [xx, yy, zz] = [x, y, z].map(|a| g.mul(a, a));
    let r2 = g.add(xx, yy);
    let r2 = g.add(r2, zz);
    let one = g.constant(1.0);
    let shape = g.sub(r2, one);
    let plane = g.constant(0.23);
    let d = g.sub(x, plane);
    let colour = step(&mut g, d);
    let mut p = painted(&g, shape, &[colour], [-1.2; 3], [1.2; 3], 0.2);
    let cut = mesh(&p, 0.0, false);
    p.paint.clear();
    let plain = mesh(&p, 0.0, false);
    assert!(cut.tris.len() > plain.tris.len());
    assert!((analyze(&cut.mesh()).volume - analyze(&plain.mesh()).volume).abs() < 1e-12);
}
