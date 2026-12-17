//! The connected bodies of fluid and their sections, and the grid's nodes and wrapping.

use super::*;

/// One connected piece of a port's section, where the port's cells meet
/// fluid outside it across open links along the axes: its oriented area
/// (the sum of its faces' areas times their normals out of the port, mm^2:
/// a staircase counts as the surface it steps along) and its faces.
#[derive(Clone, Debug)]
pub struct Section {
    /// The port, 0-based.
    pub port: usize,
    pub oriented: V3,
    pub faces: usize,
    /// The port's records in the piece (its staircase's corners too, joined
    /// by open axis links).
    pub records: Vec<usize>,
}

impl Section {
    /// The size of its oriented area (mm^2).
    pub fn area(&self) -> f64 {
        ink_core::v3::norm(self.oriented)
    }
    /// Its faces' summed area (mm^2).
    pub fn faces_area(&self, h: f64) -> f64 {
        self.faces as f64 * h * h
    }
    /// Its oriented area is under half its faces': a piece that closes on
    /// itself (round a port inside the passage) is no cut across a passage.
    pub fn closed(&self, h: f64) -> bool {
        self.area() < 0.5 * self.faces_area(h)
    }
}

/// The ports' sections: the faces between a port's cells and the fluid
/// cells its links along the axes reach (unwalled), in connected pieces
/// (the cells either side of a face, and the port's nodes joined by an
/// open axis link, are one piece), with the port's records in each.
pub fn sections(vox: &Voxels, h: f64, periodic: [bool; 3]) -> Vec<Section> {
    let dims = vox.dims;
    type Parents = std::collections::HashMap<u32, u32>;
    fn find(p: &mut Parents, x: u32) -> u32 {
        let mut r = x;
        while let Some(&q) = p.get(&r) {
            if q == r {
                break;
            }
            r = q;
        }
        p.insert(x, r);
        r
    }
    let union = |p: &mut Parents, a: u32, b: u32| {
        p.entry(a).or_insert(a);
        p.entry(b).or_insert(b);
        let (ra, rb) = (find(p, a), find(p, b));
        if ra != rb {
            p.insert(ra, rb);
        }
    };
    let step = |id: usize, a: usize, d: i64| -> Option<usize> {
        let mut c = ijk(id, dims).map(|v| v as i64);
        c[a] += d;
        wrapped_index(c, dims, periodic)
    };
    let mut parent = Parents::new();
    // (port, axis, sign of the normal out of the port, fluid cell)
    let mut faces = vec![];
    for (r, &cell) in vox.rec.cell.iter().enumerate() {
        let p = vox.rec.port[r];
        if p == 0 {
            continue;
        }
        let id = cell as usize;
        // every node the port's links reach, a corner too
        parent.entry(cell).or_insert(cell);
        for a in 0..3 {
            for d in [-1i64, 1] {
                // the link from the port's cell at id + d e_a brings c_j = -d e_a
                let mut cj = [0i32; 3];
                cj[a] = -d as i32;
                if vox.rec.q[dir(cj)][r] == Link::Port(p).code()
                    && let Some(n) = step(id, a, d)
                {
                    faces.push((p as usize - 1, a, -d as f64, id as u32));
                    union(&mut parent, id as u32, n as u32);
                }
            }
        }
    }
    let touched: Vec<u32> = parent.keys().copied().collect();
    for &t in &touched {
        for a in 0..3 {
            // the link into n = t + e_a from t brings c_j = e_a
            let mut cj = [0i32; 3];
            cj[a] = 1;
            if let Some(n) = step(t as usize, a, 1)
                && parent.contains_key(&(n as u32))
                && vox.pulled(n, dir(cj))
            {
                union(&mut parent, t, n as u32);
            }
        }
    }
    let mut pieces: Vec<((usize, u32), Section)> = vec![];
    for (p, a, d, cell) in faces {
        let key = (p, find(&mut parent, cell));
        let i = match pieces.iter().position(|(k, _)| *k == key) {
            Some(i) => i,
            None => {
                pieces.push((key, Section { port: p, oriented: [0.0; 3], faces: 0, records: vec![] }));
                pieces.len() - 1
            }
        };
        pieces[i].1.oriented[a] += d * h * h;
        pieces[i].1.faces += 1;
    }
    for (r, &cell) in vox.rec.cell.iter().enumerate() {
        let p = vox.rec.port[r];
        if p == 0 {
            continue;
        }
        let key = (p as usize - 1, find(&mut parent, cell));
        if let Some((_, s)) = pieces.iter_mut().find(|(k, _)| *k == key) {
            s.records.push(r);
        }
    }
    pieces.into_iter().map(|(_, s)| s).collect()
}

pub fn node(lo: V3, h: f64, c: [usize; 3]) -> V3 {
    std::array::from_fn(|a| lo[a] + (c[a] as f64 + 0.5) * h)
}

/// Coordinate `c` on an axis of `n` nodes: wrapped if periodic, None if
/// outside.
pub(super) fn wrap(c: i64, n: usize, periodic: bool) -> Option<usize> {
    let n = n as i64;
    if (0..n).contains(&c) {
        Some(c as usize)
    } else if periodic {
        Some(c.rem_euclid(n) as usize)
    } else {
        None
    }
}

/// Cell at signed coordinates, with periodic axes wrapped and coordinates past other edges rejected.
pub(crate) fn wrapped_index(c: [i64; 3], dims: [usize; 3], periodic: [bool; 3]) -> Option<usize> {
    let x = wrap(c[0], dims[0], periodic[0])?;
    let y = wrap(c[1], dims[1], periodic[1])?;
    let z = wrap(c[2], dims[2], periodic[2])?;
    Some(index([x, y, z], dims))
}
