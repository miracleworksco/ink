## Magnetics

`(magnetics ...)` answers what field a model's permanent magnets and
coils make: its strength over a sensor, how even and how well aligned it
is, and the force each magnet or coil feels from the others. A body
declares itself a magnet or a coil, so the field follows the parts as
they are placed and moved. Every source has a known formula, so there is
no mesh and no resolution to choose.

### Quick start

Two disc magnets and a Helmholtz pair hold the field on a diamond sensor:

<!-- example examples/bias-stage.ink -->
```lisp
; The bias field of a nitrogen-vacancy magnetometer: two N52 disc magnets on one axis hold the
; field, and a Helmholtz pair round them trims it. The diamond sits in the middle.
; ink magnetics examples/bias-stage.ink: the field over the diamond, and the forces;
; add --out field.png for a picture.
(import "std")

(def gap 60)                                 ; between the magnets' near faces, mm
(def bias-current 0.5)                       ; the coils' current, A

(body disc (shape (cylinder-z 10 5)) (attr density 7.5g/cm3)
  (attr magnetic (permanent-magnet (cylinder 10mm 5mm) (remanence 1.45))))
(def winding (subtract (cylinder-z 42 4) (cylinder-z 38 5)))
(body coils (shape (min (move winding 0 0 20) (move winding 0 0 -20)))
  (attr magnetic (current-coil (helmholtz 40mm) (turns 100) (current bias-current))))
(body diamond (shape (box 2 2 0.5)) (frame centre (at)))

(assembly root
  (instance low disc (at (move 0 0 (- 0 (/ gap 2) 2.5))))
  (instance high disc (at (move 0 0 (+ (/ gap 2) 2.5))))
  (instance coils coils (at))
  (instance diamond diamond (at)))

(magnetics bias (region (sphere 1mm) (frame-of root/diamond centre)))   ; 2 mm across

(require strong-enough (min-flux-density bias > 0.010))     ; tesla
(require even-enough (flux-variation bias < 0.01))          ; largest less least, over the mean
(require on-axis (flux-tilt bias < 0.5deg))
(require magnets-hold (magnetic-force bias < 1N (of root/high)))
```

Run from sim/ (under a second):

<!-- run -->
```sh
ink require examples/bias-stage.ink
```

```json
{"all_yes": true,
 "requirements": [{"name": "strong-enough", "verdict": "yes", "value": 0.0197, "band": {"low": 0.0197}},
                  {"name": "even-enough", "verdict": "yes", "value": 0.0066, "band": {"high": 0.0070}},
                  {"name": "on-axis", "verdict": "yes", "value": 0.126},
                  {"name": "magnets-hold", "verdict": "yes", "value": 0.139}]}
```

The diamond sees 19.7 mT, within 0.66% of even (0.70% at the very most)
and tilted at most 0.13 degrees. By hand the coils give (4/5)^1.5 mu0 N I
/ R = 1.12 mT of it. `ink magnetics` gives the whole answer, and a
picture:

<!-- run -->
```sh
ink magnetics examples/bias-stage.ink --out field.png
```

```json
{"region": {"variation": {"percent": 0.663, "ppm": 6631.4}, "tilt_deg": {"deg": 0.126}},
 "centre": {"magnitude_mt": 19.74, "magnitude_gauss": 197.4}}
```

- `region`: |B| at its least, largest and mean, `peak_to_peak_t`, the
  `variation` (peak to peak over the mean) as a fraction, percent and ppm,
  and `tilt_deg`, the widest angle between B and the region's z. Each has
  its `bounds`.
- `centre`, and `probes` at each point of `--points '[[0,0,10]]'`: B
  (`b_t`, tesla; its size in mT and gauss too), its gradient
  (`gradient_t_per_m`, row i column j dBi/dxj; and in G/cm) and what
  rounding may put each off by (`error_t`, `gradient_error_t_per_m`).
- `sources`: each magnet and coil, its moment (A m2), and the `force_n`
  and `torque_nmm` (about its own origin) it feels from all the others,
  in the world's axes.
- `out`: a slice of the field, |B| as colour on a log scale and arrows
  along B. `--plane xy`, `xz` (default) or `yz`; `--through` where it cuts
  the third axis; `--span` how many mm it shows, about the region.

### Forms

```lisp
(body disc (shape (cylinder-z 5 3))
  (attr magnetic (permanent-magnet (cylinder 5mm 3mm) (remanence 1.45))))

(permanent-magnet (cylinder R L [BORE-R]) (remanence BR) [FRAME])         ; along z; a ring with BORE-R
(permanent-magnet (block SX SY SZ) (remanence BR) [FRAME])                ; along z
(permanent-magnet (block SX SY SZ) (remanence BX BY BZ) [FRAME])          ; any way
(current-coil (loop R) (turns N) (current I) [FRAME])                     ; all turns at R
(current-coil (solenoid R L) (turns N) (current I) [FRAME])               ; one layer
(current-coil (solenoid R-INNER R-OUTER L LAYERS) (turns N) (current I) [FRAME])
(current-coil (helmholtz R) (turns N) (current I) [FRAME])                ; two loops R apart, N turns each
(current-coil (maxwell R) (turns N) (current I) [FRAME])                  ; two loops sqrt(3) R apart, opposed
(current-coil (path P P ...) (turns N) (current I) [FRAME])               ; straight wires, P (vec x y z)

(magnetics NAME [(of TARGET)] [(region SHAPE FRAME)])
(region (sphere R) FRAME)  (region (box X Y Z) FRAME)  (region (cylinder R L) FRAME)
```

- A body is a source by its attribute `magnetic`, one source or a `(vec
  ...)` of them. It sits with its middle at the body's origin and its axis
  along the body's z, or at FRAME, a frame in the body's coordinates such
  as `(at (rot-y 90) (move 0 0 5))`.
- Remanence is in tesla and current in amperes, plain numbers: ink has no
  unit for either. Use your magnet's data sheet (an N52's is about 1.45). A
  negative one points the other way. Current runs round z by the right
  hand, or from a path's first point to its last. Both, and every size, may
  read params and `t`.
- A magnet may touch another or a coil. It shares space with neither: a
  magnet or a wire in a magnet's metal is an error.
- The attribute states the magnet; the body's shape draws it. `ink
  magnetics` warns where a magnet and its body differ, away from the
  edges.
- `(magnetics NAME)` takes every source under `root`, or under TARGET, at
  one moment (`--t`). With a region, it answers for the field in it; the
  region's frame may be a part's, `(frame-of root/sensor die)`.
- Arrays (Halbach, opposing pairs) are instances: one body per
  magnetization, or one body turned.

### Claims

```lisp
(require strong (min-flux-density bias > 0.010))          ; tesla, the least |B| in the region
(require safe (max-flux-density bias < 0.050))
(require about (mean-flux-density bias > 0.012))
(require even (flux-variation bias < 1e-4))               ; (largest - least) / mean: 100 ppm
(require aligned (flux-tilt bias < 1deg))                 ; from the region's z
(require holds (magnetic-force latch > 15N (of root/keeper)))
(require calm (magnetic-torque latch < 5N*mm (of root/keeper)))
```

A claim rests on its sources, their placement and shape, and its region: a
mass or density in the model is no part of it.
A claim holds or fails only where the whole band does. Where a region or
a force has no band the claim is not settled, and says why. Where the
field in the region is or may be zero, its evenness and tilt are undefined
(null), and a claim on either is not settled. So is one on a region so far
from the origin that a double cannot place its points. Over a motion, a
claim is read at moments and is not settled between them: ask it at one
(`--t`), or over a short span.

### How it is worked out

- A block's poles and a straight wire have closed forms. A cylinder's
  poles, a loop and a solenoid are one integral round the rim, summed at
  enough points to converge to rounding. The gradient is the formula's own
  derivative, not a difference.
- **A region's bounds.** B is read on a grid that reaches the region's
  surface. A field this far from its sources can vary only so fast, which
  bounds it between the points. The bounds assume a double's rounding is
  as small as `error_t` says; they are not interval proofs. They need every
  magnet, wire and winding outside the ball about the region. Otherwise
  `bounds` is null, and the values are the largest and least read.
- **Forces** are the field of the others on every pole face or turn, summed
  over panels small enough that how fast the others' field can vary bounds
  the error (`force_error_n`, `torque_error_nmm`). Where a magnet touches
  another or a coil, an edge or wire comes as near, or the parts are too far
  from the origin for a double to place them, nothing bounds it on either:
  the error is null, the force an estimate (`force_estimate` says so), and a claim on it is not
  settled. Ask it with a small gap: two 10 mm discs 0.01 mm apart are bounded
  to about a millionth of a newton. `as_a_dipole` is what a point dipole would
  feel, with how far off that is.
- A point on a magnet's face or a winding, or at an edge or a thin wire, has
  no one value: it is `refused`, with why and how far to move.

Checked against textbook formulas (`ink-fem/src/magnetostatics/tests.rs`):
loops, Helmholtz and Maxwell pairs, solenoids, disc, ring and bar magnets,
wires; off the axis, elliptic integrals and high-precision integration;
no divergence and no curl in free space; the same field however the rig is
turned; forces between loops (to a ten-thousandth of their size apart), distant
dipoles and touching bars.

### What it does not model

- **Iron and steel.** Nothing is magnetized by the field: no yokes, keepers,
  steel plates or cores. Near any, the answer is wrong.
- **How real magnets differ.** Each is magnetized evenly, by the same amount
  in any field. A real one's remanence varies by a few percent and falls as
  it heats; near an opposing magnet it is weakened a little, or for good.
- **Cylinders magnetized across their axis** (the diametric magnets rotary
  encoders use), spheres and arcs.
- **Wire thickness.** A loop's turns share one line, a solenoid's layer is an
  even sheet. Keep a few wire diameters away.
- **Change over time.** Each moment is steady: no eddy currents or induced
  voltage. The earth's field, about 0.05 mT, is not added.
- A source's force is from the other sources, not its own (a pair's loops
  on each other).
