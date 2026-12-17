//! The wall law's layer, the solids' bounds, and the nodes a thin port reaches.

use super::*;

/// The wall law's layer (`shader::collide`): per cell within it, the law
/// node whose wall it lies over (its record + 1; 0 none) and its distance
/// from that wall (cells): the law nodes themselves, and the nodes along
/// their walls' normals (the lattice direction nearest it, as the law
/// samples) out to one past the node the law samples, the first three
/// nodes off the wall; a cell two walls claim takes the nearer. None where
/// no wall takes the law.
pub fn wall_layer(vox: &Voxels) -> Option<(Vec<u32>, Vec<f32>)> {
    let rec = &vox.rec;
    if !rec.law.iter().any(|l| l.is_some()) {
        return None;
    }
    let n = vox.kind.len();
    let (mut node, mut dist) = (vec![0u32; n], vec![f32::INFINITY; n]);
    for (r, l) in rec.law.iter().enumerate() {
        let Some(l) = l else { continue };
        let id = rec.cell[r] as usize;
        let c0 = ijk(id, vox.dims);
        let step: f64 = (0..3).map(|a| C[l.dir][a] as f64 * l.n[a]).sum();
        for m in 0..3i64 {
            let c = std::array::from_fn(|a| c0[a] as i64 + m * C[l.dir][a] as i64);
            let Some(k) = wrapped_index(c, vox.dims, vox.periodic) else { break };
            if vox.kind[k] & 3 == SOLID {
                break;
            }
            let d = (l.y[0] + m as f64 * step) as f32;
            if d < dist[k] {
                (node[k], dist[k]) = (r as u32 + 1, d);
            }
        }
    }
    // Keep the sigma model past the 3-node wall layer: Smagorinsky C_s = 0.20 in
    // the bulk relaminarized coarse turbulent pipes when the wall cap no longer
    // injected artificial roughness.
    Some((node, dist))
}

/// Where the field is not fluid inside the box (lo, cells of size h, dims):
/// the hull of the BLOCK^3 blocks its interval bounds do not show wholly
/// fluid (the solid, and the blocks a wall crosses), in the box's own
/// coordinates; None if it is fluid throughout. Conservative: a block
/// counted is at most one block bigger than the solid in it. What decides
/// where the lattice is refined (`refine`).
///
/// Solid whose walls ride the free stream is left out: the walls'
/// motions are `motions` (region, whether it rides: `crate::rides`), and
/// a point takes the first whose region holds it (as `motion_of`'s
/// crossings do). A block counts unless its bounds show that every solid
/// point in it takes a riding motion: the regions in order, the first that
/// may hold a part of it and does not ride counts it, the first that holds
/// all of it decides; one that rides and holds a part of it is decided in
/// eighths, to `SPLITS` halvings past a cell (a rail's region a margin
/// round it, its surface's cells partly out of it: so a rail is not
/// refined round, while a still body beside it, or held first by a still
/// region, is), and counted where still undecided.
pub fn solid_bounds(fluid: &Tape, motions: &[(&Tape, bool)], lo: V3, h: f64, dims: [usize; 3], faces: [[Face; 2]; 3], ctx: &Ctx) -> Option<(V3, V3)> {
    let periodic: [bool; 3] = std::array::from_fn(|a| faces[a][0] == Face::Periodic);
    let dom = Domain { lo, size: std::array::from_fn(|a| dims[a] as f64 * h), periodic };
    let blocks = Blocks::classify(fluid, ctx, dom, h, dims);
    let nb = blocks.nb;
    let (mut a, mut b) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    let riding = motions.iter().any(|m| m.1);
    let solid: Vec<bool> = blocks
        .class
        .par_iter()
        .enumerate()
        .map(|(k, c)| {
            if *c == Class::In {
                return false;
            }
            if !riding {
                return true;
            }
            let c0 = [k % nb[0], (k / nb[0]) % nb[1], k / (nb[0] * nb[1])].map(|v| v * BLOCK);
            let b: [I; 3] = std::array::from_fn(|ax| I::new(lo[ax] + c0[ax] as f64 * h, lo[ax] + ((c0[ax] + BLOCK).min(dims[ax])) as f64 * h));
            // (a block is BLOCK cells, 2^3 of them)
            counted(fluid, motions, ctx, b, 3 + SPLITS)
        })
        .collect();
    for k in (0..solid.len()).filter(|&k| solid[k]) {
        let ijk = [k % nb[0], (k / nb[0]) % nb[1], k / (nb[0] * nb[1])];
        for ax in 0..3 {
            a[ax] = a[ax].min(lo[ax] + (ijk[ax] * BLOCK) as f64 * h);
            b[ax] = b[ax].max(lo[ax] + (((ijk[ax] + 1) * BLOCK).min(dims[ax])) as f64 * h);
        }
    }
    a[0].is_finite().then_some((a, b))
}

/// Halvings past a cell to which `solid_bounds` decides a cell a riding
/// region holds part of: an eighth of a cell.
const SPLITS: u32 = 3;

/// Whether the box `b` may hold solid of `fluid` that takes no riding
/// motion (`solid_bounds`), halving it `depth` more times where a riding
/// region holds part of it.
fn counted(fluid: &Tape, motions: &[(&Tape, bool)], ctx: &Ctx, b: [I; 3], depth: u32) -> bool {
    if eval_interval(fluid, ctx, b, None).hi < 0.0 {
        return false;
    }
    for (region, rides) in motions {
        let v = eval_interval(region, ctx, b, None);
        if v.lo >= 0.0 {
            continue;
        }
        if !*rides {
            return true;
        }
        if v.hi < 0.0 {
            return false;
        }
        // a riding region holds part of it: in eighths, or counted
        return depth == 0
            || (0..8).any(|o: usize| {
                let e: [I; 3] = std::array::from_fn(|ax| {
                    let m = 0.5 * (b[ax].lo + b[ax].hi);
                    if (o >> ax) & 1 == 0 { I::new(b[ax].lo, m) } else { I::new(m, b[ax].hi) }
                });
                counted(fluid, motions, ctx, e, depth - 1)
            });
    }
    true
}

/// The nodes a port takes beside its region's fluid where that fluid holds
/// no node of the port near them: a region thinner than a cell (a slice at
/// a passage's end) holds a node only at some placements of the lattice.
/// A fluid node outside every port is the port's where one of its closed
/// links reaches the region's fluid through fluid alone, from the node,
/// before the field's first solid along it (wherever the link's closure is
/// put: a wall a gap's closure moves half a link out is still where it is)
/// or the box face that closes it, and none of the cells its links draw
/// from is the port's: its region's fluid lies between the node and the
/// wall, in the node's own fluid, so the port's edge is the node's far
/// side, the nearest the lattice holds, and the port touches the fluid at
/// every placement. Fluid of the region past a wall, in a passage the
/// node does not reach, joins nothing. A region a node lies in keeps its
/// nodes as they are. Each link is searched in order from the node to
/// 1/256 of it (interval bounds, then a sample); a piece that cannot be
/// told fluid there is taken as the wall.
#[allow(clippy::too_many_arguments)]
pub(super) fn thin_port_nodes(
    fluid: &Tape,
    ports: &[(&str, &Tape)],
    ctx: &Ctx,
    lo: V3,
    h: f64,
    dims: [usize; 3],
    periodic: [bool; 3],
    rec: &Records,
    port_of: &[u32],
    overlap: &(dyn Fn(u32, usize, usize) -> Error + Sync),
) -> Result<Vec<(usize, u32)>, Error> {
    let cell_at = |c| wrapped_index(c, dims, periodic);
    // Walking the segment from a to b in order: whether it reaches the
    // region's fluid (both fields negative) before any solid (`Reach`).
    #[derive(PartialEq)]
    enum Reach {
        Region,
        Solid,
        Neither,
    }
    fn walk(region: &Tape, fluid: &Tape, ctx: &Ctx, a: V3, b: V3, depth: u32, s: &mut Vec<I>) -> Reach {
        let bx: [I; 3] = std::array::from_fn(|k| I::new(a[k].min(b[k]), a[k].max(b[k])));
        let f = eval_interval_in(fluid, ctx, bx, None, s);
        if f.lo >= 0.0 {
            return Reach::Solid;
        }
        let r = eval_interval_in(region, ctx, bx, None, s);
        if f.hi < 0.0 && r.lo >= 0.0 {
            return Reach::Neither;
        }
        if f.hi < 0.0 && r.hi < 0.0 {
            return Reach::Region;
        }
        let m: V3 = std::array::from_fn(|k| 0.5 * (a[k] + b[k]));
        if depth == 0 {
            // (not told apart: the midpoint says; where the fluid may end,
            // anything but the region's fluid there is taken as the wall)
            let at = |t: &Tape| ink_core::eval::eval_point(t, ctx, m) < 0.0;
            return match (f.hi < 0.0, at(fluid) && at(region)) {
                (_, true) => Reach::Region,
                (true, false) => Reach::Neither,
                (false, false) => Reach::Solid,
            };
        }
        match walk(region, fluid, ctx, a, m, depth - 1, s) {
            Reach::Neither => walk(region, fluid, ctx, m, b, depth - 1, s),
            first => first,
        }
    }
    let found: Vec<Result<Option<(usize, u32)>, Error>> = (0..rec.cell.len())
        .into_par_iter()
        .map_init(Vec::new, |s, r| {
            let id = rec.cell[r] as usize;
            if rec.port[r] != 0 || port_of[id] != 0 {
                return Ok(None);
            }
            let c = ijk(id, dims);
            let x = c.map(|v| v as i64);
            let p0 = node(lo, h, c);
            // (the ports whose region reaches the node's links at all)
            let around: [I; 3] = std::array::from_fn(|a| I::new(p0[a] - h, p0[a] + h));
            let near: Vec<usize> = (0..ports.len()).filter(|&k| eval_interval_in(ports[k].1, ctx, around, None, s).lo < 0.0).collect();
            if near.is_empty() {
                return Ok(None);
            }
            let mut took: Option<u32> = None;
            for (j, cj) in C.iter().enumerate().skip(1) {
                // how far the link is searched: a wall of the field's whole
                // link (the walk stops at its first solid, wherever the
                // closure put the wall), a box face's to the face, half way
                let q = rec.q[j][r];
                let t = if q > 0.0 {
                    1.0
                } else if q < 0.0 && q > -100.0 {
                    0.5
                } else {
                    continue;
                };
                let p1: V3 = std::array::from_fn(|a| p0[a] - t * cj[a] as f64 * h);
                for &k in &near {
                    let (region, k1) = (ports[k].1, k as u32 + 1);
                    if took == Some(k1) || walk(region, fluid, ctx, p0, p1, 8, s) != Reach::Region {
                        continue;
                    }
                    if let Some(o) = took {
                        return Err(overlap(o, k, id));
                    }
                    // (a port with a node beside this one reaches it already)
                    let beside = C.iter().skip(1).any(|o| cell_at(std::array::from_fn(|a| x[a] - o[a] as i64)).is_some_and(|n| port_of[n] == k1));
                    if !beside {
                        took = Some(k1);
                    }
                }
            }
            Ok(took.map(|k| (id, k)))
        })
        .collect();
    found.into_iter().filter_map(|r| r.transpose()).collect()
}
