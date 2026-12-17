//! Local grid refinement: levels of cells, each half the size of the one
//! outside it, the finest round the field's walls and in their wake, the
//! coarsest over the whole box.
//!
//! Factor-2 levels with acoustic scaling (Rohde et al. 2006, Schornbaum and
//! Ruede 2016, VirtualFluids): level L's cells are h_f 2^(K - L) across
//! (K the finest), its time step dt_f 2^(K - L), the lattice speed the same
//! on every level, tau_L - 1/2 = 2^(L - K) (tau_K - 1/2); one step of level
//! L is two of L + 1. Levels are nested boxes: the finest is the hull of
//! where the field is solid (`geometry::solid_bounds`) with a quarter of
//! its largest side round it and two of its lengths downstream (along the
//! free stream, where the box has free faces), each coarser the next
//! finer's with twice that margin round it and twice its wake (at least
//! `MARGIN` of its own cells), snapped to whole cells of the level outside
//! it; the coarsest is the box. (Sized in cells, the finest ended 2.5
//! diameters behind a sphere 96 cells across, its margin a twelfth of one:
//! the drag at Reynolds 1e4 moved 3-5% with the levels.) (A box is a
//! special region: the coupling is cell by cell, so a region any shape the
//! field gives, an octree's blocks, changes the indexing only.)
//!
//! The levels meet by the compact interpolation of Geier, Greiner and
//! Korvink (2009) in 3D as Kutscher, Geier and Krafczyk (2019, Comput.
//! Fluids 193, 103733) give it and VirtualFluids codes it, with no
//! interpolation in time: only density, velocity and strain cross. Every
//! cell of a level whose stress the other level needs writes its density,
//! velocity and five strain combinations, read from its stress with its
//! own omega (`shader::collide`, `SIDE`), into a side buffer; from the 8
//! sources round it a velocity quadratic in each direction (11 terms, the
//! trilinear part from the corners' velocities, the quadratic one from
//! their strains), and a trilinear density, give at the destination its
//! density, velocity and velocity gradient; its populations are those a
//! collision leaves (`interp`): the stress -2 rho c_s^2 (tau_d - 1) dev S
//! from that gradient with the destination's own tau (its viscosity's and
//! the subgrid model's from that gradient), every central moment past the
//! second the Maxwellian's (the cumulant at rates 1). So no constant
//! rescales the stress between levels: each side's is the strain's at its
//! own tau.
//!
//! Ghosts (VirtualFluids' order, no time interpolation): the finer level has
//! two layers of cells outside its region (G1, G2: children of the coarse
//! cells next to it), the coarser one layer of its cells just inside the
//! finer region (X_b). Every cell steps as fluid; a coupling overwrites the
//! ghosts before any cell that matters reads them, after the coarse step
//! (both levels then at one time): fine to coarse (X_b from its 8
//! children), then coarse to fine (G1, G2 from their dual cubes of 8 coarse
//! cells, X_b among them). Within the two fine substeps the inner fine
//! layer pulls G1 (written; then stepped from G2 and itself), and nothing
//! that matters pulls G2 or the second substep's G1. Coarse cells deeper in
//! the finer region are not stepped. The interpolation does not conserve
//! mass (VirtualFluids has no correction); a ledger of what crosses the
//! edge puts back what it does not balance, over the coarsest level
//! (`Ledger`).
//!
//! A gap level (`gap_level`) goes finer than the finest where its gaps are
//! under `GAP_CELLS`: its region a mask of cells (`Place::mask`), the walls
//! outside it on the level that owns them, their forces summed over the
//! levels (`Lbm::means`); a fine-to-coarse transfer next to a wall reads its
//! fluid children only. One of an answer's runs on another lattice puts it
//! round the cells the answer's run put its own round (`CellSet`,
//! `crate::LevelAs`), not round what its own cells show it.
//!
//! First version's limits, refused with a reason: no ports (the stream comes
//! through free faces), no body force, a periodic axis spanned whole by
//! every level.

use crate::geometry::{self, Voxels};
use crate::gpu::Gpu;
use crate::shader;
use crate::{Error, Face, Setup};
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::grid::{ijk, index};

mod interface;
pub use interface::*;
mod coupling;
pub use coupling::*;

/// The fewest cells of a level between the next finer level's region and
/// its own region's edge (and round the field's solid, for the finest);
/// the margins are sized in the body's length (`places`).
pub const MARGIN: usize = 8;

/// A band level's cells round the walls (`Setup::band`); downstream it
/// reaches a body length (`places`). With 8 cells downstream the near wake
/// lay on cells twice as coarse: a sphere's drag read 2-4% over the box's
/// (Re 1e3, 24 across: 0.489 / 0.511 at two placements against 0.481 /
/// 0.495; Re 1e4, 32 across: 0.376 against 0.360); with a body length,
/// 0.476 / 0.499 and 0.365, at 5-14% more time a run, an Ahmed body's 30%.
/// A derby car (170 mm, 5 m/s) on a 1 mm band, 50,000 steps: Cd 1.3867
/// against 1.386 with its whole 1 mm box (two car lengths of wake), 2.73
/// against 12.58 ms a step (RTX 3090); with 8 cells round and 42 downstream,
/// 1.360; 16 and 85, 1.368.
pub const BAND: usize = 8;

/// Floats per source cell in a level's side buffer (`shader::collide`): its
/// density deviation, velocity, and the strain's combinations E_xy, E_xz,
/// E_yz, E_1 = du/dx - dv/dy, E_2 = du/dx - dw/dz (lattice units of the
/// level: velocity gradients per cell).
pub const SIDE: usize = 9;

/// A level's place: the cells it owns (`mask`, per grid cell, whole cells
/// of the level outside it) within the box `region`, and its grid (the
/// region and its ghost band), as finest-cell index boxes [lo, hi) from the
/// box's corner, and its cells' size in finest cells. Grid cells it neither
/// owns nor has as ghosts (`ghost`) are not stepped.
#[derive(Clone, Debug)]
pub struct Place {
    pub region: [[usize; 3]; 2],
    pub grid: [[usize; 3]; 2],
    pub size: usize,
    pub mask: Vec<bool>,
}

impl Place {
    /// The place owning the whole of `region`.
    fn boxed(region: [[usize; 3]; 2], grid: [[usize; 3]; 2], size: usize) -> Place {
        let mut p = Place { region, grid, size, mask: vec![] };
        let d = p.dims();
        p.mask = (0..d.iter().product::<usize>())
            .map(|id| {
                let c = ijk(id, d);
                (0..3).all(|a| {
                    let x = grid[0][a] + c[a] * size;
                    x >= region[0][a] && x < region[1][a]
                })
            })
            .collect();
        p
    }

    /// Whether the cell at finest-cell index `x` lies in a cell this level
    /// owns.
    pub fn covers(&self, x: [usize; 3]) -> bool {
        (0..3).all(|a| x[a] >= self.grid[0][a] && x[a] < self.grid[1][a]) && self.owns(std::array::from_fn(|a| (x[a] - self.grid[0][a]) / self.size))
    }

    /// Whether grid cell `c` is a ghost: not owned, within a cell of the
    /// level outside (two of its own) of one it owns.
    pub fn ghost(&self, c: [usize; 3]) -> bool {
        let d = self.dims();
        !self.owns(c)
            && (0..125).any(|k| {
                let o = [k % 5, (k / 5) % 5, k / 25];
                (0..3).all(|a| (c[a] + o[a]).checked_sub(2).is_some_and(|v| v < d[a])) && self.owns(std::array::from_fn(|a| c[a] + o[a] - 2))
            })
    }
    /// The grid's cells per axis.
    pub fn dims(&self) -> [usize; 3] {
        std::array::from_fn(|a| (self.grid[1][a] - self.grid[0][a]) / self.size)
    }
    /// Cell `c` of the grid's centre, in finest cells from the box's corner.
    pub fn centre(&self, c: [usize; 3]) -> [f64; 3] {
        std::array::from_fn(|a| self.grid[0][a] as f64 + (c[a] as f64 + 0.5) * self.size as f64)
    }
    /// Whether the level owns grid cell `c`.
    pub fn owns(&self, c: [usize; 3]) -> bool {
        self.mask[index(c, self.dims())]
    }
}

/// The levels' places for a setup of `levels` levels, coarsest first, its
/// cells `h` at the finest: the box grown to whole coarsest cells.
pub fn places(s: &Setup, ctx: &Ctx) -> Result<Vec<Place>, Error> {
    let k = s.levels - 1;
    let top = 1usize << k;
    let h0 = s.h * top as f64;
    let dims0: [usize; 3] = std::array::from_fn(|a| ((s.hi[a] - s.lo[a]) / h0 - 1e-9).ceil().max(1.0) as usize);
    let n: [usize; 3] = dims0.map(|d| d * top);
    let periodic: [bool; 3] = std::array::from_fn(|a| s.faces[a][0] == Face::Periodic);
    // where the field is solid, in finest cells (bounded by blocks of them),
    // less the walls that ride the free stream (`crate::rides`): as a moving
    // floor's, they bring no flow to refine round but the body's own
    let stream = s.faces.iter().flatten().find_map(|f| if let Face::Free(u) = f { Some(*u) } else { None });
    let motions: Vec<(&ink_core::tape::Tape, bool)> = s.wall_motion.iter().map(|m| (&m.region, crate::rides(m, stream, s.h))).collect();
    let Some((a, b)) = geometry::solid_bounds(&s.fluid, &motions, s.lo, s.h, n, s.faces, ctx) else {
        return Err(Error::Setup(
            "refinement needs a wall of the field inside the box to refine round: the field is fluid throughout, or its walls all ride the free stream".into(),
        ));
    };
    let to = |x: f64, a: usize, up: bool| {
        let v = (x - s.lo[a]) / s.h;
        (if up { v.ceil() } else { v.floor() }).clamp(0.0, n[a] as f64) as usize
    };
    let mut lo: [usize; 3] = std::array::from_fn(|ax| to(a[ax], ax, false));
    let mut hi: [usize; 3] = std::array::from_fn(|ax| to(b[ax], ax, true));
    // the stream's way, if the box opens to one: its largest component
    let down = stream.and_then(|u| {
        let ax = (0..3).max_by(|&i, &j| u[i].abs().total_cmp(&u[j].abs())).unwrap();
        (u[ax] != 0.0).then_some((ax, u[ax] > 0.0))
    });
    // sized in the body's length (its hull's largest side, finest cells):
    // round it a quarter of that at the finest level, two lengths of wake
    // downstream, both twice as far at each level out (and at least
    // `MARGIN` of the level's own cells)
    // With `band`, the finest level is a band round the walls (`BAND` of
    // its cells) and a body length downstream (at least `BAND`), each level
    // out sized as the one inside it would have been without it.
    let body = (0..3).map(|ax| hi[ax] - lo[ax]).max().unwrap_or(0);
    let mut out = vec![];
    for level in (1..=k).rev() {
        let size = 1usize << (k - level);
        let parent = 2 * size;
        // levels out from the finest, the band not counted
        let i = match (s.band, k - level) {
            (true, 0) => None,
            (true, i) => Some(i - 1),
            (false, i) => Some(i),
        };
        let (margin, wake) = match i {
            None => (BAND, if down.is_some() { BAND.max(body) } else { 0 }),
            Some(i) => ((body / 4) << i, if down.is_some() { (2 * body) << i } else { 0 }),
        };
        let m = margin.max(MARGIN * size);
        for ax in 0..3 {
            if periodic[ax] {
                lo[ax] = 0;
                hi[ax] = n[ax];
                continue;
            }
            let (mut l, mut h) = (lo[ax].saturating_sub(m), hi[ax] + m);
            if let Some((d, plus)) = down
                && d == ax
            {
                if plus { h += wake } else { l = l.saturating_sub(wake) }
            }
            // whole cells of the level outside, within the box
            lo[ax] = (l / parent) * parent;
            hi[ax] = (h.div_ceil(parent) * parent).min(n[ax]);
        }
        // its ghosts: a parent cell (two of its own) past its region inside
        // the box
        let grid = [std::array::from_fn(|ax| if lo[ax] > 0 { lo[ax] - parent } else { 0 }), std::array::from_fn(|ax| if hi[ax] < n[ax] { hi[ax] + parent } else { n[ax] })];
        out.push(Place::boxed([lo, hi], grid, size));
    }
    out.push(Place::boxed([[0; 3], n], [[0; 3], n], top));
    out.reverse();
    // each finer level's region, with its ghosts and the coarse cells round
    // them that their interpolation reads, inside the coarser one's region
    for w in out.windows(2) {
        let (c, f) = (&w[0], &w[1]);
        for ax in 0..3 {
            let pad = 2 * c.size;
            let inner_lo = f.region[0][ax] > 0 && f.region[0][ax] < c.region[0][ax] + pad && c.region[0][ax] > 0;
            let inner_hi = f.region[1][ax] < n[ax] && f.region[1][ax] + pad > c.region[1][ax] && c.region[1][ax] < n[ax];
            if inner_lo || inner_hi {
                return Err(Error::Setup(format!("refinement: level regions too close along axis {ax}: {c:?} and {f:?}")));
            }
        }
    }
    Ok(out)
}

/// The fewest cells a gap of the field takes across (`gap_level`): ink's
/// own "resolve gaps with 3 cells or more"; snappyHexMesh's gapLevel is
/// asked for 3 or 4.
pub const GAP_CELLS: f32 = 3.0;

/// The most a layer level's box may hold, as a multiple of the cells it owns
/// (`Lbm::refined` builds the gaps' level alone past this, `spread`): its
/// grid is a box, every cell of it held. Round one sphere it owns 70% of it.
pub const LEVEL_SPREAD: usize = 8;

/// Per cell of the finest level `fin`'s grid, whether a level finer than it
/// is put round the cell (`gap_level`): one it owns where its gaps are under
/// `GAP_CELLS` across (`Voxels::gap_runs` of its voxels `vox`), as
/// snappyHexMesh refines its gaps (gapLevel), or at a wall of a
/// solid whose laminar boundary layer is under a cell thick (`thin`, per
/// record of `vox`: `Lbm::thin_layers`), as snappyHexMesh refines its surfaces and
/// Geier, Pasquali and Schönherr (2017) put the finest of their sphere's
/// levels on its surface. Such a layer's drag follows where the wall sits
/// among the cells; a level round the walls alone,
/// not their wake, took most of that out, its mean within the placement
/// spread of refining everything to its cells: (ladder, the box moved 0 to 1/2 of a cell in 5 steps, 3
/// levels; mean and half-spread) a sphere at Re 1e4, 32 across, 0.418
/// +-12.9% without it, 0.387 +-5.0% with it, 0.383 +-4.4% on 64 across
/// everywhere (published 0.393-0.411); at Re 1e3, 24 across, 0.485 +-1.9%
/// against 0.467 +-1.3% (the mean moved 3.7%; 0.463-0.484); a cube at Re 1e4, 32 across, 1.190
/// +-8.9% against 1.196 +-3.6% (64 everywhere: 1.209, 1.237). A run took
/// 1.9 times as long with it, 5 times on 64 across everywhere (RTX 3090).
/// The box faces `faces` marks (the
/// moving ones) count as walls: a body's contact with a moving floor is a
/// gap, and so are the nodes closed at it. So do walls riding the free
/// stream (`riding`, per record of `vox`: its walls all ride, `crate::rides`),
/// which have no layer.
pub fn marks(fin: &Place, vox: &Voxels, faces: [bool; 6], riding: &[bool], thin: &[bool]) -> Vec<bool> {
    let d = fin.dims();
    // (a wheel's drag on a moving floor followed the cells at 1 mm, 3.0-5.4
    // mN, and at 0.5 mm agreed on one level and two, 4.05 and 4.19)
    let w = vox.gap_runs(faces).0;
    // (a node closed at a contact, `geometry::close_contacts`, is a gap's
    // too: hidden, a derby car's 1 mm level lost 4 mm of its width)
    let closed = |i: usize| vox.contacts.binary_search_by_key(&(i as u32), |p| p.0).is_ok();
    let layer = |i: usize| still_wall(vox, riding, i) && thin.get((vox.kind[i] >> 2) as usize).is_some_and(|t| *t);
    (0..w.len()).map(|i| ((vox.kind[i] & 3 != geometry::SOLID && w[i] < GAP_CELLS) || closed(i) || layer(i)) && fin.owns(ijk(i, d))).collect()
}

/// Cells of a lattice, where they lie in the flow's own space: those a
/// run's level finer than its finest was put round (`marks`), which another
/// run of the flow, on a lattice of other cells or moved among them, puts
/// its own round (`on`, `crate::LevelAs`). What a level is put round is so
/// one thing on every lattice: found again on each, a gap under a coarser
/// cell held no node to find, and two solids a cell or two apart were one
/// (`crate::own_level`).
#[derive(Clone, Debug, PartialEq)]
pub struct CellSet {
    /// The corner (mm) of the box that holds them, their size (mm), and the
    /// box's cells per axis.
    pub lo: V3,
    pub h: f64,
    pub dims: [usize; 3],
    /// Per cell of the box, x fastest, whether it is one.
    pub mask: Vec<bool>,
}

impl CellSet {
    /// Those `marked` of a grid of `dims` cells of `h` mm from `lo`, in the
    /// box that holds them; None where there is none.
    pub fn of(lo: V3, h: f64, dims: [usize; 3], marked: &[bool]) -> Option<CellSet> {
        let (mut a, mut b) = ([usize::MAX; 3], [0usize; 3]);
        for c in marked.iter().enumerate().filter(|(_, m)| **m).map(|(i, _)| ijk(i, dims)) {
            (a, b) = (std::array::from_fn(|k| a[k].min(c[k])), std::array::from_fn(|k| b[k].max(c[k] + 1)));
        }
        if a[0] == usize::MAX {
            return None;
        }
        let d: [usize; 3] = std::array::from_fn(|k| b[k] - a[k]);
        let mask = (0..d.iter().product::<usize>())
            .map(|id| {
                let c = ijk(id, d);
                marked[index(std::array::from_fn(|k| a[k] + c[k]), dims)]
            })
            .collect();
        Some(CellSet { lo: std::array::from_fn(|k| lo[k] + a[k] as f64 * h), h, dims: d, mask })
    }

    /// Per cell of a grid of `dims` cells of `h` mm from `lo`, whether it
    /// holds the middle of one of these: on the lattice they are of, each
    /// itself; on the same cells moved, as many, moved with them (every
    /// cell that meets one is up to eight for each, a shell of wall nodes
    /// two thick for the answer's one, and its level a cell larger each
    /// way: a block's drag read 0.02 to 0.03% more at each such placement).
    pub fn on(&self, lo: V3, h: f64, dims: [usize; 3]) -> Vec<bool> {
        let mut out = vec![false; dims.iter().product()];
        for p in self.middles() {
            let c: [f64; 3] = std::array::from_fn(|a| ((p[a] - lo[a]) / h).floor());
            if (0..3).all(|a| c[a] >= 0.0 && c[a] < dims[a] as f64) {
                out[index(c.map(|v| v as usize), dims)] = true;
            }
        }
        out
    }

    /// Whether the point `p` (mm) lies in one of them.
    pub fn holds(&self, p: V3) -> bool {
        let c: [f64; 3] = std::array::from_fn(|a| ((p[a] - self.lo[a]) / self.h).floor());
        (0..3).all(|a| c[a] >= 0.0 && c[a] < self.dims[a] as f64) && self.mask[index(c.map(|v| v as usize), self.dims)]
    }

    /// The middle (mm) of each of them.
    pub fn middles(&self) -> impl Iterator<Item = V3> + '_ {
        (0..self.mask.len()).filter(|&id| self.mask[id]).map(|id| geometry::node(self.lo, self.h, ijk(id, self.dims)))
    }

    /// How many they are.
    pub fn count(&self) -> usize {
        self.mask.iter().filter(|m| **m).count()
    }
}

/// Whether cell `i` of `vox` is a node at a wall of the field that does not
/// ride the free stream (`riding`, per record).
fn still_wall(vox: &Voxels, riding: &[bool], i: usize) -> bool {
    let r = (vox.kind[i] >> 2) as usize;
    vox.kind[i] & 3 == geometry::BOUNDARY && vox.rec.wall_port[r] & 1 != 0 && !riding.get(r).is_some_and(|x| *x)
}

/// The levels' places with a level finer than the finest (`places`' last,
/// its voxels `vox`, the box `n` of its cells) round the cells `marked`
/// (per cell of its grid: `marks`, its gaps and thin layers, or the cells
/// another run's was put round, `CellSet::on`), in its cells, each place's
/// twice as many; None where it owns none of them with room for the level.
/// Its region those cells grown by `MARGIN` cells of the level
/// outside it, its edge never cutting a wall (below), in whole cells of it;
/// the walls outside it stay on that level. The edge may cut walls riding
/// the free stream (`riding`, per record of `vox`), as it cuts a moving floor: a
/// guide rail under a car running the box's length took the level along all
/// of it (1376 mm of 1 mm cells, 6.7 million against 1 million).
pub fn gap_level(places: &[Place], vox: &Voxels, n: [usize; 3], riding: &[bool], marked: &[bool]) -> Option<Vec<Place>> {
    let fin = places.last()?;
    let d = fin.dims();
    let cells = d.iter().product::<usize>();
    let walls: Vec<bool> = (0..cells).map(|i| still_wall(vox, riding, i)).collect();
    let marked: Vec<bool> = (0..cells).map(|i| marked[i] && fin.owns(ijk(i, d))).collect();
    if !marked.iter().any(|m| *m) {
        return None;
    }
    // the finest level's cells within MARGIN of its own (twice as many of the
    // new level's) of a gap. (Within half that, a derby car's gap level ended
    // across its plank's base, where the flow separates, and the plank read
    // 0.924 against 0.508 without the level, at 0.38 s of flow; within 6, 8
    // and 12 cells, 0.541, 0.560, 0.464, nearing the 1 mm grid's 0.42 as the
    // level covers more of the car)
    //
    // Its edge never cuts a wall of the field: where walls lie within two
    // cells inside the edge, it grows by MARGIN round them again, until its
    // edge lies in open fluid or at the finest level's own edge (itself in
    // open fluid, MARGIN or more from every wall), and of that region it
    // keeps the interface's padding (three of the finest level's cells).
    let m = MARGIN;
    let n2o = n;
    let allowed: Vec<bool> = (0..cells)
        .map(|i| {
            let c = ijk(i, d);
            fin.owns(c)
                && (0..3).all(|ax| {
                    let x = fin.grid[0][ax] + c[ax] * fin.size;
                    (fin.region[0][ax] == 0 || x >= fin.region[0][ax] + 3) && (fin.region[1][ax] == n2o[ax] || x + 3 < fin.region[1][ax])
                })
        })
        .collect();
    let mut grown = dilate(&marked, d, m);
    for (g, a) in grown.iter_mut().zip(&allowed) {
        *g &= *a;
    }
    for _ in 0..64 {
        let inner = dilate(&grown.iter().map(|g| !g).collect::<Vec<_>>(), d, 2);
        let cut: Vec<bool> = (0..cells).map(|i| grown[i] && inner[i] && walls[i]).collect();
        let more = dilate(&cut, d, m);
        let mut changed = false;
        for i in 0..cells {
            if more[i] && allowed[i] && !grown[i] {
                grown[i] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // in the new level's cells (the finest-cell index doubled)
    let mut out: Vec<Place> =
        places.iter().map(|p| Place { region: p.region.map(|v| v.map(|x| 2 * x)), grid: p.grid.map(|v| v.map(|x| 2 * x)), size: 2 * p.size, mask: p.mask.clone() }).collect();
    let f = out.last().unwrap().clone();
    let (mut lo, mut hi) = ([usize::MAX; 3], [0usize; 3]);
    for (i, _) in grown.iter().enumerate().filter(|(_, g)| **g) {
        let c = ijk(i, d);
        for a in 0..3 {
            lo[a] = lo[a].min(f.grid[0][a] + c[a] * 2);
            hi[a] = hi[a].max(f.grid[0][a] + (c[a] + 1) * 2);
        }
    }
    // its ghosts and the cells their interpolation reads inside the finest
    // level's region, where that meets a coarser level (not the box)
    // (clipped to that: a body's contact grown by its margin reached past a
    // band of 8 cells round the walls, and was refused)
    let n2 = n.map(|v| 2 * v);
    for a in 0..3 {
        if f.region[0][a] > 0 {
            lo[a] = lo[a].max(f.region[0][a] + 6);
        }
        if f.region[1][a] < n2[a] {
            hi[a] = hi[a].min(f.region[1][a] - 6);
        }
    }
    if (0..3).any(|a| lo[a] >= hi[a]) {
        return None;
    }
    let grid = [std::array::from_fn(|a| lo[a].saturating_sub(2)), std::array::from_fn(|a| (hi[a] + 2).min(n2[a]))];
    let mut p = Place { region: [lo, hi], grid, size: 1, mask: vec![] };
    let pd = p.dims();
    p.mask = (0..pd.iter().product::<usize>())
        .map(|id| {
            let c = ijk(id, pd);
            let x: [usize; 3] = std::array::from_fn(|a| grid[0][a] + c[a]);
            (0..3).all(|a| x[a] >= lo[a] && x[a] < hi[a]) && grown[index(std::array::from_fn(|a| (x[a] - f.grid[0][a]) / 2), d)]
        })
        .collect();
    out.push(p);
    Some(out)
}

/// Cells within `m` of a marked one (along each axis in turn: a box of side
/// 2 m + 1), on a grid of `d` cells; outside the grid counts as unmarked.
fn dilate(marked: &[bool], d: [usize; 3], m: usize) -> Vec<bool> {
    let mut cur = marked.to_vec();
    for ax in 0..3 {
        let stride = [1, d[0], d[0] * d[1]][ax];
        let mut next = vec![false; cur.len()];
        for i in 0..cur.len() {
            if !cur[i] {
                continue;
            }
            let c = (i / stride) % d[ax];
            let (lo, hi) = (c.saturating_sub(m), (c + m).min(d[ax] - 1));
            for k in lo..=hi {
                next[i - c * stride + k * stride] = true;
            }
        }
        cur = next;
    }
    cur
}

/// One level's setup: its grid as a box, its cells' size (finest cells `h`
/// mm), the box's faces where it meets them (else a wall nothing reaches:
/// ghosts are written).
pub fn level_setup(s: &Setup, p: &Place, n: [usize; 3], h: f64) -> Setup {
    let lo: V3 = std::array::from_fn(|a| s.lo[a] + p.grid[0][a] as f64 * h);
    let hi: V3 = std::array::from_fn(|a| s.lo[a] + p.grid[1][a] as f64 * h);
    let mut faces = s.faces;
    for a in 0..3 {
        if p.grid[0][a] > 0 {
            faces[a][0] = Face::Wall;
        }
        if p.grid[1][a] < n[a] {
            faces[a][1] = Face::Wall;
        }
    }
    Setup {
        fluid: s.fluid.clone(),
        named: s.named.clone(),
        lo,
        hi,
        h: h * p.size as f64,
        viscosity: s.viscosity,
        density: s.density,
        ports: vec![],
        faces,
        accel: s.accel,
        // the whole box's speed scale: a level inside it meets none of its
        // free or moving faces (whose speeds set it), and started from rest
        // took a lattice speed of 0
        speed: Some(s.speed.unwrap_or_else(|| {
            s.faces.iter().flatten().fold(ink_core::v3::norm(s.initial_velocity), |v, f| match f {
                Face::Moving(u) | Face::Free(u) => v.max(ink_core::v3::norm(*u)),
                _ => v,
            })
        })),
        lattice_speed: s.lattice_speed,
        density_spread: s.density_spread,
        initial_velocity: s.initial_velocity,
        // (the finest level's walls move as the setup's say: `Lbm::refined`)
        wall_motion: vec![],
        field_results: s.field_results,
        max_steps: s.max_steps,
        tol: s.tol,
        levels: 1,
        band: false,
        level_as: None,
    }
}
