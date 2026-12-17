//! Incompressible flow on implicit geometry, without meshing: the `flow`
//! form, solved by the lattice Boltzmann engine (ink-lbm: D3Q27
//! on the GPU, or the same kernels on Mesa's lavapipe without one), and
//! conjugate heat on the solved flow.
//!
//! Walls are not meshed: each lattice link is closed where the fluid field
//! first reaches zero along it. Flow enters and leaves through ports:
//! regions of fluid held at a pressure (outlets at 0), or, for inlets given
//! a flow rate, fed that flow as a mass source; each port's flow is
//! measured as the mass crossing its edge. A flow that does not settle to a
//! steady state (turbulent, shedding) is averaged over time to a stated
//! spread (ink-lbm's `Regime`). Heat is a steady energy solve on the lattice's cells, advected by the flow's
//! time average made exactly divergence-free on the cells' faces. Units:
//! mm, s, tonnes (so N, MPa): viscosity in Pa s and density in kg/m^3 (the
//! language's g/mm^3 times 1e6) are converted; ports' pressures are MPa.
// test: gpu

// The crates it builds on, at the paths the package's code uses.
use ink_core::grid::{ijk, index};
use ink_core::{V3, eval, graph, tape};
use ink_kernel::query;
use ink_lang as lang;
use ink_lang::InkError;
use ink_lang::sexp;

mod command;
mod forms;
mod heat;
mod linear;
mod multigrid;
mod setup;
pub use self::forms::*;
use self::heat::*;
use self::linear::*;
use self::multigrid::*;
pub use self::setup::*;
pub use ink_lbm::{CellSet, LevelAs, Progress, Regime, Spread, YPlus, lavapipe_threads};

use crate::eval::{Ctx, eval_points_par};
use crate::tape::Tape;
use rayon::prelude::*;

/// Whether each point is inside `tape`, as ink reads every point
/// (`ink_core::sign::drawn`): a 0 where pieces meet flush inside it is
/// inside, a 0 on a surface is not.
fn inside_at(tape: &Tape, ctx: &Ctx, pts: &[V3]) -> Vec<bool> {
    let mut v = eval_points_par(tape, ctx, pts);
    ink_core::sign::drawn(tape, ctx, pts, &mut v, None);
    v.into_iter().map(ink_core::sign::inside).collect()
}

#[derive(Clone, Copy, Debug)]
pub enum Drive {
    /// Held at this scalar pressure field (MPa), at the run's params.
    Pressure(graph::NodeId),
    /// Delivering this volume flow (mm^3/s) into the fluid.
    FlowRate(f64),
    /// Held at this mean speed (mm/s) through each of its sections, along
    /// each one's direction (`ink_lbm::Drive::Speed`).
    Speed(f64),
    /// Holding each node at this field's speed (mm/s, of x y z) along its
    /// section's direction (`ink_lbm::Drive::Profile`).
    Profile(graph::NodeId),
}

/// The density deviation the lattice runs at (`ink_lbm::Setup::
/// density_spread`): its compressibility error. A creeping flow's rate
/// through a bore, for its pressure gradient, reads about half of it low
/// (ink-ext/tests/flow.rs); finer costs time steps as its square root.
const DENSITY_SPREAD: f64 = 0.01;

pub struct Setup {
    /// The flow: fluid, box, cell size, fluid properties, ports (ink-lbm's).
    pub flow: ink_lbm::Setup,
    /// Conjugate heat transfer, solved on the converged flow.
    pub heat: Option<Heat>,
    /// The names of the fluid field's constructions, by graph tag id
    /// (`Graph::tag_names`): the pieces of its wall the forces are on.
    pub names: Vec<String>,
}

/// Heat carried by the flow and conducted through fluid and solid: steady
/// rho cp u.grad T = div(k grad T) + q on the flow's cells, with the solid
/// where `solid` is negative (and not fluid), inlet ports held at
/// `inlet_temperature`, and anything else insulating.
pub struct Heat {
    pub solid: Tape,
    /// W/(m K).
    pub k_solid: f64,
    pub k_fluid: f64,
    /// J/(kg K).
    pub cp_fluid: f64,
    /// Held in ports that deliver flow into the fluid.
    pub inlet_temperature: f64,
    /// (name, region, power W): spread over the solid inside the region.
    pub sources: Vec<(String, Tape, f64)>,
}

pub struct Solution {
    pub origin: V3,
    /// Its cells (mm): its finest level's, which its fields are on.
    pub h: f64,
    /// The cells it was asked on (mm; `(res h)`, `--res`): `h`, but where a
    /// refined flow took a level of its own finer than them
    /// (`ink_lbm::LevelAs`), whose cells `h` then is, half these. What its
    /// band's and a claim's other runs are sized from.
    pub res: f64,
    /// The level of its own it took, as another run of the flow is told it
    /// (`ink_lbm::LevelAs`: what it was put round, or that it took none).
    pub level: LevelAs,
    /// Cells per axis; cell centres at origin + (i + 1/2) h.
    pub dims: [usize; 3],
    /// Cell velocity (mm/s) and pressure (MPa), NaN in solid: means over
    /// the time the report's regime states (steady: the last check
    /// interval), and in the averaging window the rms of the speed's
    /// fluctuation (mm/s; None: steady).
    pub velocity: Vec<V3>,
    pub pressure: Vec<f64>,
    pub rms_speed: Option<Vec<f64>>,
    /// Cell temperatures (conjugate heat), NaN where insulating.
    pub temperature: Option<Vec<f64>>,
    /// Heat was asked for (`(heat ...)`).
    pub heat_asked: bool,
    pub report: Report,
}

impl Solution {
    /// Why the solve gave nothing to read, if it failed: its heat not
    /// solved (on a flow that is unsteady, or ended before it was steady, or
    /// not to its tolerance, or not settled).
    pub fn failure(&self) -> Option<String> {
        let r = &self.report;
        match r.regime {
            _ if !self.heat_asked => {}
            ink_lbm::Regime::Steady => {}
            // its averages stationary: unsteady
            ink_lbm::Regime::Unsteady { stationary: true, .. } => {
                return Some(
                    "the flow is not steady, so its heat was not solved: heat carried by a time-averaged flow needs the \
                     eddies' own transport, which ink flow does not model yet"
                        .into(),
                );
            }
            ink_lbm::Regime::Unsteady { stationary: false, .. } => {
                let (ended, more) = self.ended();
                return Some(format!("its heat was not solved: the flow was still changing when {ended}; {more}"));
            }
        }
        if self.heat_asked
            && let Some(why) = self.quiet_past_transition()
        {
            return Some(format!("its heat was not solved: {why}"));
        }
        let h = r.heat.as_ref()?;
        (!h.settled).then(|| {
            if !h.representable {
                return "the heat solve failed: its temperatures are not representable (not finite)".to_string();
            }
            let why = if h.solved {
                format!("its {} advection corrections did not settle", h.corrections)
            } else {
                format!("a solve did not reach its target in {HEAT_ITERATIONS} iterations")
            };
            format!("the heat solve failed: {why}; the equation's residual at its temperatures is {:e} of the sources, not {HEAT_TOL:e}", h.residual)
        })
    }
}

/// A steady flow past transition (`Solution::quiet_past_transition`).
fn past_transition(r: &Report) -> bool {
    r.port_reynolds.iter().flatten().any(|re| *re > ink_lbm::TRANSITION)
}

impl Solution {
    /// What the answer cannot decide, if anything: averages not known to
    /// their spread (`unsettled`), or a steady flow past transition
    /// (`quiet_past_transition`). It stands, with this warning; no claim is
    /// decided on it (study-field refuses it), and its heat is not solved.
    pub fn undecided(&self) -> Option<String> {
        self.unsettled().or_else(|| self.quiet_past_transition())
    }

    /// A flow that settled steady though a port's Reynolds number is past
    /// transition: a laminar branch holds where the real flow, disturbed, is
    /// likely turbulent; steady, the subgrid model adds nothing, and the
    /// walls are laminar's. A flow-rate inlet brings its fluid in quiet; a
    /// speed inlet past transition brings turbulence in.
    pub fn quiet_past_transition(&self) -> Option<String> {
        let r = &self.report;
        if r.regime != ink_lbm::Regime::Steady {
            return None;
        }
        if !past_transition(r) {
            return None;
        }
        let (k, re) = r.port_reynolds.iter().enumerate().filter_map(|(k, re)| re.map(|v| (k, v))).max_by(|a, b| a.1.total_cmp(&b.1))?;
        Some({
            format!(
                "the flow settled steady, but port '{}''s Reynolds number is about {}, past transition ({}): its \
                 inflow comes in quiet (a flow-rate inlet brings no turbulence in; a speed inlet does), so it can hold a laminar flow where \
                 the real one, disturbed, is likely turbulent; its answer decides nothing",
                r.ports[k].0,
                sig(re),
                ink_lbm::TRANSITION
            )
        })
    }

    /// Why the averages of a flow that is not steady were not known to
    /// their 1% when its steps ran out, if they were not. The answer stands,
    /// with its stated spread and this warning, and decides no claim
    /// (`forms::SolvedFlow`: what reads it as a field is refused). (Making it a
    /// failure is returning it from `failure`.)
    pub fn unsettled(&self) -> Option<String> {
        let r = &self.report;
        let (ended, more) = self.ended();
        match r.regime {
            ink_lbm::Regime::Unsteady { stationary, settled: false, transient, averaged, .. } => Some(if stationary {
                format!(
                    "the flow is not steady, and its time averages over {} s (after a transient of {} s) were not known to 1% \
                     (95%) when {ended}: their spreads are as reported; {more}",
                    sig(averaged),
                    sig(transient),
                )
            } else {
                let last = match r.history.last() {
                    Some(&(_, c)) => format!(" (its last check changed by {c:.2e}, steady under {:e})", r.tol),
                    None => " (it reached no check)".into(),
                };
                format!("the flow is not steady, and was still changing (not stationary) when {ended}{last}: its averages and spreads are of a transient; {more}")
            }),
            _ => None,
        }
    }

    fn still_changing(&self) -> Option<String> {
        matches!(self.report.regime, Regime::Unsteady { stationary: false, .. }).then(|| self.unsettled().unwrap_or_else(|| "the flow was still changing".into()))
    }

    /// How a flow that is not steady ended, and what goes further: its
    /// time limit (its watch, `run_with`) or its steps.
    fn ended(&self) -> (String, &'static str) {
        let r = &self.report;
        if r.stopped {
            (format!("it was stopped for its time limit after {} steps", r.steps), "give it more time, or coarser cells (res)")
        } else {
            (format!("its {} steps ran out", r.steps), "give it more (steps n)")
        }
    }
}

/// `v` to 4 significant digits.
fn sig(v: f64) -> String {
    let d = if v == 0.0 || !v.is_finite() { 0 } else { (3 - v.abs().log10().floor() as i32).clamp(0, 12) as usize };
    format!("{v:.d$}")
}

/// How a flow's `walls` report (each body's first-node y+, `ink_lbm::YPlus`)
/// is obtained, as `ink flow` states it; docs/FLOW.md says it in these words
/// (a test holds them together).
/// How `ink flow`'s `forces` are found, as its answer says it.
pub const FORCES_BASIS: &str = "Per name on the path that decides the fluid's wall (each def, body and tag whose min, max or select branch forms it, as ink names a surface point), the force of the fluid on the walls it names (N): pressure and shear, by momentum exchange on each wall link, each link credited to the names at its own crossing, so a piece's force is its own walls' where another piece's lie within a cell or two (a node between the two gives each its links'); a name inside another is in both. Box faces are not counted. Over the same time as force_on_solid_n, with its spread where averaged; drag_n, where the flow meets a free stream, the force along it (`drag` of the piece, (of NAME)).";

/// The wall law a body's walls may take (`walls`' `wall_model`).
pub use ink_lbm::WALL_LAW;

pub const WALLS_BASIS: &str = "Per connected body of fluid, named by the ports it meets, over its wall nodes (those with a link to the field's wall): y+ is the node's distance from the wall times u_tau over the kinematic viscosity, u_tau = sqrt(tau / density), tau = |sigma|_F / sqrt 2 of the deviator of the node's own viscous stress (its non-equilibrium, at the fluid's viscosity plus the subgrid model's). Where the flow by a wall is simple shear that is the wall's shear stress, whatever the wall's direction; at a stagnation point it is the extensional stress. It is the stress at the node, not at the wall: in laminar flow under the wall's by about the node's distance over the passage's, and in turbulent flow without the resolved eddies' part. The distance is the nearest crossing of the field's wall along one of the node's links: exact where a link is normal to a plane wall, never under the true distance, and over a plane wall at most sqrt 2 times it. A wall that no link of the node crosses is not seen: beside a feature smaller than a cell that its links pass, the distance is to a farther wall, with no bound. The mean is weighted by each node's wall area; unknown_nodes counts wall nodes whose links found no crossing, left out of min, mean and max. Over the same time as the fields (steady, the last check interval; else `fields_averaged_s`); box faces are not counted. Each body's `wall_model` says which treatment its walls got and why: the wall law (on a body in a free stream past a boundary layer's transition, Reynolds number 5e5 on its walls' length; at how many of its wall nodes) or the no-slip wall. Where they took the law, u_tau at those nodes is the law's (Musker's, from the second node along the wall's normal), not the node's own stress. A body in a free stream under the transition reports `boundary_layer_cells`, its laminar boundary layer's scale L / sqrt(Re) in cells: under one, its drag depends on where it sits among the cells (a warning says so; a sphere at Re 1e4 at 0.32 of a cell read Cd 0.360 to 0.468 moved half a cell). A refined flow puts a level finer round the walls of a solid whose layer is under a cell (judged on that solid's own length; the report is the body of fluid's), and the number is then on that level's cells (the sphere at 0.64 of a cell: 0.371 to 0.409).";

#[derive(Debug, Clone)]
pub struct Report {
    pub steps: usize,
    pub converged: bool,
    /// Stopped by its watch (`run_with`) before steady, settled or its
    /// steps' end; and each check's step and relative change
    /// (`ink_lbm::Report::history`).
    pub stopped: bool,
    pub history: Vec<(usize, f64)>,
    /// Steady when a check changes by under this (`ink_lbm::Setup::tol`).
    pub tol: f64,
    /// The last relative change between checks, and the steps between them.
    pub change: f64,
    pub interval: usize,
    /// Cell Reynolds number (max speed x cell / kinematic viscosity).
    pub reynolds: f64,
    /// Per port, its largest section that does not close on itself (where
    /// its region meets the rest of the fluid), as a round pipe: its
    /// oriented area (mm^2) and that area's diameter sqrt(4 area / pi)
    /// (mm); None where every section closes on itself.
    pub sections: Vec<Option<(f64, f64)>>,
    /// Per port, its Reynolds number: its sections' largest, each as a
    /// round pipe's, |flow| x diameter / (area x kinematic viscosity) of its
    /// share of the port's flow; None (unknown) where it has no open
    /// section, or its flow was not measured (no steps).
    pub port_reynolds: Vec<Option<f64>>,
    /// Steady, or time-averaged (ink-lbm's `Regime`).
    pub regime: ink_lbm::Regime,
    /// Per port, where averaged, its flow's spread (mm^3/s) and its
    /// pressure's (MPa); and the force's per axis (N).
    pub port_spread: Vec<(Option<ink_lbm::Spread>, Option<ink_lbm::Spread>)>,
    pub force_spread: Option<[ink_lbm::Spread; 3]>,
    /// mm^2/s.
    pub kinematic_viscosity: f64,
    pub max_speed: f64,
    /// Per port: name, pressure (MPa), volume flow into the fluid (mm^3/s).
    pub ports: Vec<(String, f64, f64)>,
    /// Force of the fluid on the solid (N): wall shear and pressure.
    pub force: V3,
    /// The same per piece of the wall (ink-lbm's `PieceReport`): per name
    /// on the path deciding a wall, the force on the walls it names (N),
    /// with its spread per axis where averaged.
    pub pieces: Vec<(String, V3, Option<[ink_lbm::Spread; 3]>, Option<&'static str>)>,
    /// Per connected body of fluid bounded by walls: the ports it meets
    /// (their indices in `ports`), its walls' first-node y+ (`YPlus`) and
    /// its walls' treatment (`ink_lbm::WallLaw`: the wall law or the no-slip wall, and why).
    pub walls: Vec<(Vec<usize>, YPlus, Option<ink_lbm::WallLaw>)>,
    pub cells: usize,
    pub fluid_cells: usize,
    /// The lattice: time step (s), relaxation time, the speed scale in
    /// cells per step; how often it was retimed, and the density spread
    /// (relative) at the last check.
    pub dt: f64,
    pub tau: f64,
    pub u_lb: f64,
    pub retimes: usize,
    pub density_spread: f64,
    /// The lattice's mass change over the run (`ink_lbm::Report::
    /// mass_change`).
    pub mass_change: f64,
    /// The adapter it ran on (a GPU, or lavapipe: software).
    pub adapter: String,
    /// What the grid does not resolve.
    pub warnings: Vec<String>,
    pub ms: f64,
    /// Seconds building the lattice, and stepping it; its lattice updates
    /// per second (million).
    pub setup_seconds: f64,
    pub seconds: f64,
    pub mlups: f64,
    /// Conjugate heat: max solid temperature and where, per source its mean
    /// temperature, the outlet temperature (of what the outlets carry out),
    /// and the energy balance (W in by sources, out by the flow).
    pub heat: Option<HeatReport>,
}

#[derive(Debug, Clone, Default)]
pub struct HeatReport {
    pub max_solid: (f64, V3),
    pub sources: Vec<(String, f64)>,
    pub outlet_temperature: f64,
    pub power_in: f64,
    /// W the flow carries out through the outlets (the cells that swallow
    /// it): the sources' less the equation's residual summed, so within
    /// sqrt(cells) times `residual` of the sources' 2-norm — and of
    /// `power_in` where every source is non-negative, which `(heat ...)`
    /// enforces (fluid comes in at the inlet temperature; the ports' cells
    /// are outside, and conduct nothing).
    pub power_out: f64,
    pub iterations: usize,
    /// Advection corrections solved.
    pub corrections: usize,
    /// The whole equation's residual (the second-order corrections
    /// included) at the reported temperatures, relative to the sources: the
    /// largest over the blocks.
    pub residual: f64,
    /// Every solve reached its target (the answer stands if it is settled
    /// all the same).
    pub solved: bool,
    /// Every temperature and value reported is finite.
    pub representable: bool,
    /// The whole equation held to its tolerance (else the last iterate is
    /// reported).
    pub settled: bool,
}

pub fn solve(s: &Setup, ctx: &Ctx) -> Result<Solution, String> {
    solve_with(s, ctx, &mut |_| true)
}

/// `solve`, its flow watched (`ink_lbm::solve_with`).
pub fn solve_with(s: &Setup, ctx: &Ctx, watch: &mut dyn FnMut(&Progress) -> bool) -> Result<Solution, String> {
    let t0 = std::time::Instant::now();
    let f = &s.flow;
    let sol = ink_lbm::solve_with(f, ctx, watch).map_err(|e| e.to_string())?;
    let r = &sol.report;
    let nu = f.viscosity / f.density * 1e6;
    let n = sol.dims;
    let total = n[0] * n[1] * n[2];
    let velocity: Vec<V3> = sol.mean_velocity.iter().map(|u| u.map(|v| v as f64)).collect();
    let pressure: Vec<f64> = sol.mean_pressure.iter().map(|p| *p as f64 * 1e-6).collect();
    let mut report = Report {
        steps: r.steps,
        converged: r.converged,
        stopped: r.stopped,
        history: r.history.clone(),
        tol: f.tol,
        change: r.change,
        interval: r.interval,
        reynolds: r.max_speed * sol.h / nu,
        sections: r.ports.iter().map(|p| p.section).collect(),
        port_reynolds: r.ports.iter().map(|p| p.reynolds).collect(),
        regime: r.regime,
        port_spread: r.ports.iter().map(|p| (p.flow_spread, p.pressure_spread.map(|s| ink_lbm::Spread { half_width: s.half_width * 1e-6, rms: s.rms * 1e-6 }))).collect(),
        force_spread: r.force_spread,
        kinematic_viscosity: nu,
        max_speed: r.max_speed,
        ports: r.ports.iter().map(|p| (p.name.clone(), p.pressure * 1e-6, p.flow)).collect(),
        force: r.force,
        pieces: r.pieces.iter().map(|p| (s.names.get(p.tag as usize).cloned().unwrap_or_else(|| format!("tag {}", p.tag)), p.force, p.force_spread, p.unsettled)).collect(),
        walls: r.bodies.iter().filter_map(|b| b.y_plus.map(|y| (b.ports.clone(), y, b.wall_law.clone()))).collect(),
        cells: total,
        fluid_cells: r.fluid_cells,
        dt: r.lattice.map_or(f64::NAN, |l| l.dt),
        tau: r.lattice.map_or(f64::NAN, |l| l.tau),
        u_lb: r.lattice.map_or(f64::NAN, |l| l.u_lb),
        retimes: r.retimes,
        density_spread: r.density_spread,
        mass_change: r.mass_change,
        adapter: r.adapter.clone(),
        warnings: r.warnings.clone(),
        ms: 0.0,
        setup_seconds: r.setup_seconds,
        seconds: r.seconds,
        mlups: r.mlups,
        heat: None,
    };
    let temperature = match &s.heat {
        // (on a flow that did not settle there is nothing steady to carry heat:
        // its failure is the answer)
        Some(ht) if r.regime == ink_lbm::Regime::Steady && !past_transition(&report) => {
            let g = Cells::from(&sol);
            // each port edge node's measured flow, in a body something drives
            // a flow through (in one nothing does, the steady flow is none:
            // what its ports measure is the lattice's noise)
            let edge: Vec<f64> = (0..sol.port_flow.len())
                .map(|l| {
                    let b = sol.body[l] as usize;
                    if sol.body[l] != u32::MAX && r.bodies[b].through { sol.port_flow[l].1 } else { 0.0 }
                })
                .collect();
            let (u, source) = faces(&g, &velocity, &edge);
            let (t, hr) = heat(&g, ht, ctx, &u, &source, f.density, HEAT_TOL)?;
            report.heat = Some(hr);
            Some(t)
        }
        _ => None,
    };
    report.ms = t0.elapsed().as_secs_f64() * 1e3;
    let rms_speed = sol.rms_speed.as_ref().map(|v| v.iter().map(|x| *x as f64).collect());
    Ok(Solution { origin: sol.origin, h: sol.h, res: f.h, level: sol.level.clone(), dims: n, velocity, pressure, rms_speed, temperature, heat_asked: s.heat.is_some(), report })
}

#[cfg(test)]
mod tests;

// `code()`, the cache-key identity of this crate (build.rs). Must stay last.
include!(concat!(env!("OUT_DIR"), "/code.rs"));
