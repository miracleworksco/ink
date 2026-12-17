//! What a solve reports: forces, ports, bodies and their walls.

use super::*;

/// The first-node y+ of a body's walls (`Lbm::y_plus`): per node by a wall
/// of the field, its distance from the wall (`Wall::reach`) times u_tau
/// over the viscosity, u_tau = sqrt(tau / rho), tau = |sigma|_F / sqrt 2 of
/// the node's own viscous stress's deviator (the fluid's and the subgrid
/// model's, `shader::wall_stress`): a wall's shear stress exactly where the
/// flow by it is simple shear, whatever the wall's normal; at a stagnation
/// or other extensional point, the extensional stress. That is the stress
/// at the node, not at the wall: in laminar flow it is under the wall's by
/// the node's distance over the passage's (a channel's stress goes as 1 -
/// d / a from its middle, a pipe's as 1 - d / R); in a turbulent wall layer
/// it also leaves out the resolved eddies' part of the stress at the node,
/// -rho <u'v'>. Its smallest, its mean weighted by the nodes' wall area
/// (`Wall::area`), and its largest, over the nodes whose distance is known
/// (NaN if none is), and the count of those whose is not.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct YPlus {
    pub min: f64,
    pub mean: f64,
    pub max: f64,
    pub unknown: usize,
}

/// Means over the samples since they restarted.
pub struct Means {
    /// The force on the field's walls (N), in all and per body.
    pub force: V3,
    pub body_force: Vec<V3>,
    /// Per port: the volume flow out of it into the rest of the fluid
    /// (mm^3/s; negative: into it), and its mean pressure (Pa).
    pub flow: Vec<f64>,
    pub pressure: Vec<f64>,
    /// Per port section (`Domain::sections`), the volume flow its nodes
    /// brought into the fluid (mm^3/s).
    pub section_flow: Vec<f64>,
    /// Per piece of the field's wall (`pieces`), the force on it (N).
    pub piece_force: Vec<V3>,
}

impl Means {
    pub(crate) fn add_body_force(&mut self, body: usize, force: [f32; 3], scale: f64) {
        for a in 0..3 {
            let f = force[a] as f64 * scale;
            self.body_force[body][a] += f;
            self.force[a] += f;
        }
    }
}

pub(crate) fn add_piece_force(force: &mut V3, records: &[u32], means: &[gpu::RecordMeans], scale: f64) {
    for &r in records {
        for a in 0..3 {
            force[a] += means[r as usize].force[a] as f64 * scale;
        }
    }
}

pub(crate) fn force_scale(lattice: &Lattice, density: f64) -> f64 {
    density * (lattice.dx * 1e-3).powi(4) / (lattice.dt * lattice.dt)
}

/// The force on a piece of the field's wall (`pieces`): its name (a graph
/// tag id), the mean force on it (N) over the time the answers are
/// (`Regime`), and where averaged its spread per axis.
pub struct PieceReport {
    pub tag: u32,
    pub force: V3,
    pub force_spread: Option<[Spread; 3]>,
    /// Why its force is not settled, where it is not (`RIDING_CUT`).
    pub unsettled: Option<&'static str>,
}

pub struct PortReport {
    pub name: String,
    /// Mean pressure over its edge (the fluid cells its links reach) (Pa).
    pub pressure: f64,
    /// The volume flow out of the port into the rest of the fluid (mm^3/s;
    /// negative: into the port), measured as the mass that crosses its
    /// edge, over the density.
    pub flow: f64,
    /// Mean velocity over its edge (mm/s).
    pub velocity: V3,
    /// Its region's cells, outside the lattice.
    pub cells: usize,
    /// Its largest section that does not close on itself: area (mm^2) and
    /// round diameter (mm); None if it has none.
    pub section: Option<(f64, f64)>,
    /// Its Reynolds number (`Lbm::reynolds`); None where unknown.
    pub reynolds: Option<f64>,
    /// Where the flow was averaged (`Regime::Unsteady`): its flow's and
    /// pressure's spread.
    pub flow_spread: Option<Spread>,
    pub pressure_spread: Option<Spread>,
}

/// How a solve ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Regime {
    /// Steady to `Setup::tol`: the answers are the last check interval's
    /// means.
    Steady,
    /// Not steady: the answers are time averages over `averaged` seconds
    /// after `transient` discarded (MSER-5's cut, or past it where the
    /// window opened, or started again past a later cut), the cell means
    /// over `fields` (the same window where it opened). Where none was
    /// averaged (`averaged` 0: stopped, or out of steps, before the window
    /// opened), the answers and the cell means are the running means since
    /// the last check (or the start, or a retime), over `fields`: the last
    /// check interval, or less where it ended between checks.
    /// `stationary`: its window has stayed open past the cut long enough
    /// to judge (`stats::Window::stationary`; else the steps ran out
    /// first); `settled`: and every judged quantity is known to `SPREAD`
    /// at 95%.
    Unsteady { transient: f64, averaged: f64, fields: f64, stationary: bool, settled: bool },
}

/// A time average's spread: its 95% half-width (NaN where too few batches
/// were kept to tell), and the rms of the quantity's fluctuation about it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spread {
    pub half_width: f64,
    pub rms: f64,
}

/// The precision an unsteady flow's averages are run to: each quantity
/// the steady rule judges, its 95% half-width within this of that rule's
/// scale for it.
pub const SPREAD: f64 = 0.01;

pub struct BodyReport {
    pub cells: usize,
    pub driven: bool,
    /// Something drives a flow through it: a body force, a moving wall,
    /// a velocity or flow-rate inlet, or ports at two pressures. Without, its
    /// steady flow is none, whatever its ports measure.
    pub through: bool,
    /// Its last change between check intervals, of its momentum, kinetic
    /// energy, force and ports' answers, against the largest it has had
    /// (one nothing drives through: against the flow's speed scale and
    /// largest port flow; see `solve`).
    pub change: f64,
    /// Mean force on its walls (N).
    pub force: V3,
    /// The ports it meets (indices into `Report::ports`).
    pub ports: Vec<usize>,
    /// Its walls' first-node y+, from their nodes' stress over the time the
    /// cell means are (`Regime`) (None: no wall of the field bounds it).
    pub y_plus: Option<YPlus>,
    /// Its walls' treatment: the wall law or the no-slip wall, and why.
    pub wall_law: Option<WallLaw>,
}

/// A body's walls' treatment: whether they took the law of the wall
/// (`shader::wall_law`; else the no-slip wall), at how many of its wall
/// nodes, of how many, and why (`turbulent`).
#[derive(Clone, Debug, PartialEq)]
pub struct WallLaw {
    pub law: bool,
    /// Its laminar boundary layer's scale L / sqrt(Re) in cells (`Treatment`).
    pub layer_cells: Option<f64>,
    pub nodes: usize,
    pub wall_nodes: usize,
    pub why: String,
}

/// The law, as the answer names it.
pub const WALL_LAW: &str = "Musker's law of the wall (1979) sampled at the second node along the wall's normal (as Haussmann et al. 2020 \
     on curved walls), its stress rho u_tau^2 applied via a cap-free local-slip wall velocity u_w = (1 - nu_m / nu_1) t_1 projected onto \
     the normal-momentum nullspace of the wall links (eliminating curved-wall normal suction), leaving the node's own flow free to separate; \
     van-Driest damped mixing-length eddy viscosity in the 3-node wall layer and the sigma model in the bulk";

pub struct Report {
    /// The lattice it ran on (None: it stopped before building one).
    pub lattice: Option<Lattice>,
    /// The adapter it ran on (empty if none).
    pub adapter: String,
    pub cells: usize,
    pub fluid_cells: usize,
    /// Fluid cells next to a wall, a box face or in a port.
    pub boundary_cells: usize,
    pub steps: usize,
    /// Steady within `tol`, or averaged to `SPREAD`, before `max_steps`.
    pub converged: bool,
    /// Stopped by its watch (`solve_with`) before that.
    pub stopped: bool,
    /// Each check's step and the monitored quantities' largest relative
    /// change from the check before (the steady rule's, against `tol`).
    pub history: Vec<(usize, f64)>,
    pub regime: Regime,
    /// The monitored quantities' last relative change between intervals.
    pub change: f64,
    /// Steps per check of the steady state (the last lattice's).
    pub interval: usize,
    /// Times the lattice was retimed (`Setup::density_spread`).
    pub retimes: usize,
    /// The largest density deviation across a body at the last check
    /// (relative).
    pub density_spread: f64,
    /// The lattice's mass at the end over its mass when it last started
    /// (from rest, or again at a shorter time step), less one: through
    /// ports, what came in less what went out; with none, the solver's own
    /// error (a free face holds its stream's pressure, so the mass of an
    /// open box settles with the flow).
    pub mass_change: f64,
    /// Mean force of the fluid on the field's walls (N): pressure and
    /// shear; over the time the answers are (`Regime`), with its spread per
    /// axis where averaged.
    pub force: V3,
    pub force_spread: Option<[Spread; 3]>,
    /// The same per piece of the field's wall (`pieces`).
    pub pieces: Vec<PieceReport>,
    pub ports: Vec<PortReport>,
    pub bodies: Vec<BodyReport>,
    /// The speed scale (mm/s) and the largest mean speed (mm/s). Without
    /// field results, the latter uses sample-time cell means: a diagnostic,
    /// not the force/port/stationarity criterion.
    pub speed: f64,
    pub max_speed: f64,
    /// What the grid does not resolve, and anything else to know.
    pub warnings: Vec<String>,
    /// Lattice updates per second over the solve (million), and its wall
    /// time; the setup's (voxels, GPU buffers, kernels).
    pub mlups: f64,
    pub seconds: f64,
    pub setup_seconds: f64,
}

pub struct Solution {
    pub origin: V3,
    pub h: f64,
    pub dims: [usize; 3],
    /// The last state: velocity (mm/s) and pressure (Pa) per cell, x
    /// fastest, at nodes origin + (i + 1/2) h; NaN in solid.
    pub velocity: Vec<[f32; 3]>,
    pub pressure: Vec<f32>,
    /// Their means over the time `Regime` states (steady: the last check
    /// interval), and in the averaging window the rms of the speed's
    /// fluctuation.
    pub mean_velocity: Vec<[f32; 3]>,
    pub mean_pressure: Vec<f32>,
    pub rms_speed: Option<Vec<f32>>,
    /// Per cell, its body of fluid (`Report::bodies`; u32::MAX outside the
    /// lattice's fluid).
    pub body: Vec<u32>,
    /// Per cell, its port (1-based; 0 none) and its open links toward +x,
    /// +y, +z (`Lbm::cell_links`), and per axis whether its faces join.
    pub port_of: Vec<u32>,
    pub links: Vec<u8>,
    pub periodic: [bool; 3],
    /// Per cell, the port whose links reach it and the flow they brought
    /// into it over the running means' time (`Lbm::port_flows`; mm^3/s).
    pub port_flow: Vec<(u32, f64)>,
    /// The level of its own it took (`LevelAs`), as another run of the
    /// flow is told it.
    pub level: LevelAs,
    pub report: Report,
}
