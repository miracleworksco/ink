//! The lattice on the GPU: buffers, the kernels of `shader`, stepping,
//! sampling and reading back.
//!
//! How arrays fit a binding's limit (2 GiB on most GPUs, 128 MiB on Mesa's
//! lavapipe), in one place, `plan`: per-cell arrays hold one 4-byte
//! component per cell, so a grid fits while 4 bytes times its cells does;
//! a population set's arrays share as few buffers as that limit allows
//! (`shader::Packing`); records are split into as many arrays of whole
//! records as their count needs. A grid or record count past the adapter's
//! limits is an error saying so.

use crate::Error;
use crate::d3q27::{Q, equilibrium};
use crate::geometry::{Link, Records, Voxels};
use crate::inflow::Inflow;
use crate::shader::{self, Grid, Kernel, Packing, R_CELL, R_PORT, R_Q, STRIDE, WG};
use bytemuck::Zeroable;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;
use wgpu::BufferUsages as B;

mod device;
pub use device::*;
mod build;
pub use build::*;
mod turn;
pub use turn::*;
mod read;
mod run;
#[cfg(test)]
mod tests;

/// Cells per chunk when uploading or reading fields.
const CHUNK: usize = 1 << 22;
/// Steps recorded per submission.
const BATCH: usize = 128;

/// `shader::UNIFORM`: a sample's weights or a read's cells, and the time
/// step's constants (`Constants`), written with each.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniform {
    w: f32,
    off: u32,
    cnt: u32,
    nrec: u32,
    /// The averaging window's weight (`shader::sample`; 0: closed).
    wc: f32,
    tau: f32,
    /// The drives' share of their values (`Gpu::drive`).
    drive: f32,
    /// The next step scales every population by 1 + mass (`Gpu::rescale`).
    mass: f32,
    g: [f32; 4],
    wall: [[f32; 4]; 6],
    /// Collect per-step cell fields while the averaging window is open
    /// (`[0]`); `[3]` is 0, a value the step's compiler cannot see
    /// (`shader::DF64`).
    collect: [u32; 4],
    /// The lattice's sizes (`shader::UNIFORM`): nx, ny, nz, cells; a
    /// dispatch row's threads, the bulk cells, the records' threads and
    /// their row's; the ports' running means' weight a step.
    grid: [u32; 4],
    size: [u32; 4],
    ema: [f32; 4],
    offs: [u32; 96],
}

/// What a lattice's kernels take of its time step (lattice units): the
/// relaxation time, the body force, per box face its wall's velocity, the
/// ports' parameters and the turbulent inflow. A retimed lattice writes
/// them anew (`Gpu::retime`) and runs the same kernels: what is compiled in
/// of them (`Gpu::built`), a time step's scale does not change.
pub struct Constants {
    pub tau: f64,
    pub accel: [f64; 3],
    pub walls: [[f64; 3]; 6],
    pub ports: Vec<PortParams>,
    pub inflow: Inflow,
    /// Lattice velocity per mm/s (dt / dx): the moving walls' motions
    /// (`Records::motions`) are kept in mm/s.
    pub wall_scale: f64,
}

/// The series summed over records every sample (`shader::series`): per
/// port its flow and pressure, then the force on the bodies' walls along x,
/// y, z, then each piece's (`Lbm::pieces`).
pub fn series_count(nports: usize, npieces: usize) -> usize {
    2 * nports + 3 * (1 + npieces)
}

/// Per body: sums of its mean velocity and of its square, and the
/// spread of its mean density.
pub type Watch = HashMap<u32, ([f64; 3], f64, f64)>;

/// Port parameters for the kernels, lattice units: (1, u) for a velocity
/// inlet, (2, drho, 0, 0) for a pressure outlet, (3, mass per step, edge
/// nodes, 0) for a flow-rate inlet (`shader::port_mass`).
pub type PortParams = [f32; 4];

/// A record's means (lattice units): the force on its walls (on those its
/// own sum is of, `geometry::Records::sum`; a share's has the force alone),
/// its node's viscous stress over the density (its deviator's xx, yy, xy,
/// xz, yz: the running means', and the averaging window's), and for a
/// port's cell the mass it sends out of the port per step and its pressure.
#[derive(Clone, Copy, Debug, Default)]
pub struct RecordMeans {
    pub force: [f32; 3],
    pub stress: [f32; 5],
    pub window_stress: [f32; 5],
    pub flux: f32,
    pub pressure: f32,
}

/// The buffers for `n` cells and `nrec` records (their shares with them,
/// `geometry::Records::sums`) under a binding limit of
/// `limit` bytes: (name, bytes) each, and the records per `rec{k}` array;
/// or why they do not fit. The population sets are buffers "s0.b" and
/// "s1.b" (`sets`); the kernels' bindings `a_{b}` (read) and `b_{b}`
/// (written) name the current and the next.
pub struct Plan {
    pub buffers: Vec<(String, u64)>,
    pub rec_chunk: usize,
    pub chunks: usize,
    pub sets: Packing,
}

/// `pieces`: how many, and their sums' count summed with the bodies' walls'.
/// `rorder`: the records' threads, in waves of one class (`classes`).
pub fn plan(n: usize, nrec: usize, rorder: usize, nports: usize, pieces: (usize, usize), order: usize, limit: u64, cap: Option<u64>) -> Result<Plan, String> {
    // the ports' edges list every record a port reaches (at most all of
    // them), then the walls' and the pieces' theirs; (a kernel indexes in u32)
    let limit = limit.min(4 * u32::MAX as u64);
    // The split-record test caps bindings. On Metal keep population packing
    // fixed: splitting those too exceeds the stage limit (69 buffers vs 28).
    let record_limit = cap.unwrap_or(limit).min(limit);
    #[cfg(not(all(test, target_os = "macos")))]
    let limit = record_limit;
    if 4 * n as u64 > limit {
        return Err(format!("{n} cells need {} bytes per population array, past the adapter's {limit}: coarsen the grid", 4 * n));
    }
    // (the adapter's, not the lattice's: the kernels index records by it)
    let rec_chunk = (record_limit as usize) / (4 * STRIDE);
    let chunks = nrec.max(1).div_ceil(rec_chunk);
    let sets = Packing { n, per: ((limit / (4 * n.max(1) as u64)) as usize).min(shader::SET) };
    let mut b: Vec<(String, u64)> = vec![];
    for set in 0..2 {
        for k in 0..sets.buffers() {
            b.push((format!("s{set}.{k}"), 4 * (n * sets.arrays(k)) as u64));
        }
    }
    for m in shader::MEANS.into_iter().chain(["kind"]).chain(shader::WINDOW).chain(shader::TOTAL) {
        b.push((m.into(), 4 * n as u64));
    }
    for k in 0..chunks {
        let count = rec_chunk.min(nrec.saturating_sub(k * rec_chunk)).max(1);
        b.push((format!("rec{k}"), (4 * STRIDE * count) as u64));
    }
    b.push(("order".into(), 4 * order as u64));
    b.push(("rorder".into(), 4 * rorder.max(1) as u64));
    b.push(("wclass".into(), 4 * rorder.div_ceil(shader::WAVE as usize).max(1) as u64));
    b.push(("part".into(), 32 * (order / WG as usize) as u64));
    b.push(("ports".into(), 16 * nports.max(1) as u64));
    b.push(("sums".into(), 4 * nports.max(1) as u64));
    b.push(("eoff".into(), 4 * (nports + pieces.0 + 2) as u64));
    b.push(("edges".into(), 4 * (nrec + pieces.1).max(1) as u64));
    let ns = series_count(nports, pieces.0);
    b.push(("sval".into(), 4 * ns as u64));
    b.push(("sscale".into(), 4 * ns as u64));
    b.push(("acc".into(), 8 * ns as u64));
    b.push(("out".into(), 16 * n.min(CHUNK) as u64));
    if let Some((name, bytes)) = b.iter().find(|(_, bytes)| *bytes > limit) {
        return Err(format!("'{name}' needs {bytes} bytes, past the adapter's binding limit {limit}"));
    }
    Ok(Plan { buffers: b, rec_chunk, chunks, sets })
}

/// A refined level's extras (`refine`): per cell its side-buffer slot
/// (u32::MAX: none) and the slots' count, and the cells the level owns
/// (the rest, its ghosts and covered cells, are not monitored).
pub struct Sources<'a> {
    pub src: &'a [u32],
    pub slots: usize,
    pub owned: &'a [bool],
    /// The coarsest level of a closed flow: its step adds the density the
    /// levels' edges missed (its "gain" buffer: `refine::Ledger`).
    pub gain: bool,
    /// A level of a closed flow its moving walls drive (on any level): its
    /// step takes the mass's correction (`Lbm::hold_mass`).
    pub held: bool,
}

pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    lost: Lost,
    turn: Arc<Turn>,
    pub adapter: String,
    n: usize,
    nrec: usize,
    /// Groups across x per dispatch row; rows of `gx * WG` threads.
    gx: u32,
    bufs: HashMap<String, wgpu::Buffer>,
    uniform: wgpu::Buffer,
    /// The time step's part of the uniform (`Constants`).
    step_u: Uniform,
    /// The set holding the state.
    cur: usize,
    /// Local steps accumulated since the last sample.
    pending_steps: u32,
    /// Half the body force per step (lattice units): the stored state's
    /// momentum carries it (see `shader::moments_stored`).
    half_g: [f64; 3],
    /// What the kernels were built for (`Gpu::built`).
    built: (bool, [bool; 6], bool),
    /// The records (to restart them), and per array.
    rec: Records,
    rec_chunk: usize,
    chunks: usize,
    sets: Packing,
    /// Each step's kernels, each over its part of the cells (`shader::Part`)
    /// with its workgroups: the bulk's, then the records' if there are
    /// records.
    passes: Vec<(wgpu::ComputePipeline, [wgpu::BindGroup; 2], (u32, u32))>,
    sample: (wgpu::ComputePipeline, [wgpu::BindGroup; 2]),
    snapshot: (wgpu::ComputePipeline, [wgpu::BindGroup; 2]),
    sample_records: (wgpu::ComputePipeline, wgpu::BindGroup),
    /// The ports' edge sums, if a flow-rate inlet needs them each step.
    reduce: Option<((wgpu::ComputePipeline, wgpu::BindGroup), u32)>,
    /// The series' sums each sample (`shader::series`), if there are records.
    series: (wgpu::ComputePipeline, wgpu::BindGroup),
    nports: usize,
    /// The pieces of the field's wall whose forces the series sum.
    npieces: usize,
    monitor: (wgpu::ComputePipeline, wgpu::BindGroup),
    order_len: usize,
    /// The body each of the monitor's workgroups sums.
    wg_body: Vec<u32>,
    /// The turbulent inflow (`inflow`): per record its port's velocity,
    /// and the eddies and their nodes' kernels, if a port is turbulent.
    inflow: Inflow,
    eddies: Option<[(wgpu::ComputePipeline, wgpu::BindGroup); 4]>,
    /// What was submitted at the last `pace`.
    paced: Option<wgpu::SubmissionIndex>,
    /// Kernels run after each step, bound by the set it wrote (a refined
    /// level's ledger: `refine::Ledger`).
    after: Vec<(wgpu::ComputePipeline, [wgpu::BindGroup; 2], (u32, u32))>,
    /// What the steps after it sum across steps (the ledger's partial
    /// sums): zeroed when the level starts again, with its `gain`.
    sums_after: Vec<wgpu::Buffer>,
    /// The kernels it built that no lattice before had (`pipeline`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) compiled: usize,
}
