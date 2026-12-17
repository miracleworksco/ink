use ink_core::V3;
use ink_core::v3::{EMPTY_BOX, box_union, cross, direction, dot, norm, normal, sub};

type Map<K, V> = std::collections::HashMap<K, V, rustc_hash::FxBuildHasher>;

mod lanes;
mod query;
mod sample;
#[cfg(test)]
mod tests;
mod tree;
mod triangle;

use lanes::*;
use query::*;
use tree::*;
use triangle::*;

pub fn read_stl(bytes: &[u8]) -> Result<Vec<[V3; 3]>, String> {
    // Binary headers may begin with "solid": an exact binary length wins.
    let count = bytes.get(80..84).map(|n| u32::from_le_bytes(n.try_into().unwrap()));
    let binary = count.is_some_and(|n| 84 + u64::from(n) * 50 == bytes.len() as u64);
    let ascii = !binary && std::str::from_utf8(&bytes[..bytes.len().min(512)]).is_ok_and(|s| s.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case("solid")));
    if ascii {
        let text = std::str::from_utf8(bytes).map_err(|_| "STL is not valid UTF-8")?;
        return read_ascii(text);
    }
    let Some(n) = count else {
        return Err("STL too short".into());
    };
    let n = n as usize;
    if bytes.len() < 84 + 50 * n {
        return Err(format!("binary STL says {n} triangles but is truncated"));
    }
    let tri = |t: usize| {
        let o = 84 + 50 * t + 12;
        let f = |k: usize| f32::from_le_bytes(bytes[o + 4 * k..o + 4 * k + 4].try_into().unwrap()) as f64;
        [[f(0), f(1), f(2)], [f(3), f(4), f(5)], [f(6), f(7), f(8)]]
    };
    if n >= 16_384 {
        use rayon::prelude::*;
        return Ok((0..n).into_par_iter().map(tri).collect());
    }
    Ok((0..n).map(tri).collect())
}

// Strict: a skipped vertex would shift every triangle after it.
fn read_ascii(text: &str) -> Result<Vec<[V3; 3]>, String> {
    let coordinates = |words: &[&str]| -> Option<V3> {
        let [x, y, z] = words else { return None };
        Some([x.parse().ok()?, y.parse().ok()?, z.parse().ok()?])
    };
    // Next expected: 0 solid, 1 facet/endsolid, 2 outer loop, 3..=5 vertex, 6 endloop, 7 endfacet.
    let mut at = 0;
    let mut tri = [[0.0; 3]; 3];
    let mut tris = Vec::new();
    let mut last = 0;
    for (i, line) in text.lines().enumerate() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(word) = words.first() else { continue };
        last = i + 1;
        let err = |want: &str| format!("STL line {}: expected {want}, got '{}'", i + 1, line.trim());
        at = match (at, word.to_ascii_lowercase().as_str()) {
            (0, "solid") => 1,
            (1, "facet") => {
                if !words.get(1).is_some_and(|w| w.eq_ignore_ascii_case("normal")) || coordinates(&words[2..]).is_none() {
                    return Err(err("'facet normal nx ny nz', three numbers"));
                }
                2
            }
            (1, "endsolid") => 0,
            (2, "outer") if words.get(1).is_some_and(|w| w.eq_ignore_ascii_case("loop")) && words.len() == 2 => 3,
            (3..=5, "vertex") => {
                tri[at - 3] = coordinates(&words[1..]).ok_or_else(|| err("'vertex x y z', three numbers"))?;
                at + 1
            }
            (6, "endloop") if words.len() == 1 => 7,
            (7, "endfacet") if words.len() == 1 => {
                tris.push(tri);
                1
            }
            (0, _) => return Err(err("'solid'")),
            (1, _) => return Err(err("'facet' or 'endsolid'")),
            (2, _) => return Err(err("'outer loop'")),
            (3..=5, _) => return Err(err(&format!("vertex {} of 3", at - 2))),
            (6, _) => return Err(err("'endloop' (a facet has three vertices)")),
            _ => return Err(err("'endfacet'")),
        };
    }
    if at != 0 {
        return Err(format!("STL ends inside a {} at line {last}: the file is truncated", if at == 1 { "solid (no endsolid)" } else { "facet" }));
    }
    Ok(tris)
}

#[cfg(test)]
thread_local!(static MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
#[cfg(test)]
thread_local!(static ASKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

// Entries per SIMD lane.
const LW: usize = 16;
const TOP: usize = 8;
const LEAF: usize = 4;
const MOST_TOP: usize = 16384;
const MOST: usize = 4096;

pub(super) struct PseudoNormals {
    pub(super) face_n: Vec<V3>,
    pub(super) vert_n: Vec<V3>,
    pub(super) edge_n: Map<(u32, u32), (V3, u32)>,
}

// Distances are found as squares: beyond about 1e154 they are inf.
pub struct MeshDistance {
    verts: Vec<V3>,
    tris: Vec<[u32; 3]>,
    // Each triangle's corners, so a measurement reads one place.
    at: Vec<[V3; 3]>,
    pseudo: std::sync::OnceLock<PseudoNormals>,
    bounds: (V3, V3),
    nodes: Vec<Node>,
    order: Vec<u32>,
    turned: Vec<NodeOriented>,
    closed: bool,
    odd: usize,
    fitting: bool,
    // Per-triangle fast-path bits when `!fitting`; empty when every triangle fits.
    fit_mask: Vec<u64>,
}

impl MeshDistance {
    pub fn new(tris_in: &[[V3; 3]]) -> MeshDistance {
        Self::made(tris_in, false).expect("not timed")
    }

    // None where ink_kernel::stop's time limit passes first.
    pub fn in_time(tris_in: &[[V3; 3]]) -> Option<MeshDistance> {
        Self::made(tris_in, true)
    }

    // Build from an already-indexed mesh for unsigned/externally-signed grid sampling
    // (skips vertex deduplication and odd-edge parity counting).
    pub fn from_indexed_unsigned_in_time(verts: Vec<V3>, tris_in: &[[u32; 3]]) -> Option<MeshDistance> {
        use rayon::prelude::*;
        let distinct = |t: &[u32; 3]| t[0] != t[1] && t[1] != t[2] && t[0] != t[2];
        let tris: Vec<[u32; 3]> = if tris_in.len() >= 16_384 { tris_in.par_iter().copied().filter(distinct).collect() } else { tris_in.iter().copied().filter(distinct).collect() };
        Self::made_indexed(verts, tris, true, false)
    }

    fn pseudo_normals(&self) -> &PseudoNormals {
        self.pseudo.get_or_init(|| self.build_pseudo_normals())
    }

    // Signed by the nearest feature's pseudo-normal.
    pub fn distance(&self, p: V3) -> f64 {
        self.distance_within(p, f64::INFINITY)
    }

    // Given the mesh lies within `reach` of p; the answer is the same as `distance`.
    pub fn distance_within(&self, p: V3, reach: f64) -> f64 {
        let (d2, q, t, feat) = self.closest_within(p, reach);
        let pn = self.pseudo_normals();
        let tri = self.tris[t as usize];
        let n = match feat {
            0 => pn.face_n[t as usize],
            1..=3 => pn.vert_n[tri[(feat - 1) as usize] as usize],
            _ => {
                let (a, b) = match feat {
                    4 => (tri[0], tri[1]),
                    5 => (tri[1], tri[2]),
                    _ => (tri[2], tri[0]),
                };
                pn.edge_n[&(a.min(b), a.max(b))].0
            }
        };
        let s = if dot(sub(p, q), n) < 0.0 { -1.0 } else { 1.0 };
        s * d2.sqrt()
    }

    pub fn triangles(&self) -> usize {
        self.tris.len()
    }

    pub fn bounds(&self) -> (V3, V3) {
        self.bounds
    }

    pub fn surface_points(&self) -> Vec<V3> {
        let centroid = |t: &[u32; 3]| -> V3 { std::array::from_fn(|a| t.iter().map(|&i| self.verts[i as usize][a]).sum::<f64>() / 3.0) };
        self.verts.iter().copied().chain(self.tris.iter().map(centroid)).collect()
    }

    // None means the mesh bounds a solid (a mod-2 cycle), whichever way it faces.
    pub fn odd_edges(&self) -> usize {
        self.odd
    }
}
