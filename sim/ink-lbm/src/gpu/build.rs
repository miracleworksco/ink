//! Building the lattice on a device: its buffers, its records' waves, and its kernels bound.

use super::*;

/// The turbulent inflow's buffers and their sizes (bytes).
pub(super) fn inflow_buffers(f: &Inflow) -> [(&'static str, usize); 5] {
    [("inodes", 4 * f.nodes.len() * 24), ("eddies", 16 * f.eddies.len()), ("seeds", 4 * f.seeds.len()), ("tports", 4 * f.ports.len() * 12), ("tflux", 16 * f.flux.len())]
}

/// The kernels' largest count of storage bindings for a plan (the step's).
pub(super) fn bindings(chunks: usize, sets: Packing) -> u32 {
    let g = Grid {
        forced: false,
        codes: vec![],
        moving: [false; 6],
        rec_chunk: 1,
        chunks,
        sources: true,
        gain: true,
        held: true,
        layer: true,
        wall_moving: true,
        classes: vec![shader::Class::ALL],
        sets,
    };
    shader::step(&g, shader::Part::Records).bindings.iter().filter(|b| b.1 != "uniform").count() as u32
}

/// The records in waves of one class each (`shader::Class`: what their
/// links and node take), `shader::WAVE` threads a wave, a wave short of
/// records padded with u32::MAX, the waves in the order of their first
/// records (the records' own, by cell); each wave's class, by its place in
/// the classes present; those classes.
pub fn classes(rec: &Records) -> (Vec<u32>, Vec<u32>, Vec<shader::Class>) {
    use shader::Class;
    let class = |r: usize| {
        let mut c = 0;
        for j in 1..Q {
            c |= match Link::from_code(rec.q[j][r]) {
                Link::Pull => 0,
                Link::Wall(_) => Class::WALL,
                Link::Port(_) => Class::PORT,
                Link::Bounce | Link::Face(_) | Link::Free(_) | Link::Slip(_) => Class::FACE,
            };
        }
        if matches!(rec.law.get(r), Some(Some(_))) {
            c |= Class::LAW;
        }
        if !rec.shares_of(r).is_empty() {
            c |= Class::SPLIT;
        }
        // a port's node closes its port's state whether or not a link of
        // its own reaches the port (`port_state`)
        if rec.port[r] != 0 {
            c |= Class::PORT;
        }
        Class(c)
    };
    let w = shader::WAVE as usize;
    // each class's records, in order, cut into waves
    let mut by: Vec<(Class, u32)> = (0..rec.len()).map(|r| (class(r), r as u32)).collect();
    by.sort();
    let mut present: Vec<Class> = by.iter().map(|b| b.0).collect();
    present.dedup();
    let mut waves: Vec<(u32, u32, &[(Class, u32)])> = vec![];
    for (k, c) in present.iter().enumerate() {
        let run: &[(Class, u32)] = {
            let a = by.partition_point(|b| b.0 < *c);
            let b = by.partition_point(|b| b.0 <= *c);
            &by[a..b]
        };
        waves.extend(run.chunks(w).map(|ch| (ch[0].1, k as u32, ch)));
    }
    waves.sort_by_key(|v| v.0);
    let mut order = Vec::with_capacity(waves.len() * w);
    for v in &waves {
        order.extend(v.2.iter().map(|b| b.1));
        order.resize(order.len().next_multiple_of(w), u32::MAX);
    }
    (order, waves.iter().map(|v| v.1).collect(), present)
}

/// Interleaves pure-bulk and pure-record workgroups of `wg` threads (each
/// partial trailing group padded with `u32::MAX`) so a CPU adapter's static
/// workgroup partition (`lp_cs_tpool`) gives every thread the same mix of
/// bulk and boundary work in a single dispatch with zero SIMD divergence
/// between bulk and boundary lanes.
pub(super) fn interleave_cpu_workgroups(bulk: &[u32], recs: &[u32], wg: usize) -> Vec<u32> {
    let nb = bulk.len().div_ceil(wg);
    let nr = recs.len().div_ceil(wg);
    let total = nb + nr;
    let mut out = Vec::with_capacity(total * wg);
    let mut bi = 0;
    let mut ri = 0;
    let mut push_group = |slice: &[u32]| {
        out.extend_from_slice(slice);
        out.resize(out.len() + (wg - slice.len()), u32::MAX);
    };
    while bi < nb || ri < nr {
        // Pick whichever stream is further behind its proportional share.
        let take_rec = ri < nr && (bi >= nb || (2 * ri + 1) * nb < (2 * bi + 1) * nr);
        if take_rec {
            let start = ri * wg;
            push_group(&recs[start..(start + wg).min(recs.len())]);
            ri += 1;
        } else {
            let start = bi * wg;
            push_group(&bulk[start..(start + wg).min(bulk.len())]);
            bi += 1;
        }
    }
    out
}

impl Gpu {
    /// `pieces`: per piece of the field's wall, its sums (`Lbm::pieces`).
    pub fn new(vox: &Voxels, codes: Vec<Link>, c: Constants, pieces: &[Vec<u32>], cap: Option<u64>, refine: Option<Sources>) -> Result<Gpu, Error> {
        let ports = &c.ports[..];
        let inflow = &c.inflow;
        let n = vox.kind.len();
        // (the records with their shares: sums a kernel reaches as records)
        let nrec = vox.rec.sums();
        // Every body, cell by cell, each body's run padded to whole
        // workgroups.
        let mut by_body: Vec<Vec<u32>> = vec![vec![]; vox.bodies.cells.len()];
        for (id, &b) in vox.bodies.label.iter().enumerate() {
            if b != u32::MAX && refine.as_ref().is_none_or(|r| r.owned[id]) {
                by_body[b as usize].push(id as u32);
            }
        }
        let (mut order, mut wg_body) = (vec![], vec![]);
        for (b, cells) in by_body.iter().enumerate() {
            if cells.is_empty() {
                continue;
            }
            let len = cells.len().next_multiple_of(WG as usize);
            order.extend_from_slice(cells);
            order.resize(order.len() + len - cells.len(), u32::MAX);
            wg_body.extend(std::iter::repeat_n(b as u32, len / WG as usize));
        }
        if order.is_empty() {
            order.resize(WG as usize, u32::MAX);
            wg_body.push(u32::MAX);
        }

        // the bodies' walls' sums: what the walls' force is summed over
        let walls: Vec<u32> = vox.rec.body_sums().map(|(a, _)| a as u32).collect();
        let listed = (pieces.len(), walls.len() + pieces.iter().map(|p| p.len()).sum::<usize>());
        let (rorder, wclass, classes) = classes(&vox.rec);
        let (adapter, plan) = adapter(n, nrec, rorder.len(), ports.len(), listed, order.len(), cap)?;
        let info = adapter.get_info();
        let al = adapter.limits();
        let (device, queue, lost, turn) = device(adapter)?;
        turn.take();
        let building = Building { turn: Some(turn.clone()), device: device.clone() };
        #[cfg(test)]
        if REFUSE.get() {
            return Err(Error::Gpu("refused after taking the turn, for a test".into()));
        }
        let groups = n.div_ceil(WG as usize);
        let gx = groups.min(65535) as u32;
        let built = Gpu::built(&c);
        let layer = crate::geometry::wall_layer(vox);
        let bulk: Vec<u32> = (0..n as u32).filter(|&id| vox.kind[id as usize] == 0).collect();
        let fuse_cpu = info.device_type == wgpu::DeviceType::Cpu && nrec > 0;
        let bulk_buf: Vec<u32> = if fuse_cpu {
            let active_recs: Vec<u32> = (0..n as u32).filter(|&id| (vox.kind[id as usize] & 3) == 2).collect();
            interleave_cpu_workgroups(&bulk, &active_recs, shader::CPU_WG as usize)
        } else {
            bulk.clone()
        };
        let grid = Grid {
            forced: built.0,
            codes,
            moving: built.1,
            rec_chunk: plan.rec_chunk,
            chunks: plan.chunks,
            sources: refine.is_some(),
            gain: refine.as_ref().is_some_and(|r| r.gain),
            held: refine.as_ref().is_some_and(|r| r.held),
            layer: layer.is_some(),
            classes,
            wall_moving: vox.rec.wall_motion.iter().flatten().any(|m| *m != 0),
            sets: plan.sets,
        };

        let scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let mut bufs = HashMap::new();
        let mut extra: Vec<(String, u64)> =
            refine.as_ref().map_or(vec![], |r| vec![("src".into(), 4 * n as u64), ("side".into(), (4 * crate::refine::SIDE * r.slots.max(1)) as u64)]);
        extra.push(("bulk".into(), 4 * bulk_buf.len() as u64));
        if grid.gain {
            extra.push(("gain".into(), 4));
        }
        if layer.is_some() {
            extra.extend([("wmr".to_string(), 4 * n as u64), ("wmd".to_string(), 4 * n as u64)]);
        }
        if !vox.rec.motions.is_empty() {
            extra.push(("motions".to_string(), (48 * vox.rec.motions.len()) as u64));
        }
        let usage = B::STORAGE | B::COPY_DST | B::COPY_SRC;
        for (name, bytes) in plan.buffers.iter().chain(&extra) {
            bufs.insert(name.clone(), buffer(&device, None, (*bytes).max(16), usage));
        }
        let turbulent = built.2;
        if turbulent {
            let limit = al.max_storage_buffer_binding_size;
            for (name, bytes) in inflow_buffers(inflow) {
                if bytes as u64 > limit {
                    return Err(Error::Gpu(format!("the turbulent inflow's '{name}' needs {bytes} bytes, past the adapter's binding limit {limit}")));
                }
                bufs.insert(name.into(), buffer(&device, None, bytes as u64, usage));
            }
        }
        let uniform = buffer(&device, None, std::mem::size_of::<Uniform>() as u64, B::UNIFORM | B::COPY_DST);
        if let Some(e) = pollster::block_on(scope.pop()) {
            let gb = plan.buffers.iter().map(|(_, b)| *b as f64).sum::<f64>() / 1e9;
            return Err(Error::Gpu(format!("{} has too little memory for {n} cells (about {gb:.1} GB): {e}", info.name)));
        }
        queue.write_buffer(&bufs["kind"], 0, bytemuck::cast_slice(&vox.kind));
        queue.write_buffer(&bufs["bulk"], 0, bytemuck::cast_slice(&bulk_buf));
        if let Some((r, d)) = &layer {
            queue.write_buffer(&bufs["wmr"], 0, bytemuck::cast_slice(r));
            queue.write_buffer(&bufs["wmd"], 0, bytemuck::cast_slice(d));
        }
        if !vox.rec.motions.is_empty() {
            queue.write_buffer(&bufs["motions"], 0, bytemuck::cast_slice(&vox.rec.motions));
        }
        if let Some(r) = &refine {
            queue.write_buffer(&bufs["src"], 0, bytemuck::cast_slice(r.src));
        }
        queue.write_buffer(&bufs["order"], 0, bytemuck::cast_slice(&order));
        // each port's edge: its records, port by port; then the bodies'
        // walls' sums, then each piece's
        let mut edges: Vec<u32> = vec![];
        let mut eoff = vec![0u32];
        for p in 1..=ports.len() as u32 {
            edges.extend((0..vox.rec.len() as u32).filter(|&r| vox.rec.port[r as usize] == p));
            eoff.push(edges.len() as u32);
        }
        for p in [&walls[..]].into_iter().chain(pieces.iter().map(|p| &p[..])) {
            edges.extend(p);
            eoff.push(edges.len() as u32);
        }
        if !edges.is_empty() {
            queue.write_buffer(&bufs["edges"], 0, bytemuck::cast_slice(&edges));
        }
        queue.write_buffer(&bufs["eoff"], 0, bytemuck::cast_slice(&eoff));
        // the series: per port its edge's flow (summed) and pressure (their
        // mean), then the walls' force along each axis, then each piece's
        let (mut sval, mut sscale) = (vec![], vec![]);
        for p in 0..ports.len() {
            let count = (eoff[p + 1] - eoff[p]).max(1) as f32;
            sval.extend([shader::R_MI as u32, shader::R_PI as u32]);
            sscale.extend([1.0, 1.0 / count]);
        }
        for _ in 0..=pieces.len() {
            for a in 0..3 {
                sval.push((shader::R_FI + a) as u32);
                sscale.push(1.0f32);
            }
        }
        queue.write_buffer(&bufs["sval"], 0, bytemuck::cast_slice(&sval));
        queue.write_buffer(&bufs["sscale"], 0, bytemuck::cast_slice(&sscale));

        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let compiled = std::cell::Cell::new(0);
        let invalid = std::cell::RefCell::new(None);
        let compile = |k: &Kernel| {
            let Built { pipe, layout, new, error } = pipeline(&device, k);
            compiled.set(compiled.get() + new as usize);
            if error.is_some() && invalid.borrow().is_none() {
                *invalid.borrow_mut() = error;
            }
            (pipe, layout)
        };
        // a_{b} is the current set's buffers, b_{b} the next's.
        let group = |k: &Kernel, layout: &wgpu::BindGroupLayout, c| {
            bind_group(&device, layout, k, |name| match (name.strip_prefix("a_"), name.strip_prefix("b_")) {
                (Some(b), _) => &bufs[&format!("s{c}.{b}")],
                (_, Some(b)) => &bufs[&format!("s{}.{b}", 1 - c)],
                _ if name == "u" => &uniform,
                _ => &bufs[name],
            })
        };
        let single = |k: Kernel| {
            let (pipe, layout) = compile(&k);
            (pipe, group(&k, &layout, 0))
        };
        let pair = |k: Kernel| {
            let (pipe, layout) = compile(&k);
            (pipe, std::array::from_fn(|c| group(&k, &layout, c)))
        };
        // The records in waves of one class (`classes`).
        if !rorder.is_empty() {
            queue.write_buffer(&bufs["rorder"], 0, bytemuck::cast_slice(&rorder));
            queue.write_buffer(&bufs["wclass"], 0, bytemuck::cast_slice(&wclass));
        }
        let (passes, step_z, step_w) = if fuse_cpu {
            let (pipe, groups) = pair(shader::step(&grid, shader::Part::All));
            let rows = shader::rows(bulk_buf.len(), shader::CPU_WG);
            (vec![(pipe, groups, rows)], bulk_buf.len() as u32, rows.0 * shader::CPU_WG)
        } else {
            let (pipe, groups) = pair(shader::step(&grid, shader::Part::Bulk));
            let mut passes = vec![(pipe, groups, Self::groups_in(bulk.len(), gx))];
            if nrec > 0 {
                let (pipe, groups) = pair(shader::step(&grid, shader::Part::Records));
                passes.push((pipe, groups, shader::rows(rorder.len(), shader::RWG)));
            }
            (passes, rorder.len() as u32, shader::rows(rorder.len(), shader::RWG).0 * shader::RWG)
        };
        let sample = pair(shader::sample(&grid));
        let snapshot = pair(shader::snapshot(&grid));
        let sample_records = single(shader::sample_records(&grid));
        let reduce = ports
            .iter()
            .any(|p| p[0] == 3.0)
            .then(|| if info.device_type == wgpu::DeviceType::Cpu { (single(shader::reduce_cpu(&grid)), 1u32) } else { (single(shader::reduce(&grid)), ports.len() as u32) });
        let series = single(shader::series(&grid));
        let monitor = single(shader::monitor());
        let eddies = turbulent.then(|| [single(shader::eddies(&grid)), single(shader::inflow(&grid)), single(shader::influx(&grid, false)), single(shader::influx(&grid, true))]);
        // (what the coarsest level's step added is spent: `Sources::gain`)
        let clear = grid.gain.then(|| pair(shader::clear_gain()));
        if let Some(e) = pollster::block_on(scope.pop()).map(|e| e.to_string()).or_else(|| invalid.borrow_mut().take()) {
            return Err(Error::Gpu(format!("the lattice kernels do not build on {}: {e}", info.name)));
        }
        let nports = ports.len();
        let mut gpu = Gpu {
            device,
            queue,
            lost,
            turn,
            adapter: format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type),
            n,
            nrec,
            gx,
            bufs,
            uniform,
            step_u: Uniform {
                drive: 1.0,
                grid: [vox.dims[0] as u32, vox.dims[1] as u32, vox.dims[2] as u32, n as u32],
                size: [gx * WG, bulk.len() as u32, step_z, step_w],
                offs: std::array::from_fn(|k| (k * n) as u32),
                // the box's lowest sound, a quarter wave along its longest
                // side (4 L / c_s steps), as an angular rate
                ema: [(std::f64::consts::TAU / (4.0 * 3f64.sqrt() * *vox.dims.iter().max().unwrap() as f64)) as f32, 0.0, 0.0, 0.0],
                ..Uniform::zeroed()
            },
            cur: 0,
            pending_steps: 0,
            half_g: [0.0; 3],
            built,
            rec: vox.rec.clone(),
            rec_chunk: plan.rec_chunk,
            chunks: plan.chunks,
            sets: plan.sets,
            passes,
            sample,
            snapshot,
            sample_records,
            reduce,
            series,
            nports,
            npieces: pieces.len(),
            monitor,
            order_len: order.len(),
            wg_body,
            inflow: Inflow::default(),
            eddies,
            paced: None,
            after: vec![],
            sums_after: vec![],
            compiled: compiled.get(),
        };
        if let Some((pipe, groups)) = clear {
            gpu.after.push((pipe, groups, (1, 1)));
        }
        building.built();
        gpu.retime(c);
        Ok(gpu)
    }
}
