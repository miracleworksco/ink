use crate::common;
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::graph::{Graph, NodeId, Var};
use ink_core::tape::Tape;
use ink_core::v3::normal;
use ink_io::export;
use ink_io::seen::{How, make};
use ink_kernel::mesh::{Limit, Mesh, analyze, crossing};
use std::collections::HashMap;
use std::sync::Arc;

fn check_files(m: &Mesh, holes: usize) {
    let stl = export::stl_meshes([m], m.tris.len(), "");
    check_triangles(ink_io::stl::read_stl(&stl).unwrap(), holes);

    let colors = vec![[0.0; 3]; m.verts.len()];
    let part = export::Object { name: "part", mesh: m, colors: &colors, paint: &[] };
    let bytes = export::three_mf_instanced(&[part], &[export::Placed { object: 0, name: "part", transform: None }], "");
    let (verts, tris, _) = common::three_mf(&bytes);
    check_triangles(tris.iter().map(|t| t.map(|i| verts[i as usize])), holes);
}

// Weld the actual serialized positions, including duplicates under different indices.
fn check_triangles(points: impl IntoIterator<Item = [V3; 3]>, holes: usize) {
    let mut ids = HashMap::new();
    let mut verts = Vec::new();
    let mut tris = Vec::new();
    for p in points {
        assert_ne!(normal(p), [0.0; 3], "collapsed {p:?}");
        let t = p.map(|p| {
            assert!(p.iter().all(|x| x.is_finite()));
            *ids.entry(p.map(|x| if x == 0.0 { 0 } else { x.to_bits() })).or_insert_with(|| {
                verts.push(p);
                verts.len() as u32 - 1
            })
        });
        tris.push(t);
    }
    // For a triangulated closed shell V - E + F = V - F/2.
    assert_eq!(2 * verts.len() + 4 * holes, tris.len() + 4);
    // Each directed edge once and one cycle around every welded vertex.
    let mut links = vec![HashMap::new(); verts.len()];
    for t in &tris {
        for i in 0..3 {
            assert!(links[t[i] as usize].insert(t[(i + 1) % 3], t[(i + 2) % 3]).is_none(), "repeated directed edge");
        }
    }
    for mut link in links {
        let start = *link.keys().next().unwrap();
        let mut v = start;
        while let Some(next) = link.remove(&v) {
            v = next;
        }
        assert_eq!(v, start);
        assert!(link.is_empty(), "multiple fans");
    }
    assert!(crossing(&verts, &tris, 1.0).is_empty());
    let a = analyze(&Mesh { verts, tris });
    assert_eq!((a.boundary_edges, a.nonmanifold_edges, a.shells.len()), (0, 0, 1));
    assert!(a.volume > 0.0);
}

fn check_exports(tape: &Arc<Tape>, lo: V3, hi: V3, holes: usize, cap: Option<(Arc<Tape>, f64)>) {
    for tol_per_res in [0.0, 1.0 / 30.0] {
        let how = How { res: 1.0, limit: Limit::GRID, tol: None, tol_per_res, bend: None, export: true };
        let ctx = Ctx::new(0.0, vec![]);
        let view = make(tape, &[], &ctx, lo, hi, how);
        assert_eq!((view.res, view.tol), (1.0, tol_per_res));
        if tol_per_res == 0.0 {
            assert_eq!(view.tris.len(), view.uniform_triangles);
        }
        assert!(crossing(&view.verts, &view.tris, 1.0).is_empty());
        check_files(&view.mesh(), holes);
        if let Some((paint, height)) = &cap {
            let cut = make(tape, std::slice::from_ref(paint), &ctx, lo, hi, how);
            assert!(!cut.paint.is_empty());
            for (i, t) in cut.tris.iter().enumerate() {
                let above = t.iter().map(|&v| cut.verts[v as usize][2]).sum::<f64>() / 3.0 >= *height;
                for v in cut.paint_of(i) {
                    assert_eq!(cut.paint_at[v as usize][2] >= *height, above);
                }
            }
            check_files(&cut.mesh(), holes);
        }
    }
}

fn axes(g: &mut Graph, offset: f64) -> [NodeId; 3] {
    let origin = g.constant(offset);
    [Var::X, Var::Y, Var::Z].map(|v| {
        let a = g.var(v);
        g.sub(a, origin)
    })
}

#[test]
fn saddle_arcs_survive_float_export() {
    // xy + z² + (x² + y²)²/4 reaches 0.3125 at the two outside corners
    // of the central face. Move the surface up to and onto those corners,
    // then cut a paint step through the fans near their tips.
    for (delta, offset) in [(1e-10, 0.0), (2e-8, 0.0), (0.0, 0.0), (0.0, 0.5), (1e-7, 100.0), (1e-10, -10.25)] {
        let mut g = Graph::new();
        let [x, y, z] = axes(&mut g, offset);
        let [xx, yy, zz] = [x, y, z].map(|v| g.mul(v, v));
        let r2 = g.add(xx, yy);
        let r4 = g.mul(r2, r2);
        let quarter = g.constant(0.25);
        let cap = g.mul(quarter, r4);
        let xy = g.mul(x, y);
        let saddle = g.add(xy, zz);
        let field = g.add(saddle, cap);
        let level = g.constant(0.3125 - delta);
        let f = g.sub(field, level);
        let (at, zero, one) = (g.constant(0.4), g.constant(0.0), g.constant(1.0));
        let d = g.sub(z, at);
        let paint = g.select(d, zero, one);
        let lo = [-2.5, -2.5, -7.0].map(|v| v + offset);
        let hi = [2.5, 2.5, 7.0].map(|v| v + offset);
        check_exports(&Arc::new(Tape::new(&g, f)), lo, hi, 0, Some((Arc::new(Tape::new(&g, paint)), offset + 0.4)));
    }
}

#[test]
fn connected_saddles_keep_their_holes() {
    for ring in [false, true] {
        let mut g = Graph::new();
        let [x, y, z] = axes(&mut g, 1.0);
        let [xx, yy, zz] = [x, y, z].map(|v| g.mul(v, v));
        let r2 = g.add(xx, yy);
        let r2 = g.add(r2, zz);
        let (m, cut) = if ring {
            // Four nearly unit balls on ±x and ±y. Four saddle arcs
            // encircle the small through hole at the common grid corner.
            let [ax, ay] = [x, y].map(|v| {
                let n = g.neg(v);
                g.max(v, n)
            });
            (g.max(ax, ay), g.constant(0.0))
        } else {
            // Three balls on +x, +y, +z. Cut back the yz overlap so
            // the xy and xz saddles share a fan but leave no hole.
            let yz = g.max(y, z);
            let m = g.max(x, yz);
            let zero = g.constant(0.0);
            let (y, z) = (g.max(y, zero), g.max(z, zero));
            let yz = g.mul(y, z);
            let three = g.constant(3.0);
            (m, g.mul(three, yz))
        };
        let twice = g.add(m, m);
        let balls = g.sub(r2, twice);
        let f = g.add(balls, cut);
        let gap = g.constant(1e-10);
        let f = g.add(f, gap);
        check_exports(&Arc::new(Tape::new(&g, f)), [-2.0; 3], [4.0; 3], ring as usize, None);
    }
}
