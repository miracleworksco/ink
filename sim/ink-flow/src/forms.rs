//! `(flow ...)`: steady flow problems.

use crate::InkError;
use crate::eval::Ctx;
use crate::graph::NodeId;
use crate::lang::*;
use crate::sexp::Sexp;

type R<T> = Result<T, InkError>;

/// `(flow ...)`: steady incompressible flow through (or around) a field.
pub struct FlowDef {
    pub name: String,
    /// Where the fluid is (< 0).
    pub shape: NodeId,
    /// Pa s.
    pub viscosity: NodeId,
    /// Scalar density in kg/m^3 at the run's params.
    pub density: NodeId,
    /// Regions of fluid held at a pressure or delivering a flow rate.
    pub ports: Vec<(String, NodeId, crate::Drive)>,
    /// The names in its shape (`Graph::pieces`' tags): the pieces of its
    /// wall `drag` may be asked of, `(of NAME)`, as its answer's `forces`
    /// names them.
    pub pieces: Vec<String>,
    pub res: Option<f64>,
    /// The lattice steps allowed (None: ink-lbm's limit).
    pub steps: Option<usize>,
    /// Levels of cells (`ink_lbm::Setup::levels`; 1: uniform).
    pub levels: usize,
    /// The finest level a band round the walls (`ink_lbm::Setup::band`):
    /// `(band)` / `(band on)`, `(band off)`; None, as the flow's faces say
    /// (a band where it is open to a free stream).
    pub band: Option<bool>,
    /// How each face of the lattice's box closes the flow (per axis, its
    /// low and high side): walls unless `(faces ...)` says otherwise.
    pub faces: [[ink_lbm::Face; 2]; 3],
    /// Per axis whose faces are periodic, its period (mm): `(periodic P)`.
    pub periods: [Option<f64>; 3],
    /// Fluid conductivity W/(m K) and heat capacity J/(kg K).
    pub k_fluid: Option<NodeId>,
    pub cp_fluid: f64,
    pub heat: Option<FlowHeat>,
    /// `(moving-wall ...)`: walls of the field within a region moving in
    /// their own surface (`ink_lbm::WallMotion`): region, velocity (mm/s),
    /// spin (rad/s) and the point it spins about (mm).
    pub wall_motion: Vec<(NodeId, [f64; 3], [f64; 3], [f64; 3])>,
    /// `(body-force ax ay az)`: a uniform body force per unit mass (mm/s^2,
    /// `ink_lbm::Setup::accel`): gravity, or a pressure gradient over the
    /// density driving a periodic flow.
    pub body_force: [f64; 3],
    /// `(speed v)`: the largest speed expected (mm/s), which sets the time
    /// step (`ink_lbm::Setup::speed`); None, the drives' (a body force gives
    /// none).
    pub speed: Option<f64>,
}

/// `(heat ...)` in a flow: conjugate heat transfer through a solid.
pub struct FlowHeat {
    pub solid: NodeId,
    /// W/(m K).
    pub k_solid: NodeId,
    pub inlet_temperature: f64,
    /// (name, region, power W)
    pub sources: Vec<(String, NodeId, f64)>,
}

/// The flow package: `(flow ...)`.
pub struct Flow;

impl Package for Flow {
    fn name(&self) -> &'static str {
        "flow"
    }

    fn forms(&self) -> &'static [&'static str] {
        &["flow"]
    }

    fn code(&self) -> Option<u128> {
        Some(crate::code())
    }

    fn read(&self, r: &mut Reader, form: &Sexp, _head: &str, args: &[Sexp]) -> R<std::sync::Arc<dyn Form>> {
        Ok(std::sync::Arc::new(read_flow(r, form, args)?))
    }

    fn commands(&self) -> &'static [ink_lang::command::Command] {
        &crate::command::COMMANDS
    }

    fn metrics(&self) -> &'static [(&'static str, &'static str)] {
        &[
            ("drag", "the force (N) of the fluid on the walls along the free stream, of a flow open to one, with its measured band"),
            ("pressure-drop", "the largest of a flow's port pressures less the smallest (MPa), with its measured band"),
            ("max-speed", "the largest mean speed (mm/s) anywhere in a steady flow's fluid, with its measured band"),
            ("flow-in", "the volume flow (mm3/s) from one port into the fluid, (of PORT), negative where it leaves, with its measured band"),
            ("flow-out", "the volume flow (mm3/s) out of the fluid through one port, (of PORT): flow-in negated, with its measured band"),
        ]
    }

    fn metric_quantity(&self, metric: &str) -> Option<Quantity> {
        match metric {
            "drag" => Some(Quantity::Force),
            "pressure-drop" => Some(Quantity::Pressure),
            "max-speed" => Some(Quantity::Speed),
            "flow-in" | "flow-out" => Some(Quantity::FlowRate),
            _ => None,
        }
    }

    /// A metric's grid error from its means on the claim's three grids, by
    /// the rule `ink flow`'s band takes (`command::lattice_error`), so a
    /// claim is decided on the band `ink flow` states: what each grid's mean
    /// is known to is its `resolves` (`command::known_to`, of the placements
    /// that gave it, as `ink flow` reads each size's), and what two means
    /// resolve the two in quadrature. Every triple of values is read by it,
    /// none by the kernel's `grids_error`: means read as moving apart or
    /// swinging wider, or as alike (the two finest within what they resolve,
    /// f) with the coarsest further off the finest than both f and what it
    /// and the finest resolve (f4), and no more than 2f off on the second's
    /// side (`max(f, f4) < d <= 2f`), give an infinite grid error, and the
    /// claim is unknown (as `ink flow` states no `low` and `high`), not
    /// three times their larger difference. A grid one placement answered
    /// has no value (`SolvedFlow::metric_of`: no band), as `ink flow` reads
    /// no mean of one (`command::band`).
    fn metric_grid_error(&self, _metric: &str, grids: [&Measured; 3]) -> Option<(f64, &'static str)> {
        use crate::command::lattice_error;
        let [x, x2, x4] = grids.map(|g| g.value.as_ref().ok().copied());
        Some(lattice_error(x?, x2?, x4?, grids.map(|g| g.resolves)))
    }
}

impl Form for FlowDef {
    fn name(&self) -> &str {
        &self.name
    }

    /// Cell-centred speed (mm/s) and pressure (MPa): the means over the
    /// solve's last check interval, or a flow's time averages where it is
    /// not steady; and the rms of the speed's fluctuation (mm/s; 0 where the
    /// flow is steady).
    fn results(&self) -> Vec<ResultSpec> {
        vec![ResultSpec::scalar("speed", "mm/s"), ResultSpec::scalar("pressure", "MPa"), ResultSpec::scalar("rms-speed", "mm/s")]
    }

    /// `drag` where it is open to a free stream, `pressure-drop` where it
    /// has two ports or more, `max-speed` always, `flow-in` and `flow-out`
    /// where it has a port.
    fn metrics(&self) -> Vec<&'static str> {
        let free = self.faces.iter().flatten().any(|f| matches!(f, ink_lbm::Face::Free(v) if v.iter().any(|c| *c != 0.0)));
        let ported = !self.ports.is_empty();
        [(free, "drag"), (self.ports.len() > 1, "pressure-drop"), (true, "max-speed"), (ported, "flow-in"), (ported, "flow-out")]
            .into_iter()
            .filter_map(|(gives, m)| gives.then_some(m))
            .collect()
    }

    /// `drag` of one piece of its wall (a name in its shape), as well as
    /// of all of them; a port's flow of one port only.
    fn metric_parts(&self, metric: &str) -> Vec<String> {
        match metric {
            "drag" => self.pieces.clone(),
            "flow-in" | "flow-out" => self.ports.iter().map(|p| p.0.clone()).collect(),
            _ => Vec::new(),
        }
    }

    fn metric_whole(&self, metric: &str) -> bool {
        !matches!(metric, "flow-in" | "flow-out")
    }

    /// Its band holds every metric, of the whole and of each piece and port,
    /// each read from it at no cost: a view keeps them all from each run, so
    /// a file's claims on one flow run each grid of their ladder once.
    fn measures_all(&self) -> bool {
        true
    }

    fn run(&self, doc: &mut Doc, ctx: &Ctx, opts: &RunOpts) -> R<Box<dyn Outcome>> {
        // Every cached outcome requests full fields through run() (its
        // fields, the first placement's), and the band its metrics take, as
        // `ink flow` answers. Summary commands use direct run_with, so a
        // cheap summary can never satisfy a later lazy field read.
        // A claim's other grid (`opts.split_as`: the claim's own cells)
        // takes a refined flow's level of its own round what the claim's
        // own grid put its own round, or leaves it as that grid does, so
        // its finest cells differ from that grid's as its `res` does
        // (`Measured::finest`), round the same walls. What the claim's own
        // grid's first placement took (`Solution::level`) is found again
        // here, on its cells, as that run found it and without a GPU: the
        // kernel hands a grid its size, not that run.
        let name = doc.kept_name(self)?.to_string();
        let level_as = match opts.split_as {
            Some(cells) if self.levels > 1 => Some(crate::level_taken(doc, ctx, &name, cells, [0.0; 3], None)?.0),
            Some(_) => Some(crate::LevelAs::Left),
            None => None,
        };
        let (sol, _, band) = crate::command::banded(doc, ctx, &name, opts.res, level_as, crate::command::PLACEMENTS, false, true)?;
        Ok(Box::new(SolvedFlow(sol, band)))
    }
}

/// Why no claim is decided on a flow's field (Outcome::undecided).
pub const FIELD_UNBANDED: &str = "a flow's field is its first placement's, an estimate: how far it moves with where the lattice sits among the cells, \
    and with the cell size, is measured as a band for its metrics only, not for its fields. A claim on a flow is decided on those metrics \
    ((drag F < v), of one piece of its wall with (of PIECE); (pressure-drop F < v); (max-speed F < v): the largest speed in its fluid; \
    (flow-in / flow-out F > v (of PORT))); the field itself reads and shows as it is";

/// A solved flow's results as fields, and its answer's band (`ink flow`'s;
/// None: run at one placement), its metrics.
pub(crate) struct SolvedFlow(pub(crate) crate::Solution, pub(crate) Option<crate::command::Band>);

impl Outcome for SolvedFlow {
    /// A failed solve, or an answer that decides nothing (`undecided`):
    /// either way no claim is decided on it, and study-field refuses it.
    /// A flow not known to its 1% but stationary decides where its band is
    /// measured: each placement's time average counts, its error within the
    /// band.
    fn failure(&self) -> Option<String> {
        let banded = self.1.as_ref().is_some_and(|b| b.incomplete.is_none());
        let stationary = matches!(self.0.report.regime, crate::Regime::Unsteady { stationary: true, .. });
        self.0.failure().or_else(|| if banded && stationary { self.0.quiet_past_transition() } else { self.0.undecided() })
    }

    /// `drag`, `pressure-drop` and `max-speed`: of the whole flow
    /// (`metric_of`'s, of no part).
    fn metric(&self, metric: &str) -> Option<Measured> {
        self.metric_of(metric, None)
    }

    /// `drag` (of the whole flow, or of one piece of its wall),
    /// `pressure-drop`, `max-speed`, and `flow-in` and `flow-out` of one
    /// port: the placements' mean, with its band; none where the run failed
    /// or the band is not measured (why). An unsteady flow has no
    /// `max-speed`: its band's placements give none (command.rs `member`),
    /// nor a steady one some of whose placements are not (its row `lacking`
    /// them); one stopped still changing says that first. A piece's drag is
    /// its force along the stream, none where that force is not settled;
    /// the whole flow's is the force on its walls, leaving out wall links
    /// that ride the free stream (their force is their piece's alone,
    /// FLOW.md), so a wall riding the stream — including one not settled
    /// for riding past a level's end (`ink_lbm::RIDING_CUT`) — is not in it.
    /// `flow-out` is a port's `flow-in` negated, its band turned with it.
    fn metric_of(&self, metric: &str, of: Option<&str>) -> Option<Measured> {
        use crate::command::Metric;
        let (key, sign) = match (metric, of) {
            ("drag", piece) => (Metric::Drag(piece.map(str::to_string)), 1.0),
            ("pressure-drop", None) => (Metric::PressureDrop, 1.0),
            ("max-speed", None) => (Metric::MaxSpeed, 1.0),
            ("flow-in", Some(port)) => (Metric::FlowIn(port.to_string()), 1.0),
            ("flow-out", Some(port)) => (Metric::FlowIn(port.to_string()), -1.0),
            _ => return None,
        };
        let band = self.1.as_ref();
        let row = band.and_then(|b| b.metric(&key));
        // (a piece the answer has no settled force on has no row: why)
        let gone = of.filter(|_| metric == "drag" && row.is_none()).and_then(|p| {
            let pieces = &self.0.report.pieces;
            match pieces.iter().find(|q| q.0 == p) {
                Some((.., Some(why))) => Some(format!("the force on '{p}' is not settled: {why}")),
                Some(_) => None,
                None => {
                    let on: Vec<&str> = pieces.iter().map(|q| q.0.as_str()).collect();
                    Some(format!("no wall of '{p}' is in its lattice: its forces are on {}", if on.is_empty() { "nothing".into() } else { on.join(", ") }))
                }
            }
        });
        let ends = row.and_then(crate::command::Row::mean_and_half);
        let value = match (self.0.failure(), ends) {
            (Some(why), _) => Err(why),
            // (a flow stopped still changing says so first: its largest
            // speed would be no more steady's than its drag)
            (None, _) if metric == "max-speed" && !matches!(self.0.report.regime, crate::Regime::Steady) => {
                Err(self.0.still_changing().unwrap_or_else(|| crate::command::UNSTEADY_PEAK.into()))
            }
            (None, Some((m, _))) => Ok(sign * m),
            _ => Err(gone.unwrap_or_else(|| match row.and_then(|r| r.lacking.as_deref()) {
                Some(lacking) if metric == "max-speed" => format!("its band is not measured: {lacking}, not steady there ({})", crate::command::UNSTEADY_PEAK),
                Some(lacking) => format!("its band is not measured: {lacking}"),
                None => format!("its band is not measured: {}", band.map_or("the flow was run at one placement", |b| b.incomplete.as_deref().unwrap_or("no placement gave it"))),
            })),
        };
        let band = match (&value, band, row, ends) {
            (Ok(x), Some(band), Some(row), Some((_, half))) => Some(ink_lang::Band {
                low: x - half,
                high: x + half,
                parts: [(crate::command::PLACEMENT, row.placement), ("grid", row.grid.map(|g| g.0))].into_iter().filter_map(|(k, w)| Some((k.to_string(), w?))).collect(),
                basis: band.basis.clone(),
                narrows: Vec::new(),
            }),
            _ => None,
        };
        Some(Measured {
            value,
            at: None,
            // (its cells as asked, which a claim's other grids are sized
            // from, and where it took a level of its own, that level's)
            res: Some(self.0.res),
            finest: (self.0.h < self.0.res * (1.0 - 1e-9)).then_some(self.0.h),
            warnings: Vec::new(),
            excluded: Vec::new(),
            unseen: None,
            unseen_finer: true,
            // (what its mean is known to, `command::known_to`: what a
            // claim's grids differ by and are alike, `metric_grid_error`)
            resolves: row.and_then(crate::command::Row::known).unwrap_or(0.0),
            unbounded: Some(NOT_CLASSIFIED.to_string()),
            extent: None,
            widely: None,
            clear: [None, None, None],
            round: None,
            read_error: None,
            proven: false,
            setup: None,
            held: None,
            band,
        })
    }

    /// Every field: it is the first placement's, its band not measured
    /// (FIELD_UNBANDED).
    fn undecided(&self, _result: &str) -> Option<String> {
        Some(FIELD_UNBANDED.into())
    }

    fn samples(&self, q: &str) -> Option<Samples> {
        let sol = &self.0;
        if self.failure().is_some() {
            return None;
        }
        let values: Vec<f32> = match q {
            "speed" => sol.velocity.iter().map(|u| ink_core::v3::norm(*u) as f32).collect(),
            "pressure" => sol.pressure.iter().map(|p| *p as f32).collect(),
            "rms-speed" => match &sol.rms_speed {
                Some(r) => r.iter().map(|v| *v as f32).collect(),
                None => sol.velocity.iter().map(|u| if u[0].is_nan() { f32::NAN } else { 0.0 }).collect(),
            },
            _ => return None,
        };
        let cover = vec![1.0; values.len()];
        Some(Samples { origin: sol.origin.map(|o| o + 0.5 * sol.h), h: sol.h, dims: sol.dims, values, cover })
    }
}

const VISCOSITY: Magnitude = Magnitude {
    name: "dynamic viscosity (Pa*s)",
    // Hydrogen at 300 K is 8.9e-6 Pa s (NIST, Viscosity of Gases).
    // Pitch measured (2.3 ± 0.5)e8 Pa s (doi:10.1088/0143-0807/5/4/003).
    range: (1e-7, 1e9),
    strict: false,
    zero: false,
    why: |v| format!("viscosity {v} is outside the supported fluid range; write its unit, e.g. 1cP or 0.001Pa*s"),
};

// A bare pressure this large is likely in Pa. An explicit pressure
// carries its unit through the language and needs no magnitude heuristic.
const BARE_PRESSURE: Magnitude = Magnitude {
    name: "bare flow pressure (MPa)",
    range: (-1.0, 1.0),
    strict: true,
    zero: false,
    why: |p| format!("pressure {p} MPa: flow pressures are MPa, as in studies, and laminar flow runs far below 1 MPa (10 bar); if it is Pa, write {p}Pa"),
};

const BODY_FORCE_USAGE: &str = "usage: (body-force ax ay az): a uniform force per unit mass of the fluid (an acceleration with its unit: m/s2, mm/s2, ft/s2 or in/s2; only 0 may be bare): gravity, (body-force 0 0 -9.81m/s2), or a pressure gradient G driving a periodic flow, G / density (1 Pa/m on water: 1e-3m/s2); with (speed v), the largest speed expected (a speed with its unit, e.g. 20mm/s), where no moving wall, free stream or velocity or flow-rate inlet gives one: e.g. (faces (x (periodic 20))) (body-force 1e-3m/s2 0 0) (speed 20mm/s)";

const SPEED_USAGE: &str = "usage: (speed v): the inlet's mean speed through each of its sections (a speed with its unit, e.g. 0.5m/s; only 0 may be bare), or a profile, a speed at each point of its edge, a field of x y z (mm) with its unit, along each section's direction, positive in: a pipe of radius 4 mm along x, (speed (* 0.3m/s (- 1 (/ (+ (square y) (square z)) 16))))";

/// An inlet's `(speed ...)`: a number, its mean speed (`Drive::Speed`);
/// or a field of x y z, its speed at each point (`Drive::Profile`), which
/// does not change in time (the language refuses one worked out of bare
/// numbers where a speed is taken). Either is known at load time: no solved
/// value, and no param without a value then (a conditional estimate's
/// marker), which the lattice's evaluation would read as 0.
fn inlet_speed(r: &mut Reader, v: &Sexp) -> R<crate::Drive> {
    use crate::graph::Var;
    let value = r.value_of(v, Quantity::Speed, "speed")?;
    let crate::lang::Value::Field(f, _) = value else {
        return Err(r.err_hint(v, "an inlet's speed is a number or a field of x y z", Some(SPEED_USAGE.into())));
    };
    if r.graph().depends_on(f, |x| x == Var::T) {
        return Err(r.err_hint(v, "an inlet's speed is steady: a field of x y z, not of the time t", Some(SPEED_USAGE.into())));
    }
    let params = r.load_ctx().params;
    let unknown = r.graph().depends_on(f, |x| matches!(x, Var::Param(k) if !params.get(k as usize).is_some_and(|p| p.is_finite())));
    if unknown || r.reads_solved(f) {
        return Err(r.err_hint(v, "an inlet's speed must be known at load time: constants, params and x y z, no solved value or conditional estimate", Some(SPEED_USAGE.into())));
    }
    if r.graph().depends_on(f, |x| matches!(x, Var::X | Var::Y | Var::Z)) {
        return Ok(crate::Drive::Profile(f));
    }
    match r.load_value(f) {
        Some(s) if s.is_finite() => Ok(crate::Drive::Speed(s)),
        _ => Err(r.err_hint(v, "an inlet's speed must be a finite number known at load time", Some(SPEED_USAGE.into()))),
    }
}

/// (flow name (shape f) (fluid water|air | (viscosity Pa-s) (density 1000kg/m3))
///   (inlet name (region r) (pressure MPa) | (flow-rate mm3/s) | (speed mm/s, or a field of x y z)) ... (outlet name (region r)) ... [(res h)] [(steps n)] [(faces ...)])
pub(super) fn read_flow(r: &mut Reader, form: &Sexp, args: &[Sexp]) -> R<FlowDef> {
    let usage = "usage: (flow name (shape fluid-region) (fluid water|air) | (fluid (viscosity Pa-s) (density 1000kg/m3)) \
                 (inlet name (region r) (pressure MPa, e.g. 200Pa) | (flow-rate mm3/s, e.g. 2mL/s) | (speed mm/s, e.g. 0.5m/s, or a profile of x y z with its unit)) (outlet name (region r) [(pressure MPa)]) [(res mm)] [(levels n)] [(band on|off)] [(steps n)] [(faces (y slip) (-z (moving vx vy vz)) ...)] [(body-force ax ay az) (speed v)])";
    let Some((name, clauses)) = args.split_first() else {
        return Err(r.err_hint(form, "bad flow", Some(usage.into())));
    };
    let n = r.name(name)?;
    r.new_result_name(name, &n)?;
    let mut def = FlowDef {
        name: n,
        shape: 0,
        viscosity: 0,
        density: 0,
        ports: Vec::new(),
        pieces: Vec::new(),
        res: None,
        steps: None,
        levels: 1,
        band: None,
        faces: [[ink_lbm::Face::Wall; 2]; 3],
        periods: [None; 3],
        k_fluid: None,
        cp_fluid: f64::NAN,
        heat: None,
        wall_motion: Vec::new(),
        body_force: [0.0; 3],
        speed: None,
    };
    let mut shape = None;
    let mut density = None;
    let mut viscosity = None;
    let mut fluid_site = form.clone();
    for c in &r.clauses(clauses)? {
        let (head, args) = c.head_args().ok_or_else(|| r.err_hint(c, "flow clauses are lists", Some(usage.into())))?;
        match (head, args) {
            ("shape", [e]) => shape = Some(r.field(e)?),
            ("fluid", [m]) if m.sym().is_some() => {
                // A fluid from the library (../kernel/std/materials.ink).
                let f = crate::lang::materials::lookup(m.sym().unwrap()).filter(|f| f.get("viscosity").is_some());
                let Some(f) = f else {
                    return Err(r.err_hint(m, format!("fluids: {}, or (viscosity ..) (density ..)", crate::lang::materials::fluids().join(", ")), Some(usage.into())));
                };
                let key = |k: &str| f.get(k).and_then(|v| v.as_f64()).unwrap_or(f64::NAN);
                viscosity = Some(r.graph().constant(key("viscosity")));
                def.k_fluid = f.get("conductivity").and_then(|v| v.as_f64()).map(|v| r.graph().constant(v));
                def.cp_fluid = key("capacity");
                if let Some(why) = materials::CAPACITY.error(def.cp_fluid) {
                    return Err(r.err(m, why));
                }
                density = Some(r.graph().constant(key("density")));
            }
            ("fluid", kv) => {
                for it in kv {
                    match it.head_args() {
                        Some(("viscosity", [v])) => {
                            let f = r.parametric_number_of(v, Quantity::Viscosity, "viscosity")?.0;
                            r.guard_magnitude(v, f, None, VISCOSITY)?;
                            viscosity = Some(f);
                        }
                        Some(("density", [v])) => {
                            fluid_site = v.clone();
                            density = Some(r.parametric_number_of(v, Quantity::Density, "density")?.0);
                        }
                        Some(("conductivity", [v])) => {
                            let f = r.parametric_number_of(v, Quantity::Conductivity, "conductivity")?.0;
                            r.guard_magnitude(v, f, None, materials::CONDUCTIVITY)?;
                            def.k_fluid = Some(f);
                        }
                        Some(("capacity", [v])) => def.cp_fluid = r.bounded_number_of(v, Quantity::Capacity, materials::CAPACITY)?,
                        _ => {
                            return Err(r.err_hint(it, "fluid takes (viscosity Pa-s) (density 1000kg/m3) [(conductivity W/mK) (capacity J/kgK)]", Some(usage.into())));
                        }
                    }
                }
            }
            ("inlet" | "outlet", [nm, rest @ ..]) => {
                use crate::Drive;
                let (mut region, mut drive) = (None, None);
                for item in rest {
                    match item.head_args() {
                        Some(("region", [e])) => region = Some(r.field(e)?),
                        Some(("pressure", [v])) => {
                            let (p, bare) = r.parametric_number_of(v, Quantity::Pressure, "pressure")?;
                            r.guard_magnitude(v, bare, None, BARE_PRESSURE)?;
                            drive = Some(Drive::Pressure(p))
                        }
                        Some(("flow-rate", [v])) if head == "inlet" => drive = Some(Drive::FlowRate(r.number_of(v, Quantity::FlowRate, "flow-rate")?)),
                        Some(("speed", [v])) if head == "inlet" => drive = Some(inlet_speed(r, v)?),
                        _ => {
                            return Err(r.err_hint(item, format!("bad {head} clause"), Some(usage.into())));
                        }
                    }
                }
                let nm = r.name(nm)?;
                let region = region.ok_or_else(|| r.err(c, format!("{head} needs (region field)")))?;
                let drive = match (head, drive) {
                    (_, Some(d)) => d,
                    ("outlet", None) => Drive::Pressure(r.graph().constant(0.0)),
                    _ => {
                        return Err(r.err(c, "inlet needs (pressure MPa), (flow-rate mm3-per-s) or (speed mm-per-s)"));
                    }
                };
                if def.ports.iter().any(|p| p.0 == nm) {
                    return Err(r.err(c, format!("two ports named '{nm}'")));
                }
                def.ports.push((nm, region, drive));
            }
            ("moving-wall", items) => {
                // (moving-wall (region field) [(velocity vx vy vz)] [(spin wx wy wz)] [(about x y z)])
                let mw_usage = "usage: (moving-wall (region field) [(velocity vx vy vz)] [(spin wx wy wz)] [(about x y z)]): the field's walls inside the region move in their own surface at velocity + spin x (x - about), spin in rad/s; e.g. a wheel on an axle along y at (25, 0, 16): (moving-wall (region (cylinder ...)) (spin 0 312.5 0) (about 25 0 16))";
                let (mut region, mut v, mut w, mut about) = (None, [0.0; 3], [0.0; 3], [0.0; 3]);
                for it in items {
                    match it.head_args() {
                        Some(("region", [e])) => region = Some(r.field(e)?),
                        Some(("velocity", [x, y, z])) => {
                            v = [r.number_of(x, Quantity::Speed, "velocity")?, r.number_of(y, Quantity::Speed, "velocity")?, r.number_of(z, Quantity::Speed, "velocity")?]
                        }
                        Some(("spin", [x, y, z])) => w = [r.number(x)?, r.number(y)?, r.number(z)?],
                        Some(("about", [x, y, z])) => about = [r.number(x)?, r.number(y)?, r.number(z)?],
                        _ => return Err(r.err_hint(it, "bad moving-wall clause", Some(mw_usage.into()))),
                    }
                }
                let region = region.ok_or_else(|| r.err_hint(c, "moving-wall needs (region field)", Some(mw_usage.into())))?;
                def.wall_motion.push((region, v, w, about));
            }
            ("body-force", [x, y, z]) => {
                // the language's m/s^2, the lattice's mm/s^2
                let mut g = [0.0; 3];
                for (g, e) in g.iter_mut().zip([x, y, z]) {
                    *g = 1e3 * r.number_of(e, Quantity::Acceleration, "body-force")?;
                    if !g.is_finite() {
                        return Err(r.err_hint(e, "a body force is a finite acceleration", Some(BODY_FORCE_USAGE.into())));
                    }
                }
                def.body_force = g;
            }
            ("body-force", _) => return Err(r.err_hint(c, "bad body-force clause", Some(BODY_FORCE_USAGE.into()))),
            ("speed", [v]) => {
                let v = r.number_of(v, Quantity::Speed, "speed")?;
                if !(v > 0.0 && v.is_finite()) {
                    return Err(r.err_hint(c, format!("a speed scale is a speed over 0, got {v} mm/s"), Some(BODY_FORCE_USAGE.into())));
                }
                def.speed = Some(v);
            }
            ("res", [h]) => def.res = Some(r.cell_size(h)?),
            ("steps", [k]) => def.steps = Some(r.number(k)?.max(0.0) as usize),
            ("levels", [k]) => {
                let n = r.number(k)?;
                if !(1.0..=8.0).contains(&n) || n.fract() != 0.0 {
                    return Err(r.err_hint(k, "levels is a whole number from 1 to 8", Some("(levels 4): cells (res h) round the walls, twice as large at each level out".into())));
                }
                def.levels = n as usize;
            }
            ("band", []) => def.band = Some(true),
            ("band", [k]) => {
                def.band = Some(match k.sym() {
                    Some("on") => true,
                    Some("off") => false,
                    _ => {
                        return Err(r.err_hint(
                            k,
                            "band is on or off",
                            Some("(band off): the finest level a box round the walls and their wake, not a band round the walls".into()),
                        ));
                    }
                })
            }
            ("faces", items) => {
                // (faces (SIDE KIND) ...): SIDE x, y, z (both sides) or -x .. +z;
                // KIND wall, slip, periodic, (moving vx vy vz) or (free vx vy vz)
                let faces_usage = "usage: (faces (SIDE wall|slip|(periodic P)|(moving vx vy vz)|(free vx vy vz)) ...), SIDE x, y or z (both sides) or -x, +x, -y, +y, -z, +z; e.g. (faces (y slip) (+z slip) (-z (moving 60m/s 0 0))), or open air: (faces (x (free 5m/s 0 0)) (y (free 5m/s 0 0)) (+z (free 5m/s 0 0)) (-z (moving 5m/s 0 0)))";
                for it in items {
                    let Some([side, kind]) = it.list() else { return Err(r.err_hint(it, "bad faces clause", Some(faces_usage.into()))) };
                    let sides: &[(usize, usize)] = match side.sym() {
                        Some("x") => &[(0, 0), (0, 1)],
                        Some("y") => &[(1, 0), (1, 1)],
                        Some("z") => &[(2, 0), (2, 1)],
                        Some("-x") => &[(0, 0)],
                        Some("+x") => &[(0, 1)],
                        Some("-y") => &[(1, 0)],
                        Some("+y") => &[(1, 1)],
                        Some("-z") => &[(2, 0)],
                        Some("+z") => &[(2, 1)],
                        _ => return Err(r.err_hint(side, "a face is x, y, z, -x, +x, -y, +y, -z or +z", Some(faces_usage.into()))),
                    };
                    let face = match (kind.sym(), kind.head_args()) {
                        (Some("wall"), _) => ink_lbm::Face::Wall,
                        (Some("slip"), _) => ink_lbm::Face::Slip,
                        // The period: the fluid's field cannot say it (a wall
                        // at the end of the period and none at all are the
                        // same fluid)
                        (Some("periodic"), _) => {
                            return Err(r.err_hint(
                                kind,
                                "a periodic face states its period, the length its pattern repeats over: (z (periodic 3)); the lattice spans it from where the fluid begins along the axis, a wall at its end kept",
                                Some(faces_usage.into()),
                            ));
                        }
                        (_, Some(("periodic", [p]))) => {
                            let p = r.number_of(p, Quantity::Length, "periodic")?;
                            if !(p > 0.0) {
                                return Err(r.err_hint(kind, format!("a period is a length over 0, got {p}"), Some(faces_usage.into())));
                            }
                            for &(a, _) in sides {
                                def.periods[a] = Some(p);
                            }
                            ink_lbm::Face::Periodic
                        }
                        (_, Some((mode @ ("moving" | "free"), [vx, vy, vz]))) => {
                            let speed = [r.number_of(vx, Quantity::Speed, mode)?, r.number_of(vy, Quantity::Speed, mode)?, r.number_of(vz, Quantity::Speed, mode)?];
                            if mode == "moving" { ink_lbm::Face::Moving(speed) } else { ink_lbm::Face::Free(speed) }
                        }
                        _ => return Err(r.err_hint(kind, "a face is wall, slip, periodic, (moving vx vy vz) or (free vx vy vz)", Some(faces_usage.into()))),
                    };
                    for &(a, side) in sides {
                        def.faces[a][side] = face;
                    }
                }
            }
            ("heat", kv) => {
                // (heat (solid field) (k W/mK) | (material m) [(inlet-temperature C)] (source name (power W) (region r)) ...)
                let heat_usage = "usage: (heat (solid field) (k W-per-m-K) | (material name) [(inlet-temperature C)] (source name (power W) (region r)) ...)";
                let mut ht = FlowHeat { solid: 0, k_solid: 0, inlet_temperature: 20.0, sources: Vec::new() };
                let mut solid = None;
                let mut k_solid = None;
                for it in kv {
                    match it.head_args() {
                        Some(("solid", [f])) => solid = Some(r.field(f)?),
                        Some(("k", [v])) => {
                            let f = r.parametric_number_of(v, Quantity::Conductivity, "k")?.0;
                            r.guard_magnitude(v, f, None, materials::CONDUCTIVITY)?;
                            k_solid = Some(f);
                        }
                        Some(("material", [m])) => {
                            let m = r.material(m)?;
                            k_solid = m.get("k").and_then(|v| v.as_f64()).map(|v| r.graph().constant(v));
                            if let Some(f) = k_solid {
                                r.guard_magnitude(it, f, None, materials::CONDUCTIVITY)?;
                            }
                        }
                        Some(("inlet-temperature", [v])) => ht.inlet_temperature = r.number_of(v, Quantity::Temperature, "inlet-temperature")?,
                        Some(("source", [nm, rest @ ..])) => {
                            let (mut power, mut region) = (None, None);
                            for item in rest {
                                match item.head_args() {
                                    Some(("power", [v])) => power = Some(r.number_of(v, Quantity::Power, "power")?),
                                    Some(("region", [e])) => region = Some(r.field(e)?),
                                    _ => return Err(r.err_hint(item, "bad source clause", Some(heat_usage.into()))),
                                }
                            }
                            let nm = r.name(nm)?;
                            let power = power.ok_or_else(|| r.err(it, "source needs (power W)"))?;
                            if power < 0.0 {
                                return Err(r.err(it, "source power cannot be negative"));
                            }
                            let region = region.ok_or_else(|| r.err(it, "source needs (region field)"))?;
                            ht.sources.push((nm, region, power));
                        }
                        _ => return Err(r.err_hint(it, "bad heat clause", Some(heat_usage.into()))),
                    }
                }
                ht.solid = solid.ok_or_else(|| r.err_hint(c, "heat needs (solid field)", Some(heat_usage.into())))?;
                ht.k_solid = k_solid.ok_or_else(|| r.err_hint(c, "heat needs the solid's (k W-per-m-K) or (material name)", Some(heat_usage.into())))?;
                def.heat = Some(ht);
            }
            _ => {
                return Err(r.err_hint(c, format!("bad flow clause '{head}'"), Some(usage.into())));
            }
        }
    }
    def.shape = shape.ok_or_else(|| r.err(form, "flow needs (shape fluid-region)"))?;
    let g = r.graph();
    def.pieces = g
        .pieces(&[def.shape])
        .into_iter()
        .filter_map(|n| match g.nodes[n as usize] {
            crate::graph::Node::Tag(t, _) => Some(g.tag_names[t as usize].clone()),
            _ => None,
        })
        .collect();
    def.pieces.sort_unstable();
    def.pieces.dedup();
    if def.heat.is_some() && !(def.k_fluid.is_some() && def.cp_fluid > 0.0) {
        return Err(r.err_hint(form, "heat needs the fluid's (conductivity ..) and (capacity ..), or a named fluid", Some(usage.into())));
    }
    let density = density.ok_or_else(|| r.err_hint(form, "flow needs (fluid ...)", Some(usage.into())))?;
    def.viscosity = viscosity.ok_or_else(|| r.err_hint(form, "flow needs (fluid ...)", Some(usage.into())))?;
    // The solver's kg/m^3, from the language's g/mm^3.
    r.guard_magnitude(&fluid_site, density, None, Magnitude { zero: false, ..materials::DENSITY })?;
    let kg_m3 = r.graph().constant(1e6);
    def.density = r.graph().mul(density, kg_m3);
    // (a free face holds the far stream's pressure itself; a closed flow,
    // no port and no free face, driven by its moving walls, is held at its
    // mass: `Lbm::hold_mass`)
    let pressure = def.ports.iter().any(|p| matches!(p.2, crate::Drive::Pressure(_)));
    let free = def.faces.iter().flatten().any(|f| matches!(f, ink_lbm::Face::Free(_)));
    let moving = def.faces.iter().flatten().any(|f| matches!(f, ink_lbm::Face::Moving(u) if u.iter().any(|v| *v != 0.0)))
        || def.wall_motion.iter().any(|(_, v, w, _)| v.iter().chain(w).any(|c| *c != 0.0));
    let forced = def.body_force.iter().any(|g| *g != 0.0);
    if !pressure && !free && !(def.ports.is_empty() && (moving || forced)) {
        return Err(r.err_hint(
            form,
            "flow needs a port held at a pressure, e.g. (outlet ...) (pressure 0 by default), a free face open to a stream, or, closed (no port), a moving wall or a body force to drive it",
            Some(usage.into()),
        ));
    }
    // (nothing says how fast a body force drives its flow, nor do pressure
    // ports: its speed scale is the writer's, unless another drive gives one)
    let drives_speed = moving || free || def.ports.iter().any(|p| !matches!(p.2, crate::Drive::Pressure(_)));
    if forced && def.speed.is_none() && !drives_speed {
        return Err(r.err_hint(
            form,
            "a flow with a body force and no moving wall, free stream or velocity or flow-rate inlet needs its speed scale, the largest speed expected: (speed v), e.g. (speed 20mm/s), which sets the time step (too low, the run is retimed as it outgrows it; too high, it takes more steps)",
            Some(BODY_FORCE_USAGE.into()),
        ));
    }
    Ok(def)
}
