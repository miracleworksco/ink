//! Closing one link (`link`), the box's bodies of fluid (`bodies`), and the reflections.

use super::*;

/// How a link was closed, and what of it the grid does not resolve.
pub(super) struct Closed {
    pub(super) link: Link,
    /// The field's wall along the link where there is one (its fraction),
    /// though the closure may move it.
    pub(super) at: Option<f64>,
    /// The wall was moved (half way: no second fluid node to interpolate
    /// with).
    pub(super) moved: bool,
    /// Moved, but not for a gap or a box face (the node beyond is a port's,
    /// or the link grazes one wall): not warned of.
    pub(super) by_port: bool,
    /// Where along the link (its fraction) a piece neither bounds nor
    /// samples decided, taken as fluid (as sampled).
    pub(super) undecided: Option<f64>,
    /// For a box wall's link, the port (1-based; 0 none) of the cell it
    /// draws from mirrored back across the faces it crosses.
    pub(super) port: u32,
}

/// How the link bringing direction `cj` into fluid node `x` is closed: by
/// the field's wall, where it is reached first along the link from x
/// (searched on `seg`, None where x's block is all fluid), or else by the
/// port whose cell it comes from, or the box face it crosses.
pub(super) fn link(
    x: [i64; 3],
    cj: [i32; 3],
    dims: [usize; 3],
    faces: [[Face; 2]; 3],
    is_fluid: &impl Fn([i64; 3]) -> bool,
    is_contact: &impl Fn([i64; 3]) -> bool,
    port_at: &impl Fn([i64; 3]) -> u32,
    seg: Option<Segment>,
    s: &mut Vec<I>,
    out: &mut Vec<f64>,
) -> Closed {
    let closed = |link, undecided| Closed { link, at: None, moved: false, by_port: false, undecided, port: 0 };
    let to = |o: [i32; 3]| -> [i64; 3] { std::array::from_fn(|a| x[a] + o[a] as i64) };
    let src = to(Link::Pull.source(cj).unwrap());
    // The box faces the link crosses (not periodic ones: those wrap).
    let (mut wall, mut mask, mut free) = (None, 0u32, None);
    let mut resting = false;
    for a in 0..3 {
        let side = if src[a] < 0 {
            0
        } else if src[a] >= dims[a] as i64 {
            1
        } else {
            continue;
        };
        match faces[a][side] {
            Face::Periodic => {}
            Face::Wall => {
                resting = true;
                wall = Some(2 * a + side);
            }
            Face::Moving(_) => wall = wall.or(Some(2 * a + side)),
            Face::Slip => mask |= 1 << a,
            Face::Free(_) => free = free.or(Some(2 * a + side)),
        }
    }
    // A box wall or free-slip face half way along the link closes it unless
    // the field's wall comes first; so does a node closed at a contact
    // (`close_contacts`), solid to its cell's edge.
    let contact = wall.is_none() && mask == 0 && free.is_none() && is_contact(src);
    let reach = if wall.is_none() && mask == 0 && free.is_none() && !contact { 1.0 } else { 0.5 };
    let mut undecided = None;
    if let Some(seg) = &seg
        && let Some(hit) = seg.first_solid(0.0, reach, s, out, &mut undecided)
    {
        // (a wall found within its refinement of half way is half way)
        let q = hit.clamp(Q_MIN, 1.0);
        let q = if (q - 0.5).abs() < 1e-6 { 0.5 } else { q };
        // Below half, the interpolation reads the next node into the fluid
        // (x + c_j, the link to it open). Without one (a gap under two cells
        // across, or a box face behind the node) no closure tried represents
        // the wall: it is taken half way, and
        // reported as moved.
        // (the cell the link bringing -c_j pulls from)
        let next = to(Link::Pull.source(cj.map(|v| -v)).unwrap());
        let ahead = Segment { d: seg.d.map(|v| -v), ..*seg };
        // (the next link's undecided pieces are its own to report)
        let behind = ahead.first_solid(0.0, 1.0, s, out, &mut None);
        if q < 0.5 && !(is_fluid(next) && behind.is_none()) {
            // Not a gap where the node beyond is a port's (outside the
            // lattice), nor where the link grazes a wall the cells resolve,
            // meeting it on both sides of the node (a node by a pipe's
            // wall): two crossings a chord c apart whose normals turn by
            // an angle phi lie on a circle of radius c / (2 sin(phi / 2)),
            // and a wall that turns no faster than one round a passage 3
            // cells across (the warning's own bar) is resolved. A slit
            // between two blocks' corners (normals 90 degrees apart, a
            // cell or so between), a V-groove's flanks or two plates
            // facing each other turn faster, and are gaps.
            let normal = |p: V3| -> V3 {
                let e = 1e-3 * seg.d.iter().map(|v| v * v).sum::<f64>().sqrt();
                let f = |k: usize, sgn: f64| {
                    let mut x = p;
                    x[k] += sgn * e;
                    ink_core::eval::eval_point(seg.tape, seg.ctx, x)
                };
                let g: V3 = std::array::from_fn(|k| f(k, 1.0) - f(k, -1.0));
                let l = g.iter().map(|v| v * v).sum::<f64>().sqrt();
                if l > 0.0 { g.map(|v| v / l) } else { g }
            };
            let grazes = |t2: f64| {
                let (a, b) = (normal(seg.at(q)), normal(ahead.at(t2)));
                let cos = (0..3).map(|k| a[k] * b[k]).sum::<f64>().clamp(-1.0, 1.0);
                let len = seg.d.iter().map(|v| v * v).sum::<f64>().sqrt();
                let h = len / cj.iter().map(|v| (v * v) as f64).sum::<f64>().sqrt();
                let (chord, half) = ((q + t2) * len, 0.5 * cos.acos());
                half.sin() == 0.0 || chord / half.sin() >= 3.0 * h
            };
            let by_port = match behind {
                None => port_at(next) != 0,
                Some(t2) => grazes(t2),
            };
            return Closed { link: Link::Wall(0.5), at: Some(q), moved: true, by_port, undecided, port: 0 };
        }
        return Closed { link: Link::Wall(q as f32), at: Some(q), moved: false, by_port: false, undecided, port: 0 };
    }
    if contact {
        return Closed { link: Link::Wall(0.5), at: Some(0.5), moved: false, by_port: false, undecided, port: 0 };
    }
    if wall.is_none() && mask == 0 && free.is_none() && port_at(src) != 0 {
        return closed(Link::Port(port_at(src)), undecided);
    }
    if let Some(f) = wall {
        // where a moving wall meets a resting one, the link rests
        let link = if resting { Link::Face((0..6).find(|f| faces[f / 2][f % 2] == Face::Wall && crossed(src, dims, *f)).unwrap()) } else { Link::Face(f) };
        // the cell it draws from mirrored back across the faces it crosses
        // (as a slip face's link draws)
        let across = (0..3).filter(|&a| (src[a] < 0 || src[a] >= dims[a] as i64) && faces[a][0] != Face::Periodic).fold(0, |m, a| m | 1 << a);
        let port = port_at(to(Link::Slip(across).source(cj).unwrap()));
        return Closed { link, at: None, moved: false, by_port: false, undecided, port };
    }
    if let Some(f) = free {
        // from the free stream (a wall face it also crosses closes it first)
        return closed(Link::Free(f), undecided);
    }
    if mask != 0 {
        // reflected off the slip faces: from the node shifted along the
        // other axes only (if that is fluid)
        let from = to(Link::Slip(mask).source(cj).unwrap());
        // (reflected from a port's cell, the port's)
        let link = if is_fluid(from) {
            Link::Slip(mask)
        } else if port_at(from) != 0 {
            Link::Port(port_at(from))
        } else {
            Link::Bounce
        };
        return closed(link, undecided);
    }
    if !is_fluid(src) {
        // the field is solid at the far node, a wall the search did not see
        // (its block all fluid but this node's neighbour): closed at the far
        // end, where along the link not known
        return Closed { link: Link::Wall(1.0), at: None, moved: false, by_port: false, undecided, port: 0 };
    }
    closed(Link::Pull, undecided)
}

/// Whether a link to `src` crosses face f.
fn crossed(src: [i64; 3], dims: [usize; 3], f: usize) -> bool {
    let (a, side) = (f / 2, f % 2);
    if side == 0 { src[a] < 0 } else { src[a] >= dims[a] as i64 }
}

/// The connected bodies of fluid: nodes joined by open links (pulled, or
/// reflected off a free-slip face), found by union-find over all cells at
/// once.
pub(super) fn bodies(kind: &[u32], rec: &Records, dims: [usize; 3], faces: [[Face; 2]; 3], periodic: [bool; 3], forced: bool) -> Bodies {
    let n = kind.len();
    let parent: Vec<AtomicU32> = (0..n as u32).map(AtomicU32::new).collect();
    let find = |mut x: u32| -> u32 {
        loop {
            let p = parent[x as usize].load(Relaxed);
            if p == x {
                return x;
            }
            let g = parent[p as usize].load(Relaxed);
            let _ = parent[x as usize].compare_exchange(p, g, Relaxed, Relaxed);
            x = g;
        }
    };
    let union = |a: u32, b: u32| loop {
        let (ra, rb) = (find(a), find(b));
        if ra == rb {
            return;
        }
        let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
        if parent[hi as usize].compare_exchange(hi, lo, Relaxed, Relaxed).is_ok() {
            return;
        }
    };
    (0..n).into_par_iter().for_each(|id| {
        let k = kind[id];
        if k & 3 == SOLID {
            return;
        }
        let c = ijk(id, dims).map(|v| v as i64);
        for j in (1..Q).step_by(2) {
            let code = if k & 3 == BOUNDARY { rec.q[j][(k >> 2) as usize] } else { 0.0 };
            let Some(o) = Link::from_code(code).source(C[j]) else { continue };
            let to: [i64; 3] = std::array::from_fn(|a| c[a] + o[a] as i64);
            if let Some(to) = wrapped_index(to, dims, periodic) {
                union(id as u32, to as u32);
            }
        }
    });
    // a body's root is its first cell (unions link the later root under
    // the earlier), labelled before the rest of it
    let roots: Vec<u32> = (0..n as u32).into_par_iter().map(|id| if kind[id as usize] & 3 == SOLID { u32::MAX } else { find(id) }).collect();
    let mut label = vec![u32::MAX; n];
    let mut cells = vec![];
    for id in 0..n {
        let r = roots[id];
        if r == u32::MAX {
            continue;
        }
        let b = if r as usize == id {
            cells.push(0);
            cells.len() as u32 - 1
        } else {
            label[r as usize]
        };
        cells[b as usize] += 1;
        label[id] = b;
    }
    let mut driven = vec![forced; cells.len()];
    let mut moved = vec![false; cells.len()];
    let moving: Vec<f32> = (0..6)
        .filter(|f| matches!(faces[f / 2][f % 2], Face::Moving(u) if u.iter().any(|v| *v != 0.0)))
        .map(|f| Link::Face(f).code())
        .chain((0..6).filter(|f| matches!(faces[f / 2][f % 2], Face::Free(_))).map(|f| Link::Free(f).code()))
        .collect();
    for r in 0..rec.len() {
        let b = label[rec.cell[r] as usize] as usize;
        let m = (1..Q).any(|j| moving.contains(&rec.q[j][r]));
        moved[b] |= m;
        if rec.port[r] != 0 || m {
            driven[b] = true;
        }
    }
    Bodies { label, cells, driven, moved }
}

/// The direction reflected off the axes in `mask`.
pub fn reflect(j: usize, mask: u32) -> usize {
    let c = C[j];
    dir(std::array::from_fn(|a| if mask & (1 << a) != 0 { -c[a] } else { c[a] }))
}
