//! The lattice built for a setup, on the GPU: its levels, and building,
//! retiming and restarting it.

use super::*;

/// The lattice built for a setup, on the GPU: step it, sample it, read it.
pub struct Lbm {
    pub(crate) gpu: gpu::Gpu,
    /// Closed (no port, no free face) with a moving wall: its mass held
    /// (`hold_mass`).
    pub(crate) hold: bool,
    pub lattice: Lattice,
    pub origin: V3,
    pub dims: [usize; 3],
    /// kg/m^3, mm^2/s.
    pub(crate) density: f64,
    pub(crate) nu: f64,
    /// The speed scale (mm/s): the setup's, or the drives'.
    pub speed: f64,
    /// The pressure the lattice's rest density stands for (Pa): the
    /// pressure ports' middle one, so its deviations, which fp32 resolves
    /// relative to themselves, are the flow's differences (a fluid at rest
    /// between ports at one pressure is exactly at rest).
    pub(crate) p_ref: f64,
    /// Per body, the force a uniform density deviation of 1 pushes on its
    /// walls (lattice units): to restore the reference pressure's push.
    pub(crate) wall_push: Vec<V3>,
    /// Per record, its share of the field's wall (`Wall`).
    pub(crate) wall: Vec<Wall>,
    /// The pieces of the field's wall (`pieces`): per name, its sums of
    /// force, and the force a uniform density deviation of 1 pushes on them.
    pub(crate) pieces: Vec<(u32, Vec<u32>)>,
    /// Per body, whether its walls take the wall law and why (`turbulent`).
    pub(crate) law: Vec<Treatment>,
    pub(crate) piece_push: Vec<V3>,
    /// The cells, their links and bodies.
    pub(crate) vox: geometry::Voxels,
    pub(crate) walls: [[f64; 3]; 6],
    pub(crate) accel: V3,
    pub(crate) drives: Vec<Drive>,
    pub fluid_cells: usize,
    pub boundary_cells: usize,
    /// The fluid cells each port's links reach (its edge), in the setup's
    /// order.
    pub(crate) port_cells: Vec<Vec<usize>>,
    /// Each port's bodies.
    pub(crate) port_bodies: Vec<Vec<usize>>,
    /// The connected bodies of fluid.
    pub bodies: Vec<Body>,
    /// The ports' sections.
    pub sections: Vec<Section>,
    /// What the grid does not resolve.
    pub warnings: Vec<String>,
    pub steps: usize,
    /// How the drives come up (`Lbm::run`).
    pub(crate) ramp: Ramp,
    /// The fluid's velocity at the start (`Setup::initial_velocity`).
    start: V3,
    /// The running means, since they restarted.
    pub(crate) running: Gathered,
    /// The averaging window's (`open_window`); None: closed.
    pub(crate) window: Option<Gathered>,
    /// Full field results were requested by the caller.
    pub(crate) field_results: bool,
    /// The coarser levels of a refined lattice (`refine`); this lattice is
    /// its finest.
    pub(crate) levels: Option<Box<Levels>>,
    /// The level of its own it took (`own_level`), as another run is told
    /// it; a uniform lattice's, none.
    pub level: LevelAs,
}

/// A refined lattice's coarser levels, coarsest first, and the couplings
/// between each and the next finer (the last's with the finest, the
/// `Lbm`'s own).
pub(crate) struct Levels {
    pub(crate) coarse: Vec<Coarse>,
    pub(crate) couplings: Vec<refine::Coupling>,
    /// The cells the finest level owns (its region, not its ghosts).
    pub(crate) owned: Vec<bool>,
    /// Per piece of the wall (`Lbm::pieces`), whether its walls riding the
    /// free stream lie on more than one level (`RIDING_CUT`).
    pub(crate) cut: Vec<bool>,
}

/// Why the force of a piece whose walls ride the free stream across a
/// level's edge is not settled (`PieceReport::unsettled`).
pub const RIDING_CUT: &str = "its walls ride the free stream and cross a level's edge: each level carries its own staircase of them, and where it ends the stream meets a step their shape does not have, which the force reads (a rail 3 mm tall riding under a block, on levels of 1, 2 and 4 mm cells, read +0.44 mN over its length against -0.08 on 1 mm cells throughout, up to 0.27 mN of it in one 16 mm stretch where no wall disturbs the stream); not settled: give it the finest cells along all its length (one level), or take this force as unknown";

/// A coarser level: its cells (box, size, voxels, faces' velocities and
/// sections for its constants) on the GPU.
pub(crate) struct Coarse {
    pub(crate) gpu: gpu::Gpu,
    pub(crate) vox: geometry::Voxels,
    pub(crate) lattice: Lattice,
    pub(crate) origin: V3,
    pub(crate) dims: [usize; 3],
    walls: [[f64; 3]; 6],
    sections: Vec<Section>,
    /// The cells it owns: its region less the finer level's.
    pub(crate) owned: Vec<bool>,
    /// Per sum of force (`geometry::Records::sum`), the finest level's body
    /// its walls' force goes to (u32::MAX: none, a record's it does not own,
    /// or a sum of no wall of the field or of walls riding the free stream):
    /// the body of the finest cell at its node, where the finest grid reaches
    /// it and that cell is fluid, else the finest level's largest body (the
    /// free stream's: refined flows meet one through free faces).
    pub(crate) body_of: Vec<u32>,
    /// Per piece of the wall it holds (`pieces`): the finest level's index of
    /// that piece, and the sums of it it owns.
    pub(crate) pieces: Vec<(usize, Vec<u32>)>,
}

impl Coarse {
    /// Level `k` levels out from the finest's lattice `l`: its cells and
    /// time step 2^k times, tau - 1/2 as many times less, the lattice
    /// speed the same.
    fn lattice(l: &Lattice, k: u32) -> Result<Lattice, Error> {
        let f = (1u64 << k) as f64;
        let tau = 0.5 + (l.tau - 0.5) / f;
        if tau - 0.5 < 1e-7 {
            return Err(Error::Setup(format!("refinement: the coarsest level's relaxation time, 1/2 + {:.1e}, is past what fp32 holds: fewer levels", tau - 0.5)));
        }
        Ok(Lattice { dx: l.dx * f, dt: l.dt * f, tau, u_lb: l.u_lb })
    }
}

/// Means being gathered on the GPU: how many samples they hold, and the
/// steps they cover (from where they started to their last sample). One
/// value, so nothing restarts the one without the other.
#[derive(Clone, Copy)]
pub(crate) struct Gathered {
    pub(crate) samples: u32,
    from: usize,
    to: usize,
}

impl Gathered {
    /// Starting at step `at`, empty.
    pub(crate) fn at(at: usize) -> Gathered {
        Gathered { samples: 0, from: at, to: at }
    }

    /// A stride ending at `at`: its time weight, including a short last
    /// stride. With equal strides this is 1 / samples.
    pub(crate) fn add(&mut self, at: usize) -> f32 {
        let span = at - self.to;
        self.samples += 1;
        self.to = at;
        if at > self.from { span as f32 / (at - self.from) as f32 } else { 1.0 / self.samples as f32 }
    }

    /// The steps the samples cover: none without a sample.
    pub(crate) fn covered(&self) -> usize {
        if self.samples == 0 { 0 } else { self.to - self.from }
    }
}

/// The drives coming up (`Lbm::run`): from step `from`, over `steps`
/// steps (0: at once), from `start` of their values to all of them,
/// smoothly (half a cosine).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ramp {
    pub(crate) from: usize,
    pub(crate) steps: usize,
    start: f64,
}

impl Ramp {
    /// The drives' share of their values at step `at`.
    pub(crate) fn share(&self, at: f64) -> f64 {
        let t = ((at - self.from as f64) / self.steps as f64).clamp(0.0, 1.0);
        if self.steps == 0 { 1.0 } else { self.start + (1.0 - self.start) * (0.5 - 0.5 * (std::f64::consts::PI * t).cos()) }
    }
}

impl Lbm {
    pub fn new(s: &Setup, ctx: &Ctx) -> Result<Lbm, Error> {
        if s.levels > 1 {
            return Lbm::refined(s, ctx);
        }
        Lbm::on(s, Domain::new(s, ctx)?, None, None)
    }

    /// A refined lattice (`refine`): its finest level this `Lbm`, its
    /// coarser ones `levels`.
    fn refined(s: &Setup, ctx: &Ctx) -> Result<Lbm, Error> {
        if !s.ports.is_empty() {
            return Err(Error::Setup("refinement takes no ports yet: open the box to the stream with free faces".into()));
        }
        if s.accel.iter().any(|g| *g != 0.0) {
            return Err(Error::Setup("refinement takes no body force yet".into()));
        }
        if s.levels > 8 {
            return Err(Error::Setup(format!("{} levels: at most 8", s.levels)));
        }
        let mut places = refine::places(s, ctx)?;
        let mut n = places[0].grid[1];
        let mut k = places.len() - 1;
        let mut h = s.h;
        let mut setups: Vec<Setup> = places.iter().map(|p| refine::level_setup(s, p, n, h)).collect();
        // a level's sides that are the box's
        let boxed = |p: &refine::Place, n: [usize; 3]| -> [[bool; 2]; 3] { std::array::from_fn(|a| [p.grid[0][a] == 0, p.grid[1][a] == n[a]]) };
        let mut doms: Vec<Domain> = setups.iter().zip(&places).map(|(l, p)| Domain::moved_by(l, &s.wall_motion, boxed(p, n), ctx)).collect::<Result<_, _>>()?;
        // (its walls moving as the flow's do, which a level of its own is
        // judged by; every level's are set below, where a gap they cannot
        // move across is refused: the level of its own may resolve it)
        moving_as(s, &setups[k], &mut doms[k], ctx);
        // a level more in the finest level's thin gaps and round the walls of
        // bodies whose laminar boundary layer is under a cell (`own_level`):
        // the levels as they were, each in half as many finest cells
        let OwnLevel { places: more, level, declined, skipped } = own_level(s, &places, n, &setups[k], &doms[k])?;
        if let Some(more) = more {
            places = more;
            n = n.map(|v| 2 * v);
            h /= 2.0;
            k += 1;
            setups = places.iter().map(|p| refine::level_setup(s, p, n, h)).collect();
            doms.push(Domain::moved_by(&setups[k], &s.wall_motion, boxed(&places[k], n), ctx)?);
        }
        let mut slots: Vec<refine::Slots> = doms.iter().map(|d| refine::Slots::new(d.vox.kind.len())).collect();
        let mut ifaces = vec![];
        for l in 0..k {
            let (a, b) = slots.split_at_mut(l + 1);
            ifaces.push(refine::interface(&places[l], &doms[l].vox, &places[l + 1], &doms[l + 1].vox, &mut a[l], &mut b[0])?);
        }
        // the cells each level owns: its region, less the finer one's
        let owned: Vec<Vec<bool>> = (0..=k)
            .map(|l| {
                let d = places[l].dims();
                (0..d.iter().product::<usize>())
                    .map(|id| {
                        let c = ijk(id, d);
                        places[l].owns(c) && (l == k || !places[l + 1].covers(std::array::from_fn(|a| places[l].grid[0][a] + c[a] * places[l].size)))
                    })
                    .collect()
            })
            .collect();
        for l in 0..k {
            for &id in &ifaces[l].covered {
                doms[l].vox.kind[id] = geometry::SOLID;
            }
        }
        // a finer level's grid cells it neither owns nor has as ghosts: not
        // stepped (a box's grid has none)
        for l in 1..=k {
            let d = places[l].dims();
            for id in 0..doms[l].vox.kind.len() {
                let c = ijk(id, d);
                if !places[l].owns(c) && !places[l].ghost(c) {
                    doms[l].vox.kind[id] = geometry::SOLID;
                }
            }
        }
        // the moving walls on every level that has walls; their speed a
        // speed scale on every level, as a moving face's is (a level's
        // setup has the box's alone: `refine::level_setup`)
        let mut fastest = 0.0f64;
        for (l, d) in doms.iter_mut().enumerate() {
            let f;
            (d.vox.rec.wall_motion, d.vox.rec.motions, f) = wall_motions(&s.wall_motion, free_stream(s), setups[l].lo, setups[l].h, &d.vox, ctx)?;
            d.wall_speed = f;
            fastest = fastest.max(f);
            // (its pieces by them: a wall riding the stream is a kind of its own)
            d.pieces = pieces(&setups[l], &mut d.vox, ctx);
        }
        if s.speed.is_none() {
            for d in doms.iter_mut() {
                d.speed = d.speed.max(fastest);
            }
        }
        // a closed flow driven by moving walls on any level is held at its
        // mass on every level (`Lbm::hold_mass`)
        let levels: Vec<(&Setup, &geometry::Voxels, f64)> = setups.iter().zip(&doms).map(|(l, d)| (l, &d.vox, d.wall_speed)).collect();
        driven_where_closed(s, &levels)?;
        let held = s.ports.is_empty() && free_stream(s).is_none() && moves_fluid(&levels);
        // the wall law where the field's walls are, by the setup's own
        // drives and moving walls: the finest level meets its free stream
        // through the coarser ones (its own faces are the interfaces); a
        // coarser one by its own faces, as `Domain::new` took it
        for (l, d) in doms.iter_mut().enumerate() {
            let stream = if l == k { free_stream(s).map(|u| (u, true)) } else { free_stream(&setups[l]).map(|u| (u, false)) };
            d.law = turbulent(&setups[l], &d.vox, &d.sections, &d.port_bodies, d.nu, stream);
            d.vox.rec.law = wall_law(&setups[l], &d.vox, ctx, &d.law);
        }
        // every piece of the wall on some level reported (its force summed
        // over the levels that own its walls: `Lbm::means`)
        for l in 0..k {
            for (tag, _) in doms[l].pieces.clone() {
                if !doms[k].pieces.iter().any(|(t, _)| *t == tag) {
                    doms[k].pieces.push((tag, vec![]));
                }
            }
        }
        // the finest level's pieces: the walls in cells it owns
        {
            let d = &mut doms[k];
            let rec = &d.vox.rec;
            for (_, rs) in d.pieces.iter_mut() {
                rs.retain(|&a| owned[k][rec.cell[rec.sum(a as usize).0] as usize]);
            }
        }
        let main = doms.pop().unwrap();
        let src = slots[k].collided();
        let mut lb = Lbm::on(&setups[k], main, None, Some(gpu::Sources { src: &src, slots: slots[k].count as usize, owned: &owned[k], gain: false, held }))?;
        lb.hold = held;
        let mut coarse = vec![];
        // (closed: no free face, so its mass is the fluid's to keep)
        let closed = free_stream(s).is_none();
        let largest = (0..lb.vox.bodies.cells.len()).max_by_key(|&b| lb.vox.bodies.cells[b]).unwrap_or(0) as u32;
        for (l, d) in doms.into_iter().enumerate() {
            let lat = Coarse::lattice(&lb.lattice, (k - l) as u32)?;
            let walls: [[f64; 3]; 6] = std::array::from_fn(|f| match setups[l].faces[f / 2][f % 2] {
                Face::Moving(u) | Face::Free(u) => u,
                _ => [0.0; 3],
            });
            let c = constants(&d.vox, &lat, s.density, s.accel, walls, &[], 0.0, &d.sections, d.nu)?;
            let src = slots[l].collided();
            let g = gpu::Gpu::new(
                &d.vox,
                geometry::Link::box_codes(setups[l].faces),
                c,
                &[],
                None,
                Some(gpu::Sources { src: &src, slots: slots[l].count as usize, owned: &owned[l], gain: closed && l == 0, held }),
            )?;
            let mut body_of = vec![u32::MAX; d.vox.rec.sums()];
            for (a, r) in d.vox.rec.body_sums() {
                let id = d.vox.rec.cell[r] as usize;
                if owned[l][id] {
                    let x = geometry::node(setups[l].lo, setups[l].h, ijk(id, d.dims));
                    let fc: Option<Vec<usize>> = (0..3)
                        .map(|k| {
                            let v = ((x[k] - lb.origin[k]) / lb.lattice.dx).floor();
                            (v >= 0.0 && (v as usize) < lb.dims[k]).then_some(v as usize)
                        })
                        .collect();
                    body_of[a] =
                        fc.map(|c| c[0] + lb.dims[0] * (c[1] + lb.dims[1] * c[2])).filter(|&f| lb.vox.kind[f] & 3 != geometry::SOLID).map_or(largest, |f| lb.vox.bodies.label[f]);
                }
            }
            let pieces = d
                .pieces
                .iter()
                .filter_map(|(tag, rs)| {
                    let g = lb.pieces.iter().position(|(t, _)| t == tag)?;
                    Some((g, rs.iter().copied().filter(|&a| owned[l][d.vox.rec.cell[d.vox.rec.sum(a as usize).0] as usize]).collect()))
                })
                .collect();
            coarse.push(Coarse { gpu: g, vox: d.vox, lattice: lat, origin: setups[l].lo, dims: d.dims, walls, sections: d.sections, owned: owned[l].clone(), body_of, pieces });
        }
        let mut couplings = vec![];
        // a closed flow's coarsest cells take back what the edges miss
        // (`refine::Ledger`)
        let gain = closed.then(|| {
            let c = &coarse[0];
            (c.gpu.buffer("gain").clone(), (0..c.vox.kind.len()).filter(|&id| c.owned[id] && c.vox.kind[id] & 3 != geometry::SOLID).count())
        });
        for (l, i) in ifaces.iter().enumerate() {
            let (c, f) = coarse.split_at_mut(l + 1);
            let fine = if l + 1 == k { &mut lb.gpu } else { &mut f[0].gpu };
            couplings.push(refine::Coupling::new(&c[l].gpu, fine, i, gain.as_ref().map(|(b, n)| (b, *n)), l)?);
        }
        // (a coarser level of 0.5 mm, under a finer one round the walls, read "0 mm" in whole millimetres)
        let mm = |dx: f64| format!("{dx:.3}").trim_end_matches('0').trim_end_matches('.').to_string();
        // (the finest's cells it owns: a gap or layer level's box is mostly
        // not its own)
        let own = places[k].mask.iter().filter(|m| **m).count();
        let cells: Vec<String> =
            coarse.iter().map(|c| format!("{} mm {:?}", mm(c.lattice.dx), c.dims)).chain([format!("{:.3} mm {:?}, {own} of them its own", lb.lattice.dx, lb.dims)]).collect();
        lb.warnings.push(format!("solved on {} levels of cells, coarsest first, each a box ({}): the finest round the field's walls and their wake", k + 1, cells.join(", ")));
        if let Some((all, own)) = declined {
            lb.warnings.push(format!(
                "a solid's laminar boundary layer is under {LAYER_CELLS} of a finest cell, and no level finer was put round its walls: \
                 that level's box would hold {all} cells for {own} of its own (more than {} times), the walls it must reach far apart. \
                 Solve the solids in boxes of their own, or give a `res` at which their layer (L / sqrt(Re)) is a cell or more. Its drag \
                 follows where it sits among the cells (see the layer's warning)",
                refine::LEVEL_SPREAD
            ));
        }
        if skipped {
            lb.warnings.push(format!(
                "a solid's laminar boundary layer is under {LAYER_CELLS} of a finest cell, and no level finer was put round its walls: {} levels is the most. Its drag follows where it sits among the cells (see the layer's warning)",
                s.levels
            ));
        }
        // the pieces whose riding walls lie on more than one level
        let rides_in = |rec: &geometry::Records, rs: &[u32]| rs.iter().any(|&a| rec.sum_rides(a as usize));
        let cut: Vec<bool> = (0..lb.pieces.len())
            .map(|g| {
                let fine = rides_in(&lb.vox.rec, &lb.pieces[g].1) as usize;
                fine + coarse.iter().filter(|c| c.pieces.iter().any(|(pg, rs)| *pg == g && rides_in(&c.vox.rec, rs))).count() > 1
            })
            .collect();
        if cut.iter().any(|c| *c) {
            lb.warnings.push(format!("the force of a piece of the wall named in `forces` is not settled: {RIDING_CUT}"));
        }
        lb.levels = Some(Box::new(Levels { coarse, couplings, owned: owned[k].clone(), cut }));
        lb.level = level;
        let (p_ref, u0) = (lb.p_ref, s.initial_velocity);
        lb.init(|_| (p_ref, u0));
        Ok(lb)
    }

    /// Steps per check interval and per sample (`interval`): a refined
    /// lattice's from its coarsest level (its box's sound), in finest steps.
    pub fn interval(&self) -> (usize, usize) {
        match &self.levels {
            None => interval(self.dims, &self.lattice),
            Some(lv) => {
                let (iv, stride) = interval(lv.coarse[0].dims, &lv.coarse[0].lattice);
                (iv * self.period(), stride * self.period())
            }
        }
    }

    /// A refined lattice's coarser levels, coarsest first: per level its
    /// cells' size (mm), box corner, cells per axis, and its velocity (mm/s)
    /// and pressure (Pa) per cell, the means since they restarted or the
    /// current state; NaN in solid and in the cells a finer level covers.
    pub fn coarse_fields(&self, mean: bool) -> Vec<(f64, V3, [usize; 3], Vec<[f32; 3]>, Vec<f32>)> {
        let Some(lv) = &self.levels else { return vec![] };
        let pa = self.pa() as f32;
        lv.coarse
            .iter()
            .map(|c| {
                let cc = c.lattice.c() as f32;
                let (u, p) = c
                    .gpu
                    .fields(mean)
                    .iter()
                    .zip(&c.vox.kind)
                    .map(|(v, k)| if k & 3 == geometry::SOLID { ([f32::NAN; 3], f32::NAN) } else { ([v[0] * cc, v[1] * cc, v[2] * cc], v[3] * pa + self.p_ref as f32) })
                    .unzip();
                (c.lattice.dx, c.origin, c.dims, u, p)
            })
            .collect()
    }

    /// The fluid's mass over the lattice (kg), its current state: each cell
    /// its density times its volume, a refined lattice's cells where their
    /// level owns them (not ghosts, nor cells a finer level covers), and the
    /// density its coarsest level's next step adds to them (`refine::Ledger`).
    pub fn mass(&self) -> f64 {
        // (a cell's pressure in lattice units is its density deviation / 3)
        let sum = |raw: Vec<[f32; 4]>, kind: &[u32], owned: Option<&[bool]>, h: f64| -> f64 {
            raw.iter()
                .enumerate()
                .filter(|(id, _)| kind[*id] & 3 != geometry::SOLID && owned.is_none_or(|o| o[*id]))
                .map(|(_, v)| (1.0 + 3.0 * v[3] as f64) * self.density * (h * 1e-3).powi(3))
                .sum()
        };
        let mut m = sum(self.gpu.fields(false), &self.vox.kind, self.levels.as_ref().map(|l| &l.owned[..]), self.lattice.dx);
        if let Some(lv) = &self.levels {
            for c in &lv.coarse {
                m += sum(c.gpu.fields(false), &c.vox.kind, Some(&c.owned), c.lattice.dx);
            }
            // what the levels' edges missed, which the coarsest level's next
            // step adds to each of its cells (`refine::Ledger`)
            let c = &lv.coarse[0];
            if let Some(g) = c.gpu.gain() {
                let cells = (0..c.vox.kind.len()).filter(|&id| c.owned[id] && c.vox.kind[id] & 3 != geometry::SOLID).count();
                m += g as f64 * cells as f64 * self.density * (c.lattice.dx * 1e-3).powi(3);
            }
        }
        m
    }

    /// A closed flow with moving walls back at mass `m0` (kg) at its next
    /// step, every population scaled alike (`Gpu::rescale`); others as they
    /// are. A moving wall's links (Bouzidi's, with Lallemand and Luo's term)
    /// trade mass with the fluid: their defect, taken back node by node as
    /// a still wall's is (on the rest population), is a source and a sink
    /// along the wall that drives a flow of its own (a drum's fluid off its
    /// rigid rotation by 16%, Taylor-Couette's by 4.4% at tau 0.75 and 13.8%
    /// at 0.5025); left in the fluid, it spreads as a uniform change of
    /// density, which drives none, and is returned here.
    pub fn hold_mass(&mut self, m0: f64) {
        if !self.hold {
            return;
        }
        let e = (m0 / self.mass() - 1.0) as f32;
        if e.is_finite() && e != 0.0 {
            self.gpu.rescale(e);
            if let Some(lv) = self.levels.as_mut() {
                lv.coarse.iter_mut().for_each(|c| c.gpu.rescale(e));
            }
        }
    }

    /// Finest steps per step of the coarsest level (1 unrefined).
    pub fn period(&self) -> usize {
        self.levels.as_ref().map_or(1, |l| 1 << l.coarse.len())
    }

    /// The lattice for a setup's domain, its buffers planned for a binding
    /// limit of at most `cap`; a refined level's sources (`refine`).
    pub(crate) fn on(s: &Setup, d: Domain, cap: Option<u64>, refine: Option<gpu::Sources>) -> Result<Lbm, Error> {
        let Domain { dims, vox, sections, port_cells, port_bodies, pieces, law, nu, speed, pressure, .. } = d;
        let wall = Wall::of(&vox.rec);
        let h = s.h;
        let lat = Lattice::choose(h, nu, s.density, speed, pressure, s.lattice_speed, s.density_spread)?;
        let p0 = s.ports.iter().filter_map(|p| if let Drive::Pressure(v) = p.drive { Some(v) } else { None });
        let (lo, hi) = p0.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(v), b.max(v)));
        let p_ref = if lo.is_finite() { 0.5 * (lo + hi) } else { 0.0 };
        let mut wall_push = vec![[0.0; 3]; vox.bodies.cells.len()];
        for (a, r) in vox.rec.body_sums() {
            let b = vox.bodies.label[vox.rec.cell[r] as usize] as usize;
            wall_push[b] = ink_core::v3::add(wall_push[b], push(&vox.rec, a));
        }
        let walls: [[f64; 3]; 6] = std::array::from_fn(|f| match s.faces[f / 2][f % 2] {
            Face::Moving(u) | Face::Free(u) => u,
            _ => [0.0; 3],
        });
        let bodies: Vec<Body> = vox.bodies.cells.iter().zip(&vox.bodies.driven).map(|(&cells, &driven)| Body { cells, driven }).collect();
        let drives: Vec<Drive> = s.ports.iter().map(|p| p.drive.clone()).collect();
        let c = constants(&vox, &lat, s.density, s.accel, walls, &drives, p_ref, &sections, nu)?;
        let piece_push: Vec<V3> = pieces.iter().map(|(_, rs)| rs.iter().fold([0.0; 3], |p, &a| ink_core::v3::add(p, push(&vox.rec, a as usize)))).collect();
        let lists: Vec<Vec<u32>> = pieces.iter().map(|p| p.1.clone()).collect();
        let gpu = gpu::Gpu::new(&vox, geometry::Link::box_codes(s.faces), c, &lists, cap, refine)?;
        let hold = s.ports.is_empty() && free_stream(s).is_none() && (walls.iter().any(|w| *w != [0.0; 3]) || vox.rec.wall_motion.iter().flatten().any(|m| *m != 0));
        let gpu_note = gpu_warning(&gpu.adapter);
        let mut lb = Lbm {
            gpu,
            hold,
            lattice: lat,
            origin: s.lo,
            dims,
            density: s.density,
            nu,
            speed,
            p_ref,
            wall_push,
            wall,
            pieces,
            piece_push,
            fluid_cells: vox.fluid_cells,
            boundary_cells: vox.rec.len(),
            warnings: vox.warnings.iter().cloned().chain(law_warnings(&vox, &law, &port_bodies, s)).chain(gpu_note).collect(),
            law,
            vox,
            walls,
            accel: s.accel,
            drives,
            port_cells,
            port_bodies,
            bodies,
            sections,
            steps: 0,
            ramp: Ramp { from: 0, steps: if s.initial_velocity == [0.0; 3] { interval(dims, &lat).0 } else { 0 }, start: 0.0 },
            start: s.initial_velocity,
            running: Gathered::at(0),
            window: None,
            field_results: s.field_results,
            levels: None,
            level: LevelAs::Left,
        };
        // at the reference pressure
        let u0 = s.initial_velocity;
        lb.init(|_| (p_ref, u0));
        Ok(lb)
    }

    /// The same lattice at time step `dt`, its kernels kept, started from
    /// its means (velocity and pressure, as they are in physical units): the
    /// steps go on counting, the means start again.
    /// Started from means gathered while the drives came up (a retime at
    /// the first check), the drives start again at the share the means were
    /// gathered at, and come up over a check interval: at their full values
    /// the means met them at once, an impulsive start half as large (the
    /// Ahmed tunnel on 20 mm cells, retimed at its first check, diverged).
    pub fn retime(&mut self, dt: f64) -> Result<(), Error> {
        let (u, p) = self.fields(true);
        let (a, b) = (self.running.from, self.steps.max(self.running.from + 1));
        let mean_share = (0..64).map(|k| self.ramp.share(a as f64 + (k as f64 + 0.5) / 64.0 * (b - a) as f64)).sum::<f64>() / 64.0;
        let l = self.lattice;
        let lat = Lattice::at(l.dx, self.nu, l.u_lb * l.dx / l.dt, dt)?;
        self.gpu.retime(constants(&self.vox, &lat, self.density, self.accel, self.walls, &self.drives, self.p_ref, &self.sections, self.nu)?);
        self.lattice = lat;
        let (c, pa, p_ref) = (lat.c(), self.pa(), self.p_ref);
        self.gpu.init(&|id| {
            if p[id].is_nan() { (0.0, [0.0; 3]) } else { (3.0 * (p[id] as f64 - p_ref) / pa, u[id].map(|v| v as f64 / c)) }
        });
        self.ramp = Ramp { from: self.steps, steps: if mean_share < 1.0 { interval(self.dims, &lat).0 } else { 0 }, start: mean_share };
        self.running = Gathered::at(self.steps);
        self.window = None;
        let old = l;
        self.coarse_retime(&lat, Some(old))?;
        Ok(())
    }

    /// The coarser levels at the finest's new lattice `lat`, started from
    /// their means (`old`: the lattice they were gathered at), or (None) as
    /// they started.
    fn coarse_retime(&mut self, lat: &Lattice, old: Option<Lattice>) -> Result<(), Error> {
        let (density, accel, p_ref, nu, start) = (self.density, self.accel, self.p_ref, self.nu, self.start);
        let Some(lv) = self.levels.as_mut() else { return Ok(()) };
        let k = lv.coarse.len();
        for (l, c) in lv.coarse.iter_mut().enumerate() {
            let nl = Coarse::lattice(lat, (k - l) as u32)?;
            c.gpu.retime(constants(&c.vox, &nl, density, accel, c.walls, &[], p_ref, &c.sections, nu)?);
            let ratio = old.map(|o| o.c() / nl.c());
            let raw = c.gpu.fields(true);
            c.gpu.init(&|id| match ratio {
                // velocity in lattice units scales with c; pressure stays
                Some(r) if raw[id][0].is_finite() => (raw[id][3] as f64 * 3.0 * r * r, raw[id].map(|v| v as f64 * r)[..3].try_into().unwrap()),
                Some(_) => (0.0, [0.0; 3]),
                None => (0.0, start.map(|v| v / nl.c())),
            });
            c.lattice = nl;
        }
        Ok(())
    }

    /// The same lattice at time step `dt`, started again as it started (at
    /// the setup's initial velocity, its drives coming up from rest over a
    /// check interval): for a flow that diverged, whose state is lost. The
    /// steps go on counting, the means start again.
    pub fn restart(&mut self, dt: f64) -> Result<(), Error> {
        let l = self.lattice;
        let lat = Lattice::at(l.dx, self.nu, l.u_lb * l.dx / l.dt, dt)?;
        self.gpu.retime(constants(&self.vox, &lat, self.density, self.accel, self.walls, &self.drives, self.p_ref, &self.sections, self.nu)?);
        self.lattice = lat;
        let (p_ref, u0) = (self.p_ref, self.start);
        self.coarse_retime(&lat, None)?;
        self.init(|_| (p_ref, u0));
        // (its steps its own: the run before is gone)
        self.steps = 0;
        self.ramp = Ramp { from: self.steps, steps: if u0 == [0.0; 3] { interval(self.dims, &lat).0 } else { 0 }, start: 0.0 };
        self.running = Gathered::at(self.steps);
        self.window = None;
        Ok(())
    }

    pub fn adapter(&self) -> &str {
        &self.gpu.adapter
    }

    /// Body `b`'s walls' treatment (`WallLaw`: the wall law or the no-slip
    /// wall, and why).
    pub fn wall_law(&self, b: usize) -> Option<WallLaw> {
        let w = self.law.get(b)?;
        let (nodes, wall_nodes) = law_nodes(&self.vox, b);
        Some(WallLaw { law: w.law, layer_cells: w.layer_cells, nodes, wall_nodes, why: w.why.clone() })
    }

    pub fn cells(&self) -> usize {
        self.vox.kind.len()
    }

    pub(crate) fn pa(&self) -> f64 {
        self.density * (self.lattice.c() * 1e-3).powi(2)
    }
}

/// The spread of the pressure ports' pressures (Pa).
pub(crate) fn pressure_spread(ports: &[Port]) -> f64 {
    let p = ports.iter().filter_map(|p| if let Drive::Pressure(v) = p.drive { Some(v) } else { None });
    let (lo, hi) = p.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(v), b.max(v)));
    if lo.is_finite() { hi - lo } else { 0.0 }
}

/// The area a port's flow crosses (mm^2): its largest section that does
/// not close on itself, else all its sections' faces.
pub(crate) fn port_area(sections: &[Section], k: usize, h: f64) -> f64 {
    let open = sections.iter().filter(|s| s.port == k && !s.closed(h)).map(|s| s.area()).fold(0.0, f64::max);
    if open > 0.0 { open } else { sections.iter().filter(|s| s.port == k).map(|s| s.faces_area(h)).sum() }
}

/// The kernels' constants for these cells at lattice `lat` (`gpu::Constants`).
pub(crate) fn constants(
    vox: &geometry::Voxels,
    lat: &Lattice,
    density: f64,
    accel: V3,
    walls: [[f64; 3]; 6],
    drives: &[Drive],
    p_ref: f64,
    sections: &[Section],
    nu: f64,
) -> Result<gpu::Constants, Error> {
    let (h, c) = (lat.dx, lat.c());
    Ok(gpu::Constants {
        tau: lat.tau,
        accel: accel.map(|g| g * lat.dt * lat.dt / h),
        walls: walls.map(|u| u.map(|v| v / c)),
        ports: port_params(vox, lat, density, drives, p_ref),
        // the velocity and speed ports' velocities, and the speed sections'
        // turbulent inflow
        inflow: inflow_plan(vox, lat, drives, sections, nu, walls.map(|u| u.iter().any(|v| *v != 0.0)))?,
        wall_scale: 1.0 / c,
    })
}

/// The velocity and speed ports' velocities and the speed sections'
/// turbulent inflow (`inflow::plan`),
/// a speed section's Reynolds number from its flux, its speed times its
/// area (what its links bring, as the report measures it: `port_reynolds`).
pub(crate) fn inflow_plan(vox: &geometry::Voxels, lat: &Lattice, drives: &[Drive], sections: &[Section], nu: f64, moving: [bool; 6]) -> Result<inflow::Inflow, Error> {
    let flows: Vec<Option<f64>> = sections
        .iter()
        .map(|s| match drives[s.port] {
            // (its flux: its links bring v times its area, `inflow::plan`)
            Drive::Speed(v) => Some(v.abs() * s.area()),
            _ => None,
        })
        .collect();
    let (each, _) = port_reynolds(sections, lat.dx, nu, drives.len(), &flows);
    inflow::plan(vox, lat, drives, sections, &each, nu, moving)
}

/// The ports' parameters for the kernels at lattice `lat`, pressures from
/// the reference pressure.
fn port_params(vox: &geometry::Voxels, lat: &Lattice, density: f64, drives: &[Drive], p_ref: f64) -> Vec<gpu::PortParams> {
    let (h, c) = (lat.dx, lat.c());
    // Pa per lattice pressure (p = drho / 3)
    let pa = density * (c * 1e-3).powi(2);
    // per port, the nodes its links reach that take its mass (not its
    // staircase's corners)
    let mut edge = vec![0usize; drives.len()];
    for (r, &p) in vox.rec.port.iter().enumerate() {
        if p != 0 && !vox.rec.corner(r) {
            edge[p as usize - 1] += 1;
        }
    }
    drives
        .iter()
        .zip(&edge)
        .map(|(d, nodes)| match *d {
            Drive::Velocity(u) => [1.0, (u[0] / c) as f32, (u[1] / c) as f32, (u[2] / c) as f32],
            Drive::Speed(_) | Drive::Profile(_) => [1.0, 0.0, 0.0, 0.0],
            Drive::Pressure(p) => [2.0, (3.0 * (p - p_ref) / pa) as f32, 0.0, 0.0],
            Drive::Flow(q) => [3.0, (q * lat.dt / h.powi(3)) as f32, *nodes as f32, 0.0],
        })
        .collect()
}
