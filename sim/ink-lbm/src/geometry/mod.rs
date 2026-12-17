//! The lattice's cells from the fluid field: fluid or solid at each node,
//! and for each fluid node next to a wall, a box face or in a port, a
//! record of how each of its links is closed; the connected bodies of
//! fluid; and what the grid cannot resolve.
//!
//! Nodes sit at cell centres, lo + (i + 1/2) h, so a box face lies half way
//! along the links that cross it. A link from a fluid node x toward
//! x - c_j is closed by a wall where the field first reaches 0 along it
//! (from x), whatever the field does at the far node: a solid thinner than
//! a link, between two fluid nodes, still blocks it. Where that is, is a
//! question about the field on a segment, answered as everywhere in ink:
//! interval bounds prove a segment (or a whole block of the grid) wall-free
//! or solid, and only what they cannot decide is sampled, to the wall's
//! zero. No surface is built: the wall is the field.

use crate::d3q27::{C, Q, dir};
use crate::{Error, Face};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_interval_grad, eval_interval_in, eval_points};
use ink_core::grid::{ijk, index};
use ink_core::interval::I;
use ink_core::interval::{lipschitz, mul_up, norm};
use ink_core::sign::inside;
use ink_core::tape::{BOTH, Tape};
use rayon::prelude::*;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

mod sections;
pub use sections::*;
mod blocks;
pub(crate) use blocks::*;
mod link;
pub use link::*;
mod voxelize;
pub use voxelize::*;
mod layer;
pub use layer::*;
#[cfg(test)]
mod tests;

/// Kinds, the low two bits of a cell's word; a boundary cell's record index
/// is the rest (`word >> 2`).
pub const FLUID: u32 = 0;
pub const SOLID: u32 = 1;
pub const BOUNDARY: u32 = 2;

/// How a link into a fluid node is closed, as the f32 code its record
/// holds for it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Link {
    /// An ordinary link: the population streams in from the next node.
    Pull,
    /// A wall the field places at this fraction q (0, 1] of the link.
    Wall(f32),
    /// Bounce-back half way (a free-slip reflection whose source is solid).
    Bounce,
    /// A wall face of the box (resting or moving, `Face::Wall` or
    /// `Face::Moving`): face = 2 axis + side.
    Face(usize),
    /// From a port's region (1-based): closed by the port's condition.
    Port(u32),
    /// A free face of the box (`Face::Free`): face = 2 axis + side.
    Free(usize),
    /// Reflected off the free-slip faces whose axes are in the mask (1..=7).
    Slip(u32),
}

impl Link {
    /// The offset from a node to the cell the link bringing direction `cj`
    /// into it draws from, where it draws from one: pulled, from x - c_j;
    /// reflected off the free-slip faces in its mask, from x less c_j along
    /// the other axes. The one rule for which cells a link joins: the
    /// geometry decides each node's links by it (`link`), and the kernels
    /// read only the cells it names for the links the geometry gave
    /// (`shader`), in the box or across a periodic face.
    pub fn source(self, cj: [i32; 3]) -> Option<[i32; 3]> {
        match self {
            Link::Pull => Some(cj.map(|v| -v)),
            Link::Slip(m) => Some(std::array::from_fn(|a| if m & (1 << a) != 0 { 0 } else { -cj[a] })),
            _ => None,
        }
    }

    /// The link a code stands for (`code`'s inverse).
    pub fn from_code(q: f32) -> Link {
        match q {
            0.0 => Link::Pull,
            -1.0 => Link::Bounce,
            q if q > 0.0 => Link::Wall(q),
            q if q <= -100.0 => Link::Port((-q - 100.0) as u32),
            q if q <= -30.0 => Link::Free((-q - 30.0) as usize),
            q if q <= -20.0 => Link::Face((-q - 20.0) as usize),
            q => Link::Slip((-q - 2.0) as u32),
        }
    }

    pub fn code(self) -> f32 {
        match self {
            Link::Pull => 0.0,
            Link::Wall(q) => q,
            Link::Bounce => -1.0,
            Link::Slip(m) => -(2.0 + m as f32),
            Link::Port(p) => -(100.0 + p as f32),
            Link::Face(f) => -(20.0 + f as f32),
            Link::Free(f) => -(30.0 + f as f32),
        }
    }

    /// Every code other than a field wall's (q > 0) or a port's the box's
    /// faces can produce: the cases a kernel must handle.
    pub fn box_codes(faces: [[Face; 2]; 3]) -> Vec<Link> {
        let mut v = vec![Link::Bounce];
        // a corner link crosses up to three faces
        v.extend((1u32..8).map(Link::Slip));
        v.extend((0..6).filter(|f| is_wall(faces[f / 2][f % 2])).map(Link::Face));
        v.extend((0..6).filter(|f| matches!(faces[f / 2][f % 2], Face::Free(_))).map(Link::Free));
        v
    }
}

/// A face that is a no-slip wall (resting or moving).
pub fn is_wall(f: Face) -> bool {
    matches!(f, Face::Wall | Face::Moving(_))
}

/// The smallest wall fraction kept (a wall at a node itself).
/// (Field walls are found along each link from its fluid node.)
const Q_MIN: f64 = 1e-6;
/// Nodes per side of the blocks the field is bounded on at once.
const BLOCK: usize = 8;
/// Halvings of a link before its undecided pieces are sampled: a solid or
/// passage thinner than 2^-DEPTH of a link (6e-5) the search does not
/// resolve; it closes the link there, and says so.
const DEPTH: u32 = 14;

/// Records, one array per component.
#[derive(Default, Clone)]
pub struct Records {
    /// The cell of each record.
    pub cell: Vec<u32>,
    /// The port whose region its links reach (1-based; 0 none).
    pub port: Vec<u32>,
    /// Per incoming direction 1..Q, the link's code ([0] unused).
    pub q: Vec<Vec<f32>>,
    /// Per record, the moving box-wall links (bit j for direction j) that
    /// cross the box face where the record's port meets it: the cell the
    /// link draws from, mirrored back across the face, is the port's. The
    /// fluid such a link brings crosses the port's edge (`shader::port_mass`).
    /// Bit 0: the record has a wall link of the field.
    pub wall_port: Vec<u32>,
    /// Per record, its node's distance from the field's wall (cells): the
    /// nearest of its wall links' crossings, each along its link (where the
    /// field first reaches zero along it, whatever the closure takes); 0
    /// for a node with no wall link of the field, NaN for one whose wall
    /// links found no crossing (a wall known only to be there).
    pub wall_reach: Vec<f32>,
    /// Per record, the wall law at its node where it holds (`wall_law`;
    /// empty or None: the plain wall).
    pub law: Vec<Option<Law>>,
    /// Per record, per link the motion its wall takes (`WallMotion`,
    /// 1-based into `motions`; 0 still), the first whose region holds the
    /// link's crossing: link j's in bits 5 (j % 6) of word j / 6 (`MOTION_WORDS`;
    /// `Records::motion`). Empty: every wall still.
    pub wall_motion: Vec<[u32; MOTION_WORDS]>,
    /// The motions, per motion its velocity (mm/s), whether it rides the
    /// free stream (1 or 0: `RIDES`), its spin times the cell (mm/s per
    /// cell), and the centre it spins about in cells from the box's corner,
    /// each padded to 4 (`shader::close_link`).
    pub motions: Vec<[f32; 12]>,
    /// The links whose wall the closure moved (half way: `link`), keyed
    /// record * 32 + j, sorted, and the fraction of the link where they
    /// meet the wall: what wall it is (its motion, its name) is taken there
    /// (`Voxels::crossing`).
    pub moved: Vec<(u64, f32)>,
    /// Where a record's wall links meet walls of more than one kind (riding
    /// the free stream or not, `rides`; decided by other names:
    /// `crate::pieces`, which sets these), each kind's force is summed
    /// apart, link by link: one kind's in the record's own sums, each
    /// other's in a share, sums of its own after the records' (share k's
    /// are numbered `len() + k`: `sum`). Per share, its record and its
    /// links (bit j for direction j); a record's shares together, in the
    /// records' order.
    pub shares: Vec<(u32, u32)>,
}

/// A motion riding the free stream (`crate::rides`; in `Records::motions`,
/// its velocity's fourth component). A link to its wall is, as a moving box
/// face's, no body's: its force is not summed into the walls' (a sum of
/// its own, `Records::body_sums`; reported by its names), it takes no wall
/// law, and it grows no boundary layer.
pub const RIDES: usize = 3;

/// The words of a record's per-link motions (`Records::wall_motion`).
pub const MOTION_WORDS: usize = 5;

/// Link j's motion in a record's per-link motions (1-based; 0 still).
pub fn motion(code: &[u32; MOTION_WORDS], j: usize) -> usize {
    ((code[j / 6] >> (5 * (j % 6))) & 31) as usize
}

/// A record's per-link motions with link j's set to `m` (1-based; 0 still).
pub fn set_motion(code: &mut [u32; MOTION_WORDS], j: usize, m: usize) {
    assert!(m < 32, "at most 31 moving walls");
    let sh = 5 * (j % 6);
    code[j / 6] = (code[j / 6] & !(31 << sh)) | (m as u32) << sh;
}

/// The wall law at a node (`shader::wall_law`): the direction (its index)
/// to the node it samples, the wall's unit normal into the fluid, the
/// node's and the sample's distances from the wall along it (cells), and
/// its nearest wall link.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Law {
    pub dir: usize,
    pub n: [f64; 3],
    pub y: [f64; 2],
    /// The wall link nearest the wall, whose motion is the wall's
    /// (`Records::motion`): the law takes the flow relative to it.
    pub link: usize,
}

impl Records {
    pub fn len(&self) -> usize {
        self.cell.len()
    }

    /// Record `r`'s link j's motion (1-based into `motions`; 0 still).
    pub fn motion(&self, r: usize, j: usize) -> usize {
        self.wall_motion.get(r).map_or(0, |w| motion(w, j))
    }

    /// Whether record `r`'s link j meets a wall riding the free stream
    /// (`RIDES`).
    pub fn rides(&self, r: usize, j: usize) -> bool {
        let m = self.motion(r, j);
        m != 0 && self.motions.get(m - 1).is_some_and(|t| t[RIDES] != 0.0)
    }

    /// The sums of force on walls: the records', then the shares'
    /// (`shares`).
    pub fn sums(&self) -> usize {
        self.len() + self.shares.len()
    }

    /// Record `r`'s shares, by their place in `shares`.
    pub fn shares_of(&self, r: usize) -> std::ops::Range<usize> {
        self.shares.partition_point(|s| (s.0 as usize) < r)..self.shares.partition_point(|s| s.0 as usize <= r)
    }

    /// Sum `a`'s record and the wall links it sums (bit j for direction j):
    /// a share's own; a record's, its wall links less its shares'.
    pub fn sum(&self, a: usize) -> (usize, u32) {
        if let Some(k) = a.checked_sub(self.len()) {
            return (self.shares[k].0 as usize, self.shares[k].1);
        }
        let walls = (1..Q).filter(|&j| self.q[j][a] > 0.0).fold(0, |m, j| m | 1u32 << j);
        (a, self.shares_of(a).fold(walls, |m, k| m & !self.shares[k].1))
    }

    /// Whether sum `a`'s walls ride the free stream (`RIDES`: its links are
    /// of one kind).
    pub fn sum_rides(&self, a: usize) -> bool {
        let (r, links) = self.sum(a);
        (1..Q).any(|j| links >> j & 1 != 0 && self.rides(r, j))
    }

    /// The sums of the bodies' walls, each with its record: every sum of
    /// wall links but those of walls riding the free stream, which are no
    /// body's.
    pub fn body_sums(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        (0..self.sums()).filter_map(|a| {
            let (r, links) = self.sum(a);
            (links != 0 && !self.sum_rides(a)).then_some((a, r))
        })
    }

    /// Whether record `r` has a wall link of the field to a wall that does
    /// not ride the free stream: a body's wall.
    pub fn still_wall(&self, r: usize) -> bool {
        (1..Q).any(|j| self.q[j][r] > 0.0 && !self.rides(r, j))
    }

    /// Whether the port record `r`'s links reach reaches it only along
    /// diagonals: a corner of its staircase, which takes no share of the
    /// port's mass (`shader::port_mass`).
    pub fn corner(&self, r: usize) -> bool {
        let p = self.port[r];
        p != 0 && (1..=6).all(|j| self.q[j][r] != Link::Port(p).code())
    }

    /// The outward normal of the port record `r`'s links reach (unit; 0 if
    /// none): against the weighted sum of their directions, which point in.
    pub fn normal(&self, r: usize) -> [f64; 3] {
        let p = self.port[r];
        if p == 0 {
            return [0.0; 3];
        }
        let mut n = [0.0; 3];
        for j in 1..Q {
            if self.q[j][r] == Link::Port(p).code() {
                for a in 0..3 {
                    n[a] -= crate::d3q27::w(j) * crate::d3q27::C[j][a] as f64;
                }
            }
        }
        let l = ink_core::v3::norm(n);
        if l > 0.0 { n.map(|v| v / l) } else { n }
    }
}

/// The connected bodies of fluid: fluid nodes joined by open links.
pub struct Bodies {
    /// Per cell, its body (u32::MAX in solid).
    pub label: Vec<u32>,
    pub cells: Vec<usize>,
    /// A body something drives: a port, a moving wall, a body force. One
    /// nothing drives is steady only once it has come to rest.
    pub driven: Vec<bool>,
    /// A body a moving box wall bounds.
    pub moved: Vec<bool>,
}

pub struct Voxels {
    pub dims: [usize; 3],
    /// Per axis, whether its faces join (a cell's neighbour across one is
    /// the opposite face's cell).
    pub periodic: [bool; 3],
    /// Per cell: kind | record << 2. A port's cells are outside the
    /// lattice (solid to it): the flow meets the port at its edge.
    pub kind: Vec<u32>,
    /// Per cell, the port whose region holds it (1-based; 0 none), of the
    /// field's fluid.
    pub port: Vec<u32>,
    pub rec: Records,
    pub fluid_cells: usize,
    pub bodies: Bodies,
    /// What the grid does not resolve (walls and gaps under a cell or two).
    pub warnings: Vec<String>,
    /// The nodes closed at a contact with a moving box face
    /// (`close_contacts`), each with the node inward of it, the wall's that
    /// closed it, in order of cell.
    pub contacts: Vec<(u32, u32)>,
    /// Per record, its profiled inlet's velocity (mm/s, `Drive::Profile`);
    /// empty where no port is profiled (`profile`).
    pub profile: Vec<V3>,
}

impl Voxels {
    /// The node of the wall under which record `r`'s link bringing direction
    /// `j` comes from a node closed at a contact (`close_contacts`), if it
    /// does, and the axes of the patch's faces the link crosses (those along
    /// which the closed node's neighbour is not solid) and the axis of the
    /// face it lies on.
    pub fn contact_wall(&self, r: usize, j: usize) -> Option<(usize, [bool; 3], usize)> {
        if self.contacts.is_empty() {
            return None;
        }
        let id = self.rec.cell[r] as usize;
        let c = ijk(id, self.dims);
        let src: [i64; 3] = std::array::from_fn(|a| c[a] as i64 - C[j][a] as i64);
        let at = |p| wrapped_index(p, self.dims, [false; 3]);
        let s = at(src)? as u32;
        let k = self.contacts.binary_search_by_key(&s, |p| p.0).ok()?;
        let across = std::array::from_fn(|a| {
            C[j][a] != 0 && {
                let mut p = src;
                p[a] += C[j][a] as i64;
                at(p).is_some_and(|n| self.kind[n] & 3 != SOLID)
            }
        });
        let (n, w) = (self.contacts[k].0 as usize, self.contacts[k].1 as usize);
        let (nc, wc) = (ijk(n, self.dims), ijk(w, self.dims));
        let axis = (0..3).find(|&a| nc[a] != wc[a]).unwrap_or(2);
        Some((w, across, axis))
    }

    /// Where record `r`'s wall link bringing direction `j` meets its wall
    /// (mm), for what that wall is (its name, its motion): its crossing,
    /// along -c_j from the node, where the field reaches zero though the
    /// closure moved the wall (`Records::moved`); for a link from a node
    /// closed at a contact (`contact_wall`), the node of the wall it was
    /// closed under.
    pub fn crossing(&self, r: usize, j: usize, lo: V3, h: f64) -> V3 {
        if let Some((w, ..)) = self.contact_wall(r, j) {
            return node(lo, h, ijk(w, self.dims));
        }
        let id = self.rec.cell[r] as usize;
        let c = ijk(id, self.dims);
        let q = self.at(r, j);
        std::array::from_fn(|a| lo[a] + (c[a] as f64 + 0.5 - q * C[j][a] as f64) * h)
    }

    /// The fraction of record `r`'s wall link bringing direction `j` where
    /// it meets its wall, though the closure moved it (`Records::moved`):
    /// what ranks its walls by nearness and names them (`crossing`); the
    /// closure's own fraction is its code.
    pub fn at(&self, r: usize, j: usize) -> f64 {
        match self.rec.moved.binary_search_by_key(&((r as u64) << 5 | j as u64), |m| m.0) {
            Ok(k) => self.rec.moved[k].1 as f64,
            Err(_) => self.rec.q[j][r] as f64,
        }
    }

    /// Per cell, the width of the narrowest gap through it in cells: over
    /// the 13 lattice lines, the run of fluid nodes along the line between
    /// two of the field's walls, its nodes' span plus the walls' distances
    /// past its ends (q), times the line's length; infinite in solid and
    /// where a line's run ends anywhere but at a wall (a box face, a port,
    /// the box's edge), or at walls that do not face each other: their
    /// normals (each end node's, from its walls' links) under 120 degrees
    /// apart, as snappyHexMesh's gapLevel asks of opposite walls (at a
    /// concave corner a diagonal crosses from one wall to the other in one
    /// or two nodes, 1.4-2.8 cells, but no passage is there; an end node with walls on
    /// opposite sides faces any wall). What the scheme has across a passage: under two, a
    /// wall nearer than half a link has no node beyond it to interpolate
    /// with; a disc spinning a cell from a still wall diverged near tau 1/2.
    ///
    /// And per cell the fewest fluid nodes across a gap through it
    /// along the three axes (u32::MAX where none ends at walls on both
    /// sides): one, and the cell's velocity gradient along that axis has no
    /// neighbour on either side (`shader::collide`).
    ///
    /// The box faces `faces` marks (axis * 2 + side) count as walls too, half
    /// a link out: a body on a moving floor meets it in a gap (its contact).
    pub fn gap_runs(&self, faces: [bool; 6]) -> (Vec<f32>, Vec<u32>) {
        let [nx, ny, nz] = self.dims;
        let mut w = vec![f32::INFINITY; self.kind.len()];
        let mut across = vec![u32::MAX; self.kind.len()];
        let wall = |id: usize, j: usize| match self.kind[id] & 3 {
            BOUNDARY => match Link::from_code(self.rec.q[j][(self.kind[id] >> 2) as usize]) {
                Link::Wall(q) => Some(q),
                Link::Face(f) if faces[f] => Some(0.5),
                _ => None,
            },
            _ => None,
        };
        // a node's walls' normal into the fluid: its links from walls'
        // directions, each a unit vector, summed (about 6 at a plane wall;
        // near 0 between walls on opposite sides)
        let normal = |id: usize| -> [f32; 3] {
            let mut n = [0.0f32; 3];
            for j in 1..crate::d3q27::Q {
                if wall(id, j).is_some() {
                    let c = crate::d3q27::C[j].map(|v| v as f32);
                    let l = c.iter().map(|v| v * v).sum::<f32>().sqrt();
                    (0..3).for_each(|a| n[a] += c[a] / l);
                }
            }
            n
        };
        for j in 1..crate::d3q27::Q {
            let c = crate::d3q27::C[j];
            // each line once: its first nonzero component positive
            if c.iter().find(|v| **v != 0).is_none_or(|v| *v < 0) {
                continue;
            }
            let len = (c.iter().map(|v| (v * v) as f32).sum::<f32>()).sqrt();
            let back = crate::d3q27::opp(j);
            let step = |id: usize| -> Option<usize> {
                let [x, y, z] = ijk(id, self.dims);
                let p = [x as i64 + c[0] as i64, y as i64 + c[1] as i64, z as i64 + c[2] as i64];
                (p[0] >= 0 && p[1] >= 0 && p[2] >= 0 && (p[0] as usize) < nx && (p[1] as usize) < ny && (p[2] as usize) < nz)
                    .then(|| p[0] as usize + nx * (p[1] as usize + ny * p[2] as usize))
            };
            // walls across the run that face each other (normals 120 degrees
            // or more apart, or an end walled on opposite sides)
            let faced = |a: usize, b: usize| {
                let (na, nb) = (normal(a), normal(b));
                let (la, lb) = (na.iter().map(|v| v * v).sum::<f32>().sqrt(), nb.iter().map(|v| v * v).sum::<f32>().sqrt());
                la < 1.0 || lb < 1.0 || na.iter().zip(&nb).map(|(p, q)| p * q).sum::<f32>() <= -0.5 * la * lb
            };
            for start in 0..self.kind.len() {
                // a run starts where the link bringing c comes from a wall
                let Some(q0) = (self.kind[start] & 3 != SOLID).then(|| wall(start, j)).flatten() else { continue };
                let mut run = vec![start];
                let mut id = start;
                let end = loop {
                    if let Some(q1) = wall(id, back) {
                        break Some(q1);
                    }
                    if !self.pulled(id, back) {
                        break None;
                    }
                    match step(id) {
                        Some(n) if self.kind[n] & 3 != SOLID => {
                            id = n;
                            run.push(n);
                        }
                        _ => break None,
                    }
                };
                if let Some(q1) = end.filter(|_| faced(start, id)) {
                    let width = ((run.len() - 1) as f32 + q0 + q1) * len;
                    for &r in &run {
                        w[r] = w[r].min(width);
                        if len == 1.0 {
                            across[r] = across[r].min(run.len() as u32);
                        }
                    }
                }
            }
        }
        (w, across)
    }

    /// Whether cell `id` is fluid and the link bringing direction `j` into
    /// it is an ordinary one (pulled from the next node, a fluid one).
    pub fn pulled(&self, id: usize, j: usize) -> bool {
        match self.kind[id] & 3 {
            SOLID => false,
            BOUNDARY => self.rec.q[j][(self.kind[id] >> 2) as usize] == 0.0,
            _ => true,
        }
    }
}
