## Flow

A flow asks what a fluid does in or around a part: the pressure it takes
to push a flow through, how the flow splits between outlets, the drag on
a body in a stream, and with heat, how hot the part runs. ink solves it
on the shape's field itself, with no mesh, on a GPU or on the CPU.

### Quick start

Oil pumped through a bore, with its hand calculation in its comments:

<!-- example examples/pipe.ink -->
```lisp
; Oil pumped through a bore 4 mm across at 2 mL/s. What pressure does it
; take? By hand (Hagen-Poiseuille; oil's viscosity mu 0.1 Pa s, Reynolds 6):
; between the ports, 19 mm apart (each meets the flow at its region's edge,
; x = -9.5 and 9.5),
;   pressure drop  8 mu L Q / (pi r^4) = 8 x 0.1 x 19 x 2000 / (pi x 2^4) = 605 Pa
; ink flow examples/pipe.ink: about 612 Pa, with a band of +-6% from the
; runs that measure it.
(import "std")

(def bore (max (- (len2 y z) 2) (- (abs x) 10)))   ; radius 2, x from -10 to 10
(body block (shape (subtract (box 20 8 8) bore)))

(flow feed (shape bore) (fluid oil)                 ; the fluid is where the shape is negative
  (inlet in (region (+ x 9.5)) (flow-rate 2000mm3/s))   ; mm^3/s, in at x = -10
  (outlet out (region (- 9.5 x)))                  ; out at x = 10, held at 0
  (res 0.25))                                      ; cells of 0.25 mm: 8 across the radius
```

Run from sim/ (half a minute on a GPU; several minutes on the CPU, with
`INK_GPU=llvmpipe`):

<!-- run -->
```sh
ink flow examples/pipe.ink
```

```json
{"results": {"pressure_drop_mpa": 0.00061,
             "ports": [{"name": "in", "flow_in_mm3_s": 2000.0, "reynolds": 5.6},
                       {"name": "out", "flow_in_mm3_s": -2000.0}]},
 "band": {"rows": [{"of": "results.pressure_drop_mpa", "dominant": "grid"}]}}
```

- `pressure_drop_mpa`: the pump must give 612 Pa (0.000612 MPa; by hand,
  605). Pressures are in MPa, as in studies.
- `ports`: each port's pressure, the flow it lets in (mm³/s; negative
  leaving) and its Reynolds number, here 5.6: laminar.
- `band`: the answer is measured, not proven. ink runs the flow again
  with its lattice moved among the cells, and on cells twice and four
  times as big, and reports each number's spread, `low` to `high`: here
  575 to 649 Pa, most of it from the cell size (`dominant: grid`).
  Smaller cells (`--res`) narrow it, and take many times longer. A
  claim, `(require enough-pump (pressure-drop feed < 0.001))`, holds only
  if the whole band does.
- `warnings` say what the answer could not check: here none. Where the
  band could not be measured whole, they say which part, and why.

### Forms

```lisp
(flow split (shape channels) (fluid water)              ; or air, oil, or (fluid (viscosity 0.001Pa*s) (density 1000kg/m3))
  (inlet feed (region r) (flow-rate 2000mm3/s))               ; mm^3/s (or 2mL/s, 0.03gpm); or (pressure 200Pa): MPa, as in studies; or (speed 0.5m/s): mm/s, or a profile of x y z
  (outlet out1 (region r1))                              ; held at 0 (or (pressure ...))
  (outlet out2 (region r2))
  (res 0.4))                                             ; and (faces ...), below
```

- The fluid is where `shape` is negative; everything else is wall. No
  mesh: each link of the lattice is closed where the field first reaches
  zero along it (interval bounds, then samples; interpolated bounce-back).
- It solves the flow by lattice Boltzmann on a GPU, or with none on Mesa's
  lavapipe (the same kernels on the CPU, a few times to tens of times
  slower: Scope and limits; `solver.adapter` says which, `INK_GPU`=part of
  its name picks; `ink` starts it with two threads a CPU it may use, unless
  `LP_NUM_THREADS` says). It runs to a steady state, or averages a flow
  that never settles (`solver.regime`, below). How: Method, at the end.
- A grid too coarse for its flow is refused before a step ("the grid is
  too coarse for this flow"): the lattice's relaxation time tau, which
  falls toward 1/2 as the cells coarsen or the viscosity drops, must stay
  above 1/2 + 1e-6, what fp32 holds. Laminar water through millimetre
  passages solves on the cells such models use (the example manifold:
  Reynolds 500 in its supply, 0.4 mm cells, tau 0.5018, cell Reynolds
  number about 80).
- Ports are regions of fluid outside the lattice: the flow meets a port at
  its edge (half a cell past the region's last cells), at one pressure
  across it. A port holds the fluid nodes in its region (the first lies
  half a cell in from the lattice's faces; one on the region's surface is
  not in it), so its edge lies within half a cell of the region's surface.
  Where its region's fluid holds no node beside a node whose closed links
  pass through that fluid to the wall or box face that closes them (a
  slice thinner than a cell at a passage's end), that node is the port's,
  its edge the node's far side, up to a cell and a half past the region:
  so a port touches its fluid wherever the lattice sits among the cells,
  and its section, flow and pressure are all taken at that edge. A box set
  flush on a passage's end is part of its fluid:
  - outlets default to 0, or `(pressure p)` (MPa, as in studies: write
    `200Pa`; a bare number of 1 or more is refused as a likely Pa); an inlet
    given a pressure holds it the same way, the flow through free;
  - a flow-rate inlet delivers its flow at every step (up to the change of
    its edge's density from one step to the next; as it comes up, its
    share of it), at the pressure that
    takes, measured and reported; it brings its fluid in quiet, whatever
    its Reynolds number;
  - a speed inlet, `(speed v)` (mm/s), holds v as the mean speed through
    each of its sections, along that section's own direction (its oriented
    area, out of the port): one region meeting two passages at an angle
    feeds each along its own. A port with a section that closes on itself
    (a port inside the passage) has no direction and is refused, as is one
    with a node that takes its links from the port against its section's
    direction (a port overhanging its fluid, or a passage too narrow for its
    cells). Its flow is measured, not stated: v times its sections' areas
    to 0.1% in a bore 20 cells across. A negative speed takes fluid out, as
    a negative flow rate does. Below Reynolds 2300 (the port's number,
    below) it is uniform; past it, fluid comes in as developed turbulent
    pipe flow: El Khoury et al.'s (2013) DNS mean and Reynolds stresses at
    each node's distance from the wall, u_tau fitted to v, and eddies by
    the synthetic eddy method (Jarrin et al. 2009), each section its own,
    the flux its links bring the mean's at every step. A bore 40 cells
    across fed so holds its developed friction within 7% from one diameter
    on. A section open on a side (its nodes meeting a free-slip or moving
    face of the box) is no duct's: past 2300 too it comes in uniform and
    quiet, as into a wind tunnel's test section;
  - a profiled inlet, `(speed field)` where the field reads x, y or z (a
    speed with its unit, of the model's coordinates in mm: a pipe of radius
    4 mm along x, `(speed (* 0.3m/s (- 1 (/ (+ (square y) (square z))
    16))))`), holds each node of its edge at the field's speed along its
    section's direction (positive in, negative out), read where each of the
    node's links from the port crosses the edge: the node holds the one
    velocity whose links bring what the field there would (its links close
    half way, and one velocity a node is all a link takes, so a sheared
    profile's nodes carry the shear's momentum across the edge with it).
    As stated, at any Reynolds number: no eddies, no rescaling to a flow
    (its flow is measured: a pipe 4 mm across fed a parabola takes in the
    parabola's to 0.1%). A pipe 16 cells across fed its own Hagen-Poiseuille
    parabola at Reynolds 100 carries the developed flow from its first node
    (its speed there the profile's to 0.3%), its pressure gradient from two
    cells in Hagen-Poiseuille's to 1.5% in the first diameter and to the
    lattice's own 0.7% past it; its first node's pressure stands about a
    cell of the gradient over the line, dying away over a few cells, and
    less as tau leaves 1/2 (fed the same mean speed uniform, its first
    diameter's gradient is 1.87 times the developed one: the entrance). A
    field that changes in time is refused, as is one that is not a number
    where the port meets its fluid; its sections must be open, as a speed
    inlet's;
  - each port's flow is the mass crossing its edge, measured on the
    lattice's links (the ports' flows balance to the steadiness asked);
  - sound leaves through a pressure port (an outlet, or an inlet given a
    pressure): it holds its pressure on average, and lets a wave pass
    instead of reflecting it, so a flow between ports settles. A flow-rate
    inlet keeps its exact flow and reflects.
  The pressure drop between two ports is the passage's between their edges,
  as if it went on past them: a port is not a reservoir (no entry or exit
  loss). Where the flow leaves through a port it passes the edge as it is,
  along the edge too (an outlet cut across a stream at any angle leaves a
  uniform flow uniform); where it comes in, it comes in along the port's
  normal (the port's fluid has no velocity along its edge; a velocity
  inlet's has its own). A port cut at an angle to the grid is open all
  along its staircase. A port reaching a dead end beside its passage fills
  it at its pressure. Ports' regions must not overlap, nor come within a
  cell.
- Each port has a Reynolds number, an estimate from its sections (where
  its region meets the rest of the fluid, each connected piece one) as
  round pipes: each section's area A the size of its summed oriented face
  areas, diameter D = sqrt(4 A / pi), Reynolds |flow| D / (A nu) of the
  flow through it (its share of the port's flow, as its nodes brought it
  in); the port's is its sections' largest, and a speed inlet's sections
  turn turbulent each by its own. `section` reports the largest's area
  and diameter. A square duct reads 13% high (its round-pipe diameter
  against its hydraulic diameter), a port cut at an angle to its passage
  low by sqrt(cos angle); a narrowing between the ports is not seen. A
  section that closes on itself (its oriented area under half its faces',
  as round a port inside the passage) gives none: that port's Reynolds
  number is unknown (`reynolds: null`, and why). A flow past Reynolds
  2300 is solved like any other.
- A wall is the lattice's no-slip wall, except on a body in a free stream
  past a boundary layer's transition (a wall law: Wall law, below). A no-slip wall's
  turbulent friction is right only where the lattice
  resolves the wall's layer, its first nodes within a few wall units of
  it (y+, the distance from the wall times u_tau over nu); past that the
  error grows with the first node's y+. Measured on an RTX 3090, friction
  velocity u_tau by the momentum balance against Dean's correlation and
  Lee and Moser's DNS:
  - a periodic channel 20 cells across its half height, its first node at
    (nominal) y+ 4.5 / 13.75 / 25 / 130: u_tau -5.2% at Re_tau 180, -5.0% at 550,
    +5.9% at 1000, +41% at 5200;
  - a pipe 40 cells across fed turbulent at Reynolds 5280 (Re_tau 180,
    its first node at y+ 4.5): u_tau over the whole pipe -14% against El
    Khoury et al.'s DNS, -10% where developed.
  So for a turbulent friction or pressure drop, refine until the first
  node's y+ is a few, or take the answer at this accuracy. `ink flow`
  reports it (`walls`, below), from the lattice's own stress at its first
  nodes. The same holds for laminar flow: a laminar passage's y+ is small
  wherever its cells resolve it (a plane channel N cells across at
  Reynolds Re, sqrt(6 Re) / 2N: 3.4 at Re 2000 with 16 cells), and a large
  one means the wall's layer is thinner than a cell.
- Walls off the grid lose flow where the cell Reynolds number is high:
  laminar flow through a round pipe 16 cells across, its wall 0.3 cell off
  the grid, at relaxation time 0.500277 reads -1.4% / -15% / -24% / -40%
  at pipe Reynolds 1070 / 2150 / 4300 / 8600, and -1.1% to -1.3% at 0.51
  at any of them; a plane wall along the grid -0.4% at Reynolds 4300.
- The collision carries a subgrid eddy viscosity, always (the sigma
  model, Nicoud et al. 2011): it is zero in any two-dimensional or
  two-component flow (plane and pipe flow, a cylinder's shedding wake),
  and lets the lattice run with almost no viscosity of its own (relaxation
  times down to 1/2 + 1e-6) where it does not resolve the eddies. A steady
  three-dimensional laminar flow gets some too, which adds drag falling as
  the cell size squared: a sphere at Reynolds 100 reads 1.2% more drag at
  10 cells across it than without it, 0.3% at 20; against Clift, Grace and
  Weber's drag curve, +6.4% at 10 cells across, +2.2% at 15 and +0.9% at
  20 (at Reynolds 20, +5.5% at 10).
- `ink flow FILE --setup` builds the flow's lattice (its geometry, ports
  and kernels) and steps nothing, in the seconds a run's setup takes:
  `setup_only: true`, `grid`, the lattice's cell size, time step,
  relaxation time and lattice speed (`solver.lattice`), its `warnings`
  (thin solids, moved walls), and each port's `section`, each as a run
  stopped at its first step gives it; a port that meets no fluid is
  refused as a run is. It checks one placement and returns no probes
  or band. It does not wait for another process's turn on the GPU.
- `ink flow [--name N] [--res MM] [--points ...]` reports:
  - each port's pressure (`pressure_mpa`) and flow into the fluid
    (`flow_in_mm3_s`; negative means leaving);
  - the force of the fluid on the walls between the ports (N): wall shear
    and pressure (a bore's is its friction, the pressure drop times its
    section), each sample the mean of every step's momentum exchange over
    its stride. Each refinement level accumulates every local step (level
    k takes 2^k per coarsest step), rather than reading only stride
    endpoints. Ports' flow and pressure and wall stress use the same
    step means. Requested cell field results (speed, pressure, rms-speed
    and probes) collect every step while the averaging window is open;
    outside it their running means read the stored state at each sample.
    Summary-only runs use sample-time window means too, including for the
    diagnostic maximum speed and cell Reynolds number; these do not judge
    forces or convergence. The answer's `max_speed_basis` names the mean
    used and warns when a sampling stride can alias it; `cell_reynolds_basis`
    states how that speed is used. Empty strides
    leave all means unchanged. A shorter last stride takes its own time
    weight; spreads describe the stride means;
  - `forces`: the same per name on the path that decides a wall (each
    def, body and `tag` whose min, max or select branch forms it, as ink
    names a surface point), with its spread where averaged: the drag of a
    car in a tunnel is `(def car ...)`'s alone, apart from the tunnel's
    walls (their sound's load can be many times the car's drag), and a
    named face's is its pressure's. Each wall link is credited to the
    names at its own crossing, so a piece's force is its own walls' where
    another piece's lie within a cell or two (a node between the two gives
    each its links'); a name inside another is in both; box faces are not
    counted. Open to a free stream, each has its
    `drag_n`, its force along it (`drag` of the piece). `forces_basis`
    says so;
  - per port its Reynolds number and its section (area, diameter);
  - `walls`: per connected body of fluid its walls' first-node y+ (min,
    mean, max) and `unknown_nodes`, as Fluent's and STAR-CCM+'s Wall Y+ and
    OpenFOAM's `yPlus` (per wall patch) report it, though OpenFOAM's takes
    the wall-normal velocity gradient at the first cell. `walls_basis`
    says how, in these words:

    Per connected body of fluid, named by the ports it meets, over its wall
    nodes (those with a link to the field's wall): y+ is the node's distance
    from the wall times u_tau over the kinematic viscosity, u_tau = sqrt(tau
    / density), tau = |sigma|_F / sqrt 2 of the deviator of the node's own
    viscous stress (its non-equilibrium, at the fluid's viscosity plus the
    subgrid model's). Where the flow by a wall is simple shear that is the
    wall's shear stress, whatever the wall's direction; at a stagnation
    point it is the extensional stress. It is the stress at the node, not at
    the wall: in laminar flow under the wall's by about the node's distance
    over the passage's, and in turbulent flow without the resolved eddies'
    part. The distance is the nearest crossing of the field's wall along one
    of the node's links: exact where a link is normal to a plane wall, never
    under the true distance, and over a plane wall at most sqrt 2 times it.
    A wall that no link of the node crosses is not seen: beside a feature
    smaller than a cell that its links pass, the distance is to a farther
    wall, with no bound. The mean is weighted by each node's wall area;
    unknown_nodes counts wall nodes whose links found no crossing, left out
    of min, mean and max. Over the same time as the fields (steady, the
    last check interval; else `fields_averaged_s`); box faces are not
    counted. Each body's `wall_model` says which treatment its walls got
    and why: the wall law (on a body in a free stream past a boundary
    layer's transition, Reynolds number 5e5 on its walls' length; at how
    many of its wall nodes) or the no-slip wall. Where they took the law,
    u_tau at those nodes is the law's (Musker's, from the second node along
    the wall's normal), not the node's own stress. A body in a free stream
    under the transition reports `boundary_layer_cells`, its laminar
    boundary layer's scale L / sqrt(Re) in cells: under one, its drag
    depends on where it sits among the cells (a warning says so; a sphere at
    Re 1e4 at 0.32 of a cell read Cd 0.360 to 0.468 moved half a cell). A
    refined flow puts a level finer round the walls of a solid whose layer
    is under a cell (judged on that solid's own length; the report is the
    body of fluid's), and the number is then on that level's cells (the
    sphere at 0.64 of a cell: 0.371 to 0.409).

    That is wall y+ as LES takes it (at the wall the resolved eddies'
    stress is none). Measured: the stress at the node reads y+ 2.5% under
    the wall's across a channel 20 cells wide, 4.5% in a pipe 8 cells per
    radius, 6.0% in a turbulent pipe 40 cells across (Reynolds 5300); the
    distance reads +22.5% by a wall facing (1, 1, 1), +5.4% facing (1, 2,
    0), up to sqrt 2 by a wall a little off an axis. A passage one node
    across has its node in its middle, where the flow has no strain, so
    what it reads says nothing of its walls. The max is a node's: at a
    sharp edge, where the stress is singular, it grows as the cells shrink;
  - `solver.regime`: `steady`, or `unsteady` with the time averaged over
    (`averaged_s`), the transient discarded before it, the time the
    fields' means cover (`fields_averaged_s`), and whether it settled; for
    an unsteady flow each port's `flow_spread` and `pressure_spread` and
    the force's `force_spread` (the 95% half-width of the mean, and the rms
    of the fluctuation about it). A steady flow's values are means over its
    last check interval. One that ended before it averaged anything
    (`averaged_s` 0: stopped, or out of steps) gives the means since its
    last check or its start, ports and fields alike, over
    `fields_averaged_s`: less than a check interval where it ended between
    checks;
  - max speed and the cell Reynolds number; the lattice, its adapter, its
    steps and anything the grid does not resolve (`warnings`);
  - `solver.change_history`: each check's step and the relative change
    the steady rule judged (below), steady under `steady_under` (1e-4);
    `seconds` (`setup`: the lattice's geometry and kernels; `stepping`)
    and `mlups`, its lattice updates per second (million): lavapipe (its
    `adapter` says llvmpipe) on 6
    cores of a Ryzen AI MAX+ 395 runs 6-12, its Radeon 8060S 300-740;
  - `solver.stopped`: null, or why it stopped before it was steady. Given
    a time limit (`ink mcp`'s `timeout_s`), a flow stops where its next
    check would end past it less what its answer takes (its reads and
    walks of the cells, timed once its lattice is built), at the rate
    measured since its first sample (which compiles the kernels on
    lavapipe), or sooner if its steps slow or its checks' trend makes it
    steady only past the limit (an estimate, stated: its last 5 checks'
    changes each below the one before, carried on to `steady_under`), and
    answers with the state it reached, as when its `(steps n)` run out: not steady,
    deciding nothing, the warning saying so; "at step 540: its next check,
    at step 2100, would end past the call's time limit (in about 79 s at
    50.430 s per 1000 steps; 77 s left)". As it runs it says where it is:
    the lattice it chose, its step, rate, last check and the time to the
    next, and once its checks show that trend, when it would be steady.
- `(study-field flow speed|pressure|rms-speed)` turns the result into a
  field: the means over the solve's last check interval, or a flow's time
  averages where it is not steady; `rms-speed` is the speed's fluctuation
  about its mean (0 where the flow is steady). It is the first placement's
  field, an estimate with no band: it reads and shows as it is, but a claim
  that reads it is unknown, saying so. Claims on a flow are decided on its
  metrics (below), which carry the band: its largest speed is one,
  `max-speed`.
- A flow that does not settle to a steady state (turbulence, vortex
  shedding) is averaged instead. Each check interval that is not steady
  gives eight observations (its eighths' means) of each body's momentum,
  energy and wall force and each port's flow and pressure; MSER-5 (White, Cobb and Spratt 2000) cuts the
  start's transient. The averaging window opens when the run is first
  stationary past the cut, closes if a later transient makes it not, and
  opens again; the cell means gather over the same window
  (`solver.regime` states it). The run is stationary (its time averages
  count, as a placement of the band) once its window has stayed open over
  50 observations and no judged quantity trends in it: its least-squares
  line moves it by more than its precision, at over z 4.89 of the
  slope's error (from the autocorrelation of what is left about the line,
  which a ramp does not inflate as it does its own). MSER-5's cut alone
  flickered on a cube's wandering wake (stationary at one check, not at
  the next) and took a start still settling for stationary in 12-48% of
  runs whose start decays over a third of the run to twice it (0-6%
  now). The spread comes from the window's
  integrated autocorrelation time (Geyer's initial monotone sequence),
  given only where the window spans 50 of them, at Student's t, 95%. It
  runs until the answers the steady rule judges (wall forces, port flows
  and pressures; the fluid's momentum and energy need only be stationary)
  are known to 1% of that rule's scale, by its half-width: a quantity narrow within the window is not
  thereby known (a slow wander is narrow in a short window). A cylinder
  shedding at Reynolds 100 (2D, 10 cells across) settles in 505,000
  steps, 20 s on an RTX 3090: Cd 1.543 in its channel (8 diameters
  across, free-slip sides), Cl -0.002 +- 0.002 (rms 0.218). If its
  `(steps n)` run out first, the answer stands with its spreads and a
  warning (still changing, or not yet known to 1%), but decides nothing:
  `study-field` refuses it, as it does a failure.
- A flow that settles steady though a port's Reynolds number is past 2300
  stands with a warning and decides nothing, its heat not solved: ports
  bring fluid in quiet, so it can hold a laminar flow where the real one,
  disturbed, is likely turbulent (an air bore at Reynolds 5300 settles
  steady). A flow-rate inlet brings no turbulence in; a speed inlet does.
- A flow whose heat did not solve to its tolerance or settle, or that has
  heat but is unsteady (heat carried by a time-averaged flow needs the
  eddies' own transport) or was still changing when it was stopped or its
  steps ran out (`failure` says which), failed: `ink flow` reports
  `solver.failure`, and `study-field` refuses it. Steady is judged per
  connected body of fluid, the same for every body: between checks two of
  the box's acoustic periods apart, its mean momentum, kinetic energy and
  force on its walls change by under 1e-4 of the largest it has had, and
  what each of its ports answers too (a pressure port's flow, of itself or
  a thousandth of the body's largest; a flow-rate inlet's pressure, of the
  spread of the body's port pressures or its dynamic pressure). A body
  nothing drives a flow through (no moving wall, body force, velocity or
  flow-rate inlet, or ports at two pressures: a dead-end pocket) has no
  steady flow, and is judged against the flow's speed scale and its largest
  port flow instead: its own motion is the lattice's noise. A body at rest,
  or coasting, is steady at the first check.
- Results are numerical estimates (`accuracy: null`), second order in the cell size.
  Measured (RTX 3090): creeping flow through a round bore, for a given
  pressure gradient, -2.6% at 4 cells per radius, -0.4% at 8; an oil bore
  fed 2000 mm³/s reads its pressure +5.0% over Hagen-Poiseuille's over
  the 14 mm between its port regions at 4 cells per radius (0.5 mm cells;
  Radeon 8060S), +1.1% at 8 (a port's edge lies within half a cell of its
  region, so moved among the cells it reads a few % either way; the
  band's placements hold that). A wall's error grows
  as tau nears 1/2 (low viscosity, coarse cells; a bounce-back wall is
  exactly half way at tau 7/8): a periodic water pipe at Reynolds 150-300
  (tau 0.504-0.502) carries 7% less than Hagen-Poiseuille at 4 cells per
  radius, 1.3% at 8; a sphere at Reynolds 20-100 drags 5% more than the
  standard curve at 10 cells per diameter, 0.6% at 20. Answers so move
  slightly with the time step (a slow bore beside a fast one, which sets
  the lattice's: 0.02% in speed, 7% in its 1.2 Pa). Mass is conserved on
  the lattice's links.
- `ink flow` runs the flow at `--placements n` (4) places of its lattice
  among the cells (moved by fractions of a cell along each axis but a
  periodic one, given faces with it) and each again at twice and four
  times the cell size, about 4.3 runs' time, and answers `band`: per
  number, measured (an estimate, not a bound), the mean of the placements
  that gave it, `low` and `high` the mean -+ a 95% prediction interval for
  another placement (which holds each run's convergence and time-averaging
  error and, in an unsteady flow, the rounding of the one GPU all its runs
  took, not measured apart: another GPU rounds otherwise, and can answer
  outside the band) plus the grid's error, and which `dominant`s. The
  grid's error is Roache's index over the three cell sizes' means, as a
  study claim's, and none (`low` and `high` null) where they move apart or
  swing wider, but for two things. Where the three converge faster than
  the lattice's second order, four times the cell is past the range an
  order is read from, and the grid's part is 1.25 |x - x2|, the index at
  that order. And no trend is read from a first difference the two finest
  means do not resolve: a mean of n placements is known to its 95%
  confidence half-width, t(n-1) times their standard deviation over
  sqrt(n) (its size's placement half-width over sqrt(n + 1), n the
  placements that gave it), two means resolve those in quadrature, and
  where they differ by no more than that (f) the grid's part is 1.25 f,
  whichever way the first difference fell. Unless the third mean lies
  further off the finest than f and than it and the finest resolve: a
  trend over the three is then resolved and its first step is not, so
  the three are read as where the first step crosses f, with it taken as
  f the way it fell: the second mean on the third's side of the finest,
  the second step is what is left, and they give none where the third is
  no more than 2f off (the second step no larger than the first: they may
  move apart), Roache's index of the two steps under 3f off, and 1.25 f
  from 3f on; the second on the other side, they oscillate, and the
  grid's part is three times the larger step, 3 (d + f) for the third d
  off (Why the means' own confidence, below). A size's mean is of two
  placements or more: one says nothing of what it is known to. Where
  fewer than two runs at four times the cell size answer (it closes a
  passage, or loses a port), each placement runs at 1.41 times it instead (a quarter
  of a run each, about 5.3 runs' time in all) and the index is read from
  h, 1.41h and 2h (at least 1.25 |x - x1.41|, the index at order 2 at
  that ratio); `grid` gives the `cells_mm` and `means` it read. The sizes
  are the flow's `res` (the answer's `res`) so many times over. Where a
  refined flow takes a level of its own finer than its `res` (Levels), the
  answer's lattice is that level's (`solver.lattice.dx_mm`, half its
  `res`), every run of the band puts the level round what the answer's
  run put its own round, or takes none as that run took none, and
  `cells_mm` gives each size's finest cells: a run whose lattice cannot
  hold the level there is refused before a step (`incomplete` says
  which). From two
  cell sizes there is no grid part, nor `low` and `high`: two show no
  order, nor whether the means converge (`incomplete` says so). Measured
  (RTX 3080): examples/pipe.ink at 2 cells per radius, where 4 mm cells
  close the bore, read its pressure drop 752.8 Pa +-147% from h, 1.41h
  and 2h (605.1 on cells of 0.0625 mm: inside; its placements on 1.41h
  scatter by more than the two finest means differ, 1264 +- 1636 Pa, so
  no order is read from them, where the index read as they stood gave
  +-109%), where two sizes' 3 |x -
  x2| gave +-2625%; the 1.41 ratio stands in for four times only, as it is
  no closer where four times runs (the steps between near cell sizes are
  irregular: at 8 cells per radius the pressure drop read 611.8, 628.5
  and 639.2, moving apart). A
  run counts where it is steady or stationary (its time averages), not
  where it failed, was still changing, or settled steady past a port's
  transition. Under the call's time limit the first placement has all of
  it; each later run starts only while one like the slowest that answered
  so far on its level fits (a sixteenth of the level before's where none
  has), and
  takes its share of what is left by that cost among the runs still to
  run, or room for one like it if more: a run stopped there does not
  count, and the runs after it keep theirs. `incomplete` names each run that did not count
  or start, but a number's `low` and `high` stand wherever two placements
  gave it at each of three cell sizes: they are null only for a number
  fewer than two placements gave, or no third cell size or fewer than two
  runs at twice the cell size, or whose means move apart or swing wider, or
  may (the two finest alike, and the third further off the finest than
  both what they and what it and the finest resolve but by no more than
  twice the former, on the second's side; `grid.how` says which). A claim on such a number is
  unknown, read by the same rule (the package's grid error), not given
  three times its means' larger difference as the kernel gives a study's
  grids.
  Before a cell size's first run, each of its runs is set up (its geometry
  and relaxation time, no GPU): a cell size at which a placement would be
  refused (a port touching no fluid, a relaxation time too low), or at
  which the fluid joins the ports otherwise than at the answer's cells (a
  passage narrower than the cells closed), changes the problem, so none of
  its runs is taken, and `incomplete` says why: at twice the cell size the
  grid's part is then not measured, at four times it is from 1.41 times
  (said too), and at the answer's own size, the placements' part. The rest
  of the answer and `study-field` are the first placement's. The cells'
  own numbers (`cell_reynolds`, `walls`) have none.
- Why the means' own confidence, measured (RTX 3080, 2026-11-29: 500 rows
  with a grid part from h, 2h and 4h, of 35 bands; bores at 4 to 16
  cells per radius, benchmarks 27 and 39, the example manifold, a tee, a
  cylinder, cubes, blocks over bars, spheres and plates, a wheel, on one
  to three cell sizes each). `ink flow` read the three means against the
  answer's placements' half-width, as what two means may differ by and be
  alike, and a claim against the solves' tolerance. They stated different
  bands on 80 rows, `ink flow`'s over twice the claim's on 31 (the block
  over a still bar: +-27% and +-11%) and a band where the claim had none
  on 53. Against the half-width the grid's part stepped as the first
  difference crossed it, from Roache's index to three times the second
  difference (the block over a riding bar, below: +-9.7%, and +-41% with
  its placements' drags 0.03% more), and two coarser means alike with the
  finest leaving them were given three times its step. Against the
  tolerance, means no placements tell apart are read by the order they
  fall in: a tee's inlet, fed 2000 mm^3/s, read 2000.000084, 2000.000136
  and 2000.000158, "moving apart", and a claim on it was unknown; so 60
  of the 500 rows had no grid part, and a cube's largest speed at
  Reynolds 100 (211.7, 214.0 and 219.3 mm/s on 4, 2 and 1 mm, then 220.3
  on 0.5). The tolerance for both, and no floor, also left an outlet's
  flow outside its band (2000.0013 +- 0.0010 for the 2000 fed).
  The half-width is where another placement on the answer's cells may
  lie, 3.6 of their standard deviations out for four, where their mean
  is known to 1.6; and the placements at twice the cell size scatter 2.9
  times as far (the median; 1.2 to 6.7 over four fifths of the rows), so
  what the two finest means resolve is 0.7 to 3 times that half-width
  (median 1.4).
  Read against that, 7 rows have no grid part (their means resolved, and
  moving apart or swinging wider), and of 198 references (Hagen-
  Poiseuille, 2V, the flow fed, no side force, icoFoam's range, the same
  flow's mean on cells half the size and the limits Richardson puts past
  it at first and second order) the bands hold 195, the nearest at 0.89
  of its half-width, with 3 on rows that have none: as against the
  half-width (195, 3), where a claim's held 183 with 15 on rows it gave
  none. 115 of them are on rows read alike, 53 with the third mean
  further off than the two resolve. The band is not narrower for it:
  against `ink flow`'s before, under on 185 rows and over on 182 (0.08
  to 3.7 times).
  Made-up flows (true means L + c h^p, p 1 to 2, and the same with the
  third far off; each size's placements scattered by one of four laws,
  0.5 to 8 times as far per doubling of the cell; 2, 4 or 8 placements;
  a first difference of 0 to 15 half-widths: 2,880 cases of 100,000) put
  the truth outside the band in at most 7.0% of any case (12.6% against
  the half-width, 12.6% a claim's, 13.9% the tolerance alone) and over 5%
  in 23 cases (70, 75, 105); and where the cells no longer move the answer,
  give no band to 0.1 to 7 in 100 (0 to 2 against the half-width; 5 to
  48 at the tolerance). Taken with no floor (1.25 times the difference
  as it fell, four placements), the truth lay outside in up to 15.7%.
  The third mean read where it lies further off the finest than the two
  finest and it resolve (2026-11-30): 312, 304 and 300
  with each size's placements' half-width 5 move apart and have no band;
  with 2h's 20 they were alike, +-11.5, so a poorly known second mean
  earned a band its placements known better would refuse. Made up so,
  each size's four placements scattered normally or by Student's t with
  3 degrees of freedom, h's half-width 5, 2h's 15, 20, 25 or 30 and 4h's
  5, 10, 15, 20, 25 or 30 (48 cases of 20,000), `< 330` held where they
  truly move apart on 13.53 to 31.14 of 100 read alike, on 1.47 to
  19.55 now (2.62 to 19.55 normal, the most at 2h's 20 and 4h's 30; 1.47
  to 13.46 heavy-tailed): where 4h's placements scatter as far as 2h's, 4h's mean
  is no closer known than it lies off, and the three are read alike.
  Over the same 2,880 cases, read with
  the second on either side of the finest taken as on the third's, the
  truth lies outside in at most 7.7% (24 over 5%), and no band is given
  to 0.2 to 9.3 in 100 where the cells no longer move the answer (0.1 to
  6.9 read alike): no band is narrower than the alike reading's, and those
  it no longer gives held the truth more often than not. Of 209 rows from
  three sizes of the flows run again (pipe, tee, manifold, cube, block
  over a riding bar, sphere and plates, benchmarks 27 and 39), one number
  changed: the U-bend's largest speed (321.3, 332.1 and 346.9 mm/s, read
  as converging at order 0.45 with its first step unresolved) has no band
  for +-7.6% read alike (+-13.1% before). At orders under 1 (0.3, 0.5
  and 0.75, 960 cases) every rule misses: the truth outside in over 5% of
  641 cases (643 read alike, 662 against the half-width, 692 a
  claim's). The second on the other side read as oscillating (for example, 10, 9.000001 and 12.5, f 1, were +-2.5 and 10,
  8.999999 and 12.5 +-10.5), 210 made-up cases (true means 300 + c h^p,
  p 1, 1.5 or 2, a first difference c of 0 to 15 of h's half-widths, the
  scatter 0.5 to 8 times as far per doubling, four placements, normal or
  heavy-tailed; 20,000 each) put the truth outside in at most 2.77 in
  100 as before, no case outside more often, and give no band no more
  often (0.5 to 2.5 in 100 where the cells no longer move
  the answer, 0.7 to 2.7 before). Of the manifold's 31 rows none is so
  read; of the pipe's 18, two: the force on its bore along it (0.007445,
  0.007383 and 0.008265 N), +-3.3% read as on the third's side, +-39%
  (2026-11-30, RTX 3080).
  The piecewise `d1 <= f` split is now replaced by a single continuous
  uncertainty-aware rule (command.rs `three`, closing `flow-band-third-mean`):
  an inverse-variance weighted flatness test `Q = sum ((x_i - mu) / k_i)^2`
  smoothly blends flat flows (keeping noisy 4h scatter from widening flat rows)
  with uncertainty-discounted curvature Roache GCI (damped on clear monotone
  coarse blowups), a capped turning/oscillating envelope continuous across
  `d1 = 0` and `d2 = 0`, and a `1.25 |x - x2|` floor covering mixed
  `h + s h^3` errors. In Monte Carlo (10,000 trials/case): turning means
  `L + 3b h - b h^2` miss rate drops from 38/24/9% (initially 72%) to
  2.8/2.0/0.7%; sub-first-order `q = 0.3..0.75` worst miss drops from 70.5% to
  11.6%; diverging `(312, 304, 300)` false-hold `< 330` drops from 20.6% to
  1.1%; converging `p = 1..2` worst miss drops from 3.4% to 0.7%; and the
  pipe's axial bore force narrows from +-39.3% to +-18.5%. For a +-10% band on
  steady laminar claims, use at least 8 cells per radius on internal passages
  (`examples/pipe.ink` pressure drop +-6.24%) and 10 cells across on external
  bodies (cylinder at Re 40 drag +-5.8%).
- Metrics, each the mean of the placements that gave it with their part of
  the band: `(drag flow < v)`, the force on the walls along the free stream
  (N, `drag_n`), of a flow open to one; `(pressure-drop flow < v)`, its
  largest port pressure less its smallest (MPa, `pressure_drop_mpa`), of
  one with two ports or more; `(max-speed flow < v)`, the largest mean
  speed anywhere in its fluid (mm/s, `max_speed_mm_s`), of a steady flow
  (examples/pipe.ink: 318.9 +- 11.2 mm/s at 0.25 mm cells, its placements'
  part 3.4 and its grid's 7.9, for Hagen-Poiseuille's 318.3 on the axis;
  RTX 3080). An unsteady flow's largest speed has no band, so no value:
  the band's runs read it from means sampled at their checks, which alias
  its oscillations; nor has a steady flow's where another placement or
  cell size is not steady (its row says which, `lacking`: a number some
  runs that answered do not give has no mean, the others not a sample),
  and one stopped still changing says that. A claim's flow runs its placements at its own
  cell size only; the claim reads the metric again at twice and four times
  it (its grids, as any metric claim's: IR.md Claims), widens the band by
  that grid error, and holds only across it. The grid error is read by
  the rule `ink flow`'s band takes (above), each grid's placements saying
  what its mean is known to, not by the kernel's for elements, so a claim
  is decided on the band `ink flow` states: examples/pipe.ink's pressure
  drop, 574.7 to 649.0 Pa by both (+-6.07%; a claim read 186.0 to 1037.7,
  +-69.6%, by the elements' rule past their order, and `< 700Pa` was
  unknown; RTX 3080). Where
  four times the cell size gives nothing a claim's grids go finer instead
  (half the cell size), where `ink flow` takes 1.41 times. A metric has no
  value (its
  claim `unknown`, saying why) where fewer than two placements gave it, or
  where the first placement failed or decides nothing (still changing,
  steady past a port's transition, or its averages not known to 1%); a
  first placement that is stationary though not known to 1% decides
  where every placement counted, and `study-field` then reads it.
- A metric of one part names it after the bound, `(of NAME)`. `(drag
  flow < v (of PIECE))` is one piece of its wall's drag: a name in its
  shape (a def, body or tag, as `forces` names them; the Ahmed body apart
  from its tunnel's walls), its force along the free stream (N, its
  `forces` row's `drag_n`); `(drag flow < v)` stays every wall's, a
  tunnel's too, but for walls riding the free stream, whose force is their
  piece's alone (`moving-wall`, above). A piece whose force is not settled
  (`"settled": false`) has none, saying why; the whole flow's drag has no
  part of it (a block over a riding bar cut by a level's end read 17.6 nN,
  whole and block alike to the bit, the bar's -3.4 nN apart). `(flow-in flow > v (of PORT))` is the volume flow
  from one port into the fluid (mm³/s, its `flow_in_mm3_s`): positive in,
  negative where it leaves, so an outlet's is negative; `(flow-out flow >
  v (of PORT))` is the same negated, an outlet's flow positive. Each port
  has its own, so neither is asked without `(of PORT)`. A name the flow
  lacks, or a port's flow asked of no port, is refused as the model loads,
  naming those it has. A tee of oil fed 2000 mm³/s at 0.25 mm cells sends
  1496 mm³/s straight on and 504 into its narrower branch, each +-270
  with its grid error (ink-ext/tests/flow.rs; RTX 3080). A flow-rate
  inlet's own flow is its drive: its grids agree to 1e-4 mm³/s, which
  reads as no trend, so a claim on it is unknown.
- `examples/manifold.ink` splits 2000 mm³/s of water across three branches
  of different bores: 280, 586 and 1134 mm³/s at its 0.4 mm cells, its
  supply at 18.3 Pa (16.7 at 0.3 mm, 16.1 at 0.2; Radeon 8060S).

### Faces and moving walls

- The lattice's box is the fluid's bounds (its far sides moved out to
  whole cells). Its faces are no-slip walls unless `(faces ...)` says
  otherwise: `(faces (y slip) (+z slip) (-z (moving 60m/s 0 0)))`, a side
  `x`, `y` or `z` (both) or `-x`, `+x`, `-y`, `+y`, `-z`, `+z`, each
  `wall`, `slip` (free slip, a symmetry plane), `(periodic P)` (joined to
  the opposite side, which must be too, the pattern repeating every P mm:
  the lattice spans P from where the fluid begins along the axis, in whole
  cells, the field read as it is to its end, so a wall at the end of the
  period is kept and a 2D body's force is per P; the period must be given,
  a wall there and none at all being the same fluid. A res that does not
  divide every period is refused, naming the nearest that do; the flow's
  own `(res r)`, and the default, is taken as the nearest cell that makes
  every period four cells or a multiple of four, so the band's and a
  claim's cells of twice and four times it divide it too, said in a
  warning where it differs), `(moving vx vy vz)` (a wall moving
  in its own plane, mm/s, as a rolling road; one moving across itself is
  refused; its links bounce back with Ladd's term, the populations'
  step-to-step part in the wall's own frame, and its nodes' stress is the
  mean of two steps', as a port's edge's: bounced back in the lattice's
  frame alone, a floor moving with a uniform stream grew a disturbance at
  one node from 10 mm/s to thousands near tau 1/2; steady flows are as before) or `(free vx vy vz)`: open to a free stream at that velocity far
  away (every free face the same stream), a far field that lets sound and
  the wake out. A free face's links bring the equilibrium at the state
  the free stream and the node's outgoing waves make there: the node's
  velocity (where the stream comes in, the stream's own along the face)
  and the pressure p + rho c_s (u_n - u_inf,n), so a wave leaving passes
  and none comes back (a characteristic condition, as Izquierdo and
  Fueyo 2008; the pressure ports let sound out so too). A uniform stream
  through a box of free faces stays uniform (to 1e-5 of itself in fp32),
  and a pulse of sound leaves it where a walled box keeps it ringing.
  Open air around a car: `(faces (x (free 5m/s 0 0)) (y (free 5m/s 0 0))
  (+z (free 5m/s 0 0)) (-z (moving 5m/s 0 0)))`, no ports. A face given
  reaches the fluid: the lattice's face lies where the fluid begins on
  that side (found to a thousandth of a cell by interval bounds, or where
  they stall short of it, a rotated or blended shape, by planes sampled at
  most 256 times along each other axis), and every field the flow reads
  (its shape, ports, heat, moving walls' regions) is read, past half a
  cell inside where the fluid begins, as it is there, so a box-shaped
  tunnel's own walls on that side are the face. A body touching the face
  is so carried down to it from half a cell up, under what the cells
  resolve; a body off it (an Ahmed body on its stilts) keeps its
  clearance. (Read from the bounds' whole accuracy, a 256th of the model,
  a derby car's wheels stood on blocks 5.4 mm deep, and rolling, their
  force swung by their whole drag; with the lattice's face at the bounds,
  a body's clearance grew by their slack where they had any: 5.6 mm round
  an Ahmed tunnel's sides, 0.6 and 1.5 mm round a derby lane's.) With
  both sides of an axis given, the low face lies where the fluid begins
  and the box is whole cells from it (the coarsest, refined): the high
  face lies up to a cell past where the fluid ends, the fluid read on to
  it, and where it is a moving wall or a slip plane (a channel's, a lid's)
  the answer says by how much; give the fluid a length a whole number of
  cells to put both on it. Where the faces lie sets where a body sits
  among the cells, so a body's drag moves within its placement band
  when they move: an Ahmed body on 10 mm cells
  read 0.360 with its lattice 5.6 mm further out (the bounds' slack) and
  0.399 with it on the fluid, 0.361 moved back among the cells. Where a wall of the field touches a moving or resting
  wall face, the nodes one across between them in the contact's wedge
  (beside the contact, and on while the wall rises from it) are closed
  unless the wall moves rigidly with the face (a rail riding a moving
  floor, a body at rest on a face at rest; to a billionth of the speed, as
  `rides` judges): a still wheel on a rolling road slides, and a rolling
  wheel's tread, meeting the floor at its speed, parts from it along the
  wedge. Open, those nodes carry what the lattice cannot: under a still
  wheel they pushed a mirror-symmetric derby car sideways by as much as its
  drag; ahead of a rolling wheel the floor and the descending tread
  dragged air into them, which jetted back along the floor at half the
  lattice's sound and diverged at some placements. The contact is then a
  step a cell deep, warned of with its area, its walls moving with the wall
  along its faces only: the technique car-aero CFD uses at a rotating
  wheel's contact (Diasinos, Barber and Doig 2015; Malizia and Blocken
  2020), but not its size: the steps studied are 0.003-0.009 of the
  wheel's diameter and 2.5-15 mm on a 700 mm wheel (under 10 mm
  recommended), and changed a wheel's lift by up to half; a cell is 0.03
  of a 32 mm derby wheel at 1 mm, more on coarser cells. A touching
  wheel's force, rolling or still, carries that step's error at coarse
  cells: a derby wheel 32 mm across at 3.8 m/s (Re ~8e3) read, on contact
  cells of 1, 0.5 and 0.25 mm (0.031, 0.016 and 0.0078 of diameter), 2.33,
  2.53 and 2.49 mN still and 3.32, 2.94 and 2.78 mN rolling (rolling over
  still +42%, +16%, then +12%; converging monotonically at Re ~8e3 rather
  than crossing below still as at Fackrell and Harvey's Re 5e5). Left open
  besides: a clearance that
  touches nothing and a flat one joined to a contact (the gap level
  refines them). A wind tunnel: its sides and ceiling `slip` (an open jet's
  free boundaries, or free air), its floor a wall (a ground board) or
  moving with the air; box faces carry no force, so `forces` (below) and
  the force on the walls are the body's own.
- `(moving-wall (region field) [(velocity vx vy vz)] [(spin wx wy wz)]
  [(about x y z)])`: the field's walls inside the region (its field
  negative there) move in their own surface at velocity + spin x (x -
  about) (mm/s, rad/s, mm), the shape staying where it is: a wheel spinning
  on its axle, a belt, a track moving under a car in the car's frame. Each
  wall link brings the moving wall's momentum along its own link (Bouzidi's
  interpolated bounce-back with Lallemand and Luo's 2003 term, 6 w_j rho
  c_j . u_w): u_w is taken where the closure puts the wall on the link
  (half way where it moves it), which for a rigid motion is exact, as only
  c_j . u_w enters and c_j . (w x s c_j) is 0 anywhere along the link; the
  step-to-step part bounces back in the wall's frame and the node's stress
  is the mean of two steps', as a moving box face's (below). Each link
  takes the motion of the first region that holds its own crossing, where
  the link meets the wall (a link the closure moves half way is judged
  where it meets the wall: on 8 mm cells a guide rail's links closed half a
  link out lay over its top, outside its region, and closed as a still
  wall), so a node between two walls moving otherwise (a rail and a
  wheel; a duct's floor and side sliding at 100 and 300 mm/s) moves each
  link with its own wall: one motion a node, the duct's corner node read
  162 mm/s against 200 by the Fourier series; a link a motion, 199.8. The wall's speed
  is a speed scale. A closed flow (no port, no free face) with moving walls
  is held at its mass at each check, every population scaled alike (a
  moving wall's closure defect stays in the fluid: put back node by node it
  drove a flow of its own); one with no moving wall has nothing to drive
  it, and is refused. Measured: plane Couette flow to 0.15%; the
  lid-driven cavity, closed, on 128 cells a side, its centreline within
  0.0049 (Re 100) and 0.0078 (Re 1000) of the lid's speed of Ghia's;
  Taylor-Couette flow (a cylinder 6 cells in radius spinning in one 12)
  within 1.0% at tau 0.75 and 2.8% at 0.5025, radial flow under 0.5% of the
  wall's speed; rigid rotation 0.05%; the mass within 2e-6; a derby car's
  rolling wheels at 1 mm cells over 20 s of flow. Refused: a moving wall
  with one fluid node across (along an axis) to a wall moving otherwise or
  still, naming the
  `res` that gives two cells (a disc spinning in such a gap diverged near
  tau 1/2). A body touching a moving box face
  (a wheel on a rolling road) is answered with a warning: its force follows
  the cells there (a still wheel moved half a cell read 3.6 to 6.2 mN); a small contact patch, the wheel flattened into
  the floor as car-aero CFD does, narrows it. Only walls of the field: a box face moves by
  `(faces (side (moving ...)))`. A wall that takes the wall law takes it
  in its own frame (Wall law, below). A
  wall riding the free stream
  (unspun, at a free face's velocity: a track's guide rail under a car in
  the car's frame, run through the box) is taken as a moving floor is,
  link by link (a node by the rail and the car is the car's on its links
  to the car): it is not refined round (the levels wrap the rest of the
  field; a point takes the first motion whose region holds it, so a
  still or spinning body given first is refined round inside a riding
  region), a gap level's edge may cut it, its length is not the boundary
  layer's for the wall law, it takes no wall law (as a moving face, where
  a turbulent car's law took the rail as a still wall), and its force is
  not the walls' (`force_on_solid_n`, and what the steady and settled
  rules judge), as box faces' are not: `forces` gives it by its names
  (where its walls cross a level's edge, not settled, with why: each level
  ends its staircase of them there, and the force reads the step; a rail 3
  mm tall under a block on 1, 2 and 4 mm levels read +0.44 mN against
  -0.08 on 1 mm cells throughout). A
  derby car over a guide rail the box's length had 1 mm and 2 mm cells
  along all 1.37 m of it (6.7 M cells against 1.0 M) and the turbulent
  law for the whole car (Reynolds 5.1e5 on the rail's length, 6.3e4 on
  the car's); with the rail's force in the walls' it never settled in
  250 car lengths of flow, its own force known to 0.4%.

### Body force

- `(body-force ax ay az)`: a uniform force per unit mass of the fluid, an
  acceleration with its unit (`m/s2`, `mm/s2`, `ft/s2`, `in/s2`; only 0
  may be bare): gravity, `(body-force 0 0 -9.81m/s2)`, or a pressure
  gradient G driving a periodic flow, as G / density (1 Pa/m on water is
  `1e-3m/s2`). It acts on every fluid node (F = rho g, Guo's forcing; its
  stress is none, so fluid at rest under it holds its pressure
  gradient). A body force drives a flow through its body, so a closed
  flow (no port, no free face) driven by one alone is solved, as one
  driven by moving walls is. Nothing says how fast it drives it, nor do
  pressure ports: a flow with a body force and no moving wall, free
  stream, or velocity or flow-rate inlet takes `(speed v)`, the largest
  speed expected, with its unit (`(speed 20mm/s)`), which sets its time
  step (too low, the run is retimed as it outgrows it; too high, it takes
  more steps), and is refused without. With ports it is not measured: a
  port holds one pressure across its region, whatever gradient the force
  puts along it. Measured (RTX 3080, water, 0.5 mm cells, Reynolds 80):
  periodic plates 8 mm apart, driven along them, read Poiseuille's flux
  -0.060%; a periodic round pipe of radius 4 mm (8 cells), -0.57%. On
  refined levels it is refused. Heat does not move the fluid (no
  buoyancy).

### Levels

`(levels n)` in a flow solves it on n levels of cells (open to a free
stream, the finest a band round the walls, below): `(res h)` is the
finest, round the field's walls, each level out twice as large, the
coarsest over the box (by default the coarsest's cells are the uniform
grid's, `res` 2^(n-1) times smaller).

```lisp
(flow car (shape (max (slab-x -500 2000) (slab-y -600 600) (slab-z 0 800) (neg body))) (fluid air)
  (res 2) (levels 4)
  (faces (x (free 5m/s 0 0)) (y (free 5m/s 0 0)) (+z (free 5m/s 0 0)) (-z (moving 5m/s 0 0))))
```

- Where: the finest level is the hull of where the field is solid (its
  interval bounds on blocks of finest cells) with a quarter of its largest
  side round it and two of its lengths downstream along the free stream;
  each level out, the next one's with twice the margin round it (at least
  8 of its own cells) and twice the wake, in whole cells of the level
  outside it. Each level is a box. Where the flow meets a free stream
  (a free face) the finest is a band round the field's walls instead
  (`(band off)` keeps the box; `(band on)` asks for it elsewhere), 8 of
  its cells round them and a body length downstream (at least 8 cells),
  and each level out is sized as the one inside it would have been (the
  rest of the wake on the level out). With 8 cells downstream the near
  wake lay on cells twice as coarse and a sphere read 2-4% over the box
  (Reynolds 1e3, 24 across, 0.489 / 0.511 at two placements against 0.481
  / 0.495; 1e4, 32 across, 0.376 against 0.360); with a body length 0.476
  / 0.499 and 0.365, at 5-14% more time a run (an Ahmed body's 30%).
  Measured against the box: a derby car at 1 mm, settled, Cd 1.364 and
  1.386 at two placements half a cell apart against 1.382 and 1.371 (mean
  1.375 against 1.376), in 5 minutes against 14 on a GB300; at equal
  steps, a sphere at Reynolds 1e4 (32 cells across) +3.9% and -1.9% (the
  box's own placement spread 17%), the Ahmed body at 25 degrees on 10 mm
  cells -0.3% and +6.2% (spread 10%), 2.2 to 4.6 times as fast a step.
- Time: each level's time step is its cells' size over the same lattice
  speed (acoustic scaling), so a level takes two steps of the finer one's
  for each of its own; tau - 1/2 halves at each level out.
- Where levels meet, only density, velocity and strain cross: the compact
  interpolation of Geier, Greiner and Korvink (2009; in 3D Kutscher, Geier
  and Krafczyk 2019), as VirtualFluids runs the cumulant with it: from the
  8 cells round a destination, a velocity quadratic in each direction (its
  quadratic terms from the cells' strains) and a trilinear density give
  the destination's density, velocity and gradient, and its stress is
  that gradient's at its own relaxation time. Ghost cells, two layers on
  the finer side and one on the coarser, are written where the levels are
  at one time; there is no interpolation in time. That moves density, not
  mass: on its own a closed box on three levels lost 7.4e-4 of its mass
  in 3000 finest steps, and its pressure level with it. So in a closed
  flow (no free face) each step the mass the links carry across a level's
  edge is counted on both sides (the finer's two steps, the coarser's
  one), and what they do not balance is put back at rest, the same in
  every cell of the coarsest level (a uniform change of density drives no
  flow): the box's mass then holds to 1e-7 over 3000 steps on three and
  four levels (one level: 6e-7). Put back along the edge instead, it
  turned a stream by 1-2% of its speed. An open flow's free faces bring
  and take mass and hold its pressure level; across its levels' edges mass
  moves as the interpolation moves it.
- Measured (Radeon 8060S): a ball at Reynolds 100, 12 cells across, on
  three levels drags as on a uniform grid of its finest cells, Cd 1.1796
  against 1.1802, with a fifth of the cells and time.
- Thin gaps and contacts: where the finest level has a gap under 3 cells
  across (over the lattice's 13 lines, the run of fluid between two walls
  that face each other, their normals 120 degrees or more apart, so a
  concave corner is none; a moving box face counts as a wall, so a body
  touching a moving floor has one), a level finer still covers it, grown by 8 of the outer level's
  cells and on until its edge cuts no wall (it lies in open fluid or at
  the finest level's own edge), as snappyHexMesh refines a mesh's gaps
  (gapLevel). A level's walls are those in the cells it owns; their forces
  are summed over the levels. Measured: two plates 1.5 mm apart drag 0.9917
  of their drag on the finer cells throughout (edge crossing their walls:
  1.0001); a wheel on a moving floor, whose drag at 1 mm followed the cells
  (3.0-5.4 mN), within +-4% with the finer level at its contact (4.32-4.97
  against 4.05-4.19 on 0.5 mm cells throughout); a derby car's plank 0.415
  with it against 0.42 on 1 mm cells (its level's edge across the plank's
  base, before the rule, read 0.924).
- Thin boundary layers: that finer level also goes round every wall of a
  solid in a free stream whose laminar boundary layer is under a finest
  cell thick (its scale L / sqrt(Re) under one; L the solid's own length
  along the stream, where its wall nodes' links meet the wall, the nodes
  taken by connection, so a second body downstream does not change a
  first's, nor does a wall riding the stream that runs past it; not a body
  under the wall law, nor walls riding the stream), as snappyHexMesh
  refines surfaces and Geier,
  Pasquali and Schönherr (2017) put their sphere's finest level on its
  surface: 8 of the outer level's cells round the walls, not their wake.
  Under a cell the wall's hold on the flow, and so the drag, follows where
  the wall sits among the cells. One cell is where
  that stopped mattering: a sphere at 0.76 of a cell spread +-1.9%, at 1.5
  cells +-0.4% (below). Measured (ladder, the box moved 0 to 1/2 of a cell
  along each axis in 3 to 5 steps, 3 levels, the mean and the half-spread
  over the moves): a sphere at Reynolds 1e4, 32 across, 0.360 / 0.426 /
  0.468 (0.418 +-12.9%) without it, 0.382 / 0.388 / 0.409 / 0.387 / 0.371
  (0.387 +-5.0%) with it; refined to 64 across everywhere, 0.365 / 0.386 /
  0.399 (0.383 +-4.4%): the means agree within the placement spread
  (published 0.393-0.411), at 1.9 times a run's time against 5 times (RTX
  3090). At Reynolds 1e3, 24 across, 0.485 +-1.9% against 0.467 +-1.3% (the
  mean moved 3.7%; published 0.463-0.484; 48 across everywhere 0.463
  +-0.4%); a cube at 1e4, 32 across, 1.190 +-8.9% against 1.196 +-3.6%; a
  square cylinder at 22,000, 16 across, 2.24 +-9.1% against 2.31 +-7.8% (its
  shedding's own scatter, +-0.03-0.24 a run). A derby car (2 mm, 1 mm gap
  level already over most of it, three placements) read 1.416 +-0.8%
  without it and 1.432 +-2.7% with it. A level whose box would hold more
  than 8 times the cells it owns (solids far apart) is not built: the
  gaps' level alone, and a warning says what to do.
- That level across an answer's runs: the runs an answer is read from at
  other cell sizes and places of the lattice (`ink flow`'s band, a
  claim's grids) are told what the answer's run did. Where it took none,
  they take none. Where it took one, each puts its own round the cells of
  its lattice that hold the middles of the cells the answer's run put its
  own round (the wall nodes of its thin-layered solids, the cells of its
  gaps and contacts), grown by 8 of its own cells and held off the walls
  as any such level is, and not declined for its spread. So their finest
  cells are the answer's as many times over as their `res` is, round the
  same walls. A run whose lattice cannot hold the level there is refused
  before a step, and gives no answer. A claim's grid is handed its size,
  not the claim's own run: what that run took is found again on its
  cells, without a GPU (0.03 to 0.1 s).
- Why it is carried, measured (RTX 3080, 2026-11-29; each flow `(res 1)
  (levels 2)`, four placements). Judged each on its own cells, a run on
  cells twice the size took the level its answer had no need of and read
  the walls on the answer's own cells, and one on half the size left it:
  a block 8 mm across at Reynolds 100 over a bar riding the stream 3 mm
  under it (its layer 0.8 of a cell: a level of 0.5 mm) had its band
  stated on cells of 0.5, 1 and 2 mm from runs on 0.5, 0.5 and 1, the
  means 2.2769, 2.2727 and 2.3706 uN, +-18%, and no claim on it was
  decided; a cube at Reynolds 40, which takes none (its layer 1.26
  cells) where cells of 2 and 4 mm would, had 1, 2 and 4 mm stated from
  runs on 1, 1 and 2, the means 0.4958, 0.4942 and 0.5260 uN, +-22%, and
  its claim was not decided either. Told only that the answer's run took
  one, and left to find what to put it round, a run found another thing
  on other cells, as a gap under a cell holds no node, two solids within
  a cell or two are one solid as long as both, and a shape is read half
  a cell in where it meets a moving face. Of 8
  places of the lattice, two cubes 3 mm apart in line, two spheres 1.5 mm
  apart and a block over a still bar took the level at none on 2 and on
  4 mm, a wheel on a moving floor at 6, and a block 2.6 mm over a moving
  floor at 4 on the answer's own 1 mm. And a sphere with two plates 2.6
  mm apart 60 mm behind it put the level round the sphere alone on 4 mm,
  its finest cells its size's all the same, so the run counted and its
  drag read 8.164 uN for the 7.204 of the level round both (as the flow
  at `--res 4`, judged alone, has it). Carried, every one of those takes
  it at all 8 places on cells of 0.5, 1, 1.41, 2 and 4 mm, round every
  cell the answer's run put its own round. (A solid's length is read
  where its links meet the wall: from its nodes' extent, a sphere 2 to 4
  cells across read 1/2 to 3/4 of its length at some places of the
  lattice.)
- What they read now, on cells of 0.5, 1 and 2 mm where they take the
  level (their `res` 1, 2 and 4), every run answering but one of the
  block's: the block 2.2727, 2.3707 and 2.6493 uN, 2.041 to 2.504 uN
  (+-10.2%) by `ink flow` in 66 s (157 s judged each on its own) and by a
  claim alike; the cube, on 1, 2 and 4 mm, 0.4958, 0.5254 and 0.6208 uN,
  0.442 to 0.549 uN (+-10.8%) by `ink flow` in 22 s (56 s) and by a claim
  alike; the sphere and plates 7.0215, 6.9456 and 7.2042 uN, +-5.4%
  (+-53% with the plates left on 4 mm); the two cubes 2.2572, 2.3232 and
  2.5546 uN, +-5.4%, the two spheres 1.4845, 1.5527 and 1.7963 uN,
  +-5.9%, and the block over a still bar 4.6433, 4.7107 and 5.0288 uN,
  +-4.4%, none of which took the level on 2 or 4 mm when left to find it
  (the cubes and the still bar then had no grid part); the wheel,
  rolling, 0.5745, 0.5551 and 0.5826 uN, +-52%, its placements' part the
  larger, in 80 s (207 s judged each on its own, +-58%). A claim on a
  sphere 0.5 mm over a moving floor is decided on its own cells in 70 s:
  its grid of 4 mm read nothing, and the claim stepped to cells of 0.5
  mm, 398 s. With their walls on cells half the size again (0.25 mm:
  `--res 0.25`, which takes no level of its own, two placements; the
  wheel's contact at `--res 0.5`; 2026-11-30) the block read 2.258 uN,
  the two cubes 2.244, the sphere and plates 7.138 (one placement) and
  the wheel 0.632: each inside its band, with the limits Richardson puts
  past it at second and first order, the furthest (the sphere and
  plates' at first order, 7.254) at 0.61 of its half-width.
- Two things the block's band shows. One of its four placements on 4 mm
  cells gives no answer (three of eight): its level there is of 2 mm, the
  3 mm between block and bar 1.5 of them, and where one node alone falls
  across it a moving wall is refused (Faces and moving walls); that
  size's mean is of those it ran at, and `incomplete` says so. (The
  wheel and the sphere over their moving floors answer at all of eight
  placements on every size.) And its first difference, 0.0981 uN, is
  just under what its two finest means resolve, 0.1075: its grid part is
  1.25 times that, where just over it the index (the three converge at
  order 1.5) gives 1.25 times the difference, +-9.7%: no step between
  them (Why the means' own confidence, above).
- Not yet: ports (the stream comes in through free faces), a body force,
  heat; each is refused. One finer level at most (gaps and thin layers
  share it). The fields
  (study-field, the cells) are the finest level's box.

### Wall law

- A body of fluid takes a wall law at its walls of the field (not box
  faces, not a port's edge, not a gap one node across) when it is open to
  a free stream whose Reynolds number on its walls' length along the
  stream (where its wall nodes' links meet the wall: a sphere 2 cells
  across reads 6% short at most) passes 5e5, a flat plate's boundary
  layer's
  transition in a quiet stream (Schlichting and Gersten): an external flow
  whose boundary layer is mostly turbulent and which no affordable grid
  resolves. Below it the layer is laminar and keeps the no-slip wall (a
  sphere at Reynolds 1e4, a square cylinder at 22,000, a derby car at
  6e4). On a refined lattice, the finest level's walls by the setup's free
  stream. A body fed through ports, or driven by pressures, a body force
  or a moving wall, keeps the no-slip wall too: on internal flows the law
  gave a pipe more friction than the no-slip wall at every cell size
  measured (below). The answer says which for every body,
  `walls`' `wall_model`: the law or the no-slip wall, its Reynolds number
  and why; and a warning per body that takes the law (at how many of its
  wall nodes).
- The cutoff is sharp and the boundary layer's real transition is not: it
  moves with the stream's turbulence and the wall's roughness (3.5e5 to
  1e6 on a flat plate), is earlier behind a sharp edge or a trip, and runs
  along the body (laminar from each stagnation point to it). A body just
  past 5e5 is given turbulent friction over its laminar front, one just
  under it laminar friction where a rough or disturbed layer would be
  turbulent.
- The law: Musker's (1979) law of the wall, u_tau from the velocity along
  the wall, relative to the wall's own motion (a spinning wheel's, a
  belt's), at the second node along the wall's normal (the field's
  gradient at the nearest link's crossing; the node one lattice direction
  further in, at its own distance, as Haussmann et al. 2020 sample a
  curved wall), applied via a cap-free local-slip wall velocity on
  Bouzidi's wall links: `u_w = share * t_1` along node 1's own tangential
  velocity `t_1` relative to the wall, with `share = clamp(1 - nu_m / nu_1,
  0, 1)`, `nu_m = max(u_tau^2 y_1 / |t_1|, nu)`, and `nu_1 = nu + nu_t`
  from node 1's last collision. In steady attached flow the viscous stress
  `nu_1 (t_1 - u_w) / y_1` equals `rho u_tau^2` with no singular matrix
  inversion and no velocity cap (0% of node-steps clamped, replacing iMEM's
  33-46% cap rate); in laminar or resolved sublayers (`nu_1 <= nu_m`)
  `share -> 0` recovers plain no-slip Bouzidi where eddy viscosity
  vanishes (removing only the eddy-viscosity share in a resolved sublayer);
  and in adverse pressure gradients or separation `u_w` stays aligned with
  local `t_1` so the boundary layer separates freely. On curved or
  asymmetric wall links, projecting `v_w = u_w - (M_nt . u_w / M_nn) n`
  makes the net normal momentum added by wall slip (`sum (c_j . n) df_j`)
  identically zero, eliminating curved-nose suction and off-grid corner
  instability while leaving axis-aligned flat walls untouched (`M_nt = 0`).
- Its subgrid model: in the 3-node wall layer of a body taking the law,
  a van-Driest damped mixing-length eddy viscosity `nu_t = min((kappa d)^2,
  (0.2 h)^2) |S| (1 - exp(-(d+ / 25)^3))` (`kappa = 0.41`) is blended with
  the sigma model by `1 - exp(-(h+ / 19)^3)` (`h+ = u_tau / nu`); beyond
  the 3-node wall layer the sigma model is kept in the bulk so coarse
  internal pipes stay turbulent without Smagorinsky over-damping.
- Activation (`turbulent`): external bodies in a free stream past
  `Re = 5e5` on wall length along the stream, AND under-resolved turbulent
  duct passages fed by `Speed`/`Flow` ports (excluding ports open to slip
  or moving tunnel walls, matching `inflow.rs`) past pipe transition
  (`Re > 2300`) whose estimated cell wall-unit size `h+ = 2 h Re_tau / D`
  (`Re_tau = 0.09 Re^0.88`) exceeds `25` (first node `y1+ > 12.5`).
  Resolved turbulent internal passages (e.g. 40 cells across at Re 5300,
  `h+ ~ 8.5`), laminar flows, and pressure-/body-force-/profile-driven
  internal flows keep plain Bouzidi no-slip.
- Measured (2026-12-08, Radeon 8060S & NVIDIA L4, cap-free normal-projected
  closure vs matched old capped iMEM / unprojected slip / no-slip runs):
  - 25-degree Ahmed body (Re 4.2e6, 5 mm cells on 3 levels, 28,000-step
    matched run on L4 vs RTX 3080): hull (`body`, excluding stilts) Cd
    `0.2572` (-9.8% of Ahmed et al.'s `0.285`; matched old capped law
    `0.347` (+21.8%), unprojected slip `0.342` (+20.0%)): front nose
    `0.0183` (Ahmed et al. `0.020`; old law `0.115`, unprojected slip
    `-0.089`), roof/sides/underside friction `rest` `0.0548` (Ahmed et al.
    `0.055`; old law `0.027`), slant `0.0634`, base `0.1207` (unprojected
    slip `0.279`). Total including stilts (`stilts` `0.0432`): `0.3005`
    (matched old law `0.387`, unprojected slip `0.397`; earlier longer 5 mm
    run read `0.317` old law vs `0.517` no-slip).
  - Sphere at Re 1e6 (16 cells across, 3 R3 placements): Cd `0.218-0.268`
    (old law `0.286-0.354`, no-slip `0.383`). Square rod at Re 1e6 (6 R3
    placements including off-grid placement 2): 0/6 divergences (unprojected
    slip diverged twice on placement 2), mean Cd `2.30` (old law `2.92`).
  - Coarse internal flows (10 cells/half-height or radius): channel
    `Re_tau 1000` `U_b+ = 20.01` (+0.47% of Lee & Moser `19.92`), off-grid
    (0.2/0.8) `19.86` (-0.30%, no-slip `44.9`), `Re_tau 2000` `21.45`
    (-1.63% of `21.81`), `Re_tau 180` `17.16` (+10.3% of `15.56`); periodic
    pipe `Re_tau 180` `15.37` (+4.99% of `14.64`), `Re_tau 1000` `17.17`
    (-8.9% of `18.86`, turbulent); fed pipe 20 cells across `Re 5300`
    `u_tau / U_b = 0.0639` (-6.5% of `0.0683`, old law `+58.6%`), `Re 19,000`
    `0.0627` (+8.3% of `0.0579`, old law `+99.7%`, no-slip `-15.5%`).
  - Laminar preservation (with law forced on): off-grid pipe Re 1000
    `-1.73%` (no-slip `-1.55%`, old law `-4.34%`); fed parabola Re 100
    `+0.81%` (identical to no-slip `+0.81%`, old law `+3.61%`); hydrostatic
    off-grid sphere at 500 Pa `|F| = 1.8e-8 N`, `max_u = 4.4e-4 mm/s`.

### Heat

Conjugate heat transfer: add `(heat ...)` to a flow to conduct heat through
a solid and carry it away with the computed flow:

```lisp
(flow cool (shape channel) (fluid water)                 ; water, air, and oil carry k and cp
  (inlet in (region r) (flow-rate 2000mm3/s)) (outlet out (region r2))
  (heat (solid plate) (material aluminum-6061)          ; or (k W-per-m-K)
        (inlet-temperature 25degC)
        (source chip (power 10W) (region chip-region))))
```

- It solves the steady energy equation on the flow's cells (the lattice's
  box covers the solid): conduction through fluid and solid (harmonic-mean
  conductivity), plus advection by the flow's time average on the cells'
  faces, made exactly divergence-free with the flow the lattice measured
  at each port's edge, node by node, as that cell's source: each passage
  and each body of fluid carries its own measured flow, however the ports
  are shared. The heat's cells and faces are the flow's: the ports' cells
  are outside it as they are outside the flow (they conduct nothing,
  whatever the solid's field says there), and a periodic box's faces join
  for heat as for flow. Fluid comes in at the inlet temperature wherever
  it comes in through a port (an outlet's backflow too, and a port between
  two passages into the one downstream), and leaves at its own.
- Heat crosses between two fluid cells only where the flow can (a wall the
  lattice finds between them, however thin, stops it too). A gap between
  two solid cells too thin to hold a cell of its own is not metal: the
  heat crosses it through still fluid, in series with the solid.
- A heated body that nothing cools (no flow leaves it through a port, and
  it conducts to nothing that does) has no steady temperature: the solve
  refuses it before solving, naming the source. Flow through a body counts
  only where something drives it through: a velocity or flow-rate inlet,
  ports at two pressures, a moving wall or a body force (a pocket a single
  pressure port reaches is not cooled by it). A flow that did not settle
  gets no heat solve; a heat solve that does not reach its tolerance is the
  result's failure.
- It solves for the rise over the inlet temperature, block by block:
  cells the equation does not join (passages a port separates, a solid
  touching nothing) are separate systems, solved together in one sweep of
  the cells. A body no heat reaches stays at the inlet temperature
  exactly, and one body's solve error cannot reach another.
- Advection is conservative and second order where the temperature
  changes smoothly (the same limited face values as the flow's), solved by
  deferred correction: the upwind matrix, with the limited part on the
  right side from the last temperatures, solved again. The answer is
  settled when the whole discretised equation, its second-order
  corrections included, holds at the temperatures returned to a residual
  of 1e-6 of the sources, in each block (`relative_residual` and
  `advection_settled` in the report; at most 1000 corrections): the 2-norm
  of the residual over the block's cells, relative to the 2-norm of its
  sources. It states no bound on the
  temperatures' error (benchmark 27's water U-bend, its rise 7.4 C:
  within 1.2e-5 C of the answer solved to 1e-13). A limited correction can
  chatter near 1e-9 of the sources, so a tighter tolerance is not always
  attainable. Each correction's solve (BiCGSTAB, preconditioned by a
  multigrid cycle on the conduction and then a sweep of the whole
  equation in the cells' order, which carries a temperature down a
  passage) stops at 0.01 of the residual it starts from, on stagnation,
  or after 2000 iterations.
- The answer stands on the equation's residual at the temperatures it
  returns, whatever a solve reached, and only if every temperature and
  value it reports is finite. The corrections end when that residual
  holds, or when one leaves a block short of it where it was (its next
  would be the same; a solve whose residual would end above where it
  began ends where it began). Otherwise it is the result's
  failure. A rise too small to show against the inlet
  temperature in f64 (1e-155 W at 25 C) is refused. Each block's rise is
  solved over its own largest source, so 1e155 W solves as 1 W does,
  beside a 1 W block too; answers near f64's range (a rise past about
  1e306 C, sources summing past it) are refused as not representable.
- The energy balance is the equation's own terms, taken from the
  temperatures returned: the report gives the power in (`sources`) and
  what the flow carries out, and their difference is the imbalance. It is
  the residual summed over the cells (each face's term leaves one cell
  and enters the other), so the residual bounds it, loosely: within
  sqrt(cells) times the residual of the sources' 2-norm — and of the
  power in, since source power cannot be negative — less where the
  sources are spread. A
  strip 4,096 cells long at 0.1 mm/s, heated in its first solid cell,
  settles at 1.3e-7 and carries out 5.0e-7 too much; ducts, sleeves, pin
  fins, exchangers and a heat sink of a million cells, at cell Peclet
  numbers to 77,000 and conductivity ratios to 15,000, carried out their
  power to 4.4e-8 wherever they settled; the U-bend carries out
  9.999999995 W of 10.
- A long passage at a high cell Peclet number settles as a short one
  does: a water duct 4 x 4 cells in an aluminium block, 800 cells long
  (0.5 mm) at 1 m/s (cell Peclet number 3,481), in 11 corrections and
  0.1 s; counterflow exchangers 1,024 cells long at cell Peclet numbers
  3,333 and 77,000 in 13 or fewer. (Preconditioned by the multigrid alone,
  which holds advection as a conductance with no direction, their solves
  ran away and they were refused after 14 to 46 minutes on an RTX 3080; a solve
  that runs away so now ends where it began, and the heat is refused
  after it, in seconds.)
- `ink flow` adds:
  - the maximum solid temperature and its location;
  - the mean temperature of each source;
  - the outlet temperature (of what the flow carries out);
  - the energy balance (W): `sources`, `carried_out_by_flow`.
- A custom fluid takes `(conductivity W/mK)` and `(capacity J/kgK)` in
  `(fluid ...)`.

### Scope and limits

What the band and the validations cover:

- The band is calibrated on steady flow: a cube at Reynolds 100, its band
  covering its drag at placements it did not run. An unsteady wake, a
  cube 16 cells across at Reynolds 1000 whose Cd reads 0.836 to 1.144
  among four placements, has a band that covers them once each run is
  stationary (by about 69,000 steps; at 20,000 none was, and it answered
  with no band, saying why), but too wide to decide much: 0.961 +- 1.005.
- `study-field` is the first placement's field, an estimate: a claim on
  it is unknown (claims on a flow are its metrics': its largest speed is
  `max-speed`).
- A contact's level on coarser cells: where a refined flow's finer level
  is for a gap or a contact (Levels), a run of its band or of a claim on
  cells twice or four times the size may show nothing to put it round (a
  gap under a cell may hold no node; where a body meets a moving face its
  shape there is read half a cell in, so the contact is another on other
  cells). That run does not count, and the band says so; a claim whose
  coarser grid's first placement is one reads no grid error, and is
  unknown. A wheel 12 mm across on a moving floor at `(res 1)`: 6 of 8
  placements took the level on cells of 2 mm and 6 of 8 on 4 mm.
- Heat: the energy balance is checked (a heated channel's outlet rises by
  P / (rho cp Q)), not a heat-transfer coefficient against a reference (a
  heated plate's Nusselt number), and turbulent mixing of heat is not
  modelled (heat is carried by the mean flow and conducted at the fluid's
  own conductivity). A heat sink's temperatures are estimates of unknown
  accuracy.
- Forced-air heat sinks mostly get no heat answer. Heat is solved only on
  a steady flow: carried by an unsteady flow's time average it would miss
  the eddies' own mixing, which is not modelled, so an unsteady flow's heat
  is refused (`solver.failure` says so). Air past fins with blunt ends
  sheds a wake at ordinary speeds (a cylinder past Reynolds about 47 on
  its diameter): five aluminium fins 2 mm thick in a channel at 0.5 m/s
  (Reynolds about 67 on a fin's thickness) answered no placement, after
  minutes on a GPU. What does answer: flows that stay steady, laminar
  ones through passages and past rounded or slender walls (a heated pipe,
  a cold plate's channels, a liquid-cooled block, fins whose thickness's
  Reynolds number is under about 40). Run `ink flow` without the heat
  first: a `steady` regime will take heat; an `unsteady` one will not. A
  jet into an enclosure is likewise unsteady and its band crosses zero.

What is not modelled:

- Buoyancy: heat does not move the fluid, so natural convection is
  absent.
- A wall model for flow fed through ports: a turbulent duct on coarse
  cells keeps no-slip walls (a channel at 10 cells per half height reads
  its bulk speed about 19% high).

Known limits of what is found:

- Two GPUs round the kernels differently. The step holds its populations,
  and their density, velocity and stress, in double-f32 on any device, so
  a steady flow reads alike on each (an off-grid pipe at tau 0.501:
  -1.55433% of its flow on an RTX 3080, a Radeon iGPU and lavapipe, to
  1e-5 points; in f32 they read -1.49, -1.30 and -1.35%), at about 2.8
  times f32's time. An unsteady wake grows what is left, and a laminar
  boundary layer under a cell can differ by more than the band (a car's
  drag 1.58 on one GPU, 1.65 on another, before double-f32; not measured
  since). The band is measured on the GPU the flow ran on.
- `drag` without `(of PIECE)` counts every wall in the field (a tunnel's
  own walls too) but those riding the free stream; `pressure-drop` and
  `max-speed` are of the whole flow only.
- Still wheels on a moving floor read 10 to 14% more drag at 1.4 to 2 mm
  cells than with walls bounced back, nearing it as the cells shrink;
  which is nearer the truth at coarse cells is not established.
- Without a GPU, lavapipe on 6 cores runs about 6 times slower than an
  integrated GPU (the manifold example: 102 s against 15.5), and compiles
  the kernels in a flow's first steps (each generated kernel once a device
  and process: a band's placements and coarser runs run the same kernels,
  their lattices' sizes the kernels' uniform; a refined flow's mass ledger
  still builds one small kernel a lattice): a time limit shorter than that
  is overshot.
- On an NVIDIA GB10, lattices run at once (`cargo test`'s threads) can
  fault the GPU and lose the device for every lattice in the process:
  fewer at once fail less often, so a GPU runs one thread's lattices at a
  time, of any process on the machine, though one at a time has failed
  too. A flow with a time limit does not wait for another process's
  turn: it runs beside that process's work, and warns that it did (on a
  GB10, 31 such flows each gave the answer it gives alone, and none
  faulted the GPU). A
  lost device is an error naming it, not a wrong answer. Every read of a
  flow's results waits for the GPU to finish the steps before it: beside
  other processes' work, a GB10 read a field back wrong otherwise.
- A passage only a node or two across at the band's coarser cells is
  solved there as the cells hold it: its grid part is wide, not refused
  (only a passage the cells close, or a port they lose, drops a cell size).

### Method

The lattice Boltzmann method here is D3Q27 (every velocity in
{-1, 0, 1}^3) and the cumulant collision (Geier et al. 2015): moments
in the moving fluid's own frame, the stress at the viscosity's rate, everything past it to the
Maxwellian's. Where the viscosity is low (relaxation time under 4/7) its
rates are Geier, Pasquali and Schoenherr's (2017), which make the
diffusion fourth-order accurate (with the rest at once, water through a
square duct 8 cells across at Reynolds 150 carried 30% too little; with
them, 1.3%). Where a node's
third-order cumulants are not smooth on the grid (Jameson, Schmidt and
Turkel's 1981 sensor on its face neighbours), its rates go back toward
the 2015 ones: without that a square cylinder's wake at Reynolds 22,000
burst (Cd swinging by 30 times the dynamic pressure). Each rate is taken
toward 1 as its cumulant rises past the node's own running mean (over
about 100 steps), so a flow started from rest or a burst is damped and a
steady one keeps K17's rates, at its walls too; at a node a port or a
moving wall drives, by its size as well (their limiter, lambda 0.001:
without it a lid-driven cavity gained energy through its lid until it
diverged), which at every node took a resolved flow's own cumulants (the
duct carried 8.8% too little). The wake above stays finite. On D3Q27 a uniform stream near tau 1/2
is stable to a tenth of the lattice's sound speed in every direction,
where under the D3Q19 collision ink ran before every quiet stream grew.
The lattice is
weakly compressible: its time step keeps speeds under 5% of its sound
and density differences near 1% (it is restarted at a shorter step,
`retimes`, when the flow's own grow past that; a body open to a free
stream is judged by its speed alone, its pressure differences following
from its stream's, and the largest less smallest of its density taking
the unbounded pressure at its sharp edges); `ink flow` reports
`solver.lattice`: dx, dt, tau, the speed scale in cells per step, and
`mass_change`, the lattice's mass at the end over its mass when it last
started, less one (through ports, what came in less what went out;
without, the solver's own error: a check every answer carries). The
fluid starts at rest and its drives (inlets given a speed or a flow
rate, moving walls) come up smoothly over its first check interval (two
of the box's acoustic periods, below): set going at once, an inlet sent
a density step of u / c_s (9% at the lattice's speed) through the fluid,
which a lattice near tau 1/2 barely damps, and a wind tunnel on 10 mm
cells (13 M) diverged within 2000 steps. A retime while they come up
starts them again at the share its means were gathered at, coming up
over a check interval. A flow that diverges all the
same is started again from rest once, at a time step 0.6 times as long
(counted among its `retimes`, said as it goes and in a warning, its steps
counted from there), if that leaves tau 1e-3 or more above 1/2; diverging
again, or with no room, it stops with the error, saying where the flow was
fastest at its last check and the restart it took (a rolling derby wheel
restarted six times, down to tau 1/2 + 3e-5, still answered -638 mN).
