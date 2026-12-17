//! The transfers between two levels on the GPU (`Coupling`), and their kernels' pipelines.

use super::*;

/// The transfers between a coarse level's lattice and a fine one's on the
/// GPU (one device: `gpu::device`): their kernels (`shader::interp`), each
/// bound for either population set of its destination, and the coarse
/// side's ledger (`Ledger`; the fine side's runs after each fine step,
/// `Gpu::after_step`).
pub struct Coupling {
    f2c: Option<Transfer>,
    c2f: Option<Transfer>,
    ledger: Option<[Transfer; 2]>,
}

// Bind groups retain their list and position buffers.
struct Transfer {
    pipe: wgpu::ComputePipeline,
    groups: [wgpu::BindGroup; 2],
    dispatch: (u32, u32),
}

/// A kernel's pipeline and its bind groups for either population set of
/// `dst` (`p` the set given, `o` the other), its buffers by name: `named`'s,
/// `sside` (`src`'s side buffer), `dside` and `u` (`dst`'s).
fn pipeline(src: Option<&Gpu>, dst: &Gpu, k: shader::Kernel, named: &[(&str, &wgpu::Buffer)]) -> Result<(wgpu::ComputePipeline, [wgpu::BindGroup; 2]), Error> {
    let device = dst.device();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let crate::gpu::Built { pipe, layout: bgl, error, .. } = crate::gpu::pipeline(device, &k);
    if let Some(e) = error {
        let _ = pollster::block_on(scope.pop());
        return Err(Error::Gpu(format!("the refinement's transfer kernels do not build: {e}")));
    }
    let groups = std::array::from_fn(|set| {
        crate::gpu::bind_group(device, &bgl, &k, |name| match name {
            "sside" => src.expect("a source level").buffer("side"),
            "dside" => dst.buffer("side"),
            "u" => dst.uniform_buffer(),
            p if p.starts_with("o_") => dst.buffer(&format!("s{}.{}", 1 - set, &p[2..])),
            p if p.starts_with("p_") => dst.buffer(&format!("s{set}.{}", &p[2..])),
            p => named.iter().find(|(n, _)| *n == p).expect("a named buffer").1,
        })
    });
    if let Some(e) = pollster::block_on(scope.pop()) {
        return Err(Error::Gpu(format!("the refinement's transfer kernels do not build: {e}")));
    }
    Ok((pipe, groups))
}

fn storage(device: &wgpu::Device, contents: &[u8]) -> wgpu::Buffer {
    use wgpu::util::DeviceExt;
    // (a binding is never empty)
    let contents = if contents.is_empty() { &[0u8; 4][..] } else { contents };
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST })
}

impl Transfer {
    fn new(src: &Gpu, dst: &Gpu, f2c: bool, list: &[u32], pos: Option<&[[f32; 4]]>, count: usize) -> Result<Transfer, Error> {
        let device = dst.device();
        let dispatch = shader::rows(count, shader::WG);
        let k = shader::interp(f2c, dst.sets());
        let lb = storage(device, bytemuck::cast_slice(list));
        let pb = pos.map(|p| storage(device, bytemuck::cast_slice(p)));
        let mut named = vec![("list", &lb)];
        if let Some(pb) = &pb {
            named.push(("pos", pb));
        }
        let (pipe, groups) = pipeline(Some(src), dst, k, &named)?;
        Ok(Transfer { pipe, groups, dispatch })
    }

    /// A part of the ledger on `dst` (`shader::ledger`), its workgroups'
    /// sums in `parts` (fine, coarse), the coarsest level's `gain` and one
    /// over its cells (in its cells' volume) `scale`.
    fn ledger(dst: &Gpu, part: shader::LedgerPart, l: &Ledger, groups: u32, parts: [&wgpu::Buffer; 2], gain: &wgpu::Buffer, scale: f64) -> Result<Transfer, Error> {
        use shader::LedgerPart::*;
        let device = dst.device();
        let list: &[[u32; 2]] = match part {
            Fine => &l.fine,
            Coarse => &l.coarse,
            Apply => &[],
        };
        let k = shader::ledger(part, 8.0 * l.wc + 2.0 * l.wf, scale, dst.sets());
        let lb = storage(device, bytemuck::cast_slice(list));
        let named = [("items", &lb), ("part_f", parts[0]), ("part_c", parts[1]), ("gain", gain)];
        let (pipe, bind) = pipeline(None, dst, k, &named)?;
        let dispatch = if part == Apply { (1, 1) } else { (groups, 1) };
        Ok(Transfer { pipe, groups: bind, dispatch })
    }

    fn encode(&self, dst: &Gpu, pass: &mut wgpu::ComputePass) {
        crate::gpu::dispatch(pass, &self.pipe, &self.groups[dst.current()], self.dispatch);
    }
}

impl Coupling {
    /// The coupling, and in a closed flow the fine side's ledger given to
    /// `fine` to run after each of its steps; what the edge misses goes to
    /// `gain`, the coarsest level's buffer and its cells (`Ledger`), the
    /// coarse level the `level`th (0 the coarsest).
    pub fn new(coarse: &Gpu, fine: &mut Gpu, i: &Interface, gain: Option<(&wgpu::Buffer, usize)>, level: usize) -> Result<Coupling, Error> {
        let f2c = (!i.f2c.is_empty()).then(|| Transfer::new(fine, coarse, true, &i.f2c.concat(), None, i.f2c.len())).transpose()?;
        let rows: Vec<u32> = i.c2f.iter().flat_map(|r| r.0).collect();
        let pos: Vec<[f32; 4]> = i.c2f.iter().map(|r| r.1).collect();
        let c2f = (!i.c2f.is_empty()).then(|| Transfer::new(coarse, fine, false, &rows, Some(&pos), i.c2f.len())).transpose()?;
        let mut ledger = None;
        let l = &i.ledger;
        if let Some((gain, cells)) = gain
            && !(l.fine.is_empty() && l.coarse.is_empty())
            && cells > 0
        {
            use shader::LedgerPart::*;
            let groups = l.fine.len().max(l.coarse.len()).div_ceil(shader::WG as usize).clamp(1, 64) as u32;
            let zero = vec![0f32; groups as usize];
            let parts = [storage(coarse.device(), bytemuck::cast_slice(&zero)), storage(coarse.device(), bytemuck::cast_slice(&zero))];
            // (in the fine level's cells' volume: 8^-(level + 1) of the coarsest's)
            let scale = 1.0 / (8f64.powi(level as i32 + 1) * cells as f64);
            let p = [&parts[0], &parts[1]];
            let side = Transfer::ledger(fine, Fine, l, groups, p, gain, scale)?;
            fine.after_step(side.pipe, side.groups, side.dispatch, parts.clone());
            ledger = Some([Transfer::ledger(coarse, Coarse, l, groups, p, gain, scale)?, Transfer::ledger(coarse, Apply, l, groups, p, gain, scale)?]);
        }
        Ok(Coupling { f2c, c2f, ledger })
    }

    /// The two levels at one time, the coarse just stepped: the mass the
    /// edge passed put right (`Ledger`), then fine to coarse (X_b), then
    /// coarse to fine (the fine ghosts, reading X_b).
    pub fn run(&self, coarse: &Gpu, fine: &Gpu) {
        let mut enc = coarse.device().create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            for t in self.ledger.iter().flatten() {
                t.encode(coarse, &mut pass);
            }
            if let Some(t) = &self.f2c {
                t.encode(coarse, &mut pass);
            }
            if let Some(t) = &self.c2f {
                t.encode(fine, &mut pass);
            }
        }
        coarse.queue().submit([enc.finish()]);
    }
}
