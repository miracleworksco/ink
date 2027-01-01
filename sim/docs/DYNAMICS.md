## Dynamics

The effort a mechanism's actuators supply along its written motion, by
inverse dynamics: what each motor must give for the motion as written,
and whether it can; the load each joint and the model's support carry,
and whether it stays standing. Every answer here is an estimate unless it
says otherwise (Scope and limits). How each is checked against hand
calculations: docs/DYNAMICS-VALIDATION.md.

### Quick start

A motor swinging an arm, with its hand calculation in its comments:

<!-- example examples/arm.ink -->
```lisp
; A motor swings an aluminium arm 45 degrees each way about a level shaft.
; What torque must it give? By hand: the arm (200 x 20 x 10 mm, 108 g) held
; level takes m g L / 2 = 0.108 x 9.81 x 100 = 105.9 N mm.
; ink effort examples/arm.ink: 105.9 as it passes level, and its peak,
; 106.9, just below level, where it also slows the arm's swing. ink require
; checks the motor's limits (+-150 N mm) along the whole motion: they hold.
(import "std")
(gravity 0 0 -9.81m/s2)                      ; m/s^2, z up
(t-span 0 2s)                             ; s

(body arm (shape (move (box 200 20 10) 100 0 0)) (attr material "aluminum-6061"))

(assembly (joint (angle 0))              ; angle: deg, an argument the motion passes
  (instance arm arm (at) (turn y angle) (effort-limits -150N*mm 150N*mm)))   ; the motor: N mm
(assembly root
  (instance j (joint (* 45deg (sin (* 180deg/s t))))))
```

Run from sim/ (well under a second):

<!-- run -->
```sh
ink effort examples/arm.ink
```

```json
{"actuators": [{"path": "root/j/arm",
                "peak": {"effort": -106.9, "t": 0.055},
                "rms": 91.2,
                "margin": {"margin": 43.1, "lo": -150.0, "hi": 150.0}}]}
```

- `actuators`: each joint with `(effort-limits ...)`, here the motor at
  `root/j/arm`. Its `peak` effort over the motion is -106.9 N mm (by hand,
  105.9 to hold the arm level, and 1 more to slow its swing), at
  0.055 s (as much at 0.945 s, its mirror: the earlier is shown);
  negative, as it turns the arm about -y, holding it up. `rms`
  is what heats a motor; `margin` is how near the effort comes to its
  limits, at its nearest.
- `--t 0` gives one moment instead: -105.9 N mm as the arm passes level.
- An effort is an estimate (`accuracy: null`): measured at moments
  through the motion, closely enough to find its peak (Steps).

Each actuator's limits are a claim, which `ink require` checks:

<!-- run -->
```sh
ink require examples/arm.ink
```

```json
{"counts": {"yes": 1},
 "requirements": [{"name": "effort-limits:root/j/arm", "verdict": "yes", "value": 43.1}]}
```

Its value is the margin at its nearest, 43.1 N mm to spare, less the
0.015 the arm's measured mass, centre and inertia can move the effort
within their proven bounds: 43.08. A motor too weak,
`(effort-limits -100N*mm 100N*mm)`, fails, with a moment it falls short (`t`).

### Forms

```lisp
(gravity 0 0 -9.81m/s2)                      ; m/s2: the world's, z up
(instance NAME CHILD WHERE [CFRAME] (turn z a) (effort-limits LO HI [(accuracy x)]))
(instance NAME CHILD WHERE [CFRAME] (turn z a) (actuator [LO HI]))   ; driven, and what it can give, claimed by nothing here: its part's rating is what is asked
(instance NAME CHILD WHERE (slide x s) (stiffness K))   ; a joint held by a spring (Modes, Simulation)
(attr spin-inertia 5400g*mm2)                 ; g mm2: a body's published moment about its own z
(load NAME PATH (force fx fy fz) [(torque tx ty tz)] [(at FRAME)])   ; N and N mm, the world's axes; in an assembly, its own
(reaction PATH [FRAME])                  ; a value: (vec fx fy fz mx my mz), forces and moments
(reaction PATH (by S ...))               ; a value: each part S's share of it, (vec W ...)
(supports PATH S ...)                    ; the parts S hold what joint PATH carries: each is given its share (Ratings); in an assembly, its instances' paths
(zmp R)                                  ; std: where a support's reaction R acts on its plane
(slip R)                                 ; std: its force across the plane over its push
(tension A B)                            ; a value: each line of A's and B's coupling's tension, a force (a belt written run by run: those from A to B, then those back)
(effort-rms PATH)                        ; a value: the RMS over the span of actuator PATH's effort, a torque or a force
(simulate X0 [V0])                       ; a coordinate's motion, simulated forward from its forces
(command PATH EFFORT)                    ; actuator PATH's effort in a simulation, clamped to its limits
(springs)                                ; the file's stated stiffnesses simulated as springs
(following-error PATH)                   ; a value: a sprung joint's deviation in the simulation
```

Units: lengths mm, angles deg, masses g, forces N, torques N mm, time s,
gravity m/s2; an effort is N mm on a turn and N on a slide, its rate
deg/s or mm/s.

- Its clauses are `(effort-limits ...)`, `(actuator)` and `(stiffness K)` on an
  instance with a motion, after its limits, and `(couple ...)` in a
  relation (Couplings); an ink without this package refuses them, naming
  them (IR.md, Data for other packages).
- `(gravity gx gy gz)`, in m/s², is the world's (`(gravity 0 0 0)` too).
  Only the file run's counts; twice is an error. There is no default:
  `ink effort` without one is an error. Studies keep their own. The wires
  of a `(wiring ...)` hang that way.
- `(effort-limits LO HI)` on a joint makes it an actuator, states what
  it can give and claims it. `(actuator LO HI)` states the same and
  claims nothing: the solver knows what the actuator can give (the
  effort several joined actuators share, a command's clamp, `ink
  effort`'s margin), and what is asked of it is its part's rating.
  `(actuator)` states no limit: its effort is worked out, with no
  margin. A catalog motor whose record carries its torque as a rating (a
  stepper's pull-out curve, the Kraken's torque line) writes `(actuator
  LO HI)` from the same record, and the rating is asked with `(require
  NAME (within-ratings PATH))`: one check of the curve. Of a drive no
  requirement covers, `ink check --stage proof` asks two things itself:
  that it turns no faster than its limits are known to, and that they
  hold its effort. One it finds past them fails the proof (`motors` in
  `blockers`, with the moment, the speed, what is needed and what it can
  give). Every other is named in `not_checked`, with what it has in hand
  where an estimate says so, or why it could not be asked: this leaves
  the verdict as it was, and `headline`, beside it, says so. Both are
  asked at every case of the file's params. Each joint that moves, or
  that is loaded, itself or through what couples it, with no such clause
  and no `(stiffness ...)` on it or on a joint that moves with it, is
  named there too (a motor whose file gives no figures, a drive never
  written); one left free by `(simulate ...)` is not. They are of the
  peak: neither says whether a motor stays cool, nor does its torque
  curve. The proof says so of each motor until an answer holds its RMS
  effort, `(effort-rms PATH)` or a rating of its `rms-torque`, below
  what it gives at stall (a gearbox's rating above that says nothing of
  heat). Stall is its record's figure, or what its limits give at rest,
  or, of limits written for one speed alone, what they give there. A
  stepper's heat is its driver's current, and is not asked. At a
  prescribed fixed pose a screw can hold the nut's load without motor
  torque if its explicitly stated reverse efficiency permits it (Efficiency below).
  Otherwise Ink counts no coupling friction at zero speed. Where the
  stated effort exceeds a limit at rest, Ink leaves the limit open
  if the range between creeping each way could meet it.
  Where nothing says how motors split a load (`(share WEIGHT)`), their
  limits are not settled, but fail where all of them together, losing
  nothing, cannot give it. Every other joint supplies no effort. LO and
  HI are fields of params and t, so they may read the drive's rate: a
  torque-speed line is an expression (std's `dc-torque-max` and
  `dc-torque-min`, a DC motor's at full voltage, capped at a current;
  `curve-at`, a published curve through its points). Limits that cross
  (LO > HI) hold no effort: where an actuator's data ends. A file with
  gravity claims each actuator under its root, `effort-limits:PATH` (its
  instance path, `root/arm/s/output`): `min(effort - LO, HI - effort) >=
  0`, with `terms` effort, rate, lo and hi. The run file owns the claim
  and supplies its motion, even when the joint or root is imported.
  Without gravity `ink check` names each unchecked limit under the root
  in `not_checked`. `ink require` includes these placements, though
  their parts are imported. An unchecked limit in the requested scope
  clears both hold summaries and gives exit 3. See Steps for how a step
  decides a limit when gravity is given. A design asks only what it
  places, so effort limits in an assembly the file defines but its root
  never places (a part's moving drive written beside the part, or every
  assembly of a file with no root) are claimed by nothing. `ink check`
  lists each such limit once in `effort_limits_not_placed` (its
  `assembly`, `instance` and `declared_at`). An assembly built with
  other arguments by one nothing places is listed by its build's name
  (`spare/x`), though root places it with others; one imported is its
  own file's, wherever its arguments are passed. The list is
  informational: no claim, `not_checked` entry or exit status of `ink
  require` changes with it. A file placing the assembly claims the
  limits there.
- `(attr spin-inertia J)` is a body's published moment about its own z
  axis (a datasheet's rotor inertia, where the catalog models the rotor as
  its keyed shaft). It replaces the measured moment about that axis and
  nothing else: the mass, its centre and the other moments stay the
  shape's, so a lever stating one still weighs on its motor. One smaller
  than the mass has at its centre alone, m r² (a CAD program's moment about
  the part's own centre), is no part's and is refused.
- A catalog drive is asked what it can give once. A motor whose record
  carries its torque as a rating is asked by that rating, `(require NAME
  (within-ratings PATH))`: the catalog's generated steppers (their
  published pull-out curve, read at the shaft's speed at each moment;
  below the chart's first point as its torque there, where the record's
  holding torque is no less, and otherwise not available there, saying
  so; not available past its last speed), the FRC motors and the servos
  (each one's line from stall torque to free speed, at its record's
  voltage) and the Pololu gearmotors and DC motors (that line,
  and what their gearbox takes: the root mean square of the torque over
  the duty at most the torque Pololu recommends for a continuously
  applied load, `continuous-torque`, and the torque at every moment at
  most its momentary one, where its record gives it). Its joint is `(actuator LO HI)`, the
  same curve from the same record for the solver, claimed by nothing. A
  design that sets the drive's `volts` (a stepper's supply curve) or
  `amps` (a DC motor's or servo's current cap) passes that argument to
  the rotor's ratings (`pull-out-torque` reads the matching supply curve,
  and `current-limit` caps torque by `amps`), so the rating itself holds
  the drive's setting. The others state
  `effort-limits` always: a rod actuator's line through its
  no-load and full-load points, capped at its rated force; and the five
  hand-written NEMA steppers' pull-out curve at their supply `volts`. Its rotor's inertia is its
  `spin-inertia`. Where the record gives no mass, the moving body is
  steel, an estimate its record lists.

**Coordinates.** A mechanism moves by the numbers the target's instances
pass as arguments (root's by default) that some joint's drive reads, at
any depth: its coordinates, named `INSTANCE.ARG` (`arm.shoulder`). An
expression of t is a motion, its speed and acceleration its exact
derivatives; a constant is a pose held still. An argument no joint reads
(a length), or a constant a body's shape reads too (a lead read by a
thread and a drive) — except where every such body has fixed-length
carried material along it (a routed belt held at a pose) — is a size: it
does not move. Write the motion as
arguments, `(assembly (arm (shoulder 0) (elbow 0)) ...)` placed by
`(instance arm (arm (swing 50 3) -30))`; every body whose placement reads
a coordinate moves with it, however the expressions couple them (a rotor
turning 48.8 times an arm, a CoreXY's carriage and two motors on X and
Y).

**The effort.** Each moving body's weight and inertia, from its mass
properties as `ink mass` measures them, are projected onto the
coordinates through exact derivatives of its placement (Kane's method):
the effort along q is the sum over bodies of ∂x/∂q · m (a − g) + ∂θ/∂q ·
(I α + ω × I ω). The actuators' efforts τ solve Bᵀ τ = f, B the rate of
each actuator's drive along each coordinate (radians for a turn), by
least squares of least sum of (τ / span)², span an actuator's limits'
width there: actuators alike share alike, a larger one takes more (as its
span squared). This split is a fixed policy, not what the drives' own
stiffness would give. Drives that share no coordinate are solved
independently. The solve scales each coordinate to its own drive
coefficients and decides independence on the unweighted directions.
A direction too close to separate is shared only if its dependence can
be established. Otherwise the group is undecided. A fixed-limit drive
takes its stated effort when the other drives can supply the balance.
Where that is impossible, the required departure from its fixed effort
is reported, shared by least squared departure among fixed drives. A
nonzero difference within the rounding of that drive’s load leaves its
equality claim undecided. A tension or reaction that uses this balance is
refused for a fixed-effort discrepancy only beyond the same rounding.
A moving coordinate or one held by a declared drive reports any effort
left unsupplied as `unpowered`, and every actuator depending on that
group of coordinates is undecided. A passive
joint fixed in place carries its load.

**A motor standing still.** A stopped arm can still be holding a load.
If changing any one input leaves the drive stationary to first order,
Ink reads the load at the motor's own joint, as it does for `reaction`.
This covers a drive at a turning point and one held at a stop, such as
`(max 0deg a)` while `a` is negative.

The effort stays undecided when Ink cannot tell which parts the joint
carries. This happens if a part follows the same coordinates without a
declared support or a formula of time transfers the part to a gripper.
Ink also leaves the effort open if the load rides an unpowered coordinate
or the joint carries a running belt, gear or rack whose share of the
power loss is unknown.

**Several motors on one coordinate.** Passing one argument to several
joints says how they move, not that anything joins them. Each motor then
carries its own joint's load, as it does with an argument of its own: a
level arm of two 100 mm links with 1 kg at its end, both joints driven by
one argument, asks 1,962 N mm of the shoulder and 981 of the elbow. Only
motors that declared couplings join share a load, by the split above:
those whose own loads the couplings' tensions reach and statics leaves
open (gears, a belt or a shaft coupling from each to one shaft:
Couplings). A belt that loads only an arm's bearing joins the arm's motor
to nothing. Where such a group shares its coordinate with others, give
each group an argument of its own, or how they share may be refused.

A part that moves with the argument, at any time in the motion, and
that nothing declared carries could load any of them: one placed by a
formula of the argument, or on a joint that neither has limits nor is
coupled. Their efforts are then refused, and `ink effort` gives no
number: place the part on the frame of what carries it, or give it a
joint of its own (no limits) and declare what drives that, a screw, a
rack or a belt from each motor that does. A deck two screws lift is on a
slide of its own, with `(relate m1 deck (lead-screw 8 0.9 (share 1)))`
and the same from `m2`: half its load each. They are refused as well
where the split by limits would have a cable, belt or tooth push.

A drive of a fixed effort beside several motors helps those the
couplings declared join it to; where its joint does not take all it
gives and nothing passes on the rest, theirs are refused. Beside one
motor that rest is taken to reach the motor, and its claim is settled
only where the motor's own load without it meets the same end. A
constant help or drag is plainest written as a load on what it
pushes. What each motor's effort takes for granted is in its
`assumes`, and in the notes of its claim in `ink check`.

**Carried bodies.** A body whose `carried` says its material moves (its
path or shift reads t or a moving coordinate, its profile neither: Paths)
is counted as that material: station m at the path's station m + SHIFT,
its mass per mm the profile's (measured once, spread evenly along the
pitch line), its effort integrated along the material (Gauss–Legendre on
each piece). So a belt counts where its material goes: a CoreXY belt adds
its mass to each axis and couples x and y. Not counted: the section's
offset from the path and its turning round an arc; the change of speed
where an arc advancing other than its radius per radian (a chain on a
sprocket) meets the next piece; stretch, sag and tension; material
entering or leaving (a length that changes).

**Loads.** `(load NAME PATH (force fx fy fz) (torque tx ty tz) (at
FRAME))`, the file run's (an imported file's top-level load is on that
file's root, which an importer does not place: it is not applied, and
where the importer places what it is on, `ink check` lists it apart,
`loads_not_applied`, and `ink require` says it is not covered and is
not all yes; a load that goes wherever its assembly is placed is
written inside the assembly, below), is a force in N and a torque in N mm, components in the world's
axes, on what PATH places (a body, or an assembly nothing moves inside,
as one piece; one whose parts move inside is refused, naming them),
acting at FRAME's origin, read at each moment, by default PATH's own.
`(at (frame-of root/arm/fore tip))` is a point moving with the part;
`(at (move 0 0 150))`, written as an instance's place is, a point the
force stays at while the part moves under it. A load's name is its own:
the same name stated twice is refused (it would be summed), and `ink
check` lists every load the model applies with its force at the moment asked. Components are fields of params and t and may read
frames: a spring between two parts is a load on each along the line
between their frames. Loads, placements, motions, limits and attributes
may not read a reaction (a friction load as μ times a normal force is
refused at load; whether a support slides is std's `(slip R)`: Tipping).

In an assembly, `(load NAME PATH ...)` beside its instances is a load its
parts exert, PATH an instance it places, components in its axes, FRAME
in its coordinates, all fields of its arguments, params and t. Each
instance of the assembly carries it, turned and moved as placed: a catalog
strut or a sprung hinge states its force once (`ink effort`, claims,
reactions and simulations alike). A load supplies effort along each
coordinate through its point's velocity (Kane's generalized force), so
the actuators need that much less, and it is in every reaction carrying
its path.

### Reactions

What the model works out carries its unit: a reaction's forces are forces
and its moments torques, a tension a force, an RMS
effort a torque (a turn's) or a force (a slide's). A design never types
the unit of a number the model produced; what it compares one with says
its own: `(value (nth (reaction root/x) 2) < 200N)`, `(value (effort-rms
root/m/rotor) < (* 1N*m rated))`.

`(reaction PATH [FRAME])` is a value, `(vec fx fy fz mx my mz)`: what the
rest of the model exerts on the bodies PATH carries, N and N mm about
FRAME's origin in its axes, at each moment. PATH (root, or an instance
path under it) carries the bodies under it and those placed on what it
carries (their WHERE reading its frames: in `(instance upper upper
(frame-of s output) hub)` the upper arm rides the servo's output). Every
body it carries counts, moving or still: the sum of each one's m (a − g)
and I α + ω × I ω, less the loads on them. FRAME is any frame, read at each
moment (`(at)` the world's); without one, PATH's joint's frame (its WHERE
moved by its motion). The joint keeps its declared local axis. A slide on x
uses force component 0 for its axial load, a slide on y uses 1, and a
slide on z uses 2. The corresponding moments are components 3, 4 and 5. A
jointless instance uses its placement. Root uses the world's axes. In a
joint's frame the moment about its axis is the torque the joint passes,
the force along it its axial load, and the force and moment across it the radial load and
tilting moment its bearings hold.

That is the joint's load where PATH meets the rest through that joint
alone. A coupling's lines and frictions are not in it (Couplings); a belt
not declared one, a second support or a contact reaching what it carries
is in the sum, unseparated (Supports divides it). A belt carried along its
path (std's `carried`) whose every piece lies on a coupling's span or
wraps a part a span meets is separated: its material's inertia is on the
parts it lies on (a wrap's on its wheel; a span's on its two ends, at
them, by where it is along it, as a string's load is; an open belt's tail
past a clamp on the clamp), so on what carries them. `ink effort` names the bodies
moving with its coordinates that it does not carry (place a rider by
`(frame-of ...)` to have it carried) and those placed partly on what it
carries (`moves_with`): the coordinates its joint's drive reads, or, on
no joint, those its own placement reads (a linkage's rocker placed by a
formula of the crank's angle). Where any is listed, the reaction sums
their push on what it carries where no joint is declared (a linkage's
pins), which the model does not determine: it is refused there, and a
claim reading it is `unknown`, saying so. A linkage's pin loads are
found where each link rides a joint and a relation closes the loop
(Loops). One carrying a body placed by a formula of t
through no coordinate or joint (in `driven_by_nothing`: a linkage's rocker
placed by a formula of t; a body riding a joint, a fan spun on its own
joint by t or a disc on a joint whose frame t moves, is held by that
joint) is refused too: nothing declared moves or holds that body.
Where any such body is in the model, every claim on an effort or a
reaction names it in its `notes`: no actuator is charged for its motion,
and where it touches what the claim reads its push is not in it.

A claim reading a reaction is measured at steps of its own: the efforts'
rules (Steps), what only the reaction carries, and each component in the
claim's frame within 4% of its peak of the line through its neighbours.
Bracketed minima and maxima near each component's extremes are located in
that same frame and measured in addition to the adaptive grid.
A group spinning with one link that it carries is read with its spin at
rest, round, where its bound on the reaction is within 1% of the
reaction's peaks, or where its spin is past the step budget; the claim
then holds where it holds for every value within that bound, fails where
it fails at the moment's real value, and is undecided between, saying so.
`--t` reads the real value. A claim reading several reactions, or a
reaction and an effort, is measured at every step any of them chooses.

It is `unknown` where a body it carries has no mass (named: no density is
guessed) or is not proven bounded (a ground half-space with a density),
deforms, or moves along a coordinate that is unpowered there. It needs
`(gravity ...)`. One an imported file asks for is answered in that file,
with its gravity and loads: the importer's check is `unknown`, saying so.

### Supports

A part on a joint is held by that joint: its load is the joint's
reaction, and nothing more is written for it (a carriage on its slide, a
motor's rotor). `supports` is for a body held by parts that are not its
joint (a shaft in two bearings, a table on four carriages). A part is
never its own support (an error), and a support is at what it holds: one
off a turning joint's axis by more than it is across, or clear of what a
slide carries by more than they are across together, is refused.

`(supports PATH S ...)` says what holds a joint's load, where the design
is written: at the top level with paths from root, or in an assembly
with its own instances' (`(supports motor/rotor ba bb)`). Each S is then
given its share of PATH's reaction as a fact its ratings read (Ratings).
The same division is a value where a claim reads it:

`(reaction PATH (by S ...))` divides PATH's reaction among the parts that
carry it, each S an instance path (a bearing, a carriage): `(vec W ...)`,
one per S, W `(vec fx fy fz mx my mz)` what S exerts on what PATH
carries, N and N mm about the origin of S's `load` frame in its axes, or
of FRAME where S is written `(S FRAME)`. Each rated catalog part declares
its `load` frame, `(frame-of S load)`, where its rating acts: a bearing's
centre with z along its bore (an angular-contact or tapered bearing's
effective load centre), a bushing's centre, a flange or pillow block's
insert centre, a carriage on its rail under its centre with x along it.
A part declaring none is an error naming it (an assembly placed around
one such part stands for it).

What it carries is its record's `load-ratings`: its body's `(attr spec
RECORD)` (examples/slider-loads.ink), else the `spec` its part's file
reads (every rated catalog part's): a guide carriage's force across its x
and moment about each axis; a thrust bearing's or screw nut's (`direction`
axial) force along its z, a push along +z alone unless its `thrust` is
double-direction (a pull is refused, never checked as a push); a radial
bearing's or bushing's (`direction` radial) force across its z.

PATH's joint is frictionless: no part carries force along a slide or
moment about a turn's axis, and its drive passes that; where an axial part
(a screw's nut) lies along the slide, it passes the drive along its own
line, and the carriages take that line's moment. On a slide each part is
set to its motion; one at a slant is refused. Where no nut is named, a
claim on a carriage's share says in its `notes` where the drive is taken
to pull (a belt clamped h above moves h times its pull of the moments; a
belt related as a coupling pulls along its own line).

The shares are the reaction's six equations solved: two bearings share a
shaft's radial load by statics over their spacing, one carriage takes the
force and three moments. Guide carriages of one record, two or more on
parallel rails, share as HIWIN's and THK's catalogs size them (HIWIN
G99TE24-2410, Table 1-3): a rigid table on identical blocks of equal
stiffness, their moments carrying only what their forces cannot, their
forces of least sum of squares (P = W/4 ± W a / 2c ± W b / 2d down each of
four). That is the catalogs' assumption, which a claim's `notes` state,
not the model's stiffness. A claim reading a share is `unknown`, saying
which, where statics does not determine them (three bearings on a shaft,
carriages of different records, two nuts on one slide), and where the
parts named cannot carry all of the reaction (an axial force on two radial
bearings: name the thrust bearing), however large what they do carry
beside it: what none carries is weighed against the arithmetic's own
rounding of what is summed (4096 times a double's 2.2e-16), not against
the reaction's size, so 1e12 N across two bearings hides no 20 N along
them. A share is never guessed. A support
whose record has no load-ratings, or neither a direction nor a guide's
moments, is an error naming it. A share is an estimate as the reaction
is, and carries its bound where the steps read spinning groups round. A
coupling's lines are out of the reaction, so the shares carry them (a
belt-driven shaft's bearings its belt's pull); an axial support that is
one of a coupling's parts (a screw's nut) carries the coupling's force
along its axis besides its share.

### Couplings

```lisp
(relate A B (belt-drive ra rb t0 [e [eb]] [(tensile-stiffness ea)] [(share w)]))   ; std: an open belt, pitch radii ra, rb (mm), t0 (N) a span
(relate A B (chain-drive ra rb [e] [(share w)]))     ; a chain: its slack span pulls with none
(relate A B (belt-span span t0 [e [eb]] [(tensile-stiffness ea)] [(share w)]))  ; one span of a belt, (vec p q): p leaving A, q meeting B
(relate A B (chain-span span t0 [e [eb]] [(share w)]))   ; one run of a roller chain on its mean line: t0 0N hung slack, (held T0) under a sprung tensioner
(relate A B (cable-span span t0 [e [eb]] [(tensile-stiffness ea)] [(share w)]))  ; one run of a cable or tendon, anywhere in space: it only pulls
(relate A B (gear-mesh za zb mo [pa [backlash [e]]]))   ; spur gears; bevel-mesh, rack-mesh alike
(relate A B (lead-screw lead [e [eb]] [(share w)]))  ; A the screw, B the nut
(relate A B (shaft-coupling))            ; torque alone, about A's z through its origin: B on a joint of its own
(relate A B KIND)                        ; KIND's (couple (vec (vec "link" P U) ...) 0): a pinned link or a pin closing a loop (Loops)
(held t0)                                ; std: a pretension a constant-force tensioner holds
(share w)                                ; std: positive load-sharing weight for parallel couplings (e.g. twin elevator ropes)
```

A `(drive ...)` with `(tension T0 MORE ...)` writes its runs' couplings
itself (the reference's Drives): a belt's `belt-span`s at its installed
tension; a roller chain's `chain-span`s, on the line where a sprocket of
N teeth passes N pitches a turn, so its ratio is its teeth's; a cable's
or tendon's `cable-span`s between its wheels' tangent points, in any
planes. Two tendons pulling one joint against each other are two drives:
installed at T0, their tensions differ by the joint's load over its
pulley's radius and keep their sum, until one would go slack.

When a belt is installed but its pretension is unknown, write
`(relate motor driven (belt-drive ra rb "unknown"))`. Both spans still
follow the open belt's outer tangents at the pitch radii. The driven
pulley must turn in the same sense at the pitch ratio for parallel axes
pointing the same way. The motion and speeds remain available.

The span tensions, reactions that carry them and efforts through that
train stay unknown, even at rest or with an efficiency supplied. Independent
drives retain their own effort bounds. A numeric `0` declares zero installed
tension. Give a known force per span for a spring, a held tensioner or a
natural frequency calculation. Shaft couplings and links take only `0`.

Attach any coupling at named frames on `A` or `B` by writing `(relate (A frame-a) (B frame-b) KIND)`
(with optional local `at` steps such as `(A frame-a (move 0 0 5))`) so parts never need throwaway
wrapper assemblies just to put their origin at the tie point.

For statically indeterminate parallel couplings (such as twin left and right cascade elevator ropes
or parallel belts/chains sharing one stage), pass `(share WEIGHT)` on each parallel coupling (for
example `(share 1)` on both left and right ropes for a 50/50 split, or `(share 2)` and `(share 1)`
for a 2:1 split). Every parallel coupling in the shared load path must declare a positive weight;
without `(share ...)`, parallel couplings are refused rather than guessed.

A coupling's two parts move by one coordinate: the driven part's motion
is written as a function of the driver's, never as a coordinate of its
own passed in step (that is refused: "only one of its two parts moves
with that coordinate"). A motor, a lead screw and its nut, the shortest
whole machine with one (MOTOR.ink stands for a rated gearmotor's import
path, the Pololu 4751's: `ink parts 4751` gives it where a parts catalog
is installed):
the screw sits on the motor's shaft, the nut's slide reads the motor's
angle, and the coupling says what passes between them.

```lisp
(import "std")
(import "MOTOR.ink" as m)
(gravity 0 0 -9.81m/s2)
(t-span 0 2.7s)
(param lead 8mm)
(def turned (trapezoid-position t 9000deg/s2 1800deg/s 4500deg))    ; 100 mm up at 40 mm/s, 0.2 s ramps
(body screw (shape (move (cylinder-z 4 200) 0 0 100)) (attr material "steel"))
(body nut (shape (subtract (cylinder-z 11 15) (cylinder-z 4.2 20))) (attr material "steel"))
(body load (shape (move (box 100 60 50) 0 45 0)) (attr mass 3kg))
(assembly (lift (angle 0))
  (instance motor (m.drive angle))
  (instance screw screw (frame-of motor shaft))                      ; on the motor's shaft: it turns with it
  (instance nut nut (at (move 0 0 60)) (slide z (* (/ angle 360deg) lead)))   ; the nut's slide reads the motor's angle
  (instance load load (frame-of nut))
  (relate screw nut (lead-screw (/ lead 1mm) 0.4)))                 ; 8 mm a turn, 40% efficient
(assembly root (instance z (lift turned)))
(require lift-ok (within-ratings root/z (excluding root/z/screw root/z/nut)))
```

The pair also asks whether the whole nut stays on the thread throughout
the move. Here the rod has no stated thread extent, so travel stays open.
For a known thread mark its usable ends with frames `screw-start` and
`screw-end` and the nut's ends with `nut-start` and `nut-end`. The paired
body can sit inside a carriage. A negative `on-thread` value gives the
overrun in mm at the reported pose.

The motor's torque is the load's weight and what speeding it up takes,
through the lead and the coupling's efficiency (3 kg on 8 mm a turn at
40%: 96.9 N mm). The screw and the nut here are plain bodies that carry
no rating, so the requirement leaves them out on purpose and says so.
It is yes for the motor and not all yes: nothing holds the screw but the
gearmotor's own shaft, whose record states no thrust limit, and the
answer says that load is checked by nothing. Bearings named as holding
the rotor, `(supports motor/rotor ba bb)`, take it.

What hangs from a drum is joined to it by std's `(cord R)`: one line from
where it is tied to where it leaves the drum, which pulls and never
pushes. A hoist is then a motor, a drum on its shaft, a weight whose
slide is the drum's turning, and `(relate drum weight (cord 10mm))`: the
motor's torque, its shaft's side load and the cord's pull all answer.

**Shaft couplings.** A shaft on bearings of its own, turned by a motor
through a coupling (a jaw, bellows or disc coupling), is a part on a
joint of its own, coaxial with the motor's and reading the same angle,
related to the motor's rotor by torque-only lines: each passes a moment
about the shared axis and no force, so each joint carries its own bodies'
weight and the motor's passes the whole effort. std's `(shaft-coupling)`
is that relation (a file's own `shaft-coupling` shadows it):

<!-- example examples/shaft-coupling.ink -->
```lisp
; A motor turns a cable drum on a shaft of its own through a coupling that
; passes torque alone. By hand, the shaft level (gravity across it): the
; rotor (140 g) weighs 1.37 N on the motor's bearings and the drum (1 kg)
; 9.81 N on its own, none of either on the other's. Spun up at 2000 deg/s2
; (34.9 rad/s2), the motor gives (10080 + 450000) g mm2 x 34.9 = 16.1 N mm,
; and the coupling passes the drum's 15.7 of it.
(import "std")
(gravity 0 -9.81m/s2 0)                     ; the shaft level, along z
(t-span 0 1s)
(body rotor (shape (move (cylinder-z 12 40) 0 0 20)) (attr mass 140g) (attr spin-inertia 10080g*mm2))
(body drum (shape (move (cylinder-z 30 50) 0 0 80)) (attr mass 1kg) (attr spin-inertia 450000g*mm2))
(assembly (hoist (a 0))
  (instance rotor rotor (at) (turn z a) (effort-limits -40N*mm 40N*mm))
  (instance drum drum (at) (turn z a))        ; on a joint of its own, on the motor's axis
  (relate rotor drum (shaft-coupling)))        ; std's: torque alone, about the rotor's z
(assembly root (instance h (hoist (* 1000 (/ t 1s) (/ t 1s)))))
(require motor-bearings (value (nth (reaction root/h/rotor (at)) 1) < 1.4N))   ; the rotor's 1.37 N alone
(require drum-bearings (value (nth (reaction root/h/drum (at)) 1) < 9.9N))     ; the drum's 9.81 N alone
(require passed (value (nth (tension root/h/rotor root/h/drum) 0) < 16N*mm))   ; the drum's 15.7 N mm
```

Its two lines are its torque each way, N mm (`(tension A B)` gives them
as torques, `ink effort` as `torques`), one of them 0. Both ends ride a
turn of their own on the lines' axis (to 1e-9 of its direction, and
1e-6 mm, as far as P is from the joint's origin, off it), the joints
turning as one (an end turned over, its z down the other's, turns by
the negated angle); else its torques, and every reaction it reaches,
are refused, saying which: an end on a slide or on no joint, an axis off
or tilted from the other's (a misaligned pair pushes on its bearings,
which it does not give), or a ratio. It passes its torque whole, both
ends turning as one with nothing between them to hold a loss: it takes
no efficiency, no pretension and no stiffness (each an error), and no
effort rests on its torques. Placing the drum on the rotor's frame
instead gives the same effort and the two joints' load as one.

**Loops.** A closed loop (a four-bar, a slider-crank, a servo's horn and a
link lifting a lid) is written as joints, and closed by a relation. Each
link rides a joint: one is the actuator's, the others passive, each
passive joint's motion the loop's closed form of the actuator's
coordinate (the mechanism has that one coordinate, and every part's place
is a formula of it). One joint of the loop is left out, and written
instead as what it is, a relation whose lines push as they pull:

- a pin, where two parts turn on one another: two lines through its
  centre, across its axis;
- a rigid link pinned at each end, of no mass: one line through its two
  pins.

A lid lifted by a servo's horn and a 31 mm link, the link the line that
closes the loop:

<!-- example examples/lid-link.ink -->
```lisp
; A servo's horn and a 31 mm link lift a lid: a closed loop, the servo's
; shaft, the horn's tip, the lug on the lid and the lid's hinge. The lid's
; angle is the loop's closed form of the servo's, and the link is a line
; between its two pins that pushes as it pulls: it closes the loop.
; By hand, as the lid starts level (the servo at -45 deg): its 1.47 N, 60 mm
; from the hinge, is 88.3 N mm about it; the link's line passes 39.7 mm from
; the hinge, so it pushes with 2.22 N on each of its pins; the hinge holds
; the 0.78 N left, and the servo 21.0 N mm.
; ink require examples/lid-link.ink: each holds over the lift.
(import "std")
(gravity 0 -9.81m/s2 0)
(t-span 0 1s)
(def sx 28) (def sy -22)                    ; the servo's shaft from the hinge, mm
(def arm 12) (def along 40) (def rod 31)    ; the horn, the lug along the lid, the link
(body horn (shape (move (box 12 4 3) 6 0 0)) (attr mass 2g) (frame tip (at (move arm 0 0))))
(body lid (shape (move (box 120 3 80) 60 0 0)) (attr mass 150g) (frame lug (at (move along 0 0))))
; the horn's tip at the servo's angle a (deg), and the lid's angle there (rad):
; the triangle of the hinge, the tip and the lug
(fn kx (a) (+ sx (* arm (cos (deg->rad a)))))
(fn ky (a) (+ sy (* arm (sin (deg->rad a)))))
(fn far (a) (sqrt (+ (square (kx a)) (square (ky a)))))
(fn lift (a) (+ (atan2 (ky a) (kx a)) (acos (/ (- (+ (* along along) (square (far a))) (* rod rod)) (* 2 along (far a))))))
(assembly (flap (a 0))
  (instance horn horn (at (move sx sy 0)) (turn z a) (effort-limits -40N*mm 40N*mm))   ; the servo
  (instance lid lid (at) (turn z (rad->deg (lift a))))                                 ; its hinge
  (relate horn lid (pin-link (get (frame-of horn tip) "origin") (get (frame-of lid lug) "origin"))))
(def s (/ t 1s))
(def swing (- (* 105 s s s (+ 10 (* s (- (* 6 s) 15)))) 45))                           ; -45 to 60 deg in a second, from rest to rest
(assembly root (instance e (flap swing)))
(def hinge (reaction root/e/lid (at)))
(require hinge-load (value (norm (vec (nth hinge 0) (nth hinge 1))) < 1N))              ; 0.78 N as it starts
(require link-load (value (nth (tension root/e/horn root/e/lid) 0) > -2.5N))            ; it pushes (below 0) with 2.22 N
```

<!-- run -->
```sh
ink require examples/lid-link.ink
```

```json
{"counts": {"yes": 3},
 "requirements": [{"name": "hinge-load", "verdict": "yes", "value": 0.80},
                  {"name": "link-load", "verdict": "yes", "value": -2.28},
                  {"name": "effort-limits:root/e/horn", "verdict": "yes", "value": 13.3}]}
```

`ink effort examples/lid-link.ink --t 0` gives the hand calculation: the
servo's 20.97 N mm, the link's `tensions` [-2.224] and the hinge's
(-0.258, -0.736) N. Without the relation the lid moves with the horn and
is not on it: its hinge's load is refused (Reactions), and `ink require`
says no part between them is in the model.

A link's line is `(vec "link" P U)` in a relation's `(couple LINES 0)`:
it passes a force T along U on B at P, and its opposite on A, T of either
sign (above 0 it pulls B along U; a link written from its pin Q on B
toward its pin P on A is in tension above 0 and pushes below). A
coupling's lines are all links' or none. A link's line is a joint, not a
transmission: it takes no pretension (0), no efficiency and no stiffness
(each an error), loses nothing, and `(tension A B)` gives its lines'
forces, signed, in their order (a pin's along its two lines). std's
`(pin F)` closes a loop at a frame F: A and B turn about F's z through
its origin, and the pin's two lines are the force on B along F's x and
along its y; `(pin-link P Q)` is a rigid link pinned at P on A and at Q
on B, one line written from Q toward P that pushes as it pulls. A file's
own definition of the name still shadows std's.

```lisp fragment
; A four-bar: the coupler on a joint on the crank's pin, pinned to the rocker.
(assembly (fourbar (p 0))
  (instance crank crank (at) (turn z p) (effort-limits -1N*m 1N*m))
  (instance coupler coupler (frame-of crank pin) (turn z (- (rad->deg (th3 p)) p)))
  (instance rocker rocker (at (move d 0 0)) (turn z (rad->deg (th4 p))))
  (relate coupler rocker (pin (frame-of rocker pin))))
```

A link with a mass that matters is a body: on a joint on one of its
pins, pinned at the other (a connecting rod on its crank's pin, pinned
to its piston). A pin holds across its axis alone: what its part needs
along the axis, and about the other two, is its own joint's. A pushrod
with a ball at each end is one link's line between them, in any
direction: a spatial loop is written the same way.

What the model then finds, at each moment: each passive joint of the
loop passes nothing along its own motion, so what its bodies need there
is the closure's to supply. Those balances give the links' forces; each
joint's reaction is then its own (the closure's forces left out of it, as
any coupling's are), and the actuator's effort is the loop's whole need
along its coordinate. The effort does not rest on the closure's forces:
it is the same with the relation and without. A closure's forces are as
good as the masses they rest on, and carry their band as any tension
does. Where a body's mass, moved within its measure, would leave the
balances with no forces that meet them (two passive joints reading one
link, held still only while two weights agree), the band has no bound.
Balances that barely tell a loop's forces apart read each to the
rounding of the terms that cancel to it, not to a share of what is left.
The forces are solved from the balances themselves (their singular
values), not from their squares, so such balances cost their looseness
once; what each force is read to is in the band of every joint its line
loads, and of every loss it sets.
As a rated part's fact, `tension` on a closure's part is the size
of the force its lines pass together (a pin's two lines are one force's
components).

A closure is checked against the placements at every moment: its two
parts, where a line joins them, must move as one along it, to 1e-9 of
their motion, along each coordinate and over t, and go on doing so (the
rate over t of their speed apart along it is held to 1e-9 too: two parts
whose speeds along the line only cross at a moment close there in speed
and not in acceleration, and their forces are no mechanism's). So the
passive joints' formulas must be the loop's closed form. Where they are
not (the other branch, a rounded length, a formula of t beside the
coordinate), the loop does not close, and the closure's forces, the
reactions they reach and the efforts along its coordinates are refused,
saying by how much. Each part's motion is read where the line passes
nearest its frame: a line's P may be any point on it, and may slide along
it as t goes, and the check and what it is held to are the same for
each. The line is the one its numbers give, to their last bit: its
forces, its moments about each joint and whether a pose is a dead point
are the same wherever along it P is written (2⁵² mm along it as at its
foot), however fast P slides, and wherever the joint stands from the
world's origin: a line through a pivot turns it by nothing, 2⁵² mm out
as at the origin. Where a part's eye is drilled is its shape's to claim.

Refused, as `unknown` saying which, a share never guessed:

- A redundant loop: more lines than the passive joints' balances fix (two
  links in parallel between one pair of parts, a parallelogram's second
  coupler). They share by their stiffness, which the model does not
  give. Its efforts are refused with it: at one moment it cannot be told
  from a dead point. A link in any share of a tension the balances leave
  free is redundant too, however small the share (a belt's pretension
  passing a ten-millionth of itself through a link) and however loosely
  the balances fix the rest: a link is fixed only where its share is none
  to the last bits of what the balances leave free, read back from the
  balances themselves, so one they fix outright is fixed however loosely
  they fix the rest. A pretension installs a belt's tension, never a
  link's force.
- A dead point: the links in line (a rod along its crank, a coupler along
  the crank that should turn it), where a force along them moves nothing,
  the rates of the closed form are not defined, and no force is fixed.
  Refused where the balances fix a direction to under 1e-5 of the others,
  or read a line through an arm under a millionth of its reach: how far
  from the joint's axis the line runs, where it passes nearest the axis
  and nearest each part it joins (the line's own, wherever along it P is
  written). Nearer than that the closed form's own rates fail the
  closure's check. A step
  holding such a moment is `unknown`; a motion that stays clear is read,
  the forces near a dead point as large as they are.

A loop's efforts are read at their moments, not bounded between them
(Steps), and `motion.basis` says so. In modes a link's line is rigid,
and the loop rings as one on its drive's stiffness; at a dead point the
line holds nothing to first order and the loop has two ways on, each
with its own inertia, so no frequency is given (a pin between two
pivots off their line is a rigid triangle, not a dead point). A
simulation steps
the loop's one coordinate, the passive joints following their closed
form, and stops at a dead point (Simulation).

A relation's `(couple LINES T0 [E [EB]])` (IR.md: Assemblies, Relations)
is what A and B exert on each other: each line `(vec P U [H [L [K]]])`, P
a point on it and U its direction, pulls B along U and A the other way
with a tension T >= 0 and a moment H T about U (H, mm, its pitch: a
screw's lead / 2 pi), L its length, K its stiffness (N per mm its ends
draw apart; not given, rigid), in the relating assembly's coordinates.
A torque-only line `(vec "torque" P U)` turns B about the axis through P
along U, and A the other way, by a torque T >= 0 (N mm) with no force: a
coupling's lines are all such or none (Shaft couplings). A link's line
`(vec "link" P U)` passes a force T of either sign along U (Loops).
std's `(tensile-stiffness EA)` (EA a force, its unit said, 16903N: a belt
maker's tension for 0.1% elongation, times 1000) makes each line a spring of K = EA / L (a line
with no length, or one stating its K, is then an error). A is the input
(the motor's side). std's kinds give a belt's or chain's two spans (outer
tangents of the pitch circles about each frame's z), one span of a belt
routed round several parts (std's `belt-route-span`), a gear mesh's two
lines of action through the pitch point at pa, and a screw's axis either
way at pitch lead / 2 pi. Each line must do no work along any coordinate
(its ends move alike along it, to 1e-3 of their motion's terms, each
joint's alone among them: a bevel pinion spun on an arm about their apex,
its arm's turning and its own spin cancelling at its teeth, to 1e-3 of
those); else the coupling does not match the joints' motion (a crossed
belt written open, a ratio's or lead's sign), and its tensions are
refused, naming the line and the coordinate.

**Tensions.** A passive joint carrying one end of a coupling passes
nothing along its motion: what its bodies need along it is the lines'
pull. Those balances, solved at each moment, give the tensions; a tension
they leave free (a belt's spans, a gear's two flanks) is set as installed.
It is set on every line it reaches: a pinion's two flanks drawn a
ten-millionth apart in arm pass that share of their preload to the shaft
coupling beside them, which takes it, its own lines then set again for
it. A share over a millionth of another set's, or on a line no
pretension sets, is refused, as is a loss read through such a share.
A plain T0 is installed and locked (Gates' Light Power & Precision
manual, V.D): the spans' tensions less T0, weighted by length, sum to 0,
so two equal spans carry T0 ± half the torque over the pitch radius, and
a span that would push goes slack at 0. `(held T0)` is a constant-force
tensioner: the slack span keeps T0, the tight one T0 plus the torque over
the radius. A chain's slack span pulls with none. A gear's tooth force is
the torque over the pitch radius along the tangent, with Ft tan pa
separating them (a bevel's at its mean radius, AGMA 2003); a screw's
thrust is the nut's force. `(tension A B)` is `(vec T ...)` in its lines'
order; of a belt round two pulleys written as two runs, the run from A
to B, then the one back. Its tight side, as a `belt-drive`'s, is
`(max (nth (tension A B) 0) (nth (tension A B) 1))`. `ink effort` gives each
coupling's `tensions`, at a moment or where its tightest line peaks.

A claim reading them is `unknown`, saying which, where a line no balance
reads (two actuators driving one train), where the balances cannot all
hold (a part rigidly driving a joint through no declared coupling: place
it on its driver's frame), where a tension is left free beyond the
pretension (two belts in parallel), where a line would push, where a
balance's coordinate moves with no actuator supplying it, or where a
coupling of its train passes power and gives no efficiency (its loss is
in the tensions: Efficiency). A train is the couplings whose tensions rest
on one another's (a balance reads both, or they share a part): a balance
of one train refuses no other's, and machines sharing no coupling stand
apart. A fixed-effort drive is checked against the effort the prescribed
motion requires. If they differ, its effort claim reports the mismatch
and a tension or reaction depending on that balance is undecided; where
they differ within the rounding of the drive's load, its effort claim is
unknown, and a tension or reaction resting on that motion is read to the
shortfall's share of its own rounding either way besides. Every tension
and reaction is read to its rounding either way: of what it sums, and
what each balance's rounding moves it by through the couplings' lines and
frictions (two opposed 1e18 N loads on a gear beside a 50 N mm torque
read its mesh's tension, and a reaction that tension reaches, as if the
torque were not there). A value claim holds where it holds over that
band, and is undecided where its margin is within it. A belt's own material lying on its spans and wraps is in the
balances (Reactions), a span's tension its mean along it. What else moves
with a balancing joint's coordinate that no actuated or balancing joint
carries (a coupler on a belt-driven crank, a deck sliding beside a
screw's nut) is left out of the tensions, and `unseparated` names it. A
loss resting on them can be off by at most its worst efficiency's share
of what those bodies need (each stage's worst, multiplied along the stages
moving it): an effort claim is decided only where its margin passes that
(`loss_bound`). A group spinning under a balancing joint with a
departure from round (a keyed pulley, a set screw's hole) is read at rest
as any group is (Steps), with its band carried through the balances: its
moment along the joint's axis, the part along its own spin's axis at most
what its weight across that axis and the turning of its frame give (none
in a steady spin under gravity along the shaft), and its force's moment
about the joint's axis, move what the joint needs; the tensions are linear
in that, the belt's slackening moving them by no more than a span moves;
each loss moves by at most its share of the moment entering it, as
Efficiency charges it, whichever way the power then flows, the losses of
the stages it drives added; and the reactions and efforts by what those
tensions and losses move. A routed belt's loss at a joint moving several
of its parts (a carriage pulling two idlers' axles) is shared among them
by the sizes of their pulls, which the departure moves: shares of pulls
summing to P that move by D in all move by at most 2 D / P in all, so
its friction moves what any one part's whole friction moves, by its own
move, and by that share of itself besides. A claim on a tension, a
reaction or an effort holds where it holds over that band and the band
its measured masses leave added, and fails where it fails over the
measured masses' band at the real value. That band is carried the same
way: what the measures move the joints' needs moves each loss by its
share, so an effort's band holds what a body a balancing joint carries
moves its coupling's friction by, even where it moves no coordinate's
effort (a lump turned back on its spindle so it stands still); a loss
where power leaves throughout the band moves by none. A tension's and a
reaction's band hold the losses' moves too: each friction's wrench on
what bears it, and what it moves the tensions by through the needs (a
belt between equal pulleys moves its bearing across its spans by its
friction alone). A loss's share of another's is read from the tensions'
slopes, exact: their least-norm part, and each set's lift as the line or
stretch taking it there moves it (a tensioner's least line kept at its
pretension, a locked belt's slack span at 0). A site's moment is its
lines' where the losses it carries take the needs (those of the stages
feeding it, not its own stage's nor one charged unfed), on the line or
stretch taking each lift there: a span those losses slacken charges
nothing, though taut without them, and a tensioner's switch moves no loss
by a step (read where every loss took the needs, a stepped pulley's
carriage's stepped by 300 N there). Where the band may reach a switch,
the slope's change there is carried with it, and whatever more that moves
the losses by may reach another. A
one-way line no set tightens (a standalone `belt-span`) that the band
may take to 0 would push there, its tensions refused, as the ideal
couplings give them or with the losses in: every tension, a reaction a
coupling reaches, and an effort through a lossy coupling, are then
unknown at that moment. A coupling giving no efficiency
has no loss to move: the band moves its tensions as a lossless one's.
Where read round it passes no power, it passes some wherever the band can
move what it turns on: a moving end's moment along its joint off 0 (a
routed belt's part's, past 0 against its joint's motion), or a tension
of one whose loss is on no carrier's frame. There what rests on its loss
is unknown, as where it passes power read round; a coupling the
departure does not reach is read as it is. What a body's measure leaves
unknown of its departure is carried through the balances so too, at
every moment, and passes power so too.

**Reactions.** A reaction leaves out the lines and frictions of a
coupling on what its path carries: a belt-driven shaft's joint passes no
torque, its bearings carry the belt's pull; a carriage a belt is clamped
to carries the belt's line; a motor's shaft passes its effort, the loss
among it; a shaft coupling's two joints each carry their own bodies' load,
the driven one passing nothing along its axis. What moves with a coupling's part through accounted joints is
separated, and so is it from a part on what such a joint carries that no
coupling reaches (a servo bolted to a belted carriage: the belt pulls the
carriage, so the servo's reaction is its own bodies'); the rest stays in
`moves_with`.

**Side load on a motor shaft.** With dynamics, `ink check --stage proof`
reports `shaft_load` for what each turning motor carries. It reads the
reaction at the flange, including a written force or a cable on a drum.
A reaction can show an overload even if the shaft between the mounted
parts cannot be checked. In that case a smaller reaction leaves the
answer open. The proof keeps the worst shaft result across the given
inputs and the listed parameter cases and names the case that set it.
For one rigid attachment, with at most one force at its origin and no
applied couple, Ink bounds bending along the shaft by the flange bending
plus the transverse force times the attachment's farthest reach. That
reach must also fit inside the rated distance. Multiple attachments can
hide opposing pulls, so the flange reaction alone cannot clear them.
When a motor has no radial rating and carries only attachment weight,
Ink groups those shafts in one question under `not_checked`. For rated
motors it calls out weight above a quarter of the limit in the headline.

Seat the wheel on the shaft frame and state the
installed tension. A wheel turned on a separate joint, even on the same
axis, does not tell Ink that the motor carries its load. A transmission
drawn only as parts with catalog geometry also leaves the pull unknown.
The motor record gives `mechanical.max-radial-load-N` at
`mechanical.max-radial-load-offset-mm` from its mounting face or, for a
foot-mounted motor, its `shaft-shoulder` frame. Ink adds
the installed pulls of all runs on that shaft as vectors, and their
moments about the flange. For a cable it uses the direction and point
where the run leaves the drum. The peak includes the possible pull of
an off-centre mass. An upper estimate alone cannot establish an overload.
A set screw seated in the pulley moves with it and its mass still counts.
The radial check covers sideways force and bending. A twist about the
shaft and thrust along its centreline do not bend it. Torque and axial
thrust have separate limits.
Opposing pulls can cancel at the flange but
load the shaft between wheels. If the shear or bending there exceeds
the published load or its moment, the check stays open even when the
flange loads fit. Ink also checks the joint's reaction at the
motion's sampled moments, an estimate between them. A pull within the
limit, no farther out and within the rated bending moment, is a yes by
estimate. A load exceeding both force and bending together fails even
if it is already present at installation. Other cases stay open in
`not_checked`. One published point gives no rating curve. A motor's
`mechanical.radial-load-reference` can give a figure from related
motors for comparison only. It cannot pass or fail a check.

A line with a length (a belt's span) meets an end that turns within
that wheel's width along its axis: one drawn more than a millimetre past
its faces is refused, saying where (a belt beside its pulley).

**A study's load from the motion.** A study's `(force ...)` or
`(torque ...)` may read what the model works out, a reaction or a
tension, with params; nothing is typed, and the study follows the
design:

```lisp fragment
(def shaft (reaction root/x/m/rotor))             ; the belt's pull on the motor's shaft
(study hold ... (load belt (force (nth shaft 0) (nth shaft 1) 0N) (region screw-rings)))
```

It is a number when the study is asked, not when the file loads. A
claim on the study answers for the whole motion, and no better than it
would for any part of it. `ink require` reads the model's loads at the
span's ends and the middle of each step the model's own answers are read
at, which follow how fast its motion and loads change (above; 64 even
steps where nothing chooses any). A step the model does not follow (a
load that swings faster than its finest step, a jump) leaves the claim
not settled, saying where: a yes at the moments read says nothing of it.
A static elastic study's
deflection and stress fields are linear in its loads, and every moment's
loads are a weighted sum of a few moments': as many as the loads have
independent directions over the motion (one for a pull that only grows
and shrinks, six at most for one force and torque; one more where a
typed load or gravity acts too, which every moment holds once). The
study is run at those few moments, at once where memory leaves room,
and each moment's fields are that sum of those runs'. The claim is then
decided at every moment whose loads differ, each as a run of its own
would be: its value, the stress by the supports that it leaves out, its
read's error, a sharp corner, and its own comparison of three grids.
Where the model's loads are all that drive the study and every moment's
are one moment's times a number (a pull that only grows and shrinks), the
response is that moment's times the number and every size a claim reads
is largest where the number is: the claim is decided there, and where it
is most negative, not at each moment.
What the model gives only within a band (a reaction of a spinning body
read round within what its measure is known to; a value whose own
measure leaves an error) is carried into the answer: each load is that
value times a number, so the answer moves by the band's share of the
study's response to that value alone, itself a sum of the runs (one more
run where no moment's loads lie along it). The claim holds where it holds
over that band and is not settled where the band crosses its bound,
saying the band comes from what the model gives. No band is dropped for
its size.
The answer is the least favourable moment's: a no before a not settled
before a yes. A smaller load in a direction the part bears worse is so
counted exactly.

A buckling factor is not a sum, and is bounded instead: one over it
grows no faster than the loads add, so a moment's is at least one over
the sum of each run's share, the runs' loads reversed where a weight is
negative (those runs solve their buckling both ways). A moment whose
bound reaches 1 is not settled, saying the bound; the runs' own moments
keep their own factors. A part cut at a mirror has no bound, and is not
settled over a motion.

Only the model's loads may change over the motion. Where anything else
in the study follows `t` or the motion (a pressure, a material, a
support's move, a region, the shape), a moment is no sum of others, and
the claim is not settled, saying so. A load is taken as a sum of the
picked moments' where it differs from one by under a billionth of the
largest (the rounding of the model's numbers). Between the moments read
nothing is bounded, and the answer says so. A metric that is not linear
in the loads (a buckling factor, a frequency, a compliance) is given at
the one moment the loads are largest together and is not settled over a
motion, saying why. `ink solve` shows one run, at that moment
(`run_with`). What the model cannot give (no gravity, a body with no
mass) refuses the study with what is missing.

**The books.** `ink require` adds up its own accounting from the numbers
it has worked out, at every moment read, and an answer whose books do
not balance is not a yes (`books_do_not_balance`, saying which part, how
much and which way): the shares handed to a joint's supports, summed in
the world, against the joint's reaction, force and moment; each
support's offered load against every share any joint gave it (a bearing
named as holding two shafts carries both); and the power the actuators
supply against the rate of work the motion takes along its coordinates
(equal with no efficiency stated, no less with one). And each joint's
own balance, added up apart from how its reaction was found: the weight
of every body it carries, the loads written on them, what couplings pull
on them with from outside, and the rate of change of their linear
momentum (from the masses and velocities of their centres), against the
reaction's force, at up to 33 of the moments. For the moment balance,
hold the joint frame's origin fixed at its position at the checked
instant. The reaction, weights, loads and coupling pulls about that
point must account for the rate of change of angular momentum. Ink
measures that rate using the carried bodies' centre velocities, angular
velocities and oriented inertias a little
before and after the instant. `books_balanced` counts the force and
moment checks. The balance check skips a joint that carries a belt
counted along its path, a part a carried belt lies on, or a body whose
shape moves. At a span endpoint it measures the rate from inside the
span. It skips a sample if a body's pose change disagrees with its
sampled velocities, if the momentum differences disagree across the
instant or on halving the time step, or if the balance cannot be
evaluated with finite values.

**Efficiency.** E is the share of the power A gives that B receives, EB
of what B gives that A receives (default E). A screw's EB is by default
2 − 1/E, a first-order approximation. With EB at or below zero the model
self-locks. With EB negative the motor drives a load down. What leaves is
that share of what enters, whichever end is written first (E where power
enters by A, EB by B): a screw's drive torque is F lead / (2 pi E) and
back-driven F lead EB / (2 pi) (Rexroth, screw assemblies, eq. 9 and 10).

**Verify locking with the screw supplier** before relying on it. Forward
efficiency alone cannot establish that a real screw locks. For example,
at E = 0.45 the default gives EB = −0.222, while a square thread with
8 mm lead and 7 mm pitch diameter can give EB ≈ +0.049. Give the reverse
efficiency explicitly with `(lead-screw LEAD E EB)` when known. With
only E, Ink reports the frictionless holding effort and leaves a motor
limit that needs the estimated locking effect undecided. A motor that
can hold without that help can still pass.

At a prescribed fixed pose, let W be the signed torque F lead / (2 pi).
This calculation requires a thread without preload. Opposing preloads
can cancel in the net thrust F while both contacts contribute friction.
Static friction permits any torque between EB W and W / E. For EB at
or below zero this includes zero for either sign of W. Ink checks
`effort-limits` using that balance when the author gives such an EB
and one motor directly turns one screw with its nut on a passive slide.
The thread carries the full thrust. The motor still supplies any separate
shaft torque. If this balance exceeds a limit, the limit stays open
unless every balance exceeds it.

This requires a fixed drive and constant inputs, including loads and
efficiency. Another axis can move independently. A momentary stop
during travel, shared drives and trains with several stages receive no
such credit. A holding effort alone establishes no operating motion.

The reported peak, RMS and joint reactions use the balance in `assumes`.
Actual static torque depends on how the mechanism came to rest. The
motor's `loss_open.effort` gives the range. RMS and torque ratings and
reaction checks allow for that range, even when zero motor torque can
hold the load. For example, 300 N on an 8 mm lead at E = 0.4 and
EB = −0.5 allows about −191 to +955 N mm of thread torque. A guide
rated for 100 N mm therefore remains undecided.

With a separate shaft coupling the motor and shaft torques stay open.
The passive slide can still give a guide load. At a fixed pose with
constant inputs, if only the screw acts across the slide and a single
coaxial coupling transmits torque alone, the nut's thrust sets the
range of thread torque above. Ink allows for the whole range when it
shares the load among the guide blocks. The shafts and nut may ride
the same translating stages. The result is an estimate, including when
Ink infers EB from E.

Missing efficiency, changing inputs, shared thrust or other transmission
stages can leave the guide torque open. A belt or gear can also leave
the line tension and bearing forces undecided. The screw's axial thrust
can still be known.

The loss is friction where something turns in the lines: a wheel, a drum,
a pinion or a screw. A part the lines are clamped or tied to (a carriage
on a belt, a load on a cord, a lid on its strap), a slide carrying a
wheel's axle (a gantry pulling its idlers) and a rack slip on nothing:
the lines balance such a part's own load whole, whichever way power
passes, and E is not in it. A 1.7 kg carriage at 2.134 m/s2 has 3.628 N
between its two spans speeding up and braking alike, a rack's teeth carry
its whole load, and a cord a hung one's whole weight, raised, held or let
down. Speeding up, the motor gives that over E at its pulley; braking,
the wheels lose 1 − E of it and the motor holds back the rest. What a
clamped part gives is lost at the wheels its belt runs on, each by its
tighter side's pull times its speed, less what the wheel gives itself: a
wheel whose lines are slack, or that barely turns, loses little, and none
loses more than 1 − E of what its lines pass. (Where two coordinates move
the belt at once, as a CoreXY's, by the least moments that do the work along
each.) What a slide with a drive of its own gives is lost at the wheels no drive holds.
A wheel loses in its own bearing: no guide that carries it, or that its
lines are tied to, feels a moment of it.
Where the wheels' lines pass less than the loss they are to take, or none
turns, the train's tensions and reactions are not settled, saying so; its
drives' efforts, which do not rest on where it is lost, are. Between two
wheels statics does not say which loses: it is charged to the one power
enters by, so the lines between them carry what leaves. They may carry up
to what enters, 1 / E as much: allow for it where a belt's tight side or
a tooth's load is close. A belt passes E of all the power that enters
it, by however many parts: a motor of 10 mm raising a 10 kg cab as its
9.9 kg counterweight comes down, 0.8, needs 10 mm x (98.1 / 0.8 - 97.119)
N = 255.06 N mm. Where one turning part carries some of its wheels and the
others stand or turn about that part's axis (a hub on the ground, an elbow
and an idler on the arm), what enters is what that part sees: a held 20 mm
hub belted at 0.8 to a 10 mm elbow carrying 1000 N mm asks 1500 N mm of the
arm, 500 of it lost at the hub. Two cases are refused, under an efficiency
other than 1, their loss not found: a routed belt whose wheels no one
turning part's frame holds so (wheels on two arms, or an arm carrying a
pulley and a slide past a drum on the ground beside its axis); and one that
a sliding part with no drive of its own carries some wheels of past two
others, that part held by another belt or moving apart from them (a
CoreXY's gantry), but where it stands and its motors alone give power. No
effort, tension or reaction of their trains is given, and no claim on one
holds. For an answer, give the belt an efficiency of 1 and write its
loss as a load on a wheel it passes, against its turn on the part that
carries it: 1/E − 1 of the power it then gives all it moves, or 1 − E of
what it is given where a drive holds that back and with this load still
does, over the wheel's speed. Put the opposite torque on that part where
it moves: it is what holds the wheel. A CoreXY's motors are the
simplest: its gantry moved straight against F asks F R / 2 of each with
nothing lost, and 1/E − 1 of that on each motor as its belt's loss makes
the F R / 2E it takes. Where a
turning joint carries a wheel of a drive between two parts and what is
tied to its lines or slides gives the power (a cord tied to the ground,
its drum on an arm; a rack sliding on an arm), the efforts are right and
the tensions and reactions are refused. A single coupling's
loss is on the power through each
end's own joint. Where a joint that moves carries one end's axle and not
the other's, that power is the parts' motion in the carrier's frame
(Willis's), where the lines do no work as in the world's: the end it
carries moves there by its own joint, the other by its own motion less
the carrier's, held or along the carrier's motion (a sun held still, or
coaxial with a turning carrier; a span's clamp, or a rack sliding beside
a carriage), the carriers both ends ride aside (a pinion on a carriage on
a turning arm, its rack on the arm), and the loss is charged there: a
0.98 mesh on a carrier driven round a held sun needs 1010.2 N mm where
the ideal is 1000; a pulley on a carriage rolling along a span clamped at
its far end, 0.95, a 200 N mm drag on it at 10 rad/s, needs 2000 / 0.95 N
mm/s from the carriage, and rolled back the drag driving it, the carriage
gets 0.95 of the 2000. Where no one carrier's frame moves each end by one
joint (a part on each of two carriers, or on two its partner does not
ride; a pulley turning on a fixed axis belted to one on a carriage, which
slides back across its turning in the carriage's frame), the loss is not
found: such a coupling with an efficiency under 1 is taken as one that
gives none, its efforts the least the motion needs and said as assumed,
the reactions and tensions resting on it not settled; one giving none
passes power so wherever its lines pull, though neither end turns on its
own joint (wheels held still on two turning arms, belted, pass the arms'
power as a parallelogram's coupler). A routed belt loses as one: its
spans giving different efficiencies, or some none, are refused. A routed
belt's (one mode of `belt-span`s) on the power each part gives it along
each joint moving it, its own and those carrying that (a gantry's slide
pulling its idlers' axles), but one moving every part of it. What a
clamped part or an axle gives is lost at the wheels that take it, each by
the share the part's pull sends it. The friction is the actuators' to
supply, and the parts': it is in the reactions carrying the part it acts
on (a motor's shaft passes its effort), and where that part's joint
balances couplings' tensions (an intermediate shaft, a passive output
driving back), in its balance, so the stage driving it carries it, in its
efforts and its tensions: each stage's loss is on the power entering it,
its tensions what passes through it, and stages in series multiply,
either way power flows (two 0.5 meshes lifting need the ideal torque over
0.25, the first's tooth force twice its ideal one; lowering, the motor
brakes 0.25 of it). Where a friction's pair moves the balance of another
joint than its own (a sun's, at its planet's axle, the carrier's), the
stages that balance reads carry it too, so meshes sharing a planet and
its carrier multiply as well: a sun driving a carrier round a held ring
(20, 20 and 60 teeth) through two 0.98 meshes, 1000 N mm on the carrier,
needs 1000 / (1 + 3 x 0.98^2) = 257.652 N mm, and driven back holds 1000
/ (1 + 3 / 0.98^2) = 242.501. A friction in a joint's own balance whose
pair moves another is in both: a second train's sun riding the first's
shaft is paired at its planet's axle on the second carrier, whose ring's
mesh carries it. Each balance a friction moves is carried by every stage
reading it, however many meet there: the balances fix every tension (a
tension they leave free, two belts in parallel, is refused, above), so
the stages meeting in a joint pass power in series through it. Two
planetary trains in series, the first's carrier carrying the second's
sun, multiply: at 0.6 a mesh, driven back by 1000 N mm on the second
carrier, the first sun holds 1000 / (1 + 3 / 0.6^2)^2 = 11.480 N mm;
turned the other way round, the first's carrier driving its sun into the
second's, the carrier needs 1000 (1 + 3 / 0.6^2) / (1 + 3 x 0.6^2) =
4487.179. Three meshes meeting at a planet multiply alike (a Wolfrom
train, 58:1 at 0.85 a mesh, needs 103.339 N mm for 1000, and driven back
self-locks). Once the way power passes each stage is known its friction
is linear in the others': they are solved at once, and the ways found
again until they agree. A routed belt's part passes its loss on alike:
two reductions of 4 at 0.8, the first written run by run round an idler,
driven back by 1600 N mm, hold 64 N mm at the motor.

**Which joint carries the friction?** The force or moment on one part
has an equal and opposite reaction on its partner. For a screw the
thread applies a moment about the axis to both screw and nut. When
raising a load F, the nut's guide resists F lead / (2 pi E).
When lowering it, the guide resists F lead EB / (2 pi). The thrust
is F either way.

For other couplings Ink puts the loss on the driven or driving joint,
measured in its carrier's frame. Even a fixed sun gear turns backwards
in the carrier's frame. Ink chooses the smallest reaction that balances
the friction without also charging the carrier for the lost power.

- A pinion can apply a moment to a rack. In a bevel pair the wheel
  takes a moment about the driver's axis.
- On parallel shafts a distance C apart, a friction moment M puts a
  force M/C on each bearing, perpendicular to the line of centres,
  at the height of the drive. A belt transmitting 1000 N mm at 0.9
  efficiency across 100 mm adds 1.11 N. A planet driving a fixed sun
  at 0.98 balances its 10 N mm loss at the carrier's axis, leaving
  990 N mm at the carrier. Applying the moment again about the moving
  planet's own axis would count it twice. Efficiency alone cannot tell
  how much sliding friction acts along the line of centres.
- A single run of cord, belt or chain pulls only along its length.
  The drum's bearing takes the loss when the far end is fixed or the
  arm carrying it is stationary. For a routed belt there may be several
  supports. Ink reports when it leaves the reaction at those supports
  out. Where several idlers share a joint, as on a gantry, Ink divides
  the loss in proportion to each idler's pull along that joint.
- Two slides moving together on one line or two wheels on one axle
  have no relative motion at the coupling. No power is lost there,
  whatever efficiency is specified.

**A wheel on a turning arm.** If the drum turns the same way relative
to both its bearing and the arm carrying the other wheel, efficiency
alone cannot tell how the bearing and arm share the loss. The reported
value puts the loss on the arm. For a limit on joint reaction, tension,
motor effort or RMS effort, Ink considers the range. It reports a pass
only if every split passes and a failure only if every split fails.
Otherwise it reports `unknown`, even at a single instant.

For example, when a belt drives an elbow, one loss can change the pull
that sets another loss. Ink considers up to six interacting losses
together, including splits where power reverses in another coupling.
If more than six interact, or several reverse power in different
couplings, Ink leaves the affected readings unbounded.

A coupling giving no efficiency passes none only where its lines carry
exactly none, without the losses and with them, no balance rounds that
reaches them (its own, or through another stage: an output's loads
summing to 50 N mm, rounded to 0, reach the mesh driving the rack that
drives it), no body's measure moves them, and no body moving with its
train's coordinates is left out of the balances (`unseparated`): a
moment that rounds to 0 (an idle belt's equal spans) is no proof, so it
passes power there.
A coupling giving no efficiency that passes power leaves the old effort
claim (`effort-limits`) `unknown`, and the reactions and tensions of its
train, which carry its friction; a requirement of ratings takes it as
lossless and says so once ("ASSUMING no loss in ..."), its efforts then
the least the motion can need. A synchronous belt drive's published bound
is "greater than 95%" (SDP/SI Technical Section, T-22).

### Ratings

A rated part's limits are its own (its `ratings`: CLAIMS.md), asked with
`(require NAME (within-ratings PATH))`. A design types no load: it says
how the machine is put together, and each rating is answered from the
model. A hoist: a geared stepper turns a drum that winds a cord, and two
bearings hold the drum. (The two imports stand for rated parts' import
paths, the 17HS19-1684S-PG5 geared stepper's and the 608ZZ bearing's:
`ink parts 17HS19-1684S-PG5` and `ink parts 608ZZ` give them where a
parts catalog is installed. With them every rating below answers yes.)

```lisp
(import "std")
(import "MOTOR.ink" as m)            ; a rated motor with a `drive`: a part library's geared stepper
(import "BEARING.ink" as b)          ; a rated bearing: a part library's deep-groove ball bearing
(gravity 0 -9.81m/s2 0)
(t-span 0 1.3s)
(param r 10mm)                       ; drum radius
(param v 0.1m/s)                     ; lift speed
(def rate (* (/ v r) 1rad))                               ; the drum's turning rate: a speed over a radius is radians a second
(def turned (trapezoid-position t (/ rate 0.3s) rate (* (/ 100mm r) 1rad)))   ; its angle at t

(body drum (shape (min (move (cylinder-z 4 110) 0 0 60) (move (cylinder-z r 60) 0 0 60))) (attr material "aluminum-6061"))
; what the bearings sit in: two plates bored for them, on a back plate
(body housing (shape (subtract (min (move (box 60 60 7) 0 0 38) (move (box 60 60 7) 0 0 118) (move (box 60 8 87) 0 34 78))
                               (cylinder-z 11 300)))
  (attr material "aluminum-6061"))
(assembly (hoist (angle 0))
  (instance housing housing)
  (instance motor (m.drive angle) (at (move 0 0 -2)))
  (instance ba b.bearing (at (move 0 0 38)) (fact required-life 5000h))
  (instance bb b.bearing (at (move 0 0 118)) (fact required-life 5000h))
  (instance drum drum (frame-of motor shaft))   ; on the motor's shaft: what the motor turns rides its frame
  (supports motor/rotor ba bb))                 ; what holds it: the two bearings
(assembly root (instance h (hoist turned)))
(load cord root/h/drum (force 0 -121.7N 0) (at (move r 0 78)))   ; the cord's pull, tangent to the drum
(require hoist-ok (within-ratings root/h))
```

Three things carry the answer, and each is said where the machine is
written:

- **What a motor turns rides its shaft.** The drum is placed on the
  motor's frame, `(frame-of motor shaft)`, so the rotor's joint carries
  it and its torque is the motor's. A drum on a joint of its own that
  reads the same angle moves with the rotor but is not on it: nothing
  says what joins them, and the load between them is refused, saying so,
  unless a shaft coupling relates them (Couplings): each joint then
  carries its own part, its bearings named for it.
- **What holds a joint's load is named:** `(supports PATH S ...)`, in
  the assembly with its own instances' paths (or at the top level, from
  root: `(supports root/h/motor/rotor root/h/ba root/h/bb)`). Each S is
  then given its share of PATH's reaction by statics (Supports), and
  PATH's own part carries none of it. A bearing nothing names has no
  load from the model, and its rating says to name it. A part on a
  joint needs no line: the joint holds it.
- **What moves is driven, and what is loaded is held.** A body on a
  joint of its own, moved by its own formula, is joined to nothing: the
  motor that should move it is charged nothing for it (`ink effort`'s
  `unpowered`), and `ink require` says so and is not all yes. Write its
  motion as a formula of what moves it (`(slide y (* r (/ angle 1rad)))`
  for what a drum winds) and relate the two by what is between them
  (`(relate drum weight (cord 10mm))`), or place it on that part's frame.
  The same is said of a part on a joint that does not move and is no
  actuator's, loaded along it, and of a load on a part on no joint.
- **What passes the force is in the model.** A joint moved by an
  actuator's coordinate, not riding its moving frame, that no relation
  reaches (a belt, a cord, a mesh) has nothing between it and the motor:
  the motor is charged for what it moves, but the part that would carry
  that force (its mass, tension, stiffness, losses and its own rating) is
  not checked. `ink require` names the joint and is not all yes. A joint
  that reads the coordinate through a loop is related by what closes the
  loop, a pinned link or a pin (Loops): the link is the part between.
- **The loads applied are loads:** `(load ...)`, `(gravity ...)`.

A belt axis, the machine most often built first: a stepper turns a
20-tooth GT2 pulley, the belt runs round an idler of the same size and is
clamped to a carriage, which slides. The belt is a `belt-span` a span at a
time (std), each span the line it runs along, from where it leaves one
part to where it meets the next, in the assembly's coordinates; the
carriage's slide is the motor's angle times the pulley's pitch radius.
(MOTOR.ink stands for the 17HS15-1504S stepper's import path:
`ink parts 17HS15-1504S` gives it where a parts catalog is installed.)

```lisp
(import "std")
(import "MOTOR.ink" as m)            ; a rated stepper with a `drive`: a part library's NEMA 17, its shaft 23.5 mm
(gravity 0 0 -9.81m/s2)
(t-span 0 4s)
(def r 6.366)                        ; a 20-tooth GT2 pulley's pitch radius, mm
(def L 400)                          ; motor to idler, mm
(def bz 18.5)                        ; the belt's height: the pulley's middle, 5 mm under the shaft's end
(def t0 20N)                         ; the belt's pretension
(def travel (* 150 (- 1 (cos (* 90deg/s t)))))   ; the carriage: 300 mm out and back in 4 s, again and again
(def turned (* (/ travel r) 1rad))        ; the motor's angle that moves it there

(body pulley (shape (subtract (move (cylinder-z r 6) 0 0 -5) (cylinder-z 2.5 30))) (attr material "aluminum-6061"))
(body idler (shape (subtract (cylinder-z r 6) (cylinder-z 1.5 10))) (attr material "aluminum-6061"))
(body carriage (shape (box 60 40 30)) (attr mass 500g))
(assembly (axis (a 0deg))
  (instance motor (m.drive a))
  (instance p pulley (frame-of motor shaft))                        ; on the shaft: the motor turns it
  (instance i idler (at (move L 0 bz)) (turn z a))                  ; the same size: it turns as the motor does
  (instance c carriage (at (move 50 (- r) bz)) (slide x (* r (/ a 1rad))))   ; clamped to the run a +z turn moves +x
  ; the belt, a span at a time: pulley to carriage, carriage to idler, and back from the idler to the pulley
  (relate p c (belt-span (vec (vec 0 (- r) bz) (vec (+ 50 (* r (/ a 1rad))) (- r) bz)) t0 0.95))
  (relate c i (belt-span (vec (vec (+ 50 (* r (/ a 1rad))) (- r) bz) (vec L (- r) bz)) t0 0.95))
  (relate i p (belt-span (vec (vec L r bz) (vec 0 r bz)) t0 0.95)))
(assembly root (instance x (axis turned)))
(require axis-ok (within-ratings root/x))
```

It answers yes. The motor's peak torque is 1.58 N mm: by hand 0.5 kg at
the motion's peak acceleration, 150 mm x (pi/2 per s)^2 = 0.37 m/s², is
0.185 N, 1.18 N mm on the 6.37 mm radius, and the rest turns the pulleys
and pays the belt's loss. Its answer also says what a yes here does not
cover: the pulley, idler and carriage carry no rating, and the motor's
ratings do not read the belt's pull across its shaft.

What the solvers then offer as facts, in the order `ink require` gives
them (after anything the design states):

- On the part a joint moves (its path, or a frame the part has: a
  motor's `shaft`): `torque` and `speed` (`force` and `speed` on a slide)
  where the joint is an actuator; on a frame of the part not along the
  joint's axis (across it, or turned against it), `torque` (`force` on a
  slide) is the joint's reaction's moment about that frame's z at its
  origin (its force along that z); `radial-load` and `axial-load`, the
  joint's reaction across and along its own axis (Reactions), on any
  frame of the part, however it turns; `moment-x`,
  `moment-y` and `moment-z` (N mm), that reaction's moment about each
  axis of the instance the joint moves. On a guide carriage placed on
  a slide, Ink reads the forces and roll, pitch and yaw at the carriage's
  `load` frame. Mounting by another frame leaves that point and those
  axes on the carriage. The load frame must be fixed on the part with x
  parallel to travel, or the loads are unknown.
- On a coupling's part (an end of one, or a part within an end):
  `tension` (N), the tightest of its couplings' lines there, as the
  balances give them (Tensions): a screw's thrust on its nut, a belt's
  tight span on its pulleys, a tooth's force on meshing gears; on a
  loop's closure, the size of the force its lines pass together (Loops).
- On each support: `radial-load` and `axial-load`, its share's force
  across and along its load frame's z (a guide's carriage: across its
  x, its travel, with `moment-x`, `moment-y`, `moment-z` about its
  axes); `speed`, PATH's own.
- A guide on a slide or named as its support also offers `four-way-load`
  (N) for ratings that use |Fy| + |Fz| in the guide's fixed `load` frame.
  Ink adds a support's signed shares before taking the two magnitudes.
  A stated `radial-load` on such a guide supplies the radial component
  for a manual check. In motion its size is held against the sum. Leave
  it out to use the reaction alone. The separate measured `radial-load`
  remains the length of the transverse force vector. A carriage that
  also supports another slide needs its own reaction accounted for in
  the split. Otherwise its load stays open.
- `speed` on the part of any joint, an actuator or not: the rate of its
  drive as written, which the design's formulas fix (an idler a belt
  turns, a carriage it pulls). So a speed typed under it is held beside
  it, as any typed number is.
- Each from the least it needs. A `speed` is the written motion's: it
  is answered with no mass and no gravity in the design, and solves
  nothing. A torque, a force or a load is answered where the moving
  bodies it rests on have a mass and a gravity is declared. A moving
  body with no mass leaves open ("the design lacks something", naming
  it) only what it would have changed: the efforts of the actuators it
  moves with, and the reactions that carry it. The other actuators'
  efforts are the ones the design would get without that body.
- Thrust on radial bearings: where the supports are radial bearings and
  some of them carry thrust too (a deep-groove ball bearing: its
  record's `thrust`), their radial shares are given whatever the thrust,
  and the thrust is theirs between them. Statics does not say which one
  locates the shaft, so each one's `axial-load` is between 0 and the
  whole of it, less what the design states of the others: state it,
  `(fact axial-load 20N)` on the one that locates the shaft and `0N` on
  one free to float, and each is exact. A bearing whose record carries
  no thrust takes none; with no bearing that can, the split is refused,
  saying to name a thrust bearing.

Each is read at every moment of the motion (`ink effort`'s: the efforts'
steps), as it is there, and the rating's answer is the worst moment's. A
`speed` whose drive is a formula of t is bounded between its moment and
its neighbours too: its rate's formula by intervals over each step,
halved until the bound is what the moments read or shows more, so a move
quicker than the steps (a 90 degree flick in 10 ms between two of them)
is in the band, and a drive that may jump (a select stepping its
position) leaves the speeds beside it not settled. Where the efforts'
run does not follow a step (Steps: `unchecked` or `loose`), a torque, a
force or a load at a moment beside it is not settled, and a peak's band
has no top: a rating on it is no, where a moment measured fails it, or
not settled. A
load is an estimate within what the masses it rests on can move it, each
body's mass, centre and inertia, and each carried body's mass per mm,
anywhere in its proven bounds, and within its rounding (Reactions: its
sums', and what each balance's rounding moves it by), through a split
each share's; a `tension` within every line's, the largest any of them
may be. A reaction's peak between those moments is left out,
and each fact says so. A moment across a joint's axis is left out of its part's
`radial-load`, saying how much: a shaft's rating is of a force at a
point. Where a coupling (a belt, a mesh, a screw) pulls on what a joint
carries, the joint holds that too, and its reaction has it: a carriage
a belt is clamped to, a motor's shaft under its pulley. Where the reaction or its
split is refused (Reactions, Supports), so is the fact, for that reason.

A typed number never makes an answer better than the model's. A stated
fact is held beside what the model works out about the same thing (a
load, a torque, a speed; a study's stress or deflection), by size:

- stated at or past the model's most (its band's high end), it stands:
  an allowance is the designer's to state;
- stated short of the model's least, the two are sources that disagree:
  `not settled: sources disagree`, each shown with its number and where
  it is from;
- stated inside the model's band, it does not narrow it toward the
  better: the answer is worked with the model's band, from the worse of
  the two least to the model's most, and says what was typed and where.
  (A bearing rated 1370 N whose load the model works out as 1352 to
  1408 N is not settled, typed 1360 N or not.)

Leave the fact out to be answered from the model alone.

A bearing's life is of its duty, not of a moment: over a motion it is
worked from ISO 281's equivalent load of a varying duty (`duty-load`:
the mean of the equivalent load to the life exponent, weighed by the
turns made at each moment) and the mean speed (`mean-speed`), each read
at every moment and weighed by its step's time (a step the run reads no
moment of on the moments either side of it). Where load and speed are
both stated they are the duty. At a still pose there is no duty, and a
life is not available, saying so: ask over a motion that turns, or state
the speed the bearing will run at.

`ink check` lists what the design applies and how it says it is held:
`gravity`, `loads` (each with its force and torque at the moment asked)
and `supports` (each divided reaction and its parts).

**In an expression.** std's ratios hold a carriage's share or a belt's
tension against a record written in the model, each the load over the
rating, so a static safety factor s holds where the ratio is at most 1/s.
Each takes the part's whole record (the one holding `load-ratings`, or a
belt's `belt` section), never a section of it. From
examples/slider-loads.ink:

```lisp
(def records (read-json "slider-loads.json"))
(def c (nth (reaction root/s/c (by root/s/c)) 0))
(require carriage-static (value (carriage-static-ratio c (get records "carriage")) <= 0.5))
(require belt-tension (value (belt-tension-ratio (belt-tension (nth (reaction root/s/c) 0) 30N) (get records "belt")) <= 1))
```

A bearing's static load, life and limiting speed are carried as ratings
on the bearing body and checked with `(within-ratings ...)` (as in
examples/slider-loads.ink and Ratings above).

- `(carriage-static-ratio W RECORD)`: the largest of each force across its
  travel over C0 and each moment over MR, MP and MY (HIWIN's fSL and fSM,
  each on its own).
- `(belt-tension f t0)`: a belt's tight side, installed at t0 (a force), f
  the force it passes (`(nth (reaction root/d/f) 5)` over the pulley's pitch radius, `10mm`,
  or `(nth (reaction root/axis/c) 0)` along a slide): max(t0 + |f| / 2,
  |f|) installed and locked; |f| + t0 with a constant-force tensioner. A
  belt related as a coupling gives its spans' tensions themselves,
  `(tension A B)`.
- `(belt-tension-ratio T RECORD)`: T over the belt's working tension.

To compare a motor's RMS effort with a continuous rating, use
`(effort-rms PATH)` over the file's `(t-span A B)`. For the same span,
`ink effort` reports the nominal estimate `rms` and its estimated
half-width `rms_band`, both in N or N mm. When the allowances differ
above and below the estimate, `rms_band` gives the larger one and
`rms_bounds` gives the estimated range as [low, high]. A direct
upper limit that holds reports the high end
of the estimated range. A definite failure reports the nominal value.
Overlap leaves the answer open. A separate
motor rating can include an additional allowance between samples.

For rigid motion, Ink integrates the square of the curve through each
step's middle sample and its neighbours. The half-width is the largest
effort band at the sampled moments. When the load relies on a separate
check at a change in motion, such as a transition to cruise or a hold,
the rigid RMS estimate adds 4% of peak effort for variation between
samples. The resulting interval is still an estimate. A loose step uses its middle sample alone in `ink effort`.
Check `motion.partial` before using the result.
An impulse or motion that could not be followed leaves the RMS claim
open. For a spring, the RMS band weights the effect of switching by
duration. The separate `band` on the spring covers the widest switch.

```lisp
(param rated-torque 0.98N*m)   ; the gearmotor's continuous rated torque, from its record
(require cool (value (effort-rms root/arm/g/output) < rated-torque))
```

Each reads its rating through the record's ratings vocabulary; one the
record lacks is an error naming it (`no key 'C0-N'`, with the keys there
are). No typical value stands in. They are estimates: the shares rest on
masses measured to 2%, and the ratings are the maker's.

### Tipping

`(zmp R)` (std), R `(reaction root FRAME)` with FRAME on the support's
plane and its z up into the model, is where on that plane the support's
force acts, `(vec x y)` in FRAME (x = −my / fz, y = mx / fz); where the
support does not push (fz ≤ 0: the model lifts off) it is at infinity.
The model stays on its support while that point is inside its footprint,
a field of x and y negative inside, read with `warp`:

```lisp
(def foot (max (- (abs x) 70) (- (abs y) 40)))   ; 140 x 80, centred
(def p (zmp (reaction root (at))))                ; the floor: z = 0, up
(require stands (value (warp foot (nth p 0) (nth p 1) 0) < 0))
```

Its value is how far the point is outside the footprint in mm (negative:
inside); failing, its moment. examples/servo-arm-effort.ink: a slow
swing stands, a fast one tips its stand.

It takes the support as holding by friction; whether it does is std's
`(slip R)`, R in the same frame: |(fx, fy)| / fz, infinite where the
support does not push. The model slides where that passes its friction
coefficient, which the claim states:

```lisp
(require grips (value (slip (reaction root/cart/wheel (frame-of root/cart/wheel contact))) < 0.8))
```

It is one contact's: root's reaction sums every contact, whose ratio is
no single contact's (a rear-wheel-drive cart at a/g = 0.5 reads 0.5 there
while its driven wheels may slide). A base on several contacts needs each
one's.

### ink effort

`ink effort FILE [--target A] [--t T | --t-span A:B]` answers at a moment
(`--t`), or over the span (`--t-span`, else the file's `(t-span ...)`;
neither: at t = 0). `--series N` samples the span, for a graph (A load over
time, below). `--modes` (Modes) gives its own answer.

- `loaded_motion`: whether each actuator is shown to move what it
  carries within its limits over the span, an `(effort-limits LO HI)`'s
  or a finite `(actuator LO HI)`'s (a catalog drive's): `status`
  `verified`, `failed`, or `unknown` with `reasons`, each a sentence
  saying why (no t-span, mass, load path or finite limits: a bare
  `(actuator)` has none; a ranged param to pin, `--param NAME=VALUE`; an
  effort not bounded between its steps); `ink check` runs no effort and
  gives it `unchecked`. It holds the joint's limits alone: a catalog
  drive's other ratings are asked with `(require NAME (within-ratings
  PATH))`. A motion that uses estimated inputs names them and keeps a
  detected overload. Otherwise its status remains `unknown`. The series
  keeps sampled effort and power for affected drives without proven
  extremes. An estimated drive motion also leaves the rate range unproven.
  A design built from a measured estimate qualifies every answer.
  With a released spring, the simulated effort and power have no proven
  extremes. The rate still describes the command.
  If a product weight has no bounds at the chosen size, check the
  actuator's `refused` reason. The partial figure in `effort_incomplete`
  or `peak_incomplete` cannot establish its margin.
  If an applied load differentiates a motion that may jump, the affected
  reactions and efforts stay open. For instance, a cable starting instantly
  at constant speed needs an impulse, even though its acceleration reads
  zero on either side. A join at rest resolved only to the precision of
  the clock can supply an estimate, with no proven effort or power range.
  An `effort-rms` claim checks the entire file span, even at one pose.
  A simulation stops before a possible impulse. A later time window
  cannot restore the missing history.
- `actuators`: each one's `path`, `effort`, `rate`, `lo`, `hi`, `margin`
  (min(effort − lo, hi − effort)) and `reflected_inertia` (g mm² a turn, g
  a slide: the effort per unit of its own acceleration; null for one of
  several motors on a coordinate, each at its own joint); for such a
  motor, what its effort `assumes` of what joins them; what its effort
  `leaves_out`; the couplings whose loss it leaves out for want of an
  efficiency (`loss_unknown`) and the bound on the error in coupling
  losses (`loss_bound`). If a belt or cord on a turning arm can share
  loss in several ways or a stationary screw can transmit different
  torques, `loss_open.effort` gives the lowest and highest
  effort across the sampled moments. A null bound means Ink cannot
  bound the effort. The reported `margin`, `peak` and `rms` use the
  nominal split. Use the high end of `rms_bounds` when present. Otherwise
  add `rms_band` to `rms` for the upper estimate. A refused
  claim gives a reason in `refused` and no rating margin. If Ink cannot
  establish the effort itself, `effort` is null. The partial result
  in `effort_incomplete` omits the contributions listed in `refused`.
  Do not use it to size a motor. Then its `basis`: `rigid` (inverse dynamics), `command` (it moves simulated
  coordinates alone: its command, clamped), or `spring` where the file's
  simulation releases its joint (Simulation). A `spring` actuator's effort
  is its spring's force, as its claims read it, its limits at the
  commanded speed; the rigid model's demand for the written motion is
  under `rigid`, `method` says so, and its `band`, at a moment or over a
  span, is its stiffness times the following error's band there, as its
  effort-limits claim reads it (`band_kind` `measured`, no bound). One the
  simulation refuses has `refused` and `rigid`, and at a moment its
  `rate`, `lo` and `hi`, but no effort. Over a
  span it is read at the efforts' steps (Steps) and where
  the spring's force turns back, with its own `loose` and `partial`.
- `coordinates`: each one's `name`, `value`, `rate`, `acceleration` and
  `effort`, per unit of the argument as written (N mm per degree for an
  angle in degrees; N for a length in mm).
- `reactions`: root's (the world's axes about its origin: its support's)
  and each joint's under it (in its joint's frame): `path`, `force` (N),
  `moment` (N mm); the bodies it carries `without_mass` or `unbounded`, or
  whose shape moves (`leaves_out`), `moves_with`, and any ambiguity in
  a turning arm's belt loss or a stationary screw's torque (`loss_open`),
  where its claims would be refused, force and moment null and `refused`
  saying why.
- `couplings`: each relation's `tensions` (a shaft coupling's `torques`,
  N mm; a loop's links' forces, of either sign), or why they are
  `refused`, and what they leave `unseparated`.
- `unpowered` (each coordinate's effort nothing supplies),
  `driven_by_nothing` (bodies placed by t other than through a
  coordinate: their motion is charged to no actuator), `carried` (with
  each one's mass), `deforming` (with mass, left out),
  `left_out` (with the reason: bodies with a value that is refused, where
  nothing moves them, and wires that could not be laid. Any other such
  body is an error).
- `simulated`, where the file simulates (Simulation).
- `method`: how it was found; `accuracy` null (an estimate); `masses`:
  the bodies measured, those weighed from a published mass, those with a
  `spin-inertia`, the cells measured at, those `unsettled` (not measured
  to 2%).

Each actuator's `nonzero_rate` says whether any moment read showed it
moving, even if it was still at peak effort. A false value means no
nonzero rate was observed. Rates may be unavailable, and the joint
may move between readings.

Over a span, each actuator's `peak` (effort, moment, rate, reflected
inertia; `peak_incomplete` where its effort is refused at any moment read),
`rms` and least `margin` (moment, effort, rate, limits); each
coordinate's `peak` (value, rate, acceleration); each unpowered
coordinate's `peak`; each reaction's `peak_force` and `peak_moment` (the
moment its force, or moment, is largest, with both there), or where it is
first refused, `refused` {t, why}; each coupling where its tightest line
peaks. Where groups are read with their spin at rest (Steps), each
actuator, coordinate and unpowered coordinate gives `bound`, each
reaction `bound` {force, moment}, and each coupling `bound`, its lines'
tensions': the most their departure from round moves it over the span at
any angle of their spins (absent where 0; a coupling's null where a line
that may slacken has none).
`motion` gives the `span`, the `steps`, how they were chosen (`basis`),
the intervals `unchecked` and `loose` (adjacent steps joined), and
`partial`. Every step counts but an unchecked one, where nothing is read
(a simulation that stops short leaves the span past its stop unchecked):
a loose one is read at its middle, coarser than the rule. The peaks and
margins are of the moments counted, so at least that much where some are
not; the RMS is of the curve through the same moments, and null where a
step is unchecked (a mean needs the whole span); a claim on it is not
settled where one is loose either. `partial` is
true where any step is unchecked or loose.

**A load over time.** `--series N` adds N even moments of the span, its two
ends among them (2 to 10000; 200 with no number), found in the one run: a
graph of a motor's torque needs no `--t` a point.

<!-- run -->
```sh
ink effort examples/arm.ink --series 5
```

```json
{"extremes": [{"path": "root/j/arm", "effort": {"proven": [-107.8, -63.4], "estimated": [-106.9, -63.7]}}],
 "series": {"points": 5, "t": [0, 0.5, 1, 1.5, 2],
            "actuators": [{"path": "root/j/arm", "position": [0, 45, 0, -45, 0],
                           "effort": [-105.9, -86.1, -105.9, -63.7, -105.9]}]}}
```

- `series`: `t`, and under `actuators` each one's `position` (deg or mm),
  `rate`, `effort`, `lo`, `hi` and `power_w` (W, effort times rate: below
  0 where the load drives the motor); under `coordinates` the `value`,
  `rate` and `acceleration`; under `couplings` each line's `tensions` (or
  `torques`); under `reactions` the `force` and `moment`, a list for each
  component. Each number is what `--t` gives at that moment, to 7 digits,
  null where there is none (`refused`: the first moment refused, and why).
- `extremes`: each actuator's least and most `effort`, `rate` and
  `power_w`. A peak can fall between two samples, so no sample is one.
  `proven` holds at every moment of the span, with the params as they are
  set and the masses anywhere in their bounds, by the bounds of Steps,
  within about 1% of the largest value read where 4096 pieces reach that;
  null, with `why`, where no bound is made. `estimated` is the least and
  most of every moment read, the steps' own among them, which seek each
  peak out.
- `--out loads.csv` writes the samples as a table instead, a line a moment
  and a column a number, its unit in its heading. The effort's proven
  least and most are columns too, empty where nothing is proven.

Refused: a moving body without mass (named: no density is guessed); an
actuator whose drive reads no coordinate. An actuator's effort rests on
the coordinates it moves and those coupled with them; where a deforming
body with mass moves with them (`leaves_out`), or one of them
is unpowered at a moment, its claim is `unknown` there, saying which. An
effort is found at one value of each param: over a toleranced param it
reads (a moving body's size or density, an actuator's limits), its claim
is `unknown`. An actuator held at a pose a body's shape follows leaves
that body out, and its claim is `unknown` saying so.

### Modes

`ink effort FILE --modes [--t T] [--target A]` gives a mechanism's natural
frequencies at the pose its coordinates have at t (default 0), lowest
first, and how it moves in each: small undamped oscillations about the
pose at rest, as a multibody model is linearised (Adams/Linear, Simscape's
linearize). It needs no gravity. A simulation steps the same springs
forward (Simulation).

Each coupling line stating a stiffness K (a belt's spans, given
`(tensile-stiffness EA)`) acts as a spring along the line while under
tension. With zero pretension, equal spans with opposite stretch per unit
of each coordinate contribute one spring between them. The stiffness and
each corresponding stretch coefficient may differ by floating-point rounding. An unmatched line
that can stretch at this pose leaves the linear modes undetermined.
A joint stating `(stiffness K)` has a spring on its value. K is a number
or a field of params, in N/mm for a slide and N mm per radian for a turn
(`2N*m` is 2000). Other units are an error. A catalog stepper states its
rotor's holding stiffness N_r T_h (its rotor's teeth, 90 / its step angle, times its record's holding
torque: the slope of T_h sin(N_r angle) at rest, two phases; Acarnley,
Stepping Motors); a catalog geared stepper or servo states none, so a
design held by those alone has no modes. Each joint a stiff line's end rests on (and every one
supporting it, up to the target) is released: it gets a coordinate of its
own, carrying what it carries (a belt stretches between a pulley and its
carriage, round idlers turning on their own). So is each joint its own
stiffness holds that no coordinate drives. A joint a coordinate drives
keeps that coordinate, unless another joint stating a stiffness moves
along it too (each released, each its own spring). A line stating no
stiffness is rigid: one reaching a released joint releases the joint at
its other end and holds its stretch at 0 (a rack adds J / r² to its
carriage). The mass matrix is every rigid body's measured inertia along
the coordinates and released joints; the stiffness matrix each spring's
stretch per unit of each, squared, times its K. Directions moving no body
are dropped; those with stiffness and no inertia (an idler given
`(attr spin-inertia 0)`; an inertia within a billionth of what its
bodies' masses and inertias sum to there is none, as a simulation reads
it) are condensed out (Guyan); then K φ = ω² M φ.
A mode is held where some spring stretches along it, each spring judged
on its own (a stretch under a millionth of its stretch per unit of each
coordinate times the mode's motion along it is none), and its ω² is its
springs' stretch squared times their stiffness over its inertia: a stiff
spring elsewhere hides no soft one (a 1 N/mm slider beside a 1e15 N/mm one
keeps its 5.03 Hz). A pose held still answers as one a motion passes.

- `modes`: each one's `frequency` (Hz; 0 where nothing holds it) and
  `moves`, the joints whose bodies carry its kinetic energy, most first:
  `joint`, `energy` (its share, at least 0.001) and `motion` (deg a turn,
  mm a slide, the first scaled to 1); a body no joint moves gives `body`
  and `energy`.
- `pose`, `springs` (each line's and joint's `stiffness`, N/mm, or N mm
  `per` radian, and its `site`, the file and line stating it),
  `released`, `rigid` (lines held as constraints), `carried` and
  `deforming` (left out, with their masses), `method`, `masses`,
  `accuracy` null.

Refused: nothing under the target stating a stiffness; a stiffness below
0 or not finite; a coupling's numbers an effort refuses (a tensile
stiffness written as a number after the efficiency, where EB goes, is
named); a rigid line that separates its parts; a body a coordinate moves
otherwise than through the released joints, where that coordinate drives
one of them (tied by the drives' expressions alone: relate it to what
drives it), naming it.

It is an estimate, not a bound: what it leaves out (damping, the
motion's speed, gravity's and the tensions' own stiffness, the frame's
and parts' flex, tooth and mesh stiffness and backlash, the belts' own
mass, deforming bodies) mostly lowers the frequencies, but the stated
stiffnesses err either way. No catalog belt record carries an EA (the
makers of the catalog's GT2 belts publish none); the model states its own,
as each spring's `site` shows. Gates publishes its 2MGT fibreglass-cord
belting's (Light Power & Precision manual, Table 6: LL2MGT06, 3.8 lb for
0.1%, EA 16903 N at 6 mm); other GT2 belts are measured -12% to +43% from
it, a mode the belts hold -6% to +20%. A stepper's holding stiffness is at
the current and phases its holding torque was measured with, which the
records do not state: a microstepping driver at the rated current gives
1/√2 to √2 of it, a mode the steppers hold 0.84 to 1.19 times ink's
figure. Stiffness no record states (a steel-cord belt's, a chain's, a
mesh's, a servo loop's) is not found. An abrupt change of acceleration a
leaves a mode ringing by a / ω² about where it settles; a change spread
evenly over whole periods leaves none (an input shaper).

### Simulation

A coordinate whose motion is not written but follows from the forces on
the mechanism (an arm dropping when power is cut, an arm steered by a
controller, a carriage at full voltage) is passed as `(simulate X0
[V0])`: its position X0 and speed V0 (default 0; fields of params, in the
argument's units) at the start of the file's `(t-span A B)`, from which
the mechanism is stepped forward over the span. It is the argument itself
of an instance root places, `(instance arm (arm (simulate -90)))` or
through a def; every coordinate so passed is simulated together, the
others follow their written motion. A file that says `(springs)` in
its run simulates its springs too (below) for dynamics claims and
`ink effort`. Clearance checks follow the written coordinates and estimate the
motion of simulated coordinates. They omit each released joint's extra
displacement. Where that can change the relative position of two parts,
a clash along the checked path still counts, and a gap leaves clearance open. To check the
give itself, ask for `(following-error PATH)`. A file without `(springs)`
simulates its coordinates alone, with the couplings and stiffnesses an
effort reads. What a file reads does not change its physics: a
`(following-error PATH)` is read only where it says `(springs)`, and is
refused otherwise, saying so.

The state model measures each moving body's mass and inertia once.
Its density may vary across the body in its own frame. A density that
depends on time or a moving coordinate makes the simulation unavailable,
including claims on the simulated coordinate.

```lisp
(def swing (simulate 0))
(assembly root (instance a (arm swing)))
(command root/a/s/output (- (* 40 (- 45 swing)) (* 1.2 (diff swing t))))   ; a PD to 45 deg
(command root/m/rotor 1e9)                                                ; full effort
```

- **Forces**: gravity, the loads, and each actuator moving a simulated
  coordinate, which supplies its `(command PATH EFFORT)` (N mm a turn, N
  a slide) clamped to its effort limits at that state: a command past
  them is full effort. EFFORT is a field of params, t and the simulated
  coordinates. An actuator with no command supplies none (power cut). A
  command on no actuator under root, or on one moving no simulated
  coordinate, is an error naming it; so is an actuator moving both a
  simulated and a written coordinate. A command may not read a reaction,
  a tension, an RMS effort or a following error.
- **How**: the integrator is Dormand and Prince's 5(4) pair, switching
  to Radau IIA of order 5 where the motion is stiff and back once it is
  not; a simulation of springs uses Radau IIA throughout.
  `simulated.method` says which. Positions are held to 1e-8 a step. A
  switch in t (a `select` or `floor` on t in a command, a limit, a load
  or a written motion) is found by bisection and stepped across, so a
  pulse is never stepped over (one shorter than the finest step, 1e-9 of
  the span, may fall between a step's stages). A smooth one shorter than
  a step is seen in the load itself: each load and command is bounded
  over the whole step, and where one strays between the moments a step
  reads by what would move a speed past the step's tolerance, or two of
  them would and take each other back, the step is taken again, shorter.
  So is one in which a written motion strays from the curve through
  those moments by more than 1e-5 of the most it has been (its
  acceleration by 1e-4): a machine that tips or turns and comes back
  within a step turns what lands on its parts. Between steps the motion
  is the quintic Hermite through each end's position, speed and
  acceleration.
- **Sticking**: a coupling's loss is friction in the direction power
  passes it, so at rest it holds a range of drives: a screw raising a
  load W holds between EB W and W / E. A simulated coordinate whose speed
  reaches zero is held there while what drives it (its command, gravity,
  the loads, what the other coordinates' accelerations ask of it) lies
  within what its couplings hold: its position is kept to the bit, its
  speed and acceleration zero, for as long as it is held, and the other
  coordinates and the springs move on about it. One whose drive at the
  turn is already past that range turns back without stopping. A held
  coordinate is let go the moment its drive passes the range, the way it
  passes it. So a PD lifting a load on a lossy screw overshoots, comes
  back and stays where its pull is within the range, short of its
  target; a self-locking screw (EB at most 0) holds its load with no
  drive, lifts past W / E and is driven down below EB W. The friction
  at rest is the friction moving (one efficiency gives both): nothing
  sticks harder than it slides. Each stop is found to the finest step,
  1e-9 of the span, and stepped across like a switch (the acceleration
  jumps there); each letting go to that, or to where the drive passes
  the range by 16 of its efforts' roundings, about 1e-8 of it. A
  speed's turn is its first crossing of zero on the step's interpolated
  motion, found between that speed's extremes over the step, so none
  lies between moments looked at; a turn early in a step is met there
  however near zero the speed is by the step's end. While a coordinate
  is held its steps resolve what drives it as finely as if it moved,
  and each step is read inside too, at its thirds and where the cubic
  through its readings peaks (the steps integrate a drive up to a cubic
  in t exactly, so one step can span a drive's leaving the range and
  its return): it is let go where the drive first passes the range,
  each reading judged by its own rounding (one known less well than
  the others hides no peak they show).
  Coordinates at rest whose drives pass their ranges are let go
  together where that balances; where it does not (a self-locking
  coupling let go has no motion where the inertia it leaves is
  negative, though held it may lie within what the others'
  accelerations make its friction hold), every way they may be held or
  slip is tried, the fewest let go first, and the simulation stops only
  where none balances (up to ten at rest that act on one another:
  others at rest beside them, sharing no inertia or coupling with
  them, are no part of it, and each such group is tried on its own
  forces alone, so one with no balance until its own are let go keeps
  no other from finding its own; two act on one another through a
  chain of couplings too, each one's loss feeding the next one's load,
  whatever the couplings between turn with, a written joint or none
  simulated). Where a coupling's load is zero, an
  acceleration must cost effort on the loss to either side of it, each
  side's taken whole; where several loads are zero together, to every
  side of them all, found from how each load changes with the
  accelerations and not only along one acceleration at a time (up to
  four such changes at one point, none of them fed by another's loss,
  and no two nearer one another than the accelerations tried tell
  apart, 1e-6 of their ways, unless they are one change, a coupling's
  two ends: past that the simulation stops, saying so). Only a coordinate's own
  rest is held: a coupling
  whose speed several coordinates set together is not held where that
  speed alone stops.
- **Springs**: a file saying `(springs)` releases the joints its
  springs hold (as Modes does, but an actuator that is commanded or
  states no stiffness): each one's deviation from what the coordinates
  command (a small turn, radians, or slide, mm) is a state beside the
  simulated coordinates. A stiff line pulls with its pretension plus K
  times its stretch, never below 0 (a span goes slack and pulls again once
  taut); a joint's stiffness holds its deviation at 0, at its drive's
  value (a stepper's rotor at its commanded angle). A joint carrying no
  inertia along its own motion is held where the springs leave it. The
  deviations start where the springs hold the mechanism at rest at the
  span's start; where the written motion jumps, each keeps its place and
  speed. What the motion throws a part with is taken where its springs
  have let it to, in proportion to how far and how fast: a slide of mass m
  sprung K on a table turning at w is held by K - m w², and one that gives
  as the table turns pushes it sideways. A springs-only position claim can
  read the resulting jump in following error. A speed claim across that
  jump is unknown. Speeds used in the command itself must still be defined.
  `(following-error PATH)` is joint PATH's deviation at t (mm a
  slide, deg a turn; an error where PATH is no released joint or carries
  no inertia): `(require lag (value (abs (following-error root/xy/gantry))
  < 0.11))`. It is an estimate known either way to within its band: 100
  of its tolerances (each deviation held to 1e-6 of the largest so far at
  the parts it and what it shares a part, a load or a spring line with
  move, at least a nanometre), and 0.06 more for each step
  its simulation accepted to t, and more inside a step taken across a
  switch in what drives it. A part's weight, and a load on it, are read
  where its springs let it: an upright arm leans further by its own
  weight, and a hanging one less. A load's point goes with the part, and
  one written by its place alone, `(at (move ...))`, stays (a frame a
  `def` holds is taken to go with the part); its direction
  stays too, but turns with an assembly that states it and gives as a
  whole. One whose components read frames reads them where the motion is
  written. Where the springs are too soft to hold a part up, it is let go
  at the start and falls: a claim it breaks on the way fails, and any
  other is not settled and says so. The band also holds what forces read in proportion
  to the gives leave out: as large a share of the deviation as a give
  changes the inertia it is carried with (a slide 1 mm further out on a
  sprung arm of 100 mm changes the arm's by about 2%), the square of the
  give where one turn is sprung alone, more where the turning base eases
  the spring, and what the other joints' own accelerations push by that.
  Past a fifth the simulation stops there and names the part: claims
  over the span are then not settled. Where a part gives too far, falls,
  or is not held at the start, that is said of the released joints it
  shares a part, a load or a spring line with, or that carry it or that
  it carries. The rest are followed with those kept where they are
  written (not beside a `(simulate ...)`). The band is measured, no bound (DYNAMICS-VALIDATION.md);
  a claim within it, and its masses' band (below), of its bound is
  undecided.
  A released joint's `limits` and `speed-limits` still flag a command
  outside the stated range. Inside it the answer is `unknown` because
  spring deflection can change both travel and speed. To estimate loaded
  travel, add `(following-error PATH)` to the command in a value claim.
  An actuator whose joint is released supplies its spring's force, its
  stiffness times its following error, which its effort-limits and
  effort-rms claims and `ink effort` read (`basis` `spring`), within its
  stiffness times the band at the span's end and its masses' band: at a
  moment (`ink effort --t` gives it as `band`), the masses' there and,
  inside a step across a switch, that step's band too; over a span, the
  masses' largest and the widest switch the span meets; for an RMS, each
  such step's band weighed by its share of the span. An actuator whose
  coordinates move what the springs release has its effort claims
  `unknown`, as have a reaction carrying a part they move and a sprung
  coupling's tension, each saying why.
- **What reads it** reads an ordinary motion, as an estimate
  (`solved_inputs` naming the simulated coordinates, `notes` its method):
  claims over the span are measured at the middles of 32 even steps and
  where each simulated coordinate they read turns back or its speed reaches
  an extreme of the interpolated motion. The minimum and maximum of each
coordinate’s acceleration, jerk and snap are also measured. These include
interior polynomial extrema and both sides of interpolation knots. At
launch its jerk and snap come
  from the first accepted step. An actuator moving only simulated
  coordinates supplies its clamped command, within its limits by
  construction, so its effort-limits claim nothing. What no actuator
  supplies along a simulated coordinate is never `unpowered`.
- **Masses**: each body's mass, centre and inertia are measured, each of
  its ten moments known to its proven bounds (Scope and limits), and the
  motion is known, to first order, to within what those move it. A
  simulated coordinate, a following error and their rates to the fourth
  are each known either way to within that band: a claim within it of its
  bound is not settled, one past it decided. A body's own published mass
  (`(attr mass M)` on it, read at the configuration it is published for)
  is its mass exactly; a share of an assembly's published mass, or one
  read at another configuration, is its density times its measured
  volume, each known to its bounds. A carried body's mass per mm is known
  as far as its profile's measure is. The band is first order, no bound
  (DYNAMICS-VALIDATION.md): a rerun at one side reads its second-order
  part too, up to 1.8 times the band. A claim on an effort, a reaction or
  a tension in a file whose simulated coordinate has a band is not
  settled. Where a coordinate stops, or turns back, how far the masses
  move that moment is carried into the band; a held coordinate keeps
  the band its position stopped with, its speed and acceleration none.
  Where a coupling's loss is charged each moment's change is read
  through it (a lifted load's weighs 1 / E of itself, a rotor's its
  own) and moves the motion by the inertia the loss leaves (I + EB m
  r^2 on a screw driven back, not I + m r^2): a body its couplings
  keep still too, whose weight loads them (one whose mass is not
  measured leaves the band unknown where its weight reaches a coupling
  whose loss is charged on a simulated coordinate, itself or through
  the couplings it feeds; one standing on a mechanism beside, moved by
  its own mass again to ask, leaves the band as it is), and each on
  the way power passes the couplings at that moment, however near a
  load's change of sign: read toward the far side of the moment's
  bounds or away from it, whichever keeps that way. Exactly on one (a nut carrying nothing) the band is unknown
  from there: a mass a little more takes the motion to one side of the
  change and a little less to the other, each by its own side's
  inertia, and no one slope is both. The forcing is read at five
  moments of each step (its ends, its middle, and Gauss's two points
  to either side of that), and a step whose band the ends and middle
  alone would leave off by more than a thousandth of itself, past the
  motion's own tolerance, is taken again shorter: a motion the steps
  would take whole (a slider kept still on an accelerating base by a
  force to match) is stepped as finely as its masses' forcing needs.
  Between a step's ends the band is the quintic through each end's
  sensitivity, rate and acceleration, and a step is taken again shorter
  too where that quintic's acceleration at the step's middle is more
  than a thousandth of the band there from what the equation gives
  there (the forcing read at the middle, and the sensitivity the
  quintic has there). That is read at moments, no bound: a forcing
  zero at all five of a step's is not seen, and between the moments
  the band is as near as the quintic is (where its acceleration
  passes through little, within a tenth of that little, measured on
  one). Where several speeds turn
  back at one moment and one's turn changes another's acceleration, a
  mass a little more turns them in one order and a little less in the
  other: the band is the larger of the two.
- `ink effort`'s `simulated`: the simulated `coordinates`; how far it was
  stepped (`end`), why it stopped short (`stopped` {t, why}, null where it
  ran its span), its `steps`, `rejected` steps and `evaluations`, its
  `method`, `accuracy` null; and, with springs, `springs`: `joints`, each
  released joint's largest following error (`peak`, `at`), its value at
  the `end`, its spring's largest force (`effort`) and, once the written
  motion is at rest, its `ringing` (`from` then, `amplitude` half its
  swing, the `frequency` of the mode carrying most of it and that mode's
  `share`); the joints `held` without inertia; `spans`, each spring line's
  `least` and `most` tension with when (0 is slack); `still`, when the
  written motion comes to rest for good. Where nothing starts,
  `simulated.refused` says why, the efforts standing; where some parts are
  not held at the start, `simulated.left` names each {joint, why}. Where
  one gives way later, `end` and `stopped` are its, and every joint and
  span that asks nothing of it is read over the whole span.
- Only root's mechanism is simulated: `ink effort --target A` on another
  assembly reads its coordinates as written.

It stops, the motion read up to that moment and refused past it, saying
when and why, where the mechanism cannot go on: a dead point of a loop
(the simulated coordinates' generalized inertia has grown 10⁸-fold, its
closure's parts no longer move as one, or its closure turns over within
a step: between each two of the step's evaluations it is read along the
curve their values and their rates over t fix, and held clear of losing
its rank all along it, by as much as a moment asks before it keeps a
direction, so a loop coasting through a dead point with no
force in its links, or through it and back between two evaluations, is
not stepped across; and what its balances leave free beside it, a
belt's pretension, is held clear of its links all along, turning toward
one by no more than a moment reads as none, so it does not reach a link
between two evaluations: Loops); a
drive past its
curve's last speed; no inertia along a simulated coordinate pushed along
it (one within a billionth of what its bodies' masses and inertias sum to
there is none, as the modes read it: an idler given `(attr spin-inertia
0)` turned by it alone); accelerations not found; a command or state not finite; past 20000
stages evaluated; coordinates at rest whose holding does not settle
(letting one go changes what holds another); a self-locking coupling
driven back, from rest by more than its friction holds or while moving,
where that leaves a negative effective inertia (I + EB m r^2 below 0: a
light rotor under a heavy load, which a rigid model gives no one motion;
write the motion and read its effort instead), one it leaves positive
being stepped; or where inverse dynamics refuses the
forces (a coupling with no efficiency passing power along a simulated
coordinate, tensions not found, a body whose shape moves). Refused at the
start: no rest where the springs can hold the mechanism (naming the
joint); a motion of the released joints that nothing resists (naming its
joints); a rigid line between joints the springs release (naming it); a
body tied to a released joint by the drives' expressions alone; a
simulated coordinate moving nothing but released joints.

### Steps

Over a span an effort, and the claims on it, are measured at moments: the
span's two ends and moments chosen from the motion. Steps are halved
until, inside each, nothing the effort rests on (a coordinate's speed or
acceleration, a body's motion, a load and the point it acts at, a belt's
line, pretension and efficiency, the frame a reaction's claim is in)
strays from its value at the step's middle by more than 1% of its peak,
and each effort lies within 4% of its peak of the line through its
neighbours. An actuator's peak effort and least margin to its limits are
read where they turn back, found by bisection.

Where a branch of any of those or of an actuator's limit flips (a select,
floor, max or abs on t: a drive disabled for 0.2 ms, a push of 0.1 ms) is
found from what it is written as, to the resolution of t, and measured on
both sides. So a burst is read however short it is beside the motion, and
at its height where it jumps to or from it; one
written as a steep curve and not a branch (a narrow `exp`) is not
stepped over but left `loose`.

- A step where a coordinate's position or speed may jump is `unchecked`.
- A step still coarser after 4096 adaptive steps, one a limit may jump
  in whose range over the step can cross the effort, or one with more
  flips than are followed (512), is `loose`.
- A claim whose steps include a `loose` or `unchecked` one is `unknown`,
  unless a moment measured fails it.
- Where a motion's pieces join (a `clamp`'s end, a start, a stop), each
  piece is bounded on its own side and the claim must hold on both. A
  smooth join settles as any moment does; where the acceleration jumps,
  the effort just before it and just after are both judged.

A body spinning with a link (a rotor, a pulley on its shaft, a grub
screw in that pulley) is read with its spin at rest where its departure
from round moves each effort by at most 1% of its peak, or, where
following its spin would pass the step budget, by less than each claim's
margin; otherwise its rotation is followed as any body's. A departure its
measure cannot resolve is not read as none: it is carried at every angle,
in each effort's band. `motion.basis` names each such body, what its
moments are known to and the most it moves each effort.

**An effort claim's value** at a step is `min(effort - LO, HI -
effort)`. Its band B is what can move that effort: rounding, the
departures of bodies read at rest, the bodies' measured masses, and a
coupling's loss resting on bodies it leaves out. With X the claim's
`(accuracy x)` (0 where it gives none), the step holds where the value is
at least B − X, fails where it is below −B − X (or where the effort at
that moment is past a limit by more than its own band and X), and is
`unknown` between, saying the effort, the limits and B's parts. `ink
effort`'s facts and `(effort-rms PATH)` carry the same band. A failing
claim gives its first failing moment; a holding one its value nearest
its bound. Between moments an effort is an estimate (`"accuracy": null`),
unless it is bounded there.

**Between its moments** an effort claim is bounded, not estimated, on a
rigid mechanism whose motion is a field of t, with as many drives as
coordinates in each set they join or more, its couplings a fixed-axis
train (belts, meshes, racks and screws between shafts that do not move)
each giving its efficiency, and its rating not one number. Each step's
effort is enclosed over every moment of the step at once: a step whose
bound lies inside the limits is proven, one crossing a limit is halved
(at most 4096 halvings in all), and a failure found at a halved step's
middle is its witness. A step not settled (a dead point, a bound still
crossing at the budget) keeps its moments' reading, an estimate. The
bound is not made where the motion is simulated, sprung or moves through
a solve, carries material round a path, or has other couplings (a planet
on its carrier, a routed belt, a one-way line that can go slack, a
loop's closure, more than 8 places a loss is charged). `motion.basis` says which, and how
many steps were proven, halved and left to their moments.

### Scope and limits

What these answers are:

- Efforts, reactions, shares, tensions and RMS are measured at moments
  (Steps): estimates, not bounds over the span between them, but for an
  effort claim the bound covers (Steps, between its moments), which is
  bounded over every moment of each step it settles. The masses
  are measured to 2%, and their centres and inertias to the same share
  of their own scale, each proven. An effort, and an RMS effort, carries
  how far its bodies' measured mass, centre and inertia, and its carried
  bodies' measured mass per mm, can move it within those bounds: a claim
  within that of its limit is not settled. A
  simulated motion carries how far they move it, to first order
  (Simulation, Masses).
- Modes are a linearisation about a pose; a following error's band is
  measured, not a bound; a simulated motion's masses' band is first order,
  not a bound.

What is not modelled:

- Friction at rest above the friction moving (one efficiency gives
  both), and a coupling held where its own speed stops while the
  coordinates setting it move on (Simulation, Sticking).
- Contact and hard stops: a joint's limits are claims the motion may
  fail, not stops; nothing collides.
- Damping: none is stated, so a ringing does not decay (the integrator
  damps it slightly, within the band).
- A motor's rating, `effort-limits` and `effort-rms` name the joints and
  cable chains whose friction the effort leaves out. A load can stand in
  for that friction. `ink effort` lists them all (`friction_left_out`).
  The rest: a coupling's loss where it gives no efficiency (its
  efforts, and its train's reactions and tensions, refused); the force a
  mesh's sliding friction puts along its line of centres, and what reacts
  a routed belt's friction through its other parts' supports.
- Steppers are linear about their holding stiffness: a torque past that
  line, and so a lost step, is not seen.
- Springs are linear and lossless: no tooth or mesh stiffness, no
  backlash, no sprung coupling's loss, no belts' own mass in modes or
  springs, no tensions' stiffness, in modes no weight's or load's either,
  no shaft coupling's torsional stiffness (a shaft coupling is rigid; in
  modes it ties its joints as any rigid line does).
- A shaft coupling's misalignment: its two shafts are on one axis, or
  it is refused; what a flexible coupling's offset or tilt pushes on the
  bearings is not given.
- Rigid and sprung parts mixed: a rigid line between joints the springs
  release is refused, and an actuator whose coordinates move what the
  springs release has its effort refused.
- Bodies whose shape moves with no `carried` describing them, or whose
  mass or density is written to change,
  (`deforming`) are left out of every effort.
- How hard a wire of a `(wiring ...)` pulls where parts move apart, in a
  cable chain or hanging, and what one weighs that hangs so, is not laid, or
  is laid only as the model stands. Every effort, reaction and tension
  that a joint it crosses, or one a coupling joins to that, is asked for
  names it, and is an estimate whatever accuracy it states
  (`wires_left_out` in `ink effort`).
- A wire can rest on a part even if neither end is attached to it.
  `wires_not_counted` lists these possible loads by actuator. The central
  effort excludes their weight. Ink estimates how much of the margin their
  full weight could use at the least favourable point on a moving rigid
  body. For a translating part Ink also tests the load if the wire
  follows its acceleration. A close rating stays open, as does one
  without a finite allowance. The RMS band includes the allowance.
  Support, pull, rotation of the wire, contact with a moving belt and
  bearing loads remain unknown. The allowance
  cannot certify loaded motion, force or power. A spring simulation
  cannot settle a positive rating with an omitted wire load.
- Actuators that couplings join share by a fixed policy (The effort);
  shares statics leaves open are refused (Supports).
- No form closes a loop by solving it: a loop is placed by its closed
  form, and a relation closes it (Loops). Placed by its formulas alone,
  with no such relation, it gives no loads at its pins (a reaction on its
  links is unknown), and takes no notice of a pose where it cannot close
  (`sqrt (max a 0)` keeps its formulas defined there, and efforts are
  given for a stretched link): relate it, or claim its closure (the
  catalog's linkages' `coupler-closure`).
- A loop's closure is ideal and rigid: no pin's friction or clearance, no
  link's stretch. A redundant loop's forces, and its efforts, are refused
  (Loops); so is every answer at a dead point.
- A load averaged over a motion for life (a gearbox's average torque, a
  power mean weighted by speed and time; a bearing's mean equivalent load)
  has no value: a motor's RMS does (`effort-rms`), and a bearing's life is
  read at each moment's load.

Known limits of what is found:

- A simulation runs to the moment asked, past the call's time limit;
  under `ink mcp` such a call is stopped at the limit with no answer.
