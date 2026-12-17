//! The interface between two levels: its transfers' lists, the side buffer's slots, and the ledger of the mass its edge passes.

use super::*;

/// The interface between a coarse level and the next finer one: its
/// transfers' lists and the side-buffer slots of each level's sources.
pub struct Interface {
    /// Coarse to fine, per fine ghost cell: its cell, the coarse slots of
    /// its dual cube's 8 corners (corner k at sign (k & 1, k >> 1 & 1, k >>
    /// 2 & 1) as -1 or +1 of half a coarse cell), and its place in the cube
    /// in coarse cells from the cube's centre (+-1/4, or past the cube where
    /// the cube was moved off a wall or the box's edge: extrapolated).
    pub c2f: Vec<([u32; 9], [f32; 4])>,
    /// Fine to coarse, per coarse cell X_b: its cell, its slot, its 8
    /// children's fine slots.
    pub f2c: Vec<[u32; 10]>,
    /// The coarse cells inside the finer region past X_b: not stepped.
    pub covered: Vec<usize>,
    /// What crosses the edge (`Ledger`).
    pub ledger: Ledger,
}

/// The mass that crosses the edge between two levels, so that what one
/// side loses the other gains, in a closed flow (no free face). The
/// interpolation moves density, velocity and strain, not mass: on its own a
/// closed box on three levels lost 7.4e-4 of its mass in 3000 finest steps,
/// and its pressure level with it. Here every population an owned cell
/// pulls from a cell its level does not own (a ghost, or X_b) is mass in,
/// and every one such a cell pulls from an owned cell mass out, as the step
/// takes them (pull streaming: an owned cell's mass changes by these and by
/// its walls', which a still wall's closure returns node by node, and a
/// free-slip face's reflections, counted as pulls). Over one coarse step
/// the coarse side's net gain, times 8 (a coarse cell's volume in fine
/// ones), and the fine side's over its two steps should sum to nothing;
/// what they do not is put back as density at rest, the same in every cell
/// of the coarsest level (`shader::LedgerPart`, `Sources::gain`): a uniform
/// change of density drives no flow, as `Lbm::hold_mass` returns a moving
/// wall's. Not along the edge: cell by cell the two sides' links do not
/// pair (a coarse diagonal at the edge's corner carries what fine links
/// beside it carry), and put right there, cell by cell or as the edge's sum
/// shared along it, it was a sheet of sources that turned a stream 16 mm
/// upstream by 1-2% of its speed. So the edge still moves mass between its
/// cells as the interpolation does; the fluid's mass holds. A flow open to
/// a free stream has none: its free faces bring and take mass, and hold its
/// pressure level; where a level's edge meets one, each level's face does
/// so on its own (a 1 mm level reaching a box's free downstream face took
/// 2% of the stream's flux more through its edge than the coarser level
/// gave, from a uniform stream).
#[derive(Default)]
pub struct Ledger {
    /// Per item: the cell whose population it reads, and the population k
    /// (bit 8: mass out); on the coarse level and the fine one.
    pub coarse: Vec<[u32; 2]>,
    pub fine: Vec<[u32; 2]>,
    /// The sums of the items' weights w_k, signed (the populations are
    /// stored less w_k, `shader`).
    pub wc: f64,
    pub wf: f64,
}

/// Per link of fluid cell `id` that draws a population from another cell
/// (`Link::source`: pulled, or reflected off free-slip faces): the cell and
/// the population it draws (k: j, or j reflected).
fn draws(v: &Voxels, id: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
    let kind = v.kind[id] & 3;
    debug_assert_ne!(kind, geometry::SOLID);
    let c = ijk(id, v.dims);
    (1..crate::d3q27::Q).filter_map(move |j| {
        let link = if kind == geometry::FLUID { geometry::Link::Pull } else { geometry::Link::from_code(v.rec.q[j][(v.kind[id] >> 2) as usize]) };
        let o = link.source(crate::d3q27::C[j])?;
        let from = std::array::from_fn(|a| c[a] as i64 + o[a] as i64);
        let src = geometry::wrapped_index(from, v.dims, v.periodic)?;
        let k = match link {
            geometry::Link::Slip(m) => geometry::reflect(j, m),
            _ => j,
        };
        Some((src, k))
    })
}

/// A level's side-buffer slots: per cell the slot it writes its state to
/// after each collision (u32::MAX: none; X_b's are written by fine to
/// coarse instead, `written`), and how many.
pub struct Slots {
    pub src: Vec<u32>,
    pub written: Vec<bool>,
    pub count: u32,
}

impl Slots {
    pub fn new(cells: usize) -> Slots {
        Slots { src: vec![u32::MAX; cells], written: vec![false; cells], count: 0 }
    }
    fn of(&mut self, id: usize) -> u32 {
        if self.src[id] == u32::MAX {
            self.src[id] = self.count;
            self.count += 1;
        }
        self.src[id]
    }
    /// Per cell the slot its collision writes (none for those a transfer
    /// writes).
    pub fn collided(&self) -> Vec<u32> {
        self.src.iter().zip(&self.written).map(|(&s, &w)| if w { u32::MAX } else { s }).collect()
    }
}

/// The interface between coarse level `cp` and fine level `fp`, from their
/// voxels (`cv`, `fv`): which cells are ghosts, which coarse cells X_b, and
/// the sources each transfer reads.
pub fn interface(cp: &Place, cv: &Voxels, fp: &Place, fv: &Voxels, cslots: &mut Slots, fslots: &mut Slots) -> Result<Interface, Error> {
    let (cd, fd) = (cp.dims(), fp.dims());
    let fluid = |v: &Voxels, id: usize| v.kind[id] & 3 != geometry::SOLID;
    // coarse cells covered by the fine region (its mask whole coarse cells)
    let covered_c = |c: [usize; 3]| fp.covers(std::array::from_fn(|a| cp.grid[0][a] + c[a] * cp.size));
    let nc = cd.iter().product::<usize>();
    let mut xb = vec![false; nc];
    let mut covered = vec![];
    for id in 0..nc {
        let c = ijk(id, cd);
        if !covered_c(c) {
            continue;
        }
        // X_b: a covered cell with an uncovered neighbour in the grid
        let edge = (0..27).any(|k| {
            let o = [k % 3, (k / 3) % 3, k / 9];
            let nb: Option<Vec<usize>> = (0..3).map(|a| (c[a] + o[a]).checked_sub(1).filter(|&v| v < cd[a])).collect();
            nb.is_some_and(|nb| !covered_c([nb[0], nb[1], nb[2]]))
        });
        if edge {
            xb[id] = true;
        } else {
            covered.push(id);
        }
    }
    // fine to coarse: each X_b from its children
    let mut f2c = vec![];
    for id in 0..nc {
        if !xb[id] {
            continue;
        }
        let c = ijk(id, cd);
        // (a wall crossing the finer region's edge: a solid X_b is not
        // written, a fluid one from its fluid children, each solid child's
        // place taken by a fluid one in turn)
        if !fluid(cv, id) {
            continue;
        }
        // its children: fine cells at (coarse cell's corner - fine grid's
        // corner) / fine size + (0 or 1)
        let kids: Vec<usize> =
            (0..8).map(|k| index(std::array::from_fn(|a| (cp.grid[0][a] + c[a] * cp.size - fp.grid[0][a]) / fp.size + ((k >> a) & 1)), fd)).filter(|&fid| fluid(fv, fid)).collect();
        if kids.is_empty() {
            continue;
        }
        let mut row = [0u32; 10];
        row[0] = id as u32;
        row[1] = cslots.of(id);
        cslots.written[id] = true;
        for k in 0..8 {
            row[2 + k] = fslots.of(kids[k % kids.len()]);
        }
        f2c.push(row);
    }
    // the coarse cells a coarse-to-fine cube may read: uncovered fluid, or X_b
    let source = |c: [i64; 3]| -> Option<usize> {
        if (0..3).any(|a| c[a] < 0 || c[a] >= cd[a] as i64) {
            return None;
        }
        let cc = [c[0] as usize, c[1] as usize, c[2] as usize];
        let id = index(cc, cd);
        (fluid(cv, id) && (xb[id] || !covered_c(cc))).then_some(id)
    };
    // coarse to fine: each fine ghost from its dual cube, moved off what it
    // cannot read
    let mut offsets: Vec<[i64; 3]> = (0..27).map(|k| [k % 3 - 1, (k / 3) % 3 - 1, k / 9 - 1]).collect();
    offsets.sort_by_key(|o| o.iter().map(|v| v.abs()).sum::<i64>());
    let mut c2f = vec![];
    for fid in 0..fd.iter().product::<usize>() {
        let fc = ijk(fid, fd);
        if fp.owns(fc) || !fluid(fv, fid) || !fp.ghost(fc) {
            continue;
        }
        // its centre in coarse cell coordinates (coarse cell i's centre at i)
        let pc: [f64; 3] = std::array::from_fn(|a| (fp.centre(fc)[a] - cp.grid[0][a] as f64) / cp.size as f64 - 0.5);
        let i0: [i64; 3] = pc.map(|v| v.floor() as i64);
        let mut found = None;
        for o in &offsets {
            let base: [i64; 3] = std::array::from_fn(|a| i0[a] + o[a]);
            let corners: Option<Vec<usize>> = (0..8).map(|k| source(std::array::from_fn(|a| base[a] + ((k >> a) & 1) as i64))).collect();
            if let Some(cs) = corners {
                found = Some((base, cs));
                break;
            }
        }
        let Some((base, corners)) = found else {
            return Err(Error::Setup("refinement: a finer level's ghost cell has no coarse cells round it to read".into()));
        };
        let mut row = [0u32; 9];
        row[0] = fid as u32;
        for (k, &cid) in corners.iter().enumerate() {
            row[1 + k] = cslots.of(cid);
        }
        let p = [0, 1, 2].map(|a| (pc[a] - (base[a] as f64 + 0.5)) as f32);
        c2f.push((row, [p[0], p[1], p[2], 0.0]));
    }
    let ledger = ledger(cp, cv, fp, fv, &xb, covered_c);
    Ok(Interface { c2f, f2c, covered, ledger })
}

/// The interface's `Ledger`: X_b marked per coarse cell.
fn ledger(cp: &Place, cv: &Voxels, fp: &Place, fv: &Voxels, xb: &[bool], covered_c: impl Fn([usize; 3]) -> bool) -> Ledger {
    let (cd, fd) = (cp.dims(), fp.dims());
    let fluid = |v: &Voxels, id: usize| v.kind[id] & 3 != geometry::SOLID;
    // The coarse side's neighbours across the interface are X_b; the
    // fine side's are its ghost cells.
    let c_owned = |id| {
        let c = ijk(id, cd);
        fluid(cv, id) && cp.owns(c) && !covered_c(c)
    };
    let f_other = |id| {
        let c = ijk(id, fd);
        fluid(fv, id) && !fp.owns(c) && fp.ghost(c)
    };
    let (coarse, wc) = ledger_links(cv, c_owned, |id| fluid(cv, id) && xb[id]);
    let (fine, wf) = ledger_links(fv, |id| fluid(fv, id) && fp.owns(ijk(id, fd)), f_other);
    Ledger { coarse, fine, wc, wf }
}

/// Each link crossing the interface, with its signed population weight.
fn ledger_links(vox: &Voxels, owned: impl Fn(usize) -> bool, other: impl Fn(usize) -> bool) -> (Vec<[u32; 2]>, f64) {
    let (mut links, mut weight) = (vec![], 0.0);
    for id in 0..vox.kind.len() {
        let (own, across) = (owned(id), other(id));
        if !own && !across {
            continue;
        }
        for (src, k) in draws(vox, id) {
            if own && other(src) {
                links.push([src as u32, k as u32]);
                weight += crate::d3q27::w(k);
            } else if across && owned(src) {
                links.push([src as u32, k as u32 | (1 << 8)]);
                weight -= crate::d3q27::w(k);
            }
        }
    }
    (links, weight)
}
