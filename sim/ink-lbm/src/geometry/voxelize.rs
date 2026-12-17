//! Marking the cells and closing their links: `voxelize`, and the contacts it closes.

use super::*;

/// Where the grid falls short: the count of links, and where the first is.
#[derive(Default, Clone, Copy)]
struct Shortfall {
    links: usize,
    /// The node, and (for moved walls) the field's wall's distance from it
    /// (mm).
    first: Option<(usize, f64)>,
}

impl Shortfall {
    fn add(&mut self, id: usize, d: f64) {
        self.links += 1;
        if self.first.is_none_or(|(i, _)| id < i) {
            self.first = Some((id, d));
        }
    }
    fn merge(&mut self, o: Shortfall) {
        self.links += o.links;
        if let Some((id, d)) = o.first {
            self.links -= 1;
            self.add(id, d);
        }
    }
}

/// Mark the cells of `dims` nodes from `lo` at spacing `h`: the fluid where
/// `fluid` < 0 and no port's region is (a port's cells are outside the
/// lattice: the links from them into the fluid are closed by the port),
/// box faces as given. `forced`: a body force acts (every body is driven).
pub fn voxelize(
    fluid: &Tape,
    ports: &[(&str, &Tape)],
    lo: V3,
    h: f64,
    dims: [usize; 3],
    faces: [[Face; 2]; 3],
    walls: [[bool; 2]; 3],
    motions: &[crate::WallMotion],
    forced: bool,
    ctx: &Ctx,
) -> Result<Voxels, Error> {
    let [nx, ny, nz] = dims;
    let n = nx * ny * nz;
    let periodic: [bool; 3] = std::array::from_fn(|a| faces[a][0] == Face::Periodic);
    let dom = Domain { lo, size: std::array::from_fn(|a| dims[a] as f64 * h), periodic };
    let blocks = Blocks::classify(fluid, ctx, dom, h, dims);
    let mut is_fluid_cell = blocks.inside(ctx, lo, h, dims);
    let contacts = close_contacts(fluid, &mut is_fluid_cell, dims, faces, walls, motions, lo, h, ctx);
    if !is_fluid_cell.contains(&true) {
        return Err(Error::Setup("the flow shape has no fluid inside its bounds".into()));
    }
    // ports: fluid nodes in their regions
    let mut port_of = vec![0u32; n];
    let overlap = |a: u32, b: usize, id: usize| {
        let at = node(lo, h, ijk(id, dims));
        Error::Setup(format!("ports '{}' and '{}' overlap (both hold the fluid at {at:?}): a port's region must not reach another's", ports[a as usize - 1].0, ports[b].0))
    };
    for (k, (_, region)) in ports.iter().enumerate() {
        let inr = Blocks::classify(region, ctx, dom, h, dims).inside(ctx, lo, h, dims);
        for id in 0..n {
            if inr[id] && is_fluid_cell[id] {
                if port_of[id] != 0 {
                    return Err(overlap(port_of[id], k, id));
                }
                port_of[id] = k as u32 + 1;
            }
        }
    }
    let field_fluid = is_fluid_cell;
    // Twice at most: a port whose region's fluid holds no node next to a
    // node (`thin_port_nodes`) takes that node, and the links are found again.
    let mut again = !ports.is_empty();
    let (fluid_cells, kind, rec, thin, moved, unresolved) = loop {
        // the lattice's fluid: the field's, less the ports'
        let mut is_fluid_cell = field_fluid.clone();
        for (f, p) in is_fluid_cell.iter_mut().zip(&port_of) {
            *f &= *p == 0;
        }
        let fluid_cells = is_fluid_cell.iter().filter(|f| **f).count();
        let cell_at = |c| wrapped_index(c, dims, periodic);
        let is_fluid = |c: [i64; 3]| cell_at(c).is_some_and(|id| is_fluid_cell[id]);
        let port_at = |c: [i64; 3]| cell_at(c).map_or(0, |id| port_of[id]);
        let is_contact = |c: [i64; 3]| cell_at(c).is_some_and(|id| contacts.binary_search_by_key(&(id as u32), |p| p.0).is_ok());
        let mut kind = vec![0u32; n];
        let mut rec = Records { q: vec![Vec::new(); Q], ..Default::default() };
        // links through solid thinner than a cell between two fluid nodes; walls
        // moved; links closed where the search could not decide
        let (mut thin, mut moved, mut unresolved) = (Shortfall::default(), Shortfall::default(), Shortfall::default());
        type Row = (u32, Option<([f32; Q], [u32; Q], f32, Vec<(u8, f32)>)>, [Shortfall; 3]);
        for z in 0..nz {
            let rows: Vec<Row> = (0..nx * ny)
                .into_par_iter()
                .map_init(
                    || (Vec::new(), Vec::new()),
                    |(s, out), l| {
                        let c = [l % nx, l / nx, z];
                        let id = l + nx * ny * z;
                        let mut short = [Shortfall::default(); 3];
                        if !is_fluid_cell[id] {
                            return (SOLID, None, short);
                        }
                        let x = c.map(|v| v as i64);
                        // a node whose block is all fluid has no field wall on
                        // any of its links
                        let walled = blocks.class(c) != Class::In;
                        let near = blocks.near(c);
                        let mut codes = [0f32; Q];
                        // per link, a box wall's mirrored port (`Closed::port`)
                        let mut mirror = [0u32; Q];
                        // the nearest wall crossing along a link (cells), and
                        // whether any link meets a wall of the field
                        let (mut reach, mut walls) = (f64::INFINITY, false);
                        // the links whose wall was moved: where they meet it
                        let mut true_at = vec![];
                        for (j, cj) in C.iter().enumerate().skip(1) {
                            let seg = walled.then(|| Segment { tape: near, ctx, dom, p0: node(lo, h, c), d: cj.map(|v| -v as f64 * h) });
                            let k = link(x, *cj, dims, faces, &is_fluid, &is_contact, &port_at, seg, s, out);
                            let len = cj.iter().map(|v| (v * v) as f64).sum::<f64>().sqrt() * h;
                            let o = Link::Pull.source(*cj).unwrap();
                            let src: [i64; 3] = std::array::from_fn(|a| x[a] + o[a] as i64);
                            if k.at.is_some() && (0..3).all(|a| periodic[a] || (0..dims[a] as i64).contains(&src[a])) && is_fluid(src) {
                                short[0].add(id, 0.0);
                            }
                            if k.moved {
                                if !k.by_port {
                                    short[1].add(id, k.at.unwrap() * len);
                                }
                                true_at.push((j as u8, k.at.unwrap() as f32));
                            }
                            if let Some(t) = k.undecided {
                                short[2].add(id, t * len);
                            }
                            if let Link::Wall(_) = k.link {
                                walls = true;
                                if let Some(t) = k.at {
                                    reach = reach.min(t * len / h);
                                }
                            }
                            codes[j] = k.link.code();
                            mirror[j] = k.port;
                        }
                        let reach = if !walls {
                            0.0
                        } else if reach.is_finite() {
                            reach as f32
                        } else {
                            f32::NAN
                        };
                        if codes[1..].iter().all(|q| *q == 0.0) { (FLUID, None, short) } else { (BOUNDARY, Some((codes, mirror, reach, true_at)), short) }
                    },
                )
                .collect();
            for (l, (k, codes, short)) in rows.into_iter().enumerate() {
                let id = l + nx * ny * z;
                kind[id] = k;
                thin.merge(short[0]);
                moved.merge(short[1]);
                unresolved.merge(short[2]);
                if let Some((codes, mirror, wall_d, true_at)) = codes {
                    let r = rec.len();
                    if r >= 1 << 30 {
                        return Err(Error::Setup("over 2^30 cells next to walls or in ports: coarsen the grid".into()));
                    }
                    rec.moved.extend(true_at.into_iter().map(|(j, t)| ((r as u64) << 5 | j as u64, t)));
                    kind[id] |= (r as u32) << 2;
                    rec.cell.push(id as u32);
                    rec.wall_reach.push(wall_d);
                    // the port its links reach: one (a node between two ports
                    // would answer for both)
                    let mut reach = codes[1..].iter().filter(|q| **q <= -100.0).map(|q| (-q - 100.0) as u32);
                    let p = reach.next().unwrap_or(0);
                    if let Some(o) = reach.find(|o| *o != p) {
                        let at = node(lo, h, ijk(id, dims));
                        return Err(Error::Setup(format!(
                            "ports '{}' and '{}' are one cell apart (the node at {at:?} meets both): keep ports two cells or more apart",
                            ports[p as usize - 1].0,
                            ports[o as usize - 1].0
                        )));
                    }
                    rec.port.push(p);
                    // (bit 0: a wall link of the field, whose node's stress the
                    // collision keeps: `shader::wall_stress`)
                    let walled = (wall_d != 0.0) as u32;
                    rec.wall_port.push((1..Q).filter(|&j| p != 0 && mirror[j] == p).fold(walled, |m, j| m | 1 << j));
                    for (j, q) in codes.iter().enumerate().skip(1) {
                        rec.q[j].push(*q);
                    }
                }
            }
        }
        if again {
            again = false;
            let extra = thin_port_nodes(fluid, ports, ctx, lo, h, dims, periodic, &rec, &port_of, &overlap)?;
            if !extra.is_empty() {
                for (id, k) in extra {
                    port_of[id] = k;
                }
                continue;
            }
        }
        break (fluid_cells, kind, rec, thin, moved, unresolved);
    };
    for (k, (name, _)) in ports.iter().enumerate() {
        if !port_of.contains(&(k as u32 + 1)) {
            return Err(Error::Setup(format!(
                "port '{name}' touches no fluid: no lattice node in its region is fluid (the nodes lie {h} mm apart, the first half a cell in \
                 from the lattice's faces, and a node on the region's surface is not in it), and no link of a fluid node passes through its \
                 region's fluid to the wall or face that closes it: make the region reach the fluid"
            )));
        }
        if !rec.port.contains(&(k as u32 + 1)) {
            return Err(Error::Setup(format!(
                "port '{name}' meets no fluid: no link reaches its region from fluid outside it (a port is a region at the end of a passage, not all of it)"
            )));
        }
    }
    let bodies = bodies(&kind, &rec, dims, faces, periodic, forced);
    let at = |id: usize| node(lo, h, ijk(id, dims)).map(|v| (v * 1e4).round() / 1e4);
    let mut warnings = vec![];
    if let Some((id, _)) = thin.first {
        warnings.push(format!(
            "{} links cross solid thinner than a cell ({h} mm) between two fluid nodes (the first from the node at {:?}): the walls \
             hold the flow back, but their thickness is not resolved (resolve solids with 2 cells or more)",
            thin.links,
            at(id)
        ));
    }
    if let Some((id, d)) = moved.first {
        warnings.push(format!(
            "{} links had their wall moved: the field's wall is nearer the node than half a link (at the node at {:?}, {d:.4} mm \
             along the link) with no fluid node beyond the node to interpolate with (a gap under two cells, or a wall facing a box \
             face), so it was taken half a link out instead. The flow there is not resolved (resolve gaps with 3 cells or more)",
            moved.links,
            at(id)
        ));
    }
    if let Some((id, d)) = unresolved.first {
        warnings.push(format!(
            "{} links cross a piece under 1/{} of a link that the field's bounds could not decide and its samples found no solid in \
             (the first from the node at {:?}, {d:.6} mm along it): taken as fluid, as sampled. Neither a wall nor a passage was \
             shown there: a solid thinner than the piece would be missed",
            unresolved.links,
            1u32 << DEPTH,
            at(id)
        ));
    }
    if let Some(&(first, _)) = contacts.first() {
        let id = first as usize;
        warnings.push(format!(
            "{} nodes closed where a wall of the field touches a box face and does not move rigidly with it ({:.3} mm2 of \
             the face, the first at {:?}): one across between the face and the wall in the contact's wedge, the lattice \
             cannot carry them, so the contact is a step {h} mm deep; car-aero CFD steps a rotating wheel's contact so but \
             by 0.003-0.009 of its diameter, and a step's size changed a wheel's lift by up to half: the force on what \
             touches the face carries this step's error at coarse cells: a derby wheel 32 mm across at 3.8 m/s \
             read 2.33, 2.53 and 2.49 mN still and 3.32, 2.94 and 2.78 mN rolling, on contact cells of 1, 0.5 and 0.25 mm",
            contacts.len(),
            contacts.len() as f64 * h * h,
            node(lo, h, ijk(id, dims))
        ));
    }
    Ok(Voxels { dims, periodic, kind, port: port_of, rec, fluid_cells, bodies, warnings, contacts, profile: vec![] })
}

/// Closes the contacts the lattice cannot carry, on a box face that is a
/// wall, resting (`Face::Wall`, where `walls` says it is the box's: a
/// refined level's sides where levels meet are walls nothing reaches) or
/// moving (`Face::Moving`). A node of the first row whose next node inward
/// is solid lies one across between the face and a wall of the field; it is
/// closed where it lies in the wedge of a contact whose wall does not move
/// rigidly with the face:
///
/// - a contact: a run of first-row nodes the field holds solid (each one of
///   the eight neighbours of the next in the face's plane) with some cell
///   where the field is solid on the face itself (searched by intervals over
///   the cell's square of the face, so a line contact between nodes counts),
///   not a wall half a cell up that the floor runs under;
/// - not rigidly with it: the wall's motion (that of the first motion whose
///   region holds its node, `motions`, else rest) is not the face's
///   translation along it (`crate::moves_at`, as `crate::rides` judges): a
///   still wheel on a rolling road slides, a rolling one's tread meets the
///   floor at its speed but parts from it along the wedge; a rail riding a
///   moving floor, or a body at rest on a face at rest, is left open;
/// - the wedge: from the nodes beside such a contact, the wall above
///   them owned as the contact's (the same region, or none), on to their
///   neighbours while the wall rises away from the contact (its crossing
///   above them, found by bisection, higher than the last's), as the gap
///   between a wheel and the floor opens; a flat clearance joined to a
///   contact (a plate on a foot) is not followed.
///
/// Returns each node closed with the node inward of it, in order of cell.
///
/// Such a node is one across between two walls moving past each other:
/// under a still wheel touching a rolling road a row of them read hundreds
/// of Pa across the stream (30 times its dynamic pressure), their sign set
/// by where the wheel's sides fell among the cells, so a mirror-symmetric
/// derby car read a side force as large as its drag; with the face where the fluid begins, a wheel 16
/// mm in radius on 1 mm cells has three of them each side of its contact,
/// and closing only the nearest left the rest to diverge. Closed, the
/// contact is a patch at the cells' scale, as car-aero CFD steps or
/// flattens a tyre's contact (Diasinos, Barber and Doig 2015; Malizia and
/// Blocken 2020: rotating wheels, their contact stepped, by 0.003-0.009 of
/// the diameter and 2.5-15 mm on a 700 mm wheel; a cell here is 0.03 of a
/// 32 mm wheel at 1 mm: its error, measured, moved the wheel's drag 7-10%
/// as its contact cells halved, `a_touching_wheels_drag_follows_its_contact_cells`). A
/// rolling contact is closed so too: left open, its wedge ahead, the floor
/// and the descending tread both dragging air into a row one node across,
/// jetted it back along the floor at half the lattice's sound and diverged
/// (a derby wheel at two placements in five, a rolling derby car at two of
/// three). A clearance touching nothing is left to the gap
/// level (`refine::gap_level`), which refines the nodes closed too. The
/// patch's links move with the wall along its faces only
/// (`crate::motion_of`).
pub(super) fn close_contacts(
    field: &Tape,
    fluid: &mut [bool],
    dims: [usize; 3],
    faces: [[Face; 2]; 3],
    walls: [[bool; 2]; 3],
    motions: &[crate::WallMotion],
    lo: V3,
    h: f64,
    ctx: &Ctx,
) -> Vec<(u32, u32)> {
    let [nx, ny, _] = dims;
    let mut out: Vec<(u32, u32)> = vec![];
    for a in 0..3 {
        if dims[a] < 2 {
            continue;
        }
        for side in 0..2 {
            let uf = match faces[a][side] {
                Face::Moving(u) => u,
                Face::Wall if walls[a][side] => [0.0; 3],
                _ => continue,
            };
            let plane = lo[a] + if side == 0 { 0.0 } else { dims[a] as f64 * h };
            let (b, c) = ((a + 1) % 3, (a + 2) % 3);
            let (row, next) = if side == 0 { (0, 1) } else { (dims[a] - 1, dims[a] - 2) };
            let (mb, mc) = (dims[b], dims[c]);
            let at = |k: usize, i: usize| {
                let mut p = [0; 3];
                (p[a], p[b], p[c]) = (k, i % mb, i / mb);
                p[0] + nx * (p[1] + ny * p[2])
            };
            let pos = |k: usize, i: usize| {
                let mut p = [0; 3];
                (p[a], p[b], p[c]) = (k, i % mb, i / mb);
                node(lo, h, p)
            };
            let near = |i: usize| {
                let (u, w) = ((i % mb) as i64, (i / mb) as i64);
                (-1i64..=1)
                    .flat_map(move |dw| (-1i64..=1).map(move |du| (u + du, w + dw)))
                    .filter(move |&(uu, ww)| (uu, ww) != (u, w) && (0..mb as i64).contains(&uu) && (0..mc as i64).contains(&ww))
                    .map(move |(uu, ww)| uu as usize + mb * ww as usize)
            };
            let gap = |i: usize| fluid[at(row, i)] && !fluid[at(next, i)];
            let solid = |i: usize| !fluid[at(row, i)];
            let gaps: Vec<usize> = (0..mb * mc).filter(|&i| gap(i)).collect();
            if gaps.is_empty() {
                continue;
            }
            // the first-row solid nodes beside them, and the runs they lie in
            let mut run = vec![u32::MAX; mb * mc];
            let mut runs: Vec<Vec<usize>> = vec![];
            for &g in &gaps {
                for s0 in near(g).filter(|&n| solid(n)) {
                    if run[s0] != u32::MAX {
                        continue;
                    }
                    let id = runs.len() as u32;
                    let (mut todo, mut cells) = (vec![s0], vec![]);
                    run[s0] = id;
                    while let Some(k) = todo.pop() {
                        cells.push(k);
                        for n in near(k) {
                            if solid(n) && run[n] == u32::MAX {
                                run[n] = id;
                                todo.push(n);
                            }
                        }
                    }
                    runs.push(cells);
                }
            }
            // a run is a contact where the field is solid on the face itself
            let touches = |i: usize| {
                let x = pos(row, i);
                let mut todo = vec![(x[b] - h / 2.0, x[c] - h / 2.0, h)];
                while let Some((u0, w0, d)) = todo.pop() {
                    let mut bx = [I::new(plane, plane); 3];
                    bx[b] = I::new(u0, u0 + d);
                    bx[c] = I::new(w0, w0 + d);
                    let f = eval_interval(field, ctx, bx, None);
                    if f.lo >= 0.0 || (f.hi >= 0.0 && d <= h / 256.0) {
                        return true;
                    }
                    if f.hi >= 0.0 {
                        let e = d / 2.0;
                        todo.extend([(u0, w0, e), (u0 + e, w0, e), (u0, w0 + e, e), (u0 + e, w0 + e, e)]);
                    }
                }
                false
            };
            let contact: Vec<bool> = runs.par_iter().map(|cells| cells.iter().any(|&i| touches(i))).collect();
            // the walls' owners: at the gap nodes' nodes inward and at the
            // contacts' nodes
            let probes: Vec<(usize, usize)> =
                gaps.iter().map(|&g| (next, g)).chain((0..runs.len()).filter(|&r| contact[r]).flat_map(|r| runs[r].iter().map(|&i| (row, i)))).collect();
            let pts: Vec<V3> = probes.iter().map(|&(k, i)| pos(k, i)).collect();
            let mut owner: Vec<Option<usize>> = vec![None; pts.len()];
            let mut v = vec![];
            for (m, mo) in motions.iter().enumerate() {
                sample(&mo.region, ctx, &pts, &mut v);
                for (k, f) in v.iter().enumerate() {
                    if owner[k].is_none() && inside(*f) {
                        owner[k] = Some(m);
                    }
                }
            }
            // (the wall moves against the face: rolling, a spin's speed
            // parting from the floor's along the wedge, or sliding; not
            // riding along with it, nor both at rest)
            let moves: Vec<bool> = owner.iter().map(|o| o.map_or(uf != [0.0; 3], |m| !crate::moves_at(&motions[m], uf, h, Some(a)))).collect();
            let at_probe: std::collections::HashMap<(usize, usize), usize> = probes.iter().enumerate().map(|(k, &p)| (p, k)).collect();
            let gk = |i: usize| at_probe[&(next, i)];
            // where the wall above each gap node crosses, up from the face
            let mut t = vec![(0.0f64, 1.0f64); gaps.len()];
            let ends: Vec<(V3, V3)> = gaps.iter().map(|&g| (pos(row, g), pos(next, g))).collect();
            for _ in 0..12 {
                let mid: Vec<V3> = t.iter().zip(&ends).map(|((t0, t1), (p, q))| std::array::from_fn(|i| p[i] + (t0 + t1) / 2.0 * (q[i] - p[i]))).collect();
                sample(field, ctx, &mid, &mut v);
                for (k, f) in v.iter().enumerate() {
                    let m = (t[k].0 + t[k].1) / 2.0;
                    if inside(*f) { t[k].0 = m } else { t[k].1 = m }
                }
            }
            let mut height = vec![f64::NAN; mb * mc];
            for (k, &g) in gaps.iter().enumerate() {
                height[g] = (0.5 + (t[k].0 + t[k].1) / 2.0) * h;
            }
            // per face node: 1 a gap node whose wall moves against the face,
            // 2 closed
            let mut state = vec![0u8; mb * mc];
            for &g in &gaps {
                if moves[gk(g)] {
                    state[g] = 1;
                }
            }
            let mut todo: Vec<usize> = gaps
                .iter()
                .copied()
                .filter(|&g| {
                    state[g] == 1
                        && near(g).any(|n| {
                            solid(n) && contact[run[n] as usize] && {
                                let k = at_probe[&(row, n)];
                                owner[k] == owner[gk(g)]
                            }
                        })
                })
                .collect();
            for &g in &todo {
                state[g] = 2;
            }
            while let Some(k) = todo.pop() {
                for n in near(k) {
                    if state[n] == 1 && owner[gk(n)] == owner[gk(k)] && height[n] > height[k] + h / 256.0 {
                        state[n] = 2;
                        todo.push(n);
                    }
                }
            }
            for g in gaps {
                if state[g] == 2 {
                    out.push((at(row, g) as u32, at(next, g) as u32));
                }
            }
        }
    }
    for &(id, _) in &out {
        fluid[id as usize] = false;
    }
    out.sort_unstable();
    out.dedup_by_key(|p| p.0);
    out
}
