//! Positive-area overlap across a shared edge. This does not check for
//! intersections elsewhere, or for faces that almost lie in the same plane.
use super::Mesh;
use crate::stop::Stopped;
use ink_core::V3;
use ink_core::interval::{I, add_o, mul_o, sub_o};
use num_rational::BigRational as Q;
use std::collections::HashMap;

#[derive(Clone, Copy)]
pub enum Coordinates {
    /// As stored in memory.
    Binary,
    /// Binary32 triangle soup, after placement. Equal positions share an index.
    Stl,
    /// Indexed vertices printed with five decimal places. The build item's
    /// invertible affine placement preserves coplanarity and sidedness.
    ThreeMf,
}

impl Coordinates {
    fn bounds(self, x: f64) -> I {
        match self {
            // One full decimal step encloses the printed coordinate, even at a tie.
            Self::ThreeMf => add_o(I::point(x), I::new(-0.00001, 0.00001)),
            _ => I::point(x),
        }
    }

    fn exact(self, x: f64) -> Q {
        match self {
            // Work in integer ticks. Use the writer's formatting, including ties.
            Self::ThreeMf => Q::from_integer(format!("{x:.5}").replace('.', "").parse().unwrap()),
            _ => Q::from_float(x).unwrap(),
        }
    }

    pub fn overlaps(self, points: [V3; 4]) -> bool {
        if !points.iter().flatten().all(|x| x.is_finite()) {
            return false;
        }
        let [a, b, c, d] = points.map(|p| p.map(|x| self.bounds(x)));
        let diff = |p: [I; 3]| [0, 1, 2].map(|i| sub_o(p[i], a[i]));
        let [e, u, v] = [b, c, d].map(diff);
        // Opposite signs in any projection rule out same-side coplanarity.
        let mut det = I::point(0.);
        for i in 0..3 {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            let minor = |w: [I; 3]| sub_o(mul_o(e[j], w[k]), mul_o(e[k], w[j]));
            let (n, m) = (minor(u), minor(v));
            if (n.lo > 0. && m.hi < 0.) || (n.hi < 0. && m.lo > 0.) {
                return false;
            }
            det = add_o(det, mul_o(n, v[i]));
        }
        if !det.contains(0.) {
            return false;
        }
        // Never use a tolerance to call a sharp crease a fold. For coplanar
        // faces the normals are parallel, so one matching nonzero sign suffices.
        let [a, b, c, d] = points.map(|p| p.map(|x| self.exact(x)));
        let [e, u, v] = [b, c, d].map(|p| [0, 1, 2].map(|i| &p[i] - &a[i]));
        let zero = Q::from_integer(0.into());
        let mut det = zero.clone();
        let mut same = false;
        for i in 0..3 {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            let minor = |w: &[Q; 3]| &e[j] * &w[k] - &e[k] * &w[j];
            let n = minor(&u);
            same |= &n * minor(&v) > zero;
            det += n * &v[i];
        }
        same && det == zero
    }
}

fn scan_folds(verts: &[V3], tris: &[[u32; 3]], coords: Coordinates, stopped: impl Fn() -> bool, mut on_pair: impl FnMut(usize, usize) -> bool) -> Result<(), Stopped> {
    let mut ids = Vec::new();
    let mut points = Vec::new();
    if matches!(coords, Coordinates::Stl) {
        let mut weld = HashMap::new();
        for (i, p) in verts.iter().enumerate() {
            if i % 1024 == 0 && stopped() {
                return Err(Stopped);
            }
            let p = p.map(|x| (x as f32 + 0.) as f64);
            ids.push(*weld.entry(p.map(f64::to_bits)).or_insert_with(|| {
                points.push(p);
                (points.len() - 1) as u32
            }));
        }
    }
    let vertices = if ids.is_empty() { verts } else { &points };
    // Link each face into the lists of its two smallest vertex indices.
    // This costs two links per face. Only one vertex's edges need sorting
    // at a time, and each edge is checked at its lower endpoint.
    let triangle = |tri: [u32; 3]| {
        let mut t = tri.map(|v| if ids.is_empty() { v } else { ids[v as usize] });
        t.sort_unstable();
        t
    };
    let mut heads = vec![usize::MAX; vertices.len()];
    let mut links = Vec::with_capacity(tris.len());
    for (i, &tri) in tris.iter().enumerate() {
        if i % 1024 == 0 && stopped() {
            return Err(Stopped);
        }
        links.push([usize::MAX; 2]);
        if tri.iter().any(|&v| v as usize >= verts.len()) {
            continue;
        }
        let [a, b, c] = triangle(tri);
        if a == b || b == c || [a, b, c].iter().any(|&v| !vertices[v as usize].iter().all(|x| x.is_finite())) {
            continue;
        }
        links[i] = [a, b].map(|v| std::mem::replace(&mut heads[v as usize], i));
    }
    let mut edges = Vec::new();
    for (a, mut i) in heads.into_iter().enumerate() {
        if a % 1024 == 0 && stopped() {
            return Err(Stopped);
        }
        edges.clear();
        while i != usize::MAX {
            let [x, y, z] = triangle(tris[i]);
            if a == x as usize {
                edges.push((y, i, z));
                edges.push((z, i, y));
                i = links[i][0];
            } else {
                edges.push((z, i, x));
                i = links[i][1];
            }
        }
        edges.sort_unstable();
        for uses in edges.chunk_by(|x, y| x.0 == y.0) {
            for (k, &(b, i, c)) in uses.iter().enumerate() {
                for &(_, j, d) in &uses[..k] {
                    if k > 1 && stopped() {
                        return Err(Stopped);
                    }
                    if coords.overlaps([a as u32, b, c, d].map(|v| vertices[v as usize])) && !on_pair(j, i) {
                        return Ok(());
                    }
                }
            }
        }
    }
    Ok(())
}

/// First witness, numbered from one within this target. Keep every previous
/// use of an edge, including at pinches where more than two faces meet.
pub fn folded_faces(mesh: &Mesh, coords: Coordinates, stopped: impl Fn() -> bool) -> Result<Option<[usize; 2]>, Stopped> {
    let mut found = None;
    scan_folds(&mesh.verts, &mesh.tris, coords, stopped, |j, i| {
        found = Some([j + 1, i + 1]);
        false
    })?;
    Ok(found)
}

/// All 0-based triangle indices participating in any positive-area overlap across a shared edge.
pub fn folded_triangles(verts: &[V3], tris: &[[u32; 3]], coords: Coordinates) -> Vec<u32> {
    let mut out = Vec::new();
    let _ = scan_folds(
        verts,
        tris,
        coords,
        || false,
        |j, i| {
            out.push(j as u32);
            out.push(i as u32);
            true
        },
    );
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folded_faces_use_written_precision_and_every_edge_neighbor() {
        let mut m = Mesh { verts: vec![[10., 0., 0.], [0.0001, 0., 0.], [5., 5., 0.], [5., -5., 0.], [5., 2., 0.000001]], tris: vec![[0, 1, 2], [0, 1, 3], [1, 0, 4]] };
        let scan = |m: &Mesh, format| folded_faces(m, format, || false).unwrap();
        assert_eq!(scan(&m, Coordinates::ThreeMf), Some([1, 3]));
        assert_eq!(scan(&m, Coordinates::Stl), None);
        assert_eq!(scan(&m, Coordinates::Binary), None);
        m.verts[4][2] = 0.;
        assert_eq!(scan(&m, Coordinates::Stl), Some([1, 3]));
        m.verts.push([10. + 1e-9, -0., 0.]);
        m.tris[2][1] = 5;
        assert_eq!(scan(&m, Coordinates::Stl), Some([1, 3]));
        assert_eq!(scan(&m, Coordinates::ThreeMf), None);
        assert_eq!(folded_faces(&m, Coordinates::Stl, || true), Err(Stopped));
    }

    #[test]
    fn folded_faces_distinguish_tilted_planes_from_sharp_creases() {
        let mut m = Mesh { verts: vec![[0.; 3], [1., 1., 1.], [2., 3., 4.], [3., 4., 5.]], tris: vec![[0, 1, 2], [1, 0, 3]] };
        assert_eq!(folded_faces(&m, Coordinates::Binary, || false), Ok(Some([1, 2])));
        assert_eq!(folded_triangles(&m.verts, &m.tris, Coordinates::Binary), vec![0, 1]);
        m.verts[3][2] = 5f64.next_up();
        assert_eq!(folded_faces(&m, Coordinates::Binary, || false), Ok(None));
        assert!(folded_triangles(&m.verts, &m.tris, Coordinates::Binary).is_empty());
        m.verts[3] = [0.5; 3];
        assert_eq!(folded_faces(&m, Coordinates::Binary, || false), Ok(None));
        assert!(folded_triangles(&m.verts, &m.tris, Coordinates::Binary).is_empty());
    }
}
