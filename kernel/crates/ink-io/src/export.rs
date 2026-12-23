use ink_core::v3::{dot, norm, normal, sub};
use ink_kernel::mesh::Mesh;
use std::borrow::Borrow;
use std::fmt::Write as _;
use std::io::Write;

pub struct Object<'a> {
    pub name: &'a str,
    pub mesh: &'a Mesh,
    pub colors: &'a [[f32; 3]],
    /// Each triangle's corners' places in `colors` (seen::Viewed::paint); empty: its vertices'.
    pub paint: &'a [[u32; 3]],
}

pub fn stl(objects: &[Object], note: &str) -> Vec<u8> {
    stl_meshes(objects.iter().map(|o| o.mesh), objects.iter().map(|o| o.mesh.tris.len()).sum(), note)
}

/// Encode one mesh's triangles as 50-byte binary STL facets (no header/count).
pub fn stl_facets(mesh: &Mesh) -> Vec<u8> {
    let mut out = Vec::with_capacity(50 * mesh.tris.len());
    for t in &mesh.tris {
        let v = t.map(|i| mesh.verts[i as usize]);
        let mut nrm = normal(v);
        let l = norm(nrm);
        if l > 0.0 {
            nrm = nrm.map(|c| c / l);
        }
        for c in nrm.iter().chain(v.iter().flatten()) {
            out.extend_from_slice(&(*c as f32).to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    }
    out
}

/// Assemble binary STL bytes from pre-encoded per-mesh facet chunks.
pub fn stl_from_chunks(chunks: &[Vec<u8>], note: &str) -> Vec<u8> {
    let body_len: usize = chunks.iter().map(Vec::len).sum();
    let count = u32::try_from(body_len / 50).expect("STL triangle count");
    let mut out = Vec::with_capacity(84 + body_len);
    // An STL header must not start with "solid", which marks ASCII STL.
    let mut header = [b' '; 80];
    let tag = format!("ink {note}");
    let tag = &tag.as_bytes()[..tag.len().min(80)];
    header[..tag.len()].copy_from_slice(tag);
    out.extend_from_slice(&header);
    out.extend_from_slice(&count.to_le_bytes());
    for c in chunks {
        out.extend_from_slice(c);
    }
    out
}

/// Write one placed mesh at a time. `n` estimates capacity before collapsed facets are removed.
pub fn stl_meshes(meshes: impl IntoIterator<Item = impl Borrow<Mesh>>, n: usize, note: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(84 + 50 * n);
    // An STL header must not start with "solid", which marks ASCII STL.
    let mut header = [b' '; 80];
    let tag = format!("ink {note}");
    let tag = &tag.as_bytes()[..tag.len().min(80)];
    header[..tag.len()].copy_from_slice(tag);
    out.extend_from_slice(&header);
    out.extend_from_slice(&(n as u32).to_le_bytes());
    for mesh in meshes {
        let mesh = mesh.borrow();
        for t in &mesh.tris {
            let v = t.map(|i| mesh.verts[i as usize]);
            let mut nrm = normal(v);
            let l = norm(nrm);
            if l > 0.0 {
                nrm = nrm.map(|c| c / l);
            }
            for c in nrm.iter().chain(v.iter().flatten()) {
                out.extend_from_slice(&(*c as f32).to_le_bytes());
            }
            out.extend_from_slice(&[0, 0]);
        }
    }
    let count = u32::try_from((out.len() - 84) / 50).expect("STL triangle count");
    out[80..84].copy_from_slice(&count.to_le_bytes());
    out
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub struct Placed<'a> {
    pub object: usize,
    pub name: &'a str,
    pub transform: Option<([[f64; 3]; 3], [f64; 3])>,
}

const PLACES: usize = 5;

/// The coordinates a 3MF reader gets before applying the item's transform.
pub fn three_mf_vertex(v: [f64; 3]) -> [f64; 3] {
    v.map(|x| format!("{x:.PLACES$}").parse().unwrap())
}

/// Keep the compact decimal representation unless it could flatten, reverse,
/// or fold a triangle. All placements of a mesh must use the same precision.
pub fn three_mf_full_precision(mesh: &Mesh) -> bool {
    // Rounding each coordinate moves a point by at most half a grid
    // diagonal. A triangle cannot flatten if its smallest altitude (twice
    // the area over the longest side) exceeds a full diagonal.
    let diagonal2 = 3.0 * 10f64.powi(-2 * PLACES as i32);
    let flattens = mesh.tris.iter().any(|t| {
        let p = t.map(|i| mesh.verts[i as usize]);
        let n = normal(p);
        let area2 = dot(n, n);
        let thin = (0..3).any(|i| {
            let edge = sub(p[i], p[(i + 1) % 3]);
            area2 <= diagonal2 * dot(edge, edge)
        });
        thin && dot(n, normal(p.map(three_mf_vertex))) <= 0.0
    });
    flattens
        || (ink_kernel::mesh::folded_faces(mesh, ink_kernel::mesh::Coordinates::ThreeMf, || false).ok().flatten().is_some()
            && ink_kernel::mesh::folded_faces(mesh, ink_kernel::mesh::Coordinates::Binary, || false).ok().flatten().is_none())
}

/// Why a 3MF object is not a printable surface as its file holds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Defect {
    /// A vertex a triangle uses has a coordinate that is not a number.
    NotFinite { vertex: usize },
    /// A triangle of no area at the file's coordinates, `at` where it lies (body frame).
    ZeroArea { triangle: usize, at: [f64; 3] },
}

/// One object as its 3MF holds it: the mesh itself, or its repair.
#[derive(Clone, Debug)]
pub struct ThreeMfMesh {
    /// The mesh written in the object's place, and each of its triangles' corners' places in
    /// the object's `colors`. `None`: the object's own mesh and paint are written.
    pub repair: Option<(Mesh, Vec<[u32; 3]>)>,
    /// Triangles the repair removed.
    pub removed: usize,
    pub full_precision: bool,
    /// What is wrong with the mesh written, where no repair provably keeps its surface.
    pub defect: Option<Defect>,
}

/// Shells, Euler characteristic (used vertices - edges + triangles) and whether every edge is
/// used once in each direction: a closed, consistently wound surface without doubled triangles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Topology {
    pub shells: usize,
    pub euler: i64,
    pub closed: bool,
}

pub fn topology(mesh: &Mesh) -> Topology {
    let mut directed = rustc_hash::FxHashMap::<(u32, u32), u32>::default();
    let mut parent: Vec<u32> = (0..mesh.verts.len() as u32).collect();
    let mut used = vec![false; mesh.verts.len()];
    for t in &mesh.tris {
        for k in 0..3 {
            *directed.entry((t[k], t[(k + 1) % 3])).or_default() += 1;
            used[t[k] as usize] = true;
        }
        let root = ink_kernel::mesh::find(&mut parent, t[0]);
        for &v in &t[1..] {
            let r = ink_kernel::mesh::find(&mut parent, v);
            parent[r as usize] = root;
        }
    }
    let closed = directed.iter().all(|(&(a, b), &n)| a != b && n == 1 && directed.get(&(b, a)) == Some(&1));
    let edges = directed.keys().filter(|&&(a, b)| a < b || !directed.contains_key(&(b, a))).count();
    let (mut vertices, mut shells) = (0, 0);
    for v in 0..mesh.verts.len() {
        if used[v] {
            vertices += 1;
            shells += usize::from(ink_kernel::mesh::find(&mut parent, v as u32) == v as u32);
        }
    }
    Topology { shells, euler: vertices as i64 - edges as i64 + mesh.tris.len() as i64, closed }
}

/// Merge the ends of every triangle edge of no length and drop the triangles that lose a corner.
/// `None` when no edge has both ends at one position.
fn collapse(mesh: &Mesh, paint: &[[u32; 3]]) -> Option<(Mesh, Vec<[u32; 3]>)> {
    if !paint.is_empty() && paint.len() != mesh.tris.len() {
        return None;
    }
    let mut parent: Vec<u32> = Vec::new();
    for t in &mesh.tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if a != b && mesh.verts[a as usize] == mesh.verts[b as usize] {
                if parent.is_empty() {
                    parent = (0..mesh.verts.len() as u32).collect();
                }
                let (ra, rb) = (ink_kernel::mesh::find(&mut parent, a), ink_kernel::mesh::find(&mut parent, b));
                // The lowest index stands for the set, so the file keeps its vertex order.
                parent[ra.max(rb) as usize] = ra.min(rb);
            }
        }
    }
    if parent.is_empty() {
        return None;
    }
    let mut id = vec![u32::MAX; mesh.verts.len()];
    let mut out = Mesh::default();
    let mut kept = Vec::new();
    for (i, t) in mesh.tris.iter().enumerate() {
        let r = t.map(|v| ink_kernel::mesh::find(&mut parent, v));
        if r[0] == r[1] || r[1] == r[2] || r[2] == r[0] {
            continue;
        }
        out.tris.push(r);
        // With no paint of its own a corner is coloured by its vertex: keep the one it had.
        kept.push(if paint.is_empty() { *t } else { paint[i] });
    }
    let mut used = vec![false; mesh.verts.len()];
    out.tris.iter().flatten().for_each(|&v| used[v as usize] = true);
    for v in 0..mesh.verts.len() {
        if used[v] {
            id[v] = out.verts.len() as u32;
            out.verts.push(mesh.verts[v]);
        }
    }
    out.tris.iter_mut().flatten().for_each(|v| *v = id[*v as usize]);
    Some((out, kept))
}

fn defect(mesh: &Mesh, full: bool) -> Option<Defect> {
    for (i, t) in mesh.tris.iter().enumerate() {
        let p = t.map(|v| mesh.verts[v as usize]);
        if let Some(k) = (0..3).find(|&k| !p[k].iter().all(|x| x.is_finite())) {
            return Some(Defect::NotFinite { vertex: t[k] as usize });
        }
        // Compact decimals are only written where no triangle can flatten (`three_mf_full_precision`).
        if full && normal(p) == [0.0; 3] {
            let at = (0..3).find(|&k| p[k] == p[(k + 1) % 3]).map_or_else(|| std::array::from_fn(|a| (p[0][a] + p[1][a] + p[2][a]) / 3.0), |k| p[k]);
            return Some(Defect::ZeroArea { triangle: i, at });
        }
    }
    None
}

/// What a 3MF writes for `mesh`. A mesher can give one position two vertices; the triangles
/// between them have no area in the file. They are removed, their vertices merged, only where
/// that provably leaves the same closed surface: as many shells and handles, every edge still
/// shared by two triangles wound alike, every triangle of positive area. Otherwise the mesh is
/// written as it is and `defect` says where it fails.
pub fn three_mf_mesh(mesh: &Mesh, paint: &[[u32; 3]]) -> ThreeMfMesh {
    if let Some((repaired, kept)) = collapse(mesh, paint) {
        let before = topology(mesh);
        if before.closed && topology(&repaired) == before {
            let full_precision = three_mf_full_precision(&repaired);
            if defect(&repaired, full_precision).is_none() {
                let removed = mesh.tris.len() - repaired.tris.len();
                return ThreeMfMesh { repair: Some((repaired, kept)), removed, full_precision, defect: None };
            }
        }
    }
    let full_precision = three_mf_full_precision(mesh);
    ThreeMfMesh { repair: None, removed: 0, full_precision, defect: defect(mesh, full_precision) }
}

fn xml_rows(out: &mut String, n: usize, width: usize, row: impl Fn(&mut String, usize) + Sync) {
    use rayon::prelude::*;
    const CHUNK: usize = 1 << 16;
    let write = |s: &mut String, range: std::ops::Range<usize>| {
        s.reserve(range.len() * width);
        for i in range {
            row(s, i);
        }
    };
    if n <= CHUNK {
        write(out, 0..n);
    } else {
        out.par_extend((0..n.div_ceil(CHUNK)).into_par_iter().map(|k| {
            let mut s = String::new();
            write(&mut s, k * CHUNK..n.min((k + 1) * CHUNK));
            s
        }));
    }
}

pub fn three_mf_instanced(objects: &[Object], items: &[Placed], description: &str) -> Vec<u8> {
    let files: Vec<ThreeMfMesh> = objects.iter().map(|o| three_mf_mesh(o.mesh, o.paint)).collect();
    three_mf_prepared(objects, &files, items, description)
}

/// Write `objects` as `files` (each from `three_mf_mesh` of its object) holds them.
pub fn three_mf_prepared(objects: &[Object], files: &[ThreeMfMesh], items: &[Placed], description: &str) -> Vec<u8> {
    let mut m = String::new();
    m.push_str(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"millimeter\" xml:lang=\"en-US\" \
         xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\" \
         xmlns:m=\"http://schemas.microsoft.com/3dmanufacturing/material/2015/02\">\n",
    );
    m.push_str("<metadata name=\"Application\">ink</metadata>\n");
    if !description.is_empty() {
        let _ = writeln!(m, "<metadata name=\"Description\">{}</metadata>", xml_escape(description));
    }
    m.push_str("<resources>\n");
    use rayon::prelude::*;
    let obj_xml: Vec<String> = objects
        .par_iter()
        .zip(files.par_iter())
        .enumerate()
        .map(|(k, (o, file))| {
            let mut s = String::new();
            let (cg, obj) = (2 * k + 1, 2 * k + 2);
            let (mesh, paint) = file.repair.as_ref().map_or((o.mesh, o.paint), |(mesh, paint)| (mesh, paint.as_slice()));
            let _ = writeln!(s, "<m:colorgroup id=\"{cg}\">");
            xml_rows(&mut s, o.colors.len(), 27, |s, i| {
                let [r, g, b] = o.colors[i].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                let _ = writeln!(s, "<m:color color=\"#{r:02X}{g:02X}{b:02X}\"/>");
            });
            s.push_str("</m:colorgroup>\n");
            let _ = writeln!(s, "<object id=\"{obj}\" type=\"model\" name=\"{}\" pid=\"{cg}\" pindex=\"0\"><mesh><vertices>", xml_escape(o.name));
            let full = file.full_precision;
            xml_rows(&mut s, mesh.verts.len(), 48, |s, i| {
                let [x, y, z] = mesh.verts[i];
                if full {
                    let _ = writeln!(s, "<vertex x=\"{x}\" y=\"{y}\" z=\"{z}\"/>");
                } else {
                    let _ = writeln!(s, "<vertex x=\"{x:.PLACES$}\" y=\"{y:.PLACES$}\" z=\"{z:.PLACES$}\"/>");
                }
            });
            s.push_str("</vertices><triangles>\n");
            // A corner's colour is its own (`p1` to `p3`), so the vertices are shared where a colour steps.
            let paint = if paint.is_empty() { &mesh.tris } else { paint };
            xml_rows(&mut s, mesh.tris.len().min(paint.len()), 80, |s, i| {
                let [a, b, c] = mesh.tris[i];
                let [p, q, r] = paint[i];
                let _ = writeln!(s, "<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\" pid=\"{cg}\" p1=\"{p}\" p2=\"{q}\" p3=\"{r}\"/>");
            });
            s.push_str("</triangles></mesh></object>\n");
            s
        })
        .collect();
    let total_obj: usize = obj_xml.iter().map(String::len).sum();
    m.reserve(total_obj + items.len() * 128 + 64);
    for s in obj_xml {
        m.push_str(&s);
    }
    m.push_str("</resources>\n<build>\n");
    for it in items {
        let _ = write!(m, "<item objectid=\"{}\" partnumber=\"{}\"", 2 * it.object + 2, xml_escape(it.name));
        if let Some((r, t)) = it.transform {
            // 3MF multiplies row vectors ([x y z 1] M), so M's rows are R's columns.
            let _ =
                write!(m, " transform=\"{} {} {} {} {} {} {} {} {} {} {} {}\"", r[0][0], r[1][0], r[2][0], r[0][1], r[1][1], r[2][1], r[0][2], r[1][2], r[2][2], t[0], t[1], t[2]);
        }
        m.push_str("/>\n");
    }
    m.push_str("</build>\n</model>\n");

    let types = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
<Default Extension=\"model\" ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/></Types>";
    let rels = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Target=\"/3D/3dmodel.model\" Id=\"rel0\" Type=\"http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel\"/></Relationships>";
    zip_3mf(&[("[Content_Types].xml", types.as_bytes()), ("_rels/.rels", rels.as_bytes()), ("3D/3dmodel.model", m.as_bytes())]).expect("mesh export exceeds ZIP32 limits")
}

fn deflate_parallel(data: &[u8]) -> Vec<u8> {
    use miniz_oxide::deflate::core::{CompressorOxide, TDEFLFlush, TDEFLStatus, compress_to_output, create_comp_flags_from_zip_params};
    use rayon::prelude::*;
    if data.is_empty() {
        return miniz_oxide::deflate::compress_to_vec(data, 3);
    }
    let chunks = data.par_chunks(4 << 20);
    let n = chunks.len();
    let parts: Vec<Vec<u8>> = chunks
        .enumerate()
        .map(|(i, c)| {
            let mut d = CompressorOxide::new(create_comp_flags_from_zip_params(3, -15, 0));
            let flush = if i + 1 == n { TDEFLFlush::Finish } else { TDEFLFlush::Sync };
            let mut out = Vec::with_capacity(c.len() / 4);
            let mut input = c;
            loop {
                let (st, used) = compress_to_output(&mut d, input, flush, |b| {
                    out.extend_from_slice(b);
                    true
                });
                input = &input[used..];
                match st {
                    TDEFLStatus::Done => break,
                    TDEFLStatus::Okay if input.is_empty() && flush == TDEFLFlush::Sync => break,
                    TDEFLStatus::Okay => {}
                    other => panic!("deflate failed: {other:?}"),
                }
            }
            out
        })
        .collect();
    parts.concat()
}

/// Package named 3MF members with raw DEFLATE. Both mesh and sliced
/// plates share the same deterministic ZIP32 encoder.
pub fn zip_3mf(files: &[(&str, &[u8])]) -> Result<Vec<u8>, String> {
    let count = u16::try_from(files.len()).map_err(|_| "too many ZIP entries")?;
    let size = |n: usize| u32::try_from(n).map_err(|_| "3MF exceeds ZIP32 size limit");
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let name_len = u16::try_from(name.len()).map_err(|_| "ZIP entry name too long")?;
        let data_len = size(data.len())?;
        let comp = deflate_parallel(data);
        let comp_len = size(comp.len())?;
        let crc = crc32fast::hash(data);
        let offset = size(out.len())?;
        let header = |sig: u32, central: bool| {
            let mut h = Vec::new();
            h.extend_from_slice(&sig.to_le_bytes());
            if central {
                h.extend_from_slice(&20u16.to_le_bytes());
            }
            h.extend_from_slice(&20u16.to_le_bytes()); // version needed
            h.extend_from_slice(&0u16.to_le_bytes()); // flags
            h.extend_from_slice(&8u16.to_le_bytes()); // deflate
            h.extend_from_slice(&0u16.to_le_bytes()); // time
            h.extend_from_slice(&0x21u16.to_le_bytes()); // date 1980-01-01
            h.extend_from_slice(&crc.to_le_bytes());
            h.extend_from_slice(&comp_len.to_le_bytes());
            h.extend_from_slice(&data_len.to_le_bytes());
            h.extend_from_slice(&name_len.to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes()); // extra
            if central {
                h.extend_from_slice(&[0; 6]); // comment len, disk start, internal attrs
                h.extend_from_slice(&0u32.to_le_bytes()); // external attrs
                h.extend_from_slice(&offset.to_le_bytes());
            }
            h.extend_from_slice(name.as_bytes());
            h
        };
        out.extend(header(0x0403_4b50, false));
        out.extend_from_slice(&comp);
        central.extend(header(0x0201_4b50, true));
    }
    let cd_offset = size(out.len())?;
    let cd_size = size(central.len())?;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

pub fn png(w: usize, h: usize, rgb: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((w * 3 + 1) * h);
    for row in rgb.chunks(w * 3) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let idat = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6);
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut c = kind.to_vec();
        c.extend_from_slice(data);
        out.extend_from_slice(&c);
        out.extend_from_slice(&crc32fast::hash(&c).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &idat);
    chunk(b"IEND", &[]);
    out
}

pub struct Outline<'a> {
    pub layer: &'a str,
    pub pts: &'a [[f64; 2]],
    pub closed: bool,
    pub mark: bool,
}

pub fn dxf(outlines: &[Outline], note: &str) -> Result<Vec<u8>, String> {
    // DXF layer names may not hold <>/\":;?*|=' and are case-insensitive.
    let mut layers = Vec::new();
    let mut names = rustc_hash::FxHashMap::default();
    let mut layer_ids = Vec::with_capacity(outlines.len());
    for o in outlines {
        let l = o.layer.chars().map(|c| if "<>/\\\":;?*|='".contains(c) || c.is_whitespace() { '_' } else { c }).collect::<String>();
        let i = *names.entry(l.to_ascii_lowercase()).or_insert(layers.len());
        layer_ids.push(i);
        if i == layers.len() {
            layers.push((l, o.mark, o.layer));
        } else if layers[i].1 != o.mark {
            let (name, _, first) = &layers[i];
            let (cut, mark) = if o.mark { (*first, o.layer) } else { (o.layer, *first) };
            return Err(format!("the mark '{mark}' and the target '{cut}' would share DXF layer {}", name.to_uppercase()));
        }
    }
    drop(names);
    let mut s = format!("999\n{}\n0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1009\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n", note.replace('\n', " "));
    // ISO DASHED (acadiso.lin): 12.7 on, 6.35 off.
    s += "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nLTYPE\n70\n2\n\
          0\nLTYPE\n2\nCONTINUOUS\n70\n0\n3\nSolid line\n72\n65\n73\n0\n40\n0.0\n\
          0\nLTYPE\n2\nDASHED\n70\n0\n3\nDashed __ __ __\n72\n65\n73\n2\n40\n19.05\n49\n12.7\n49\n-6.35\n0\nENDTAB\n";
    let _ = write!(s, "0\nTABLE\n2\nLAYER\n70\n{}\n", layers.len());
    for (l, mark, _) in &layers {
        let (color, ltype) = if *mark { (1, "DASHED") } else { (7, "CONTINUOUS") };
        let _ = write!(s, "0\nLAYER\n2\n{l}\n70\n0\n62\n{color}\n6\n{ltype}\n");
    }
    s += "0\nENDTAB\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n";
    for (o, i) in outlines.iter().zip(layer_ids) {
        let l = &layers[i].0;
        if let ([a, b], false) = (o.pts, o.closed) {
            let _ = write!(s, "0\nLINE\n8\n{l}\n10\n{}\n20\n{}\n30\n0\n11\n{}\n21\n{}\n31\n0\n", a[0], a[1], b[0], b[1]);
            continue;
        }
        // Flag 128: the linetype pattern runs on across vertices.
        let _ = write!(s, "0\nPOLYLINE\n8\n{l}\n66\n1\n70\n{}\n10\n0\n20\n0\n30\n0\n", u8::from(o.closed) | if o.mark { 128 } else { 0 });
        for [x, y] in o.pts {
            let _ = write!(s, "0\nVERTEX\n8\n{l}\n10\n{x}\n20\n{y}\n30\n0\n");
        }
        let _ = write!(s, "0\nSEQEND\n8\n{l}\n");
    }
    s += "0\nENDSEC\n0\nEOF\n";
    Ok(s.into_bytes())
}

pub fn write(path: &str, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = std::path::Path::new(path).parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::File::create(path)?.write_all(bytes)
}
