//! WGSL for the lattice, generated fully unrolled for one grid (its sizes
//! and box codes are constants): a loop over the directions would keep the
//! populations in a local array, which spills. What the time step sets (the
//! relaxation time, the body force, the walls' velocities) and the drives'
//! share of their values as they come up (`Lbm::run`) is the uniform's
//! (`U`), so a lattice retimed runs the same kernels.
//!
//! Storage (`gpu::plan`): per cell, arrays of one 4-byte component: per
//! direction the populations (`a{i}` read, `b{i}` written: two sets,
//! swapped each step; a set's arrays share as few buffers as a binding's
//! limit allows, `Packing`), the cell's kind, the means. Per record, `STRIDE`
//! floats (`R_*`) in arrays `rec{k}` of `Grid::rec_chunk` whole records
//! each, as many as the count needs within a binding's limit, read and
//! written through `rget` and `rset`. Populations are stored shifted,
//! f_i - w_i.
//!
//! The step (pull streaming, then collision) for a cell:
//! 1. pull f_j(x) = f_j*(x - c_j) from the previous post-collision state;
//! 2. at a boundary cell, replace the links its record closes (walls,
//!    box faces, ports);
//! 3. moments, and collide (`collide`): each moment relaxes toward the
//!    Maxwellian's, the shear at the viscosity's rate, the rest at once.

use crate::d3q27::{C, Q, opp, w};
use crate::geometry::{Link, reflect};
use std::fmt::Write;

mod links;
use links::*;
mod step;
pub use step::*;
mod wall_law;
use wall_law::*;
mod collide;
use collide::*;
mod cumulants;
pub use cumulants::*;
mod sample;
pub use sample::*;
mod levels;
pub use levels::*;
#[cfg(test)]
mod tests;

pub const WG: u32 = 256;
/// The records' kernels' workgroup size (`pull`).
pub const RWG: u32 = 64;
/// Workgroup size for the fused CPU (`DeviceType::Cpu`) step kernel (`Part::All`).
pub const CPU_WG: u32 = 64;
/// Threads a wave of records of one class (`Class`) takes: the widest wave
/// a GPU runs in lockstep (AMD's 64; NVIDIA's warp is 32).
pub const WAVE: u32 = 64;

/// A record's floats: the port its links reach (u32 bits; 0 none, else
/// 1-based), its cell (u32 bits), per incoming direction j = 1..Q the
/// link's code at R_Q + j - 1, the mean force on its walls (x, y, z) from
/// R_F, and for a cell a port's links reach, the mass they brought into the
/// fluid the last step (R_M) and its mean (R_FLUX), its mean pressure
/// (R_P), and its density deviation the last step with its port links
/// bounced (R_D; `port_mass`), its shear stress after the last collision (5
/// floats from R_S; `collide`), the port's outward normal there (R_N..R_N +
/// 3), the running mean of its normal speed there (R_A; `port_mass`), and
/// its moving box-wall links whose fluid crosses its port's edge (R_W, u32
/// bits: `geometry::Records::wall_port`), and the stride's sums of force
/// on its walls (R_FI, 3) and pressure (R_PI: a port's cell), for the
/// series of their sums (`series`), a velocity port's velocity at its node
/// (R_U, 3: `inflow`), and the node's viscous stress over the density, its
/// deviator's xx, yy, xy, xz, yz, at the last collision (R_WI, 5:
/// `wall_stress`), its running mean and the averaging window's (R_WT and
/// R_WW, 5 each: `sample_records`), and where the wall law holds its node (`wall_law`)
/// the direction to the node it samples (R_L, u32 bits: its index; 0 none;
/// its nearest wall link's in bits 8 on),
/// the wall's normal into the fluid (R_LN, 3), the node's and the sample's
/// distances from the wall (R_LY, 2), and its last u_tau (R_UT, used by
/// the subgrid model); per link the motion its wall takes in its own
/// surface (R_V, `geometry::MOTION_WORDS` u32 words: `geometry::motion`);
/// lattice units. Where its wall links meet walls of more than one kind
/// (`geometry::Records::shares`: `Class::SPLIT`), its sums of force (R_FI,
/// R_F) are of the links in R_LM alone (u32 bits: bit j for direction j),
/// and each other kind's are a share's: a record after the nodes' own
/// (R_SH, u32 bits: the next of its chain; 0 none) that holds its own
/// R_LM, R_SH, R_FI and R_F and nothing else.
pub const R_PORT: usize = 0;
pub const R_CELL: usize = 1;
pub const R_Q: usize = 2;
pub const R_F: usize = R_Q + Q - 1;
pub const R_M: usize = R_F + 3;
pub const R_FLUX: usize = R_M + 1;
pub const R_P: usize = R_FLUX + 1;
pub const R_D: usize = R_P + 1;
pub const R_S: usize = R_D + 1;
pub const R_N: usize = R_S + 5;
pub const R_A: usize = R_N + 3;
pub const R_W: usize = R_A + 1;
pub const R_FI: usize = R_W + 1;
pub const R_PI: usize = R_FI + 3;
pub const R_U: usize = R_PI + 1;
pub const R_WI: usize = R_U + 3;
pub const R_WT: usize = R_WI + 5;
pub const R_WW: usize = R_WT + 5;
pub const R_L: usize = R_WW + 5;
pub const R_LN: usize = R_L + 1;
pub const R_LY: usize = R_LN + 3;
pub const R_UT: usize = R_LY + 2;
pub const R_NU: usize = R_UT + 1;
pub const R_V: usize = R_NU + 1;
pub const R_LM: usize = R_V + crate::geometry::MOTION_WORDS;
pub const R_SH: usize = R_LM + 1;
/// Per-stride sums of port flux and wall stress. Force and pressure sums
/// use R_FI and R_PI; none feeds the dynamics.
pub const R_MI: usize = R_SH + 1;
pub const R_WS: usize = R_MI + 1;
pub const STRIDE: usize = R_WS + 5;
/// Per-cell stride sums: velocity, pressure, squared speed.
pub const TOTAL: [&str; 5] = ["t0", "t1", "t2", "t3", "t4"];

/// What a kernel is generated for: what a flow's lattices share. Their
/// sizes are the uniform's (`UNIFORM`), not these.
pub struct Grid {
    /// A body force acts (its value is the uniform's, `U::g`).
    pub forced: bool,
    /// The box's faces' codes other than field walls (`Link::box_codes`),
    /// and per face whether its wall moves (its velocity in its plane is
    /// the uniform's, `U::wall`).
    pub codes: Vec<Link>,
    pub moving: [bool; 6],
    /// Records per `rec{k}` array, and how many arrays.
    pub rec_chunk: usize,
    pub chunks: usize,
    /// A refined level's: its cells whose state another level reads write
    /// it to the side buffer after each collision (`refine`; per cell its
    /// slot in `src`, u32::MAX for none).
    pub sources: bool,
    /// The coarsest level of a refined lattice: its step adds at rest the
    /// density the levels' edges missed (`gain`, `refine::Ledger`).
    pub gain: bool,
    /// A refined level of a closed flow its moving walls drive: its step
    /// takes the mass's correction though its own walls are still
    /// (`gpu::Sources::held`).
    pub held: bool,
    /// The wall law holds at some walls: its layer's cells (`wmr`, `wmd`:
    /// `geometry::wall_layer`) take its eddy viscosity.
    pub layer: bool,
    /// Some walls of the field move in their surface (`WallMotion`): their
    /// links bring the moving wall's momentum (`close_link`).
    pub wall_moving: bool,
    /// The records' classes present, by their place in `wclass`
    /// (`gpu::classes`).
    pub classes: Vec<Class>,
    /// How the population sets lie in their buffers.
    pub sets: Packing,
}

/// A population set's arrays: per direction, then the sensor's cumulants
/// and the velocity (`V0`), then per direction its low part (`LO`).
pub const SET: usize = LO + Q;
/// The first population's low part: a population is the pair hi + lo
/// (`DF64`), hi at `i`, lo at `LO + i`.
pub const LO: usize = V0 + VELOCITY;

/// How a population set's `SET` arrays of `n` cells lie in buffers
/// (`gpu::plan`): `per` arrays a buffer, so a kernel binds a set as
/// `SET.div_ceil(per)` buffers, not one an array. (An array a buffer, the
/// step bound 90 storage buffers, where wgpu gives Mesa's lavapipe 48 and
/// Metal 29: every flow on a CPU was refused.) The kernels name array `i`
/// `a{i}` as before; `Bindings::kernel` writes each access as its place.
#[derive(Clone, Copy, Debug)]
pub struct Packing {
    pub n: usize,
    pub per: usize,
}

impl Packing {
    pub fn buffers(self) -> usize {
        SET.div_ceil(self.per)
    }
    /// Array `i`'s buffer, and its first element there.
    pub fn at(self, i: usize) -> (usize, usize) {
        let (b, k) = self.slot(i);
        (b, k * self.n)
    }
    /// Array `i`'s buffer, and its place among the buffer's arrays.
    fn slot(self, i: usize) -> (usize, usize) {
        assert!(i < SET, "population array {i} of {SET}");
        (i / self.per, i % self.per)
    }
    /// The arrays buffer `b` holds.
    pub fn arrays(self, b: usize) -> usize {
        self.per.min(SET - b * self.per)
    }
}

/// `src` with each access `{p}{i}[e]` to array `i` of the population set
/// the kernel names `p` written as its place in the set's buffers,
/// `{p}_{b}[o + e]`, its offset `o` the uniform's (`UNIFORM`'s `offs`: the
/// kernel binds `u`).
fn pack(src: &str, p: &str, k: Packing) -> String {
    let s = src.as_bytes();
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut out = String::with_capacity(src.len());
    let (mut i, mut last) = (0, 0);
    while i < s.len() {
        if s[i..].starts_with(p.as_bytes()) && (i == 0 || !ident(s[i - 1])) {
            let d0 = i + p.len();
            let d1 = d0 + s[d0..].iter().take_while(|c| c.is_ascii_digit()).count();
            if d1 > d0 && s.get(d1) == Some(&b'[') {
                // the index, to its matching bracket
                let mut e = d1 + 1;
                let mut depth = 1;
                while depth > 0 {
                    depth += match s[e] {
                        b'[' => 1,
                        b']' => -1,
                        _ => 0,
                    };
                    e += 1;
                }
                let (b, o) = k.slot(src[d0..d1].parse().unwrap());
                let index = pack(&src[d1 + 1..e - 1], p, k);
                out.push_str(&src[last..i]);
                if o == 0 {
                    write!(out, "{p}_{b}[{index}]").unwrap();
                } else {
                    write!(out, "{p}_{b}[u.offs[{}].{} + ({index})]", o / 4, ["x", "y", "z", "w"][o % 4]).unwrap();
                }
                (i, last) = (e, e);
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&src[last..]);
    out
}

impl Grid {
    /// The body force's components (lattice units): the uniform's, or 0
    /// where none acts.
    fn accel(&self) -> [String; 3] {
        ["x", "y", "z"].map(|a| if self.forced { format!("u.g.{a}") } else { "0.0".into() })
    }
}

/// A float literal.
fn lit(v: f64) -> String {
    format!("{:.9e}", v)
}

/// The coordinate expression of node x + d along axis a (wrapped).
fn coord(a: usize, d: i32) -> String {
    let n = ["x", "y", "z"][a];
    match d {
        -1 => format!("{n}m"),
        1 => format!("{n}p"),
        _ => n.to_string(),
    }
}

/// The index of node x + d.
fn at(d: [i32; 3]) -> String {
    if d == [0, 0, 0] {
        return "id".into();
    }
    format!("ix({}, {}, {})", coord(0, d[0]), coord(1, d[1]), coord(2, d[2]))
}

fn neg(c: [i32; 3]) -> [i32; 3] {
    c.map(|v| -v)
}

/// A kernel's source and its bindings, numbered in order: (name, WGSL
/// type, read-write); the host binds its buffers by these names.
pub struct Kernel {
    pub src: String,
    pub bindings: Vec<(String, &'static str, bool)>,
}

/// A kernel's bindings, and the population sets among them (their names
/// and `Packing`).
struct Bindings(Vec<(String, &'static str, bool)>, Vec<(&'static str, Packing)>);

impl Bindings {
    fn new() -> Bindings {
        Bindings(vec![], vec![])
    }
    fn add(&mut self, name: impl Into<String>, ty: &'static str, rw: bool) -> &mut Self {
        self.0.push((name.into(), ty, rw));
        self
    }
    /// A population set, named `p` in the kernel: its buffers `{p}_{b}`.
    fn populations(&mut self, p: &'static str, rw: bool, k: Packing) -> &mut Self {
        for b in 0..k.buffers() {
            self.add(format!("{p}_{b}"), "array<f32>", rw);
        }
        self.1.push((p, k));
        self
    }
    fn records(&mut self, g: &Grid) -> &mut Self {
        for k in 0..g.chunks {
            self.add(format!("rec{k}"), "array<f32>", true);
        }
        self
    }
    fn kernel(self, src: String) -> Kernel {
        let src = self.1.iter().fold(src, |s, (p, k)| pack(&s, p, *k));
        Kernel { src, bindings: self.0 }
    }
    fn grid_header(&mut self, g: &Grid, s: &mut String) {
        self.add("u", "uniform", false).wgsl(s);
        header(g, s);
    }
    fn records_header(&mut self, g: &Grid, s: &mut String) {
        self.grid_header(g, s);
        record_access(g, s);
    }
    fn wgsl(&self, s: &mut String) {
        for (k, (name, ty, rw)) in self.0.iter().enumerate() {
            if *ty == "uniform" {
                writeln!(s, "@group(0) @binding({k}) var<uniform> {name}: U;").unwrap();
            } else {
                let access = if *rw { "read_write" } else { "read" };
                writeln!(s, "@group(0) @binding({k}) var<storage, {access}> {name}: {ty};").unwrap();
            }
        }
    }
}

/// The uniform the kernels share: a sample's or a read's parameters
/// (`gpu::Uniform`), the time step's relaxation time `tau`, body force
/// `g` and per box face its wall's velocity (lattice units), and the
/// lattice's sizes (`grid`: nx, ny, nz, cells; `size`: a dispatch row's
/// threads, the bulk cells, the records' threads and their row's; `ema`:
/// the ports' running means' weight a step; `offs`: where each population
/// array starts in its buffer, `pack`). The sizes are the uniform's, not
/// the kernels' constants, so every lattice of a flow (its placements, its
/// coarser runs) runs the same kernels, compiled once a device (`gpu::pipeline`).
/// Measured on the off-grid pipe at 1.6 M cells: 507 MLUPS with the
/// offsets as constants against 498 from the uniform on an RTX 3080 (494
/// as `k * cells`, 497 an array a buffer: NVIDIA folds a constant offset
/// into its load), the same on RADV and lavapipe; a shroud's band of 12
/// lattices took 58 s with NVIDIA's shader cache off, 25 s compiled once.
const UNIFORM: &str = "struct U { w: f32, off: u32, cnt: u32, nrec: u32, wc: f32, tau: f32, drive: f32, mass: f32, g: vec4<f32>, wall: array<vec4<f32>, 6>, collect: vec4<u32>, grid: vec4<u32>, size: vec4<u32>, ema: vec4<f32>, offs: array<vec4<u32>, 24> }\n";

/// The record accessors: float `k` of record `r`, in its chunk.
fn record_access(g: &Grid, s: &mut String) {
    let pick = |body: &dyn Fn(usize) -> String| (0..g.chunks).map(|c| format!("if (c == {c}u) {{ {} }}", body(c))).collect::<Vec<_>>().join(" else ");
    writeln!(
        s,
        "fn rget(r: u32, k: u32) -> f32 {{ let c = r / {rc}u; let o = (r % {rc}u) * {STRIDE}u + k; {} return 0.0; }}
fn rset(r: u32, k: u32, v: f32) {{ let c = r / {rc}u; let o = (r % {rc}u) * {STRIDE}u + k; {} }}",
        pick(&|c| format!("return rec{c}[o];")),
        pick(&|c| format!("rec{c}[o] = v;")),
        rc = g.rec_chunk
    )
    .unwrap();
}

/// The uniform and the index helper (a kernel with a header binds `u`).
fn header(g: &Grid, s: &mut String) {
    s.push_str("fn ix(x: u32, y: u32, z: u32) -> u32 { return x + u.grid.x * (y + u.grid.y * z); }\n");
    s.push_str(UNIFORM);
    if g.wall_moving || g.moving.contains(&true) {
        s.push_str(WALL_FRAME);
    }
}

/// Statements giving x, y, z of cell `id` and the wrapped neighbour
/// coordinates xm, xp, ...
const COORDS: &str = "  let NX = u.grid.x; let NY = u.grid.y; let NZ = u.grid.z;
  let x = id % NX; let y = (id / NX) % NY; let z = id / (NX * NY);
  let xm = select(x - 1u, NX - 1u, x == 0u); let xp = select(x + 1u, 0u, x == NX - 1u);
  let ym = select(y - 1u, NY - 1u, y == 0u); let yp = select(y + 1u, 0u, y == NY - 1u);
  let zm = select(z - 1u, NZ - 1u, z == 0u); let zp = select(z + 1u, 0u, z == NZ - 1u);
";

/// Signed sum along axis a of the named populations: "p1 - p2 + ...".
fn moment(a: usize, p: impl Fn(usize) -> String) -> String {
    let mut t = String::from("0.0");
    for (i, c) in C.iter().enumerate() {
        match c[a] {
            1 => write!(t, " + {}", p(i)).unwrap(),
            -1 => write!(t, " - {}", p(i)).unwrap(),
            _ => {}
        }
    }
    t
}
