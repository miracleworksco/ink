//! Stepping the lattice: retiming, the drives, the step and its samples.

use super::*;

impl Gpu {
    /// What the kernels are built for: whether a body force acts, which
    /// faces' walls move, whether a port's inflow is turbulent.
    pub(super) fn built(c: &Constants) -> (bool, [bool; 6], bool) {
        (c.accel.iter().any(|g| *g != 0.0), c.walls.map(|u| u.iter().any(|v| *v != 0.0)), !c.inflow.nodes.is_empty())
    }

    /// The lattice at another time step, its kernels and buffers kept: its
    /// constants written (`init` then sets its state).
    pub fn retime(&mut self, c: Constants) {
        assert_eq!(Gpu::built(&c), self.built, "a retime changed what the kernels are built for");
        if !c.ports.is_empty() {
            self.queue().write_buffer(&self.bufs["ports"], 0, bytemuck::cast_slice(&c.ports));
        }
        let f = &c.inflow;
        if self.built.2 {
            for (name, bytes) in inflow_buffers(f) {
                assert_eq!(self.bufs[name].size(), bytes as u64, "a retime changed the turbulent inflow's '{name}'");
            }
            self.queue().write_buffer(&self.bufs["inodes"], 0, bytemuck::cast_slice(&f.nodes));
            self.queue().write_buffer(&self.bufs["tports"], 0, bytemuck::cast_slice(&f.ports));
            self.queue().write_buffer(&self.bufs["tflux"], 0, bytemuck::cast_slice(&f.flux));
        }
        self.half_g = c.accel.map(|g| 0.5 * g);
        let g = c.accel.map(|v| v as f32);
        self.step_u = Uniform {
            drive: self.step_u.drive,
            tau: c.tau as f32,
            g: [g[0], g[1], g[2], c.wall_scale as f32],
            wall: c.walls.map(|u| [u[0] as f32, u[1] as f32, u[2] as f32, 0.0]),
            grid: self.step_u.grid,
            size: self.step_u.size,
            ema: self.step_u.ema,
            offs: self.step_u.offs,
            ..Uniform::zeroed()
        };
        // (the steps before the next sample read it)
        self.uniform(0.0, 0, 0, 0.0);
        self.inflow = c.inflow;
    }

    /// The steps from here on run the drives at this share of their values
    /// (0 to 1): the velocity and speed inlets' velocities, the flow-rate
    /// inlets' mass, the box's walls' velocities.
    pub fn drive(&mut self, share: f32) {
        if share != self.step_u.drive {
            self.step_u.drive = share;
            self.uniform(0.0, 0, 0, 0.0);
        }
    }

    /// Workgroups for `count` threads in rows of `gx` groups.
    pub(super) fn groups_in(count: usize, gx: u32) -> (u32, u32) {
        let g = count.div_ceil(WG as usize).max(1);
        if g <= gx as usize { (g as u32, 1) } else { (gx, g.div_ceil(gx as usize) as u32) }
    }

    pub(super) fn groups(&self, count: usize) -> (u32, u32) {
        Self::groups_in(count, self.gx)
    }

    /// Waits for the device to finish all it was given, and passes the turn.
    pub(super) fn wait(&self) {
        self.poll(wgpu::PollType::wait_indefinitely());
        self.turn.pass();
    }

    /// Polls the device. A poll that fails (wgpu panics polling a lost
    /// device) marks it lost before the panic goes on, for `solve_with`.
    fn poll(&self, t: wgpu::PollType) {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.device.poll(t))) {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                self.lost.lose(&format!("a poll failed: {e}"));
                panic!("the GPU was lost");
            }
            Err(p) => {
                self.lost.lose("a poll failed");
                std::panic::resume_unwind(p);
            }
        }
    }

    /// Wait for what was submitted up to the last call: the work queued
    /// since keeps the GPU busy, and the caller is never more than that
    /// ahead of it, so the steps it counts are the GPU's, give or take them.
    pub fn pace(&mut self) {
        let now = self.queue().submit([]);
        if let Some(i) = self.paced.replace(now) {
            self.poll(wgpu::PollType::Wait { submission_index: Some(i), timeout: None });
        }
    }

    /// Records r0..r1 (one array's).
    pub(super) fn chunk(&self, k: usize) -> (usize, usize) {
        let r0 = k * self.rec_chunk;
        (r0, (r0 + self.rec_chunk).min(self.nrec))
    }

    /// Set the state to equilibrium at `state(cell)` = (density deviation,
    /// velocity), lattice units, at each cell, and restart the records'
    /// means and the means. The ports' edge sums start from it.
    pub fn init(&mut self, state: &(dyn Fn(usize) -> (f64, [f64; 3]) + Sync)) {
        self.pending_steps = 0;
        self.step_u.collect = [0; 4];
        let mut clear = self.device.create_command_encoder(&Default::default());
        for t in shader::TOTAL {
            clear.clear_buffer(&self.bufs[t], 0, None);
        }
        // (a run started again owes nothing the run before passed)
        for b in self.bufs.get("gain").into_iter().chain(&self.sums_after) {
            clear.clear_buffer(b, 0, None);
        }
        self.queue().submit([clear.finish()]);
        let mut sums = vec![0f32; self.nports.max(1)];
        for (r, &p) in self.rec.port.iter().enumerate() {
            if p != 0 && !self.rec.corner(r) {
                sums[p as usize - 1] += state(self.rec.cell[r] as usize).0 as f32;
            }
        }
        self.queue().write_buffer(&self.bufs["sums"], 0, bytemuck::cast_slice(&sums));
        let hg = self.half_g;
        // the state is stored after a collision: its momentum holds the
        // velocity plus half the force, which reading it back takes off
        // and the velocity the first step's subgrid model reads its
        // neighbours' of (`shader::VELOCITY`): the step's, (j + F / 2) / rho
        let eq = |id: usize| -> [f32; Q + shader::VELOCITY] {
            let (drho, u) = state(id);
            let f = equilibrium(drho, std::array::from_fn(|a| u[a] + hg[a]));
            std::array::from_fn(|i| if i < Q { f[i] as f32 } else { (u[i - Q] + 2.0 * hg[i - Q]) as f32 })
        };
        for c0 in (0..self.n).step_by(CHUNK) {
            let c1 = (c0 + CHUNK).min(self.n);
            let f: Vec<[f32; Q + shader::VELOCITY]> = (c0..c1).into_par_iter().map(eq).collect();
            let cols: Vec<Vec<f32>> = (0..Q + shader::VELOCITY).into_par_iter().map(|i| f.iter().map(|v| v[i]).collect()).collect();
            for (i, col) in cols.iter().enumerate() {
                let i = if i < Q { i } else { shader::V0 + i - Q };
                // (both sets: a moving wall's closure reads the state before
                // the last, `shader::wall_frame_fill`; one set alone, a fresh
                // run's first step and a restart's would read a stale or
                // half-written history)
                for set in 0..2 {
                    let (buf, at) = self.population(set, i);
                    self.queue().write_buffer(buf, at + 4 * c0 as u64, bytemuck::cast_slice(col));
                }
            }
            self.queue().submit([]);
            self.wait();
        }
        // the third-order cumulants the sensor reads and their running
        // means: none yet (as built); the populations' low parts, 0
        let mut enc = self.device.create_command_encoder(&Default::default());
        for set in 0..2 {
            for i in (Q..shader::V0).chain(shader::LO..shader::SET) {
                let (buf, at) = self.population(set, i);
                enc.clear_buffer(buf, at, Some(4 * self.n as u64));
            }
        }
        self.queue().submit([enc.finish()]);
        for k in 0..self.chunks {
            let (r0, r1) = self.chunk(k);
            let rec = &self.rec;
            let data: Vec<f32> = (r0..r1)
                .into_par_iter()
                .flat_map_iter(|r| {
                    let mut v = [0f32; STRIDE];
                    // its sum's links, and the next share of its chain: a
                    // record's first, each share's the one after it (a
                    // record's shares follow one another)
                    let (of, links) = rec.sum(r);
                    let next = if r < rec.len() { rec.shares_of(r).start } else { r - rec.len() + 1 };
                    v[shader::R_LM] = f32::from_bits(links);
                    v[shader::R_SH] = f32::from_bits(if rec.shares.get(next).is_some_and(|s| s.0 as usize == of) { (rec.len() + next) as u32 } else { 0 });
                    if r >= rec.len() {
                        return v;
                    }
                    v[R_PORT] = f32::from_bits(rec.port[r]);
                    v[R_CELL] = f32::from_bits(rec.cell[r]);
                    // a port's node: its outward normal, and its normal
                    // speed's running mean from the start (`shader::port_mass`)
                    let n = rec.normal(r);
                    v[shader::R_N..shader::R_N + 3].copy_from_slice(&n.map(|v| v as f32));
                    let (drho, u) = state(rec.cell[r] as usize);
                    v[shader::R_P] = drho as f32 / 3.0;
                    v[shader::R_A] = (0..3).map(|a| u[a] * n[a]).sum::<f64>() as f32;
                    v[shader::R_W] = f32::from_bits(rec.wall_port[r]);
                    v[shader::R_U..shader::R_U + 3].copy_from_slice(&self.inflow.ue[r]);
                    for j in 1..Q {
                        v[R_Q + j - 1] = rec.q[j][r];
                    }
                    if let Some(w) = rec.wall_motion.get(r) {
                        for (k, w) in w.iter().enumerate() {
                            v[shader::R_V + k] = f32::from_bits(*w);
                        }
                    }
                    if let Some(Some(l)) = rec.law.get(r) {
                        v[shader::R_L] = f32::from_bits(l.dir as u32 | (l.link as u32) << 8);
                        v[shader::R_LN..shader::R_LN + 3].copy_from_slice(&l.n.map(|v| v as f32));
                        v[shader::R_LY..shader::R_LY + 2].copy_from_slice(&l.y.map(|v| v as f32));
                    }
                    v
                })
                .collect();
            if !data.is_empty() {
                self.queue().write_buffer(&self.bufs[&format!("rec{k}")], 0, bytemuck::cast_slice(&data));
            }
            self.queue().submit([]);
            self.wait();
        }
        // the eddies start again where the plan put them
        if self.eddies.is_some() {
            self.queue().write_buffer(&self.bufs["eddies"], 0, bytemuck::cast_slice(&self.inflow.eddies));
            self.queue().write_buffer(&self.bufs["seeds"], 0, bytemuck::cast_slice(&self.inflow.seeds));
        }
        let mut enc = self.device.create_command_encoder(&Default::default());
        for m in shader::MEANS.into_iter().chain(["acc"]).chain(shader::WINDOW) {
            enc.clear_buffer(&self.bufs[m], 0, None);
        }
        self.queue().submit([enc.finish()]);
        // No elapsed samples yet: expose the initialized pressure in the
        // port series, and the initialized state in the cell means.
        let mut series = vec![[0f32; 2]; series_count(self.nports, self.npieces)];
        for p in 0..self.nports {
            let cells = self.rec.port.iter().zip(&self.rec.cell).filter(|(port, _)| **port == p as u32 + 1);
            let count = cells.clone().count();
            series[2 * p + 1][0] = cells.map(|(_, &id)| state(id as usize).0 as f32 / 3.0).sum::<f32>() / count.max(1) as f32;
        }
        self.queue().write_buffer(&self.bufs["acc"], 0, bytemuck::cast_slice(&series));
        self.uniform(1.0, 0, 0, 0.0);
        let mut enc = self.device.create_command_encoder(&Default::default());
        dispatch(&mut enc.begin_compute_pass(&Default::default()), &self.sample.0, &self.sample.1[self.cur], self.groups(self.n));
        self.queue().submit([enc.finish()]);
        self.wait();
    }

    /// A buffer by name (`plan`'s; a refined level's "src" and "side").
    pub fn buffer(&self, name: &str) -> &wgpu::Buffer {
        &self.bufs[name]
    }
    /// Population array `i` of set `set`: its buffer, and where it starts
    /// there (bytes).
    pub fn population(&self, set: usize, i: usize) -> (&wgpu::Buffer, u64) {
        let (b, at) = self.sets.at(i);
        (&self.bufs[&format!("s{set}.{b}")], 4 * at as u64)
    }
    /// How the population sets lie in their buffers ("s{set}.{b}").
    pub fn sets(&self) -> Packing {
        self.sets
    }
    pub fn current(&self) -> usize {
        self.cur
    }
    pub fn uniform_buffer(&self) -> &wgpu::Buffer {
        &self.uniform
    }
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }
    /// The device's queue, once it is this thread's turn (`Turn`).
    pub fn queue(&self) -> &wgpu::Queue {
        self.turn.take();
        &self.queue
    }

    /// The arrays the records are split into.
    #[cfg(test)]
    pub fn chunks(&self) -> usize {
        self.chunks
    }

    /// Observe before sampling clears the totals: a summary solve must
    /// leave every per-step field sum untouched.
    #[cfg(test)]
    pub fn field_sums_empty(&self) -> bool {
        shader::TOTAL.iter().all(|name| bytemuck::cast_slice::<u8, f32>(&self.read(&self.bufs[*name], 0, 4 * self.n as u64, None)).iter().all(|v| *v == 0.0))
    }

    /// Record a stored-state snapshot without a CPU round trip per step.
    /// The replay test reads one batch and sums it independently in f64.
    #[cfg(test)]
    pub fn record_state(&self, dst: &wgpu::Buffer, slot: usize) {
        assert!(self.n <= CHUNK);
        let mut enc = self.snapshot(0, self.n);
        let bytes = 16 * self.n as u64;
        enc.copy_buffer_to_buffer(&self.bufs["out"], 0, dst, slot as u64 * bytes, bytes);
        self.queue().submit([enc.finish()]);
    }

    #[cfg(test)]
    pub fn recorded_states(&self, src: &wgpu::Buffer, steps: usize) -> Vec<[f32; 4]> {
        bytemuck::cast_slice(&self.read(src, 0, 16 * self.n as u64 * steps as u64, None)).to_vec()
    }

    /// The first step pass's threads, the bulk cells, the active record cells,
    /// the total cells. On GPUs (`passes` split), pass 0 is `Part::Bulk` over
    /// `WG`; on CPU adapters (`Part::All`), pass 0 fuses bulk and active record
    /// workgroups over `CPU_WG` while still skipping all solid cells.
    #[cfg(test)]
    pub fn bulk_threads(&self) -> (usize, usize, usize, usize) {
        let (x, y) = self.passes[0].2;
        let fused = self.passes.len() == 1 && self.nrec > 0;
        let wg = if fused { shader::CPU_WG } else { WG };
        let kind: Vec<u32> = bytemuck::cast_slice(&self.read(&self.bufs["kind"], 0, 4 * self.n as u64, None)).to_vec();
        let bulk = kind.iter().filter(|&&k| k == 0).count();
        let recs = kind.iter().filter(|&&k| (k & 3) == 2).count();
        (x as usize * y as usize * wg as usize, bulk, recs, self.n)
    }

    /// The step's kernel (its identity: `retime` keeps it).
    #[cfg(test)]
    pub fn step_kernel(&self) -> wgpu::ComputePipeline {
        self.passes[0].0.clone()
    }

    /// Advance `steps` steps.
    pub fn run(&mut self, steps: usize) {
        let mut done = 0;
        while done < steps {
            let m = if self.step_u.mass != 0.0 { 1 } else { (steps - done).min(BATCH) };
            let mut enc = self.device.create_command_encoder(&Default::default());
            {
                let mut p = enc.begin_compute_pass(&Default::default());
                for _ in 0..m {
                    // the turbulent ports' eddies a step on, and their
                    // nodes' velocities from them
                    if let Some([ed, nodes, sum, scale]) = &self.eddies {
                        let k = self.inflow.nodes.len();
                        dispatch(&mut p, &ed.0, &ed.1, self.groups(self.inflow.eddies.len()));
                        // A workgroup a node.
                        dispatch(&mut p, &nodes.0, &nodes.1, (k.min(65535) as u32, k.div_ceil(65535) as u32));
                        // Hold the port's flux to the planned one.
                        dispatch(&mut p, &sum.0, &sum.1, (self.inflow.flux.len() as u32, 1));
                        dispatch(&mut p, &scale.0, &scale.1, self.groups(k));
                    }
                    for (pipe, groups, size) in &self.passes {
                        dispatch(&mut p, pipe, &groups[self.cur], *size);
                    }
                    self.cur = 1 - self.cur;
                    for (pipe, groups, size) in &self.after {
                        dispatch(&mut p, pipe, &groups[self.cur], *size);
                    }
                    if let Some(((pipe, group), groups)) = &self.reduce {
                        dispatch(&mut p, pipe, group, (*groups, 1));
                    }
                }
            }
            self.queue().submit([enc.finish()]);
            done += m;
            self.pending_steps += m as u32;
            if self.step_u.mass != 0.0 {
                self.step_u.mass = 0.0;
                self.uniform(0.0, 0, 0, 0.0);
            }
        }
    }

    /// A kernel to run after each step, bound for the set the step wrote
    /// (`groups[set]`).
    pub fn after_step(&mut self, pipe: wgpu::ComputePipeline, groups: [wgpu::BindGroup; 2], dispatch: (u32, u32), sums: [wgpu::Buffer; 2]) {
        self.after.push((pipe, groups, dispatch));
        self.sums_after.extend(sums);
    }

    /// The density the next step adds to every cell (`Sources::gain`), if
    /// it adds any.
    pub fn gain(&self) -> Option<f32> {
        let b = self.bufs.get("gain")?;
        Some(bytemuck::cast_slice::<u8, f32>(&self.read(b, 0, 4, None))[0])
    }

    /// The next step scales every population by 1 + `e`: the fluid's mass
    /// by it, at each node's own velocity (`Lbm::hold_mass`).
    pub fn rescale(&mut self, e: f32) {
        self.step_u.mass = e;
        self.uniform(0.0, 0, 0, 0.0);
    }

    /// Wait for the GPU to finish what was submitted.
    pub fn finish(&self) {
        self.queue().submit([]);
        self.wait();
    }

    /// The uniform for a sample (weights `w`, `wc`) or a read (cells `off`
    /// .. `off + cnt`).
    pub(super) fn uniform(&self, w: f32, off: u32, cnt: u32, wc: f32) {
        let u = Uniform { w, off, cnt, nrec: self.nrec as u32, wc, ..self.step_u };
        self.queue().write_buffer(&self.uniform, 0, bytemuck::bytes_of(&u));
    }

    /// Fold every local step's records into their means with weight `w`
    /// (1 restarts them); sample cell fields from the stored state. An open
    /// window instead uses every local step's fields with weight `wc`
    /// (0: none; 1 restarts them). No elapsed steps: no change.
    pub fn sample(&mut self, w: f32, wc: f32) {
        if self.pending_steps == 0 {
            return;
        }
        // (off: local steps in the stride; cnt: ports, for the series)
        self.uniform(w, self.pending_steps, self.nports as u32, wc);
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut p = enc.begin_compute_pass(&Default::default());
            dispatch(&mut p, &self.sample.0, &self.sample.1[self.cur], self.groups(self.n));
            if self.nrec > 0 {
                dispatch(&mut p, &self.series.0, &self.series.1, (series_count(self.nports, self.npieces) as u32, 1));
                dispatch(&mut p, &self.sample_records.0, &self.sample_records.1, self.groups(self.nrec));
            }
        }
        self.queue().submit([enc.finish()]);
        self.pending_steps = 0;
    }

    /// Open/close cell-field collection at a sampled stride boundary.
    pub fn collect_fields(&mut self, open: bool) {
        assert!(!self.pending());
        self.step_u.collect[0] = u32::from(open);
        self.uniform(0.0, 0, 0, 0.0);
    }

    /// There are local steps waiting to be sampled.
    pub fn pending(&self) -> bool {
        self.pending_steps > 0
    }
}
