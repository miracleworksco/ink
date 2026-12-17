//! Lattice Boltzmann flow on implicit geometry, on the GPU (or, without
//! one, the same kernels on Mesa's lavapipe).
//!
//! D3Q27 (every velocity in {-1, 0, 1}^3) and the cumulant collision (Geier
//! et al. 2015; the shear at the viscosity's rate, where the viscosity is low
//! the 2017 rates; a sigma-model eddy viscosity), pull streaming between two
//! sets in fp32 (stored as deviations from rest), on a uniform grid over a
//! box, or levels of finer cells round the walls (`refine`).
//! The fluid is where a field is negative; each link from a fluid node is
//! closed where the field first reaches zero along it (found with interval
//! bounds and sampling: `geometry`), by interpolated bounce-back. No mesh
//! and no surface. Ports are regions of fluid: velocity inlets, pressure
//! outlets, and flow-rate inlets (a mass source). Box faces are walls
//! (resting or moving), free-slip, or periodic. Forces on the walls by
//! momentum exchange; each port's flow measured as the mass that crosses
//! its edge. Steady per connected body of fluid.
//!
//! The `flow` form's solver (ink-flow). Units: mm, s; viscosity Pa s,
//! density kg/m^3, pressure Pa (relative to the outlet's reference), force
//! N, volume flow mm^3/s.
// test: gpu

use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::grid::{ijk, index};
use ink_core::tape::Tape;

mod d3q27;
mod domain;
mod geometry;
mod gpu;
pub use gpu::{lavapipe_thread_count, lavapipe_threads, lose_devices, losses, wait_for_turns};
mod inflow;
pub use inflow::TRANSITION;
mod inflow_tables;
pub use ink_gpu_readback as readback;
mod layers;
mod lbm;
mod refine;
pub use refine::CellSet;
mod report;
mod run;
mod shader;
mod solve;
mod stats;
mod walls;

pub use domain::*;
pub use geometry::Section;
pub use layers::*;
pub use lbm::*;
pub use report::*;
use run::*;
pub use solve::*;
pub use walls::*;

/// Cache-key identity of `ink-lbm` and its dependencies (`ink-core`,
/// `ink-gpu-readback`, `wgpu`, `pollster`, `bytemuck`, `rayon`).
pub fn code() -> u128 {
    static CODE: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    *CODE.get_or_init(|| {
        let mut fp = ink_core::graph::Fingerprint::default();
        fp.key(ink_core::code()).raw(include_bytes!("../Cargo.toml"));
        for (_, source) in SOURCES {
            fp.raw(source);
        }
        fp.raw(include_bytes!("../../ink-gpu-readback/Cargo.toml")).raw(include_bytes!("../../ink-gpu-readback/src/lib.rs")).str(&format!(
            "{:?}{:?}{:?}",
            std::any::TypeId::of::<wgpu::Device>(),
            std::any::TypeId::of::<bytemuck::PodCastError>(),
            std::any::TypeId::of::<rayon::iter::Empty<()>>(),
        ));
        fp.value()
    })
}

/// Every file under `src/` with its bytes, as `code()` holds it (`sources`:
/// a file left out would leave cached flows standing across a change to it).
macro_rules! sources {
    ($($f:literal)*) => { &[$(($f, include_bytes!($f))),*] };
}
const SOURCES: &[(&str, &[u8])] = sources![
    "d3q27.rs" "domain.rs" "geometry/blocks.rs" "geometry/layer.rs" "geometry/link.rs" "geometry/mod.rs" "geometry/sections.rs" "geometry/tests.rs"
    "geometry/voxelize.rs" "gpu/build.rs" "gpu/device.rs" "gpu/mod.rs" "gpu/read.rs" "gpu/run.rs" "gpu/tests.rs" "gpu/turn.rs" "inflow.rs"
    "inflow_tables.rs" "layers.rs" "lbm.rs" "lib.rs" "refine/coupling.rs" "refine/interface.rs" "refine/mod.rs" "report.rs" "run.rs"
    "shader/collide.rs" "shader/cumulants.rs" "shader/levels.rs" "shader/links.rs" "shader/mod.rs" "shader/sample.rs" "shader/step.rs"
    "shader/tests.rs" "shader/wall_law.rs" "solve.rs" "stats.rs" "tests/contact.rs" "tests/kernels.rs" "tests/levels.rs" "tests/means.rs"
    "tests/mod.rs" "tests/moving.rs" "tests/ports.rs" "tests/riding.rs" "tests/stress.rs" "tests/wall_law.rs" "walls.rs"
];

/// `code()` holds every source: a CPU test (the GPU's are `tests`).
#[cfg(test)]
mod sources {
    #[test]
    fn every_source_is_in_the_crates_code() {
        fn walk(dir: &std::path::Path, from: &std::path::Path, into: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, from, into);
                } else {
                    into.push(path.strip_prefix(from).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        walk(&src, &src, &mut found);
        found.sort();
        let held: Vec<&str> = super::SOURCES.iter().map(|s| s.0).collect();
        assert_eq!(found, held, "SOURCES (lib.rs) must name every file under src/, in order");
    }
}

#[derive(Debug)]
pub enum Error {
    /// No GPU to run on.
    NoGpu(String),
    /// The setup cannot be solved as given.
    Setup(String),
    /// The flow blew up (a value not finite).
    Diverged(String),
    /// The GPU refused (memory, a kernel).
    Gpu(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::NoGpu(m) | Error::Setup(m) | Error::Diverged(m) | Error::Gpu(m) => f.write_str(m),
        }
    }
}

/// How a face of the box closes the flow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Face {
    /// No slip, half way between the last nodes and the face's mirror.
    Wall,
    /// A wall moving in its own plane at this velocity (mm/s), like a
    /// cavity's lid; at zero, a resting wall. It cannot move across itself
    /// (a velocity across the face is refused).
    Moving(V3),
    /// Free slip (a symmetry plane): reflected, no shear.
    Slip,
    /// Joined to the opposite face (both must say so).
    Periodic,
    /// Open to a free stream at this velocity (mm/s) and the reference
    /// pressure, far away: a far-field boundary that lets sound and the
    /// wake out (`shader::close_link`). Every free face gives the same
    /// stream.
    Free(V3),
}

#[derive(Clone, Debug)]
pub enum Drive {
    /// A velocity inlet: the port's cells held at this velocity (mm/s).
    Velocity(V3),
    /// A velocity inlet at this mean speed (mm/s) through each of its
    /// sections, along that section's own direction (its oriented area,
    /// out of the port: `Section`). Every section must be open (a section
    /// that closes on itself has no direction).
    Speed(f64),
    /// A velocity inlet holding each node at this field's speed (mm/s, of
    /// x y z in mm at the node) along its section's direction (as `Speed`'s:
    /// positive in, negative out), as stated: a profile, such as a pipe's
    /// parabola, fed straight in. It brings no eddies in, at any Reynolds
    /// number. Every section must be open, as `Speed`'s.
    Profile(std::sync::Arc<Tape>),
    /// A pressure outlet: held at this pressure (Pa).
    Pressure(f64),
    /// A flow-rate inlet: this volume flow (mm^3/s) of fluid at rest added
    /// to the port's cells every step, spread evenly over them; its
    /// pressure is what that takes. It does not open the box walls it
    /// touches (its flow is the source's), and its body must reach a port
    /// held at a pressure.
    Flow(f64),
}

pub struct Port {
    pub name: String,
    pub region: Tape,
    pub drive: Drive,
}

/// A motion of the field's walls within a region (`region` negative there):
/// a wall node whose wall lies in it (its nearest wall link's crossing)
/// moves at `velocity + spin x (x - about)` (mm/s, rad/s, mm), in the
/// wall's own surface: a body's shape stays where it is, as a wheel's does
/// spinning on its axle. Its links bring the moving wall's momentum
/// (`shader::close_link`).
pub struct WallMotion {
    pub region: Tape,
    pub velocity: V3,
    pub spin: V3,
    pub about: V3,
}

/// A motion's velocity at `p` (mm/s): its own plus its spin's about its
/// centre.
pub(crate) fn rigid_velocity(m: &WallMotion, p: V3) -> V3 {
    let d = ink_core::v3::sub(p, m.about);
    let w = m.spin;
    std::array::from_fn(|a| m.velocity[a] + [w[1] * d[2] - w[2] * d[1], w[2] * d[0] - w[0] * d[2], w[0] * d[1] - w[1] * d[0]][a])
}

/// Whether a motion's walls ride the free stream `stream`: unspun, at its
/// velocity, as the ground and a track's guide rail move under a car in
/// the car's frame. Like a moving box face at that speed they disturb no
/// flow but where the body has: no boundary layer grows on them in the
/// stream undisturbed. So, link by link (`geometry::RIDES`), they are not
/// refined round (`refine::places`; the gap level's edge may cut them,
/// `refine::gap_level`), their length is not the boundary layer's
/// (`turbulent`), they take no wall law (`wall_law`) and their force is no
/// body's (`Records::body_sums`).
pub fn rides(m: &WallMotion, stream: Option<V3>, h: f64) -> bool {
    stream.is_some_and(|u| ink_core::v3::norm(u) > 0.0 && moves_at(m, u, h, None))
}

/// Whether a motion moves its walls rigidly at velocity `u` (along the plane
/// across axis `across` only, where given: a box face's), to a billionth of
/// the larger speed, its spin's speed across a cell `h` counted with it: a
/// wall riding the free stream (`rides`) or a moving box face
/// (`geometry::close_contacts`; -999.9999999999999 mm/s is a face's -1000).
pub(crate) fn moves_at(m: &WallMotion, u: V3, h: f64, across: Option<usize>) -> bool {
    let tol = 1e-9 * ink_core::v3::norm(u).max(ink_core::v3::norm(m.velocity));
    let mut d = ink_core::v3::sub(m.velocity, u);
    if let Some(a) = across {
        d[a] = 0.0;
    }
    ink_core::v3::norm(d) <= tol && ink_core::v3::norm(m.spin) * h <= tol
}

pub struct Setup {
    /// Where the fluid is (< 0).
    pub fluid: Tape,
    /// The field whose names its walls take (`pieces`; None: the fluid's):
    /// the fluid as written, where `fluid` is it clipped to a box (whose
    /// side, where it meets a wall, would take the wall's name).
    pub named: Option<Tape>,
    /// The box; nodes at lo + (i + 1/2) h, as many as fit (its far side is
    /// moved to the last cell's).
    pub lo: V3,
    pub hi: V3,
    pub h: f64,
    /// Pa s and kg/m^3.
    pub viscosity: f64,
    pub density: f64,
    pub ports: Vec<Port>,
    /// Per axis, the faces at lo and hi.
    pub faces: [[Face; 2]; 3],
    /// A uniform body acceleration (mm/s^2): gravity, or a pressure
    /// gradient over the density driving a periodic flow.
    pub accel: V3,
    /// The largest speed expected (mm/s), which sets the time step; by
    /// default the drives': the fastest velocity inlet or moving wall, twice
    /// a flow-rate inlet's mean speed through its section, the initial
    /// velocity.
    pub speed: Option<f64>,
    /// The speed's size in lattice units (cells per step): the Mach number
    /// times sqrt(3). Compressibility errors go as its square; the time to
    /// a steady state as its inverse.
    pub lattice_speed: f64,
    /// The density deviation (relative) the lattice is run at: the time
    /// step is chosen so the pressure ports' differences make no more
    /// (density differences are 3 dp / (rho c^2), c = dx / dt), and a flow
    /// whose own pressure differences pass twice it (a flow-rate inlet's, a
    /// narrow duct's) is retimed: restarted from its state at the time step
    /// that brings them back to it. Compressibility errors go as it.
    pub density_spread: f64,
    /// The fluid's velocity at the start (mm/s). Started from rest, the
    /// drives come up over the first check interval (`Lbm::run`); started
    /// moving, they are at their values at once.
    pub initial_velocity: V3,
    /// Walls of the field that move in their own surface (`WallMotion`):
    /// a wheel spinning, a belt; the rest of the field's walls are still.
    pub wall_motion: Vec<WallMotion>,
    /// Cell fields are requested as results. Only these readers need
    /// every-step field sums; summary-only runs use sample-time means.
    pub field_results: bool,
    pub max_steps: usize,
    /// Steady when the monitored quantities change by less than this
    /// (relative) between successive check intervals.
    pub tol: f64,
    /// Levels of cells (`refine`): 1, a uniform grid of cells `h`; more,
    /// cells `h` round the field's walls and in their wake, each level out
    /// twice the size, the coarsest over the box.
    pub levels: usize,
    /// With levels: the finest a band round the field's walls (`refine::BAND`
    /// of its cells), not its box with the wake; the wake on the level out.
    pub band: bool,
    /// With levels: the run whose level of its own this one takes or leaves
    /// (`LevelAs`); None, judged on its own cells.
    pub level_as: Option<LevelAs>,
}

/// With levels, the level of its own a run of the flow took (`own_level`:
/// finer than its `h`, round a solid whose laminar layer is under a cell,
/// in a gap or at a contact), as another run is told it (`Setup::
/// level_as`): one of the runs an answer is read from at several cell sizes
/// and places of the lattice (a band's, a claim's grids) is given the
/// answer's, so that its finest cells are the answer's as many times over
/// as its `h` is, round the same walls.
///
/// Judged on its own cells, a run on cells twice as coarse took the level
/// the answer's had no need of, and the two read the walls on the same
/// cells; one on cells half the size left it, and they did again. Told only
/// that the answer's run took one, and left to find again what to put it
/// round (the solids whose layer is under a cell of the answer's, the gaps
/// under 3 of them), a run found another thing on other cells: a gap under
/// a cell of its own holds no node, and two solids within a cell or two are
/// one, as long as both. Measured (told a run on 1 mm took one, 8 places of
/// the lattice each): a sphere at Reynolds 100 with two plates 2.6 mm apart
/// 60 mm downstream, on 4 mm cells, put the level round the sphere and left
/// the plates on 4 mm, its finest cells its size's all the same, and the
/// whole's drag read 8.164 uN for the 7.204 of the level round both; two
/// cubes 3 mm apart in line, two spheres 1.5 mm apart and a block over a
/// still bar took it at none of 8 on 2 and on 4 mm, a wheel on a moving
/// floor at 6, and a block 2.6 mm over a moving floor at 4 on 1 mm, the
/// answer's own cells (2026-11-29, RTX 3080).
#[derive(Clone, Debug, PartialEq)]
pub enum LevelAs {
    /// It took none: nor does this one.
    Left,
    /// It put one round these cells of its finest level (`refine::marks`):
    /// this one puts its own round the cells of its finest level that hold
    /// their middles (`refine::CellSet::on`), grown and held off the walls
    /// as any is (`refine::gap_level`: by its own cells, so its edge lies
    /// as far from the walls in cells as the answer's does).
    Round(std::sync::Arc<refine::CellSet>),
}

impl Setup {
    /// Cells per axis: as many as fit the box.
    pub fn dims(&self) -> [usize; 3] {
        std::array::from_fn(|a| ((self.hi[a] - self.lo[a]) / self.h - 1e-9).ceil().max(1.0) as usize)
    }

    /// Walls on every face, no ports, at rest, lattice speed 0.05, density
    /// spread 1%.
    pub fn new(fluid: Tape, lo: V3, hi: V3, h: f64, viscosity: f64, density: f64) -> Setup {
        Setup {
            fluid,
            named: None,
            lo,
            hi,
            h,
            viscosity,
            density,
            ports: vec![],
            faces: [[Face::Wall; 2]; 3],
            accel: [0.0; 3],
            speed: None,
            lattice_speed: 0.05,
            density_spread: 0.01,
            initial_velocity: [0.0; 3],
            wall_motion: vec![],
            field_results: true,
            max_steps: 200_000,
            tol: 1e-4,
            levels: 1,
            band: false,
            level_as: None,
        }
    }
}

/// The lattice's units and relaxation.
#[derive(Clone, Copy, Debug)]
pub struct Lattice {
    /// Cell size (mm) and time step (s).
    pub dx: f64,
    pub dt: f64,
    /// Relaxation time of the viscosity: nu = (tau - 1/2) / 3 dx^2 / dt.
    pub tau: f64,
    /// The speed scale in lattice units.
    pub u_lb: f64,
}

/// The relaxation time is kept at or below this: a slower (more viscous)
/// flow takes a smaller time step instead, where a larger tau would cost
/// accuracy.
const TAU_MAX: f64 = 1.0;
/// The least relaxation time the lattice holds: 1/2 plus fp32's resolution
/// of it. Where the grid does not resolve the flow's eddies the subgrid
/// model adds viscosity (`shader::collide`).
const TAU_MIN: f64 = 0.5 + 1e-6;

impl Lattice {
    /// The lattice for cell size `h` (mm), kinematic viscosity `nu`
    /// (mm^2/s), density `rho` (kg/m^3), speed scale `speed` (mm/s; 0 for
    /// none) and pressure scale `pressure` (Pa; 0 for none): the longest
    /// time step that makes the speed at most `lattice_speed` cells per
    /// step, the pressure at most a density deviation of `spread`, and tau
    /// at most TAU_MAX. Its speed scale is the larger of `speed` and the
    /// fastest the pressure could drive the fluid, sqrt(2 p / rho)
    /// (Bernoulli's: no flow is faster), which sets the check interval;
    /// a flow's measured speed retimes it (`solve`).
    pub fn choose(h: f64, nu: f64, rho: f64, speed: f64, pressure: f64, lattice_speed: f64, spread: f64) -> Result<Lattice, Error> {
        let dt_tau = (TAU_MAX - 0.5) * h * h / (3.0 * nu);
        let dt_mach = if speed > 0.0 { lattice_speed * h / speed } else { f64::INFINITY };
        // 3 p / (rho c^2) = spread, c = h / dt in m/s
        let dt_p = if pressure > 0.0 { h * 1e-3 * (spread * rho / (3.0 * pressure)).sqrt() } else { f64::INFINITY };
        let bernoulli = (2.0 * pressure / rho).sqrt() * 1e3;
        Lattice::at(h, nu, speed.max(bernoulli), dt_tau.min(dt_mach).min(dt_p))
    }

    /// The lattice at time step `dt` (s).
    pub fn at(h: f64, nu: f64, speed: f64, dt: f64) -> Result<Lattice, Error> {
        let tau = 0.5 + 3.0 * nu * dt / (h * h);
        if tau.is_nan() || tau < TAU_MIN {
            return Err(Error::Setup(format!(
                "the grid is too coarse for this flow: relaxation time 1/2 + {:.1e} (cell Reynolds number {:.0}), under the \
                 least the lattice holds, 1/2 + 1e-6: refine the cells",
                tau - 0.5,
                speed * h / nu
            )));
        }
        Ok(Lattice { dx: h, dt, tau, u_lb: speed * dt / h })
    }

    /// mm/s per lattice speed.
    pub fn c(&self) -> f64 {
        self.dx / self.dt
    }
}

/// The lattice's own arithmetic, which needs no GPU.
#[cfg(test)]
mod lattice {
    use super::*;

    /// Water at 1 mm cells and 1 m/s: the time step is the longest the speed allows, a tenth of a cell a
    /// step, and the relaxation time is 1/2 + 3 nu dt / h^2. A pressure sets the step by the density it may
    /// spread, and the speed scale by Bernoulli's. A grid too coarse for its flow is refused, saying so.
    #[test]
    fn the_time_step_is_the_longest_the_speed_the_pressure_and_the_viscosity_allow() {
        let l = Lattice::choose(1.0, 1.0, 1000.0, 1000.0, 0.0, 0.1, 0.01).unwrap();
        assert!((l.dt - 1e-4).abs() < 1e-18 && (l.tau - (0.5 + 3e-4)).abs() < 1e-12 && (l.u_lb - 0.1).abs() < 1e-12, "{} {} {}", l.dt, l.tau, l.u_lb);
        assert!((l.c() - 1e4).abs() < 1e-6, "{}", l.c());
        // A fluid ten thousand times as viscous at the same speed: tau would pass 1, so the step is the viscosity's.
        let thick = Lattice::choose(1.0, 10000.0, 900.0, 1000.0, 0.0, 0.1, 0.01).unwrap();
        assert!((thick.tau - TAU_MAX).abs() < 1e-12 && thick.dt < 1e-4, "{} {}", thick.tau, thick.dt);
        // 500 Pa and no stated speed: Bernoulli's speed, sqrt(2 p / rho) = 1 m/s, and the pressure's step.
        let pressed = Lattice::choose(1.0, 1.0, 1000.0, 0.0, 500.0, 0.1, 0.01).unwrap();
        let dt = 1e-3 * (0.01f64 * 1000.0 / 1500.0).sqrt();
        assert!((pressed.dt - dt).abs() < 1e-15 && (pressed.u_lb - 1000.0 * dt).abs() < 1e-9, "{} {}", pressed.dt, pressed.u_lb);
        // Air at 100 m/s on 10 mm cells: the relaxation time is under what the lattice holds.
        let Err(Error::Setup(why)) = Lattice::at(10.0, 15.0, 1e5, 1e-12) else { panic!("a lattice") };
        assert!(why.starts_with("the grid is too coarse for this flow"), "{why}");
    }
}

#[cfg(test)]
mod tests;
