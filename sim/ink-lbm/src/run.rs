//! Stepping the lattice and reading it: its means, forces, fields and
//! walls' y+.

use super::*;

impl Lbm {
    /// Restart from equilibrium at `state(x)` = (pressure Pa, velocity
    /// mm/s) at each node: the step count and the means start again.
    pub fn init(&mut self, state: impl Fn(V3) -> (f64, V3) + Sync) {
        let (pa, c, p_ref) = (self.pa(), self.lattice.c(), self.p_ref);
        // All levels have the same c and pressure unit.
        let init = |gpu: &mut gpu::Gpu, origin, h, dims| {
            gpu.init(&|id| {
                let (p, u) = state(geometry::node(origin, h, ijk(id, dims)));
                (3.0 * (p - p_ref) / pa, u.map(|v| v / c))
            });
        };
        init(&mut self.gpu, self.origin, self.lattice.dx, self.dims);
        if let Some(lv) = self.levels.as_mut() {
            for l in &mut lv.coarse {
                init(&mut l.gpu, l.origin, l.lattice.dx, l.dims);
            }
        }
        self.steps = 0;
        self.running = Gathered::at(0);
        self.window = None;
    }

    /// Advance `steps` time steps (queued; `finish` waits). Started from
    /// rest, the drives (the velocity,
    /// speed and flow-rate inlets, the moving walls) come up smoothly over
    /// the first check interval, two of the box's acoustic periods, a
    /// sample's steps at a time: from 0 to 1/2 - cos(pi t / T) / 2 of their
    /// values. Set going at once, a drive sends a pressure wave of rho c_s u
    /// through the fluid (a density step of u / c_s, 8.7% at lattice speed
    /// 0.05) that a lattice near tau 1/2 barely damps: a wind tunnel on 10
    /// mm cells (13 M) diverged within 2000 steps, its density 9% apart at
    /// step 600. Coming up over T, the fluid's column (length L) is
    /// accelerated by a pressure difference of about rho L du/dt, a density
    /// spread of (pi / 2) (u / c_s) (L / c_s T), under 2% over two periods.
    pub fn run(&mut self, steps: usize) {
        let mut done = 0;
        while done < steps {
            let r = self.ramp;
            let ramping = self.steps < r.from + r.steps;
            let m = if ramping { (steps - done).min(STRIDE).min(r.from + r.steps - self.steps) } else { steps - done };
            let share = r.share(self.steps as f64 + 0.5 * m as f64) as f32;
            self.gpu.drive(share);
            if self.levels.is_some() {
                // whole steps of the coarsest level
                let p = self.period();
                let m = m.div_ceil(p) * p;
                if let Some(lv) = self.levels.as_mut() {
                    lv.coarse.iter_mut().for_each(|c| c.gpu.drive(share));
                }
                for _ in 0..m / p {
                    self.cycle(0);
                }
                self.steps += m;
                done += m;
                continue;
            }
            self.gpu.run(m);
            self.steps += m;
            done += m;
        }
    }

    /// One step of level `l` (0 the coarsest), the finer ones' two each
    /// first, then the coupling with the next finer: VirtualFluids' order
    /// (`refine`).
    fn cycle(&mut self, l: usize) {
        let k = self.levels.as_ref().unwrap().coarse.len();
        if l == k {
            self.gpu.run(1);
            return;
        }
        self.cycle(l + 1);
        self.cycle(l + 1);
        let lv = self.levels.as_mut().unwrap();
        lv.coarse[l].gpu.run(1);
        let lv = self.levels.as_ref().unwrap();
        let fine = if l + 1 == k { &self.gpu } else { &lv.coarse[l + 1].gpu };
        lv.couplings[l].run(&lv.coarse[l].gpu, fine);
    }

    pub fn finish(&self) {
        self.gpu.finish();
    }

    /// Restart the running means at this step. Unsampled steps belong to
    /// the old interval; preserve them in an open window before restarting.
    pub fn reset_means(&mut self) {
        if self.gpu.pending() {
            let wc = self.window.as_mut().map_or(0.0, |g| g.add(self.steps));
            self.gpu.sample(0.0, wc);
            if let Some(lv) = self.levels.as_mut() {
                lv.coarse.iter_mut().for_each(|c| c.gpu.sample(0.0, wc));
            }
        }
        self.running = Gathered::at(self.steps);
    }

    /// Fold every local step's wall force, port flow/pressure and stress
    /// into their means. Running cell means read the stored state at each
    /// sample; an open averaging window collects every local step's fields.
    /// A sample with no elapsed steps leaves all means unchanged.
    pub fn sample(&mut self) {
        self.sample_into(true);
    }

    /// `sample`, the window's means gathering it only if `window`.
    pub(crate) fn sample_into(&mut self, window: bool) {
        if !self.gpu.pending() {
            return;
        }
        let w = self.running.add(self.steps);
        let wc = match &mut self.window {
            Some(g) if window => g.add(self.steps),
            _ => 0.0,
        };
        self.gpu.sample(w, wc);
        if let Some(lv) = self.levels.as_mut() {
            lv.coarse.iter_mut().for_each(|c| c.gpu.sample(w, wc));
        }
    }

    /// Open the averaging window: from the next sample on, its means
    /// (`window_fields`) gather every sample, until the lattice restarts.
    /// Only a requested field result accumulates every local step; other
    /// windows use the stored state at each sample.
    pub fn open_window(&mut self) {
        if self.gpu.pending() {
            self.sample_into(false);
        }
        self.gpu.collect_fields(self.field_results);
        if let Some(lv) = self.levels.as_mut() {
            lv.coarse.iter_mut().for_each(|c| c.gpu.collect_fields(self.field_results));
        }
        self.window = Some(Gathered::at(self.steps));
    }

    /// The steps the cell means' samples cover, from where they restarted
    /// to their last sample: the averaging window's (`window_fields`), or
    /// the running means' (`fields(true)`). The one source of a duration
    /// stated for them.
    pub fn covered(&self, window: bool) -> usize {
        if window { self.window.map_or(0, |g| g.covered()) } else { self.running.covered() }
    }

    /// Close the averaging window: its means are dropped.
    pub fn close_window(&mut self) {
        if self.gpu.pending() {
            self.sample_into(false);
        }
        self.gpu.collect_fields(false);
        if let Some(lv) = self.levels.as_mut() {
            lv.coarse.iter_mut().for_each(|c| c.gpu.collect_fields(false));
        }
        self.window = None;
    }

    /// Samples the averaging window holds (None: closed).
    pub fn window_samples(&self) -> Option<u32> {
        self.window.map(|g| g.samples)
    }

    /// The averaging window's means per cell, x fastest: velocity (mm/s),
    /// pressure (Pa) and the rms of the speed's fluctuation about its mean
    /// (mm/s, sqrt(<|u|^2> - |<u>|^2)). NaN in solid.
    pub fn window_fields(&self) -> (Vec<[f32; 3]>, Vec<f32>, Vec<f32>) {
        let raw = self.gpu.window();
        let (c, pa) = (self.lattice.c() as f32, self.pa() as f32);
        let mut out = (Vec::with_capacity(raw.len()), Vec::with_capacity(raw.len()), Vec::with_capacity(raw.len()));
        for (v, k) in raw.iter().zip(&self.vox.kind) {
            if k & 3 == geometry::SOLID {
                out.0.push([f32::NAN; 3]);
                out.1.push(f32::NAN);
                out.2.push(f32::NAN);
            } else {
                out.0.push([v[0] * c, v[1] * c, v[2] * c]);
                out.1.push(v[3] * pa + self.p_ref as f32);
                out.2.push((v[4] - v[0] * v[0] - v[1] * v[1] - v[2] * v[2]).max(0.0).sqrt() * c);
            }
        }
        out
    }

    /// The series' running means and variances since the means restarted,
    /// physical units: per port its flow (mm^3/s) and pressure (Pa), then
    /// the force on the field's walls (N) along x, y, z (as `means`: with
    /// the reference pressure's push), then each piece's.
    pub fn series(&self) -> Vec<(f64, f64)> {
        let l = &self.lattice;
        let kf = force_scale(l, self.density);
        let kq = l.dx.powi(3) / l.dt;
        let pa = self.pa();
        let delta = 3.0 * self.p_ref / pa;
        let all: V3 = self.wall_push.iter().fold([0.0; 3], |a, w| ink_core::v3::add(a, *w));
        let push = |g: usize, a: usize| if g == 0 { all[a] } else { self.piece_push[g - 1][a] } * delta * kf;
        let raw = self.gpu.series();
        let np = self.port_cells.len();
        raw.iter()
            .enumerate()
            .map(|(k, v)| {
                let (m, var) = (v[0] as f64, v[1].max(0.0) as f64);
                if k >= 2 * np {
                    (m * kf + push((k - 2 * np) / 3, (k - 2 * np) % 3), var * kf * kf)
                } else if k % 2 == 0 {
                    (m * kq, var * kq * kq)
                } else {
                    (m * pa + self.p_ref, var * pa * pa)
                }
            })
            .collect()
    }

    /// The mean force of the fluid on the walls the field bounds (N) since
    /// the means restarted, relative to the reference pressure (as the
    /// reported pressure is).
    pub fn force(&self) -> V3 {
        self.means().force
    }

    /// The means since they restarted, in physical units.
    pub fn means(&self) -> Means {
        let l = &self.lattice;
        let kf = force_scale(l, self.density);
        let kq = l.dx.powi(3) / l.dt;
        let pa = self.pa();
        // the reference pressure's push on the walls, which the lattice's
        // deviations leave out
        let delta = 3.0 * self.p_ref / pa;
        let body_force: Vec<V3> = self.wall_push.iter().map(|w| w.map(|v| v * delta * kf)).collect();
        let mut m = Means {
            force: body_force.iter().fold([0.0; 3], |a, f| std::array::from_fn(|k| a[k] + f[k])),
            body_force,
            flow: vec![0.0; self.port_cells.len()],
            pressure: vec![self.p_ref; self.port_cells.len()],
            section_flow: vec![],
            piece_force: self.piece_push.iter().map(|w| w.map(|v| v * delta * kf)).collect(),
        };
        let rec = self.gpu.records();
        for (f, (_, rs)) in m.piece_force.iter_mut().zip(&self.pieces) {
            add_piece_force(f, rs, &rec, kf);
        }
        m.section_flow = self.sections.iter().map(|s| s.records.iter().map(|&r| rec[r].flux as f64 * kq).sum()).collect();
        // a refined lattice's walls on coarser levels, where they own them,
        // at their own scale (`Coarse::body_of`; a level that owns none, a
        // body's or a piece's, is not read)
        if let Some(lv) = &self.levels {
            for c in lv.coarse.iter().filter(|c| c.body_of.iter().any(|b| *b != u32::MAX) || c.pieces.iter().any(|p| !p.1.is_empty())) {
                let kc = force_scale(&c.lattice, self.density);
                let rec = c.gpu.records();
                for (g, rs) in &c.pieces {
                    add_piece_force(&mut m.piece_force[*g], rs, &rec, kc);
                }
                for (v, &b) in rec.iter().zip(&c.body_of) {
                    if (b as usize) < m.body_force.len() {
                        m.add_body_force(b as usize, v.force, kc);
                    }
                }
            }
        }
        // (a refined lattice's finest level: the walls in cells it owns, not
        // its ghosts' nor its unstepped cells', which a coarser level owns)
        let owned = self.levels.as_ref().map(|lv| &lv.owned);
        for (s, r) in self.vox.rec.body_sums() {
            let cell = self.vox.rec.cell[r] as usize;
            if owned.is_none_or(|o| o[cell]) {
                let b = self.vox.bodies.label[cell] as usize;
                m.add_body_force(b, rec[s].force, kf);
            }
        }
        for (v, &p) in rec.iter().zip(&self.vox.rec.port).filter(|(_, p)| **p != 0) {
            m.flow[p as usize - 1] += v.flux as f64 * kq;
            m.pressure[p as usize - 1] += v.pressure as f64 * pa / self.port_cells[p as usize - 1].len() as f64;
        }
        m
    }

    /// Per body, its walls' first-node y+ (`YPlus`; None: no wall of the
    /// field bounds it), from each wall node's viscous stress
    /// (`shader::wall_stress`): the running means', or the averaging
    /// window's (`window`), the window the cell means are over.
    pub fn y_plus(&self, window: bool) -> Vec<Option<YPlus>> {
        // per body: least, area-weighted sum, largest, area; nodes unknown;
        // whether any wall bounds it
        let mut acc = vec![(f64::INFINITY, 0.0, f64::NEG_INFINITY, 0.0, 0usize, false); self.bodies.len()];
        for (r, y) in self.node_y_plus(window).into_iter().enumerate() {
            let Some(y) = y else { continue };
            let e = &mut acc[self.vox.bodies.label[self.vox.rec.cell[r] as usize] as usize];
            e.5 = true;
            match y {
                Some(y) => {
                    let w = self.wall[r].area;
                    (e.0, e.1, e.2, e.3) = (e.0.min(y), e.1 + w * y, e.2.max(y), e.3 + w);
                }
                None => e.4 += 1,
            }
        }
        acc.into_iter()
            .map(|(min, sum, max, area, unknown, walled)| {
                walled.then(|| {
                    let known = area > 0.0;
                    YPlus { min: if known { min } else { f64::NAN }, mean: if known { sum / area } else { f64::NAN }, max: if known { max } else { f64::NAN }, unknown }
                })
            })
            .collect()
    }

    /// Per record, its node's y+: its distance from its wall (`Wall`) times
    /// u_tau over nu, u_tau the square root of its wall shear stress over the
    /// density, |sigma|_F / sqrt 2 of its viscous stress's deviator (a wall's
    /// simple shear, whatever its normal). None: no wall of the field by
    /// it; Some(None): its distance is not known.
    pub(crate) fn node_y_plus(&self, window: bool) -> Vec<Option<Option<f64>>> {
        let l = &self.lattice;
        // a lattice speed (u_tau) times a distance in cells, in mm/s mm, over nu
        let k = l.c() * l.dx / self.nu;
        self.gpu
            .records()
            .iter()
            .zip(&self.wall)
            .map(|(m, w)| {
                let [xx, yy, xy, xz, yz] = (if window { m.window_stress } else { m.stress }).map(|v| v as f64);
                let zz = -(xx + yy);
                let tau = ((xx * xx + yy * yy + zz * zz + 2.0 * (xy * xy + xz * xz + yz * yz)) / 2.0).sqrt();
                (w.area > 0.0).then(|| w.reach.map(|d| d * tau.sqrt() * k))
            })
            .collect()
    }

    /// Per cell, the port whose links reach it (1-based; 0 none) and the mean
    /// volume flow (mm^3/s) they brought into it since the means restarted:
    /// each port's edge, node by node, as the lattice measured it. A node
    /// is in one body of fluid, and its flow's sign is its direction (in,
    /// from the port; out, negative); a port's nodes sum to its flow. (Shared
    /// among the port's cells its links came from, found by wrapping every
    /// coordinate, a link reflected off a free-slip face credited the wrong
    /// cell: two velocity inlets read 8.694 and 54.107 mm^3/s for 5.671 and
    /// 57.130.)
    pub fn port_flows(&self) -> Vec<(u32, f64)> {
        let l = &self.lattice;
        let kq = l.dx.powi(3) / l.dt;
        let mut q = vec![(0, 0.0); self.cells()];
        let rec = &self.vox.rec;
        for (r, v) in self.gpu.records().iter().enumerate().take(rec.len()) {
            if rec.port[r] != 0 {
                q[rec.cell[r] as usize] = (rec.port[r], v.flux as f64 * kq);
            }
        }
        q
    }

    /// Velocity (mm/s) and pressure (Pa) per cell, x fastest: the means
    /// since they restarted, or the current state. NaN in solid.
    pub fn fields(&self, mean: bool) -> (Vec<[f32; 3]>, Vec<f32>) {
        let raw = self.gpu.fields(mean);
        let (c, pa) = (self.lattice.c() as f32, self.pa() as f32);
        raw.iter()
            .zip(&self.vox.kind)
            .map(|(v, k)| if k & 3 == geometry::SOLID { ([f32::NAN; 3], f32::NAN) } else { ([v[0] * c, v[1] * c, v[2] * c], v[3] * pa + self.p_ref as f32) })
            .unzip()
    }

    /// The node of cell index `id`.
    pub fn node(&self, id: usize) -> V3 {
        geometry::node(self.origin, self.lattice.dx, ijk(id, self.dims))
    }

    /// Each port's Reynolds number from its sections' flows (mm^3/s, None:
    /// not known; `port_reynolds`).
    pub fn reynolds(&self, section_flows: &[Option<f64>]) -> Vec<Option<f64>> {
        port_reynolds(&self.sections, self.lattice.dx, self.nu, self.port_cells.len(), section_flows).1
    }

    /// Port `k`'s largest section that does not close on itself (`port_section`).
    pub fn section(&self, k: usize) -> Option<(f64, f64)> {
        port_section(&self.sections, self.lattice.dx, k)
    }

    /// Per cell, the port whose region holds it (1-based; 0 none), and its
    /// links open toward +x, +y, +z (bits 0, 1, 2), to its neighbour there
    /// (across a periodic face, the opposite face's cell): between fluid
    /// cells, pulled (no wall the field places between them); between a
    /// port's cell and a fluid one, the port's link.
    pub fn cell_links(&self) -> (Vec<u32>, Vec<u8>) {
        let n = self.cells();
        let v = &self.vox;
        // the link bringing c_j into a cell from the one below it along a,
        // and from the one above
        let from_below = [[1, 0, 0], [0, 1, 0], [0, 0, 1]].map(d3q27::dir);
        let from_above = [[-1, 0, 0], [0, -1, 0], [0, 0, -1]].map(d3q27::dir);
        let code = |id: usize, j: usize| (v.kind[id] & 3 == geometry::BOUNDARY).then(|| v.rec.q[j][(v.kind[id] >> 2) as usize]);
        let links = (0..n)
            .map(|id| {
                let c = ijk(id, self.dims);
                let mut bits = 0u8;
                for a in 0..3 {
                    let mut u = c;
                    u[a] += 1;
                    if u[a] == self.dims[a] {
                        if !v.periodic[a] {
                            continue;
                        }
                        u[a] = 0;
                    }
                    let up = index(u, self.dims);
                    let open = match (v.port[id], v.port[up]) {
                        (0, 0) => v.kind[id] & 3 != geometry::SOLID && v.pulled(up, from_below[a]),
                        (p, 0) => code(up, from_below[a]) == Some(geometry::Link::Port(p).code()),
                        (0, p) => code(id, from_above[a]) == Some(geometry::Link::Port(p).code()),
                        _ => false,
                    };
                    if open {
                        bits |= 1 << a;
                    }
                }
                bits
            })
            .collect();
        (v.port.clone(), links)
    }
}

/// A record's share of the field's wall: none for a record with no wall
/// link of the field (box faces are not counted, as in the force).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Wall {
    /// The node's distance from the wall (cells): the nearest of its wall
    /// links' crossings, each along its link (`geometry::Records::
    /// wall_reach`). Exact where a link is normal to the wall, never under
    /// the true distance; over a plane wall 1 / cos of the angle between its
    /// normal and the crossing link, at most sqrt 2 (a node nearly a cell
    /// from a wall a little off an axis), sqrt(3/2) at every node of a wall
    /// facing (1, 1, 1) (`a_nodes_distance_is_along_its_nearest_link`).
    /// None: its wall links found no crossing (not known).
    pub(crate) reach: Option<f64>,
    /// The wall area it stands for (cell faces): 6 w_j over its wall links
    /// (a node by a plane wall, 1; one between two, as in a gap one node
    /// across, 2).
    pub(crate) area: f64,
}

impl Wall {
    /// Each record's.
    pub(crate) fn of(rec: &geometry::Records) -> Vec<Wall> {
        (0..rec.len())
            .map(|r| {
                let area = (1..d3q27::Q).filter(|&j| rec.q[j][r] > 0.0).map(|j| 6.0 * d3q27::w(j)).sum();
                let d = rec.wall_reach[r] as f64;
                Wall { reach: d.is_finite().then_some(d), area }
            })
            .collect()
    }
}

/// The force a uniform density deviation of 1 pushes on the walls of sum
/// `a` (`geometry::Records::sum`), by momentum exchange (lattice units: 2
/// w_j c_i over its wall links, i opposite j; a node by a plane wall, 1/3
/// of a cell face along the normal into it).
pub(crate) fn push(rec: &geometry::Records, a: usize) -> V3 {
    let links = rec.sum(a).1;
    (1..d3q27::Q).filter(|j| links >> j & 1 != 0).fold([0.0; 3], |p, j| ink_core::v3::add(p, ink_core::v3::scale(d3q27::C[d3q27::opp(j)].map(|v| v as f64), 2.0 * d3q27::w(j))))
}
