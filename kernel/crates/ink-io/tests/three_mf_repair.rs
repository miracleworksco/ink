//! A 3MF holds no triangle of no area: vertices a mesher gave one position are merged where that
//! provably keeps the surface, with each surviving corner's colour, and reported where it cannot.

use ink_io::export::{self, Defect};
use ink_kernel::mesh::Mesh;

type V3 = [f64; 3];

/// A tetrahedron whose corner 0 is split in two (0 and 4) at one position: triangles 4 and 5
/// lie between the halves and have no area.
fn split_corner() -> Mesh {
    let a = [0.0, 0.0, 0.0];
    Mesh { verts: vec![a, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], a], tris: vec![[0, 2, 1], [0, 3, 2], [4, 1, 3], [1, 2, 3], [1, 4, 0], [0, 4, 3]] }
}

/// A 3 by 3 torus with two neighbours round its short way at one position. Merging them would
/// leave that way two edges long: the tube pinched shut.
fn pinched_torus() -> Mesh {
    let n = 3u32;
    let id = |i: u32, j: u32| (i % n) * n + j % n;
    let mut m = Mesh::default();
    for i in 0..n {
        for j in 0..n {
            let (u, v) = (f64::from(i) * std::f64::consts::TAU / 3.0, f64::from(j) * std::f64::consts::TAU / 3.0);
            m.verts.push([(3.0 + u.cos()) * v.cos(), (3.0 + u.cos()) * v.sin(), u.sin()]);
        }
    }
    for i in 0..n {
        for j in 0..n {
            m.tris.push([id(i, j), id(i + 1, j), id(i + 1, j + 1)]);
            m.tris.push([id(i, j), id(i + 1, j + 1), id(i, j + 1)]);
        }
    }
    m.verts[id(1, 0) as usize] = m.verts[id(0, 0) as usize];
    m
}

fn attr<'a>(tag: &'a str, name: &str) -> &'a str {
    let at = tag.find(&format!(" {name}=\"")).unwrap_or_else(|| panic!("{name} in {tag}")) + name.len() + 3;
    &tag[at..at + tag[at..].find('"').unwrap()]
}

/// The file's vertices, and each triangle's vertices and colours.
fn read(bytes: &[u8]) -> (Vec<V3>, Vec<([usize; 3], [String; 3])>) {
    // The model is the last, stored-deflated entry: inflate each local entry by its header.
    let mut at = 0;
    let mut model = String::new();
    while bytes[at..at + 4] == [0x50, 0x4b, 3, 4] {
        let word = |o: usize| u32::from_le_bytes(bytes[at + o..at + o + 4].try_into().unwrap()) as usize;
        let name_len = u16::from_le_bytes([bytes[at + 26], bytes[at + 27]]) as usize;
        let data = at + 30 + name_len;
        if &bytes[at + 30..data] == b"3D/3dmodel.model" {
            model = String::from_utf8(miniz_oxide::inflate::decompress_to_vec(&bytes[data..data + word(18)]).unwrap()).unwrap();
        }
        at = data + word(18);
    }
    let tags = |name: &str| -> Vec<&str> { model.split(&format!("<{name} ")).skip(1).map(|t| &t[..t.find("/>").unwrap()]).collect::<Vec<_>>() };
    let colour: Vec<String> = model.split("<m:color ").skip(1).map(|t| attr(&format!(" {t}"), "color").to_string()).collect();
    let verts = tags("vertex").iter().map(|t| ["x", "y", "z"].map(|k| attr(&format!(" {t}"), k).parse().unwrap())).collect();
    let tris = tags("triangle")
        .iter()
        .map(|t| {
            let t = format!(" {t}");
            (["v1", "v2", "v3"].map(|k| attr(&t, k).parse().unwrap()), ["p1", "p2", "p3"].map(|k| colour[attr(&t, k).parse::<usize>().unwrap()].clone()))
        })
        .collect();
    (verts, tris)
}

fn write(mesh: &Mesh, colors: &[[f32; 3]], paint: &[[u32; 3]]) -> Vec<u8> {
    let object = export::Object { name: "part", mesh, colors, paint };
    export::three_mf_instanced(&[object], &[export::Placed { object: 0, name: "part", transform: None }], "")
}

fn area(p: [V3; 3]) -> f64 {
    let n = ink_core::v3::normal(p);
    ink_core::v3::dot(n, n).sqrt() * 0.5
}

#[test]
fn a_split_corner_is_merged_and_every_surviving_corner_keeps_its_colour() {
    let mesh = split_corner();
    assert!(export::topology(&mesh).closed, "the fixture is closed by index");
    // One colour a vertex, the two halves of the split corner differing.
    let shade = |k: u32| [f32::from(k as u8) * 0.2, 0.0, 1.0 - f32::from(k as u8) * 0.2];
    let by_vertex: Vec<[f32; 3]> = (0..5).map(shade).collect();
    // One colour a triangle corner, none shared.
    let by_corner: Vec<[f32; 3]> = (0..18).map(|k| [f32::from(k as u8) / 20.0, 0.5, 0.25]).collect();
    let corners: Vec<[u32; 3]> = (0..6).map(|t| [3 * t, 3 * t + 1, 3 * t + 2]).collect();
    for (what, colors, paint) in [("its vertices' colours", &by_vertex, vec![]), ("its own paint", &by_corner, corners)] {
        let file = export::three_mf_mesh(&mesh, &paint);
        let (repaired, kept) = file.repair.as_ref().unwrap_or_else(|| panic!("{what}: not repaired: {:?}", file.defect));
        assert_eq!((file.removed, file.defect, repaired.verts.len(), repaired.tris.len()), (2, None, 4, 4), "{what}");
        assert_eq!(export::topology(repaired), export::Topology { shells: 1, euler: 2, closed: true }, "{what}");
        let expected: Vec<[u32; 3]> = (0..4).map(|t| if paint.is_empty() { mesh.tris[t] } else { paint[t] }).collect();
        assert_eq!(kept, &expected, "{what}: each surviving triangle keeps its corners' places in the colours");

        let hex = |c: [f32; 3]| {
            let [r, g, b] = c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
            format!("#{r:02X}{g:02X}{b:02X}")
        };
        let (verts, tris) = read(&write(&mesh, colors, &paint));
        assert_eq!((verts.len(), tris.len()), (4, 4), "{what}: the file holds the repair");
        for (t, (v, colour)) in tris.iter().enumerate() {
            let p = v.map(|i| verts[i]);
            assert!(area(p) > 0.0, "{what}: triangle {t} has no area in the file");
            assert_eq!(p, mesh.tris[t].map(|i| mesh.verts[i as usize]), "{what}: triangle {t} moved");
            assert_eq!(colour.clone(), expected[t].map(|c| hex(colors[c as usize])), "{what}: triangle {t} changed colour");
        }
    }
}

#[test]
fn a_collapse_that_would_pinch_a_tube_shut_is_left_alone_and_located() {
    let mesh = pinched_torus();
    let before = export::topology(&mesh);
    assert_eq!(before, export::Topology { shells: 1, euler: 0, closed: true });
    let file = export::three_mf_mesh(&mesh, &[]);
    assert!(file.repair.is_none() && file.removed == 0, "merging the pair changes the surface");
    let Some(Defect::ZeroArea { triangle, at }) = file.defect else { panic!("no zero-area triangle found: {:?}", file.defect) };
    assert_eq!(at, mesh.verts[0], "located at the shared position");
    assert_eq!(area(mesh.tris[triangle].map(|i| mesh.verts[i as usize])), 0.0);
    assert!(mesh.tris[..triangle].iter().all(|t| area(t.map(|i| mesh.verts[i as usize])) > 0.0), "the first such triangle");
    // The file is the mesh as it was: nothing is hidden by a partial repair.
    let (verts, tris) = read(&write(&mesh, &vec![[0.5; 3]; mesh.verts.len()], &[]));
    assert_eq!((verts.len(), tris.len()), (mesh.verts.len(), mesh.tris.len()));
}

#[test]
fn a_vertex_that_is_not_a_number_is_a_defect_and_a_clean_mesh_is_written_as_it_is() {
    let mut mesh = split_corner();
    mesh.verts[2][1] = f64::NAN;
    let file = export::three_mf_mesh(&mesh, &[]);
    assert_eq!((file.repair.is_none(), file.defect), (true, Some(Defect::NotFinite { vertex: 2 })));

    let tetra = Mesh { verts: split_corner().verts[..4].to_vec(), tris: vec![[0, 2, 1], [0, 3, 2], [0, 1, 3], [1, 2, 3]] };
    let file = export::three_mf_mesh(&tetra, &[]);
    assert!(file.repair.is_none() && file.defect.is_none() && file.removed == 0 && !file.full_precision);
}
