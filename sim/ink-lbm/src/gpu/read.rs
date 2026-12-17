//! Reading the lattice back: series, records, monitors and fields.

use super::*;

impl Gpu {
    /// Per series (`series_count`), its running mean and variance since the
    /// means restarted (lattice units).
    pub fn series(&self) -> Vec<[f32; 2]> {
        let raw = self.read(&self.bufs["acc"], 0, 8 * series_count(self.nports, self.npieces) as u64, None);
        bytemuck::cast_slice(&raw).to_vec()
    }

    /// Per cell, the averaging window's means: velocity, pressure, and the
    /// squared speed (lattice units).
    pub fn window(&self) -> Vec<[f32; 5]> {
        self.read_columns(shader::WINDOW)
    }

    fn read_columns<const N: usize>(&self, names: [&str; N]) -> Vec<[f32; N]> {
        let mut all = vec![[0.0; N]; self.n];
        for (c, dst) in all.chunks_mut(CHUNK).enumerate() {
            for (k, name) in names.iter().enumerate() {
                let raw = self.read(&self.bufs[*name], 4 * (c * CHUNK) as u64, 4 * dst.len() as u64, None);
                for (d, v) in dst.iter_mut().zip(bytemuck::cast_slice::<u8, f32>(&raw)) {
                    d[k] = *v;
                }
            }
        }
        all
    }

    /// Per record, its velocity port's velocity at its node (R_U; lattice
    /// units), with the turbulent inflow's plan.
    #[cfg(test)]
    pub fn port_velocities(&self) -> (Vec<[f32; 3]>, &Inflow) {
        let mut v = vec![];
        for k in 0..self.chunks {
            let (r0, r1) = self.chunk(k);
            let raw = self.read(&self.bufs[&format!("rec{k}")], 0, (4 * STRIDE * (r1 - r0)) as u64, None);
            let f: &[f32] = bytemuck::cast_slice(&raw);
            v.extend(f.chunks(STRIDE).map(|r| [r[shader::R_U], r[shader::R_U + 1], r[shader::R_U + 2]]));
        }
        (v, &self.inflow)
    }

    /// Copy `size` bytes of `src` from `offset` back to the host.
    pub(super) fn read(&self, src: &wgpu::Buffer, offset: u64, size: u64, enc: Option<wgpu::CommandEncoder>) -> Vec<u8> {
        let staging = buffer(&self.device, Some("staging"), size.max(4), B::COPY_DST | B::MAP_READ);
        let mut enc = enc.unwrap_or_else(|| self.device.create_command_encoder(&Default::default()));
        enc.copy_buffer_to_buffer(src, offset, &staging, 0, size);
        self.queue().submit([enc.finish()]);
        crate::readback::make_host_visible(&self.device, self.queue(), &[&staging]);
        // The callback only records the result: wgpu also calls it when the
        // buffer is dropped, so a panic there (a lost device, the buffer
        // dropped as a poll's panic unwound) was a panic in a destructor,
        // which aborts the process.
        let mapped = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
        let m = mapped.clone();
        staging.slice(..).map_async(wgpu::MapMode::Read, move |r| m.store(if r.is_ok() { 1 } else { 2 }, std::sync::atomic::Ordering::SeqCst));
        self.wait();
        // (the callback may not have run yet: another thread's poll runs
        // it, after the buffer is mapped)
        let view = if mapped.load(std::sync::atomic::Ordering::SeqCst) == 2 { None } else { staging.slice(..).get_mapped_range().ok() };
        let Some(view) = view else {
            self.lost.lose("a read-back failed");
            panic!("the GPU was lost");
        };
        #[cfg(test)]
        READS.with(|r| r.set(r.get() + 1));
        view[..size as usize].to_vec()
    }

    /// This lattice's device and queue.
    #[cfg(test)]
    pub(crate) fn device_queue(&self) -> (&wgpu::Device, &wgpu::Queue) {
        (&self.device, self.queue())
    }

    /// Per record, its means (lattice units); then per share, its own
    /// (`geometry::Records::sums`).
    pub fn records(&self) -> Vec<RecordMeans> {
        let mut f = Vec::with_capacity(self.nrec);
        for k in 0..self.chunks {
            let (r0, r1) = self.chunk(k);
            if r1 <= r0 {
                continue;
            }
            let raw = self.read(&self.bufs[&format!("rec{k}")], 0, (4 * STRIDE * (r1 - r0)) as u64, None);
            let v: &[f32] = bytemuck::cast_slice(&raw);
            f.extend(v.chunks(STRIDE).map(|r| RecordMeans {
                force: [r[shader::R_F], r[shader::R_F + 1], r[shader::R_F + 2]],
                stress: std::array::from_fn(|a| r[shader::R_WT + a]),
                window_stress: std::array::from_fn(|a| r[shader::R_WW + a]),
                flux: r[shader::R_FLUX],
                pressure: r[shader::R_P],
            }));
        }
        f
    }

    /// Per body (by its number), the sums over its cells of the
    /// mean velocity and of its square, and the spread of its mean density
    /// (largest less smallest, relative).
    pub fn monitor(&self) -> Watch {
        let ogx = (self.order_len / WG as usize).min(65535) as u32;
        let enc = self.device.create_command_encoder(&Default::default());
        let raw = self.read_monitor(enc, Self::groups_in(self.order_len, ogx));
        let v: &[[f32; 8]] = bytemuck::cast_slice(&raw);
        let mut sums: HashMap<u32, ([f64; 3], f64, f64, f64)> = HashMap::new();
        for (p, &b) in v.iter().zip(&self.wg_body) {
            if b == u32::MAX {
                continue;
            }
            let e = sums.entry(b).or_insert(([0.0; 3], 0.0, f64::NEG_INFINITY, f64::INFINITY));
            for (s, v) in e.0.iter_mut().zip(p) {
                *s += *v as f64;
            }
            e.1 += p[3] as f64;
            // NaN wins (divergence shows)
            e.2 = if p[4].is_nan() || e.2.is_nan() { f64::NAN } else { e.2.max(p[4] as f64) };
            e.3 = e.3.min(p[5] as f64);
        }
        sums.into_iter().map(|(b, (m, k, hi, lo))| (b, (m, k, hi - lo))).collect()
    }

    /// The monitor's per-workgroup sums, dispatched `rows` rows of `across`
    /// workgroups (for a test: more than `part` holds).
    #[cfg(test)]
    pub(crate) fn monitor_parts(&self, across: u32, rows: u32) -> Vec<[f32; 8]> {
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.clear_buffer(&self.bufs["part"], 0, None);
        bytemuck::cast_slice(&self.read_monitor(enc, (across, rows))).to_vec()
    }

    fn read_monitor(&self, mut enc: wgpu::CommandEncoder, size: (u32, u32)) -> Vec<u8> {
        dispatch(&mut enc.begin_compute_pass(&Default::default()), &self.monitor.0, &self.monitor.1, size);
        let parts = self.order_len / WG as usize;
        self.read(&self.bufs["part"], 0, 32 * parts as u64, Some(enc))
    }

    pub(super) fn snapshot(&self, offset: usize, count: usize) -> wgpu::CommandEncoder {
        self.uniform(1.0, offset as u32, count as u32, 0.0);
        let mut enc = self.device.create_command_encoder(&Default::default());
        dispatch(&mut enc.begin_compute_pass(&Default::default()), &self.snapshot.0, &self.snapshot.1[self.cur], self.groups(count));
        enc
    }

    /// Velocity and pressure (lattice units) per cell: the running means, or
    /// the current state.
    pub fn fields(&self, mean: bool) -> Vec<[f32; 4]> {
        if mean {
            return self.read_columns(["m0", "m1", "m2", "m3"]);
        }
        let mut all = vec![[0.0; 4]; self.n];
        for (c, dst) in all.chunks_mut(CHUNK).enumerate() {
            let enc = self.snapshot(c * CHUNK, dst.len());
            let raw = self.read(&self.bufs["out"], 0, 16 * dst.len() as u64, Some(enc));
            dst.copy_from_slice(bytemuck::cast_slice(&raw));
        }
        all
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        self.turn.release(&self.device);
        if self.device.adapter_info().vendor == NVIDIA {
            refresh_end_at_exit();
        }
    }
}
