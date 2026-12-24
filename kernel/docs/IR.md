# ink language reference

A document is a sequence of top-level forms in S-expression syntax. `;` starts
a comment.

A code block here that begins `(import "std")` is a whole model: it loads
as written. Any other is an excerpt, read with std and the names the text
around it gives.

## Tour

A name in parentheses, like (Claims), is a section with the detail: `ink
spec --section Claims` reads it.

A design is `.ink` text files of forms in parentheses; a comment runs
from `;` to the line's end. `ink COMMAND FILE` runs a command on one and
prints JSON.

**Shapes.** A shape is a field: one function f(x, y, z) of position in mm,
negative inside, a regular solid (Fields): two blocks placed flush are
one solid, and a slit needs a width.
`(min a b)` is
the union of a and b, `(max a b)` their intersection and `(neg a)` a's
outside. Every expression is a solid, so no operation can fail.

std, the standard library (`(import "std")`, written in ink), gives:

- `(subtract a b)`: a with b cut away;
- primitives centred on the origin: `(box sx sy sz)`, `(cylinder-z r h)`,
  `(sphere r)`;
- 2D profiles such as `(rect-2d sx sy)` or `(polygon ...)`, made solid by
  `(extrude-z g z0 z1)` or, built in, `(revolve-z g)`;
- `(move f dx dy dz)`, `(rotate-z f deg)`;
- fillets, threads, gears, sheet metal and materials.

`ink std` lists its contents; `ink std --section NAME` reads a section.

**Names and numbers.** `(param name default)` is a dimension any command
can set (`--param hole=6.2`); `(param name "Ada")` a text, such as a name a
customer types (`--param name=Grace`; Text params). `(def name expr)` names
a value, `(fn name (args) expr)` a function. A param's name and an import's namespace are
plain names: letters, digits, `-` and `_`, starting with a letter.
Namespaces join with `.`.

A bare number is in mm, g, N, MPa, N mm, °C or s, or names its unit,
metric or imperial: `0.25in`, `50lbf`, `68degF` (Units). Angles are
degrees, but `sin`, `cos` and `tan` take radians.

**Bodies.** A body is one part: a shape, attributes and named frames.
`(attr material "steel")` gives `ink mass` its density and packages
(add-ons such as dynamics) its other properties. A frame is an origin and
axes, `(at (rot-x 180) (move 0 0 5))`: turn, then move. A frame where
parts touch sits on the touching face, z out of the part.

**Assemblies.** An assembly places parts frame to frame, not at
coordinates. `(instance b bolt (frame-of p top) seat)` puts the bolt's
frame `seat` on frame `top` of `p`, an instance placed before it, face to
face: z axes opposed, x along x. `(shape-of root/b)` is a placed part's
shape; `(shape-of root/b shank)` is the piece of it built as `(tag shank
...)`. A joint gives an instance one motion, `(turn z DEG)` or `(slide x
MM)`, in params and the time `t` in s. `(t-span 0 2s)` is the time that
claims about the motion cover.

**Claims.** `(require NAME CLAIM)` states a requirement: `disjoint`,
`clearance`, `touches`, `subset`, `value`, `volume`, `integral` and more
(Claims). `ink require FILE` answers each yes, no, not settled or
not available; under that, the prover's `status` is `holds` (met, to its
accuracy), `fails` (not met) or `unknown` (undecided, often with a hint
saying what would decide it). The accuracy is how far off an answer may be: 0.05
mm by default, a part's `(attr tolerance x)` or `(accuracy x)` after the
claim to change it; `null` marks
an `unknown` or an estimate. `res` is how finely ink looks, a cell size
(Resolution).

```lisp
(import "std")
(param hole 6.6)                                 ; M6 clearance, mm
(body plate (shape (subtract (box 40 40 5) (cylinder-z (/ hole 2) 10)))
  (attr material "aluminum-6061")
  (frame top (at (move 0 0 2.5))))               ; on its top face, z up out of it
(body bolt
  (shape (min (move (cylinder-z 5 4) 0 0 2)      ; the head, above its seat
              (tag shank (move (cylinder-z 3 12) 0 0 -6))))
  (attr material "steel")
  (frame seat (at (rot-x 180))))                 ; under the head, z down out of it
(assembly root
  (instance p plate)
  (instance b bolt (frame-of p top) seat))
(require seated (touches (shape-of root/p) (shape-of root/b)))
(require free-fit (clearance (shape-of root/p) (shape-of root/b shank) 0.2))
```

Both claims hold. With `--param hole=6.2`, free-fit fails: its witness is
two points 0.15 mm apart.

**The loop.**

1. Write the model.
2. `ink check`: what loaded, and errors and warnings that say how to fix
   it.
3. `ink render --out FILE.png`: four labelled views. Fix until it looks
   right.
4. Claim what the design depends on, and run `ink require`.

A wrong placement passes check, so claim where each part must be
(Placement by example).

`ink help` lists the commands, among them `interfere` (parts that
overlap, at rest or moving) and `mesh --out FILE.stl` (or .3mf, .glb). A parts catalog,
installed apart from ink, adds parts: `(import "parts/FAMILY/NAME.ink" as
b)` names its bodies `b.NAME` and its record `b.spec` (Top-level forms: Libraries).
With none installed, ink asks [ink.parts](https://ink.parts) for each part as
a model first names it (Libraries). To use one you have, point `INK_PATH` at
the directory that holds the catalog's `parts/`, not at `parts/` itself, then load a model that imports one of its parts:

<!-- not run: it needs a parts catalog, which ink does not ship -->
```sh
export INK_PATH=/path/to/catalog   # the directory holding parts/
ink check model.ink --load         # its "parts/..." imports now resolve
```

## Units

A bare number is a length in mm (so an area in mm² and a volume in mm³),
a pure number, or, where a pose is taken (`rotate`, a turn's drive), an
angle in degrees. Every other quantity says its unit where its number is
written: `(attr mass 12g)`, `(force 5N)`, `(t-span 0 2s)`,
`(speed-limits -90deg/s 90deg/s)`. A bare number where one is read is an
error that names the unit to write; a bare 0 and an infinity stand, being
no quantity's. A value worked out says its unit by a product, `(* 1g (get
spec "mass-g"))`, or, as a temperature must (a point on a scale is not
multiplied into), by a zero of its unit added to it: `(+ 0degC (* 2 x))`,
`(+ 0deg/s rate)`. Beside a quantity that is not a length or an angle a
bare term is an error too (`(- t 300)`, `(+ p 0.2)` beside a pressure):
nothing says its unit, so say it (`(- t 300ms)`). So is a value whose unit
a function lost (`(exp 1g)`, the sine of a length): divide what goes in by
its unit first. A placement's numbers are lengths and angles: `(move 2s 0
0)` and `(rot-z (* 360 t))` are errors. A param whose default is such a
quantity is given with its unit (`--param m=50g`, an import's value, a
tolerance's ends), whatever unit the default was written in. The product says
the unit of a pure number only: a formula that has already mixed a bare
number with a united one (`(/ rate 60rpm)`, rate bare) has a dimension
of its own, and is refused where another quantity is read, so say each
number's unit where it is written (`(/ (+ 0deg/s rate) 60rpm)`).

`t` is a time, in seconds, and a motion's formula carries it as any
quantity: a rate times it is a place, `(* 360deg/s t)`, `(* 20mm/s t)`;
a time is taken from it with its unit, `(- t 0.3s)`, and a share of one is
a pure number, `(/ t 0.5s)`; a sine takes an angle, `(sin (* 180deg/s
t))`, or a pure number (radians). A turn's drive is an angle and a
slide's a length: a bare number is one (a pose, in degrees or mm), a
number times t is a time and is refused, saying what to write. The rate
of a drive over t, `(diff angle t)`, is a turning rate or a speed (of a
pose held, a bare 0: `(+ 0deg/s (diff angle t))` reads either as a
turning rate). A formula that works in bare numbers takes t out as its
number of seconds, `(/ t 1s)`.

The unit a form's answers are in, and `(* 1UNIT x)` reads x in: masses
g, densities g/mm³, forces N, pressures and stresses MPa, torques N mm,
temperatures °C, times s, frequencies Hz, powers W, speeds mm/s, turning
rates deg/s, gravity m/s², conductivity W/(m K), specific heat J/(kg K),
convection W/(m² K), currents A, voltages V, resistances ohm, charges C,
capacitances F, inductances H.

A number that names another unit is converted: `(box 4in 2in
0.25in)`, `(param tq 12lbf*in)`, `(attr density 7.85g/cm3)`, `(* 3000rpm
t)`. The units:

```
length       mm cm m um in ft thou mil
area         mm2 cm2 m2 in2 ft2           volume   mm3 cm3 m3 mL L in3 ft3
mass         g mg kg lb oz                density  g/mm3 g/cm3 kg/m3 lb/in3 lb/ft3
force        N kN lbf                     torque   N*mm N*m lbf*in lbf*ft in*lbf ft*lbf
pressure     MPa Pa kPa GPa bar psi ksi Msi
temperature  degC degF K                  time     s ms min h
frequency    Hz kHz                       power    W mW kW hp BTU/h
speed        mm/s m/s in/s ft/s ft/min    turning  deg/s rpm rad/s
angle        deg rad                      turning acceleration  deg/s2 rad/s2
acceleration m/s2 mm/s2 ft/s2 in/s2       flow     mm3/s mL/s mL/min L/s L/min in3/s gpm cfm
viscosity    Pa*s mPa*s cP                conductivity  W/m/K BTU/h/ft/degF
specific heat J/kg/K BTU/lb/degF          convection    W/m2/K BTU/h/ft2/degF
heat flux    W/mm2 W/in2                  stiffness     N/mm lbf/in
inertia      g*mm2 kg*m2 lb*in2           energy        J kJ Wh mWh kWh
current      A mA uA kA                   voltage       V mV uV kV
resistance   ohm mohm kohm Mohm           charge        C Ah mAh
capacitance  F mF uF nF pF                inductance    H mH uH nH
```

- A power-of-ten conversion is exact (`2.7g/cm3` is exactly 0.0027);
  others are a rounded multiply. The inch, pound and pound-force are the
  international ones.
- `68degF` is the temperature 20 °C. A temperature difference has no
  literal: write it in °C. An accuracy or tolerance in degF or K, alone
  or in a sum, is an error.
- An energy is a force times a length, as a torque is, so the two are one
  quantity: `1J` is `1N*m`, 1000 N mm. A form that takes a torque takes a
  number in J, and an answer that is an energy is in N mm.
- Case tells units apart: `mohm` is a thousandth and `Mohm` a million,
  `C` a charge (a temperature is `degC`), `F` a capacitance (`degF`), `H`
  an inductance (an hour is `h`), `A` a current.
- Only numbers carry units. Give a bare number its unit by multiplying:
  `(* n 1in)`.
- Where a form takes a known quantity (a package form's forces and
  temperatures, a claim's bound on a metric, `clearance`, `volume`, `res`,
  a joint's limits, a body's density), another quantity's unit is an
  error saying what it takes and where that number is written. A number
  keeps its unit through names, lets, calls, the branch an `if` takes and
  a `for`'s elements, and through sums, whose terms with a unit must be
  one quantity, every one of them checked (a bare term uses the
  language's unit).
- A product, a quotient, `square`, `sqrt` and a whole-number `pow` are
  the quantity their operands make: bare operands are pure numbers and
  only scale (`(* 2 p)`, `(* n 1in)`), and operands with units combine,
  so `(* 50lbf 15mm)` is a torque, `(/ 10N 2mm2)` a pressure, `(* 12V
  2A)` a power, `(/ 12V 2A)` a resistance and `(* 10kg 9.81m/s2)` a
  force, 98.1 N (the number is put in the quantity's unit: ink's grams
  and m/s² alone would make it 98100). Units that cancel
  leave a pure number (`(/ 2in 4mm)` is 12.7, `(* 1mm (/ 1 1mm))` is 1).
  What they make that is no quantity above (a force times a time, four
  lengths) has no unit and is taken wherever a bare number is, its
  number in the base units g, mm, s, K, deg and A whatever its operands
  were said in and however they were grouped (`(* 2N 3s)` is 6000000
  g mm/s), and its powers are kept: it is never a pure number to be given a unit again,
  and is a quantity again when what is left is one (`(/ (* 2N 3s) 1s)` is
  2 N). The arithmetic is one, however it is reached: written, applied,
  folded, reduced, mapped.
- A sum, a difference, `min`, `max`, `neg`, `abs`, `floor`, `select`, a
  name (`tag`) and a promise (`lipschitz`) keep the dimension of what
  they are given. A sine, cosine or tangent of degrees, and `atan2` of
  two values of one dimension, are pure numbers. Any other function of a
  value with a unit (an exponential, a derivative, the sine of a length)
  is no quantity, marked so, with no powers: not a pure number, and a
  sum, a `min` or a `max` with such a term is no quantity either: it
  never takes another term's unit. (A bare term in a sum is taken in the
  other's unit, as it always was: every shape subtracts a length from a
  bare x.)
- A comparison, `(< a b)` or a value claim's, is of one quantity: `(< 5V
  2A)` is an error. So is a value whose unit was lost, by a root that is
  no quantity (`(sqrt 9V)`) or a function, beside one with a unit: divide
  by the unit first, `(> (sqrt (/ v 1V)) 3)`. In an expression a bare
  number is taken in the other's unit. A power is a pure number: `(pow 2
  t)` is an error, `(pow 2 (/ t 1s))` is not.
- An angle is a quantity, in degrees (`90deg`, `1.5708rad`); a form that
  takes an angle reads a bare number as it always did (degrees; radians
  for `sin`, `cos`, `tan`), and one said with its unit as the angle it
  is, so `(sin 30deg)` is 0.5. A turning rate times a time is an angle,
  degrees per mm times mm/s a turning rate, `(/ 360deg 60rpm)` a second.
  Arithmetic never drops or converts an angle: its power is carried
  like any other, so a product is one value however it is grouped,
  ordered or reached. `(* 1N*m 60rpm)` is "power with one power of
  angle", no quantity above, and stays that.
- A radian appears only where a value is read as a quantity: in a form
  that takes one (a speed limit, a mass), in a `fact`, in a printed
  unit. There a value that is that quantity times a power of angle is
  read with the angle in radians, as in every formula that has one:
  torque times a turning rate as power (`(* 1N*m 60rpm)` reads 6.28 W), a
  radius times one as a speed, a radius times an angle as an arc's
  length, power over a turning rate as a torque. To take the angle out
  inside an expression (a sum needs one dimension), divide by `1rad`:
  `(+ (/ (* r a) 1rad) 5mm)`. A bare number is a pure number, so
  `(/ 360 60rpm)` reads 57.3 s, 360 radians' worth: write `360deg`.
- A frequency and a turning rate are never read as each other: a cycle
  is not a radian, and a speed over a length is a shear rate as often as
  a spin. Each is refused where the other is taken, saying what to
  write, and the two ways a per-second arises differ by 2π: a speed over
  a radius is radians a second, `(* (/ v r) 1rad)` (a drum's or a rolling
  wheel's rate); a count of turns a second is `(* 360deg f)`; and a rate
  as turns a second is `(/ w 360deg)`. A
  root that halves an angle's power (`(sqrt (/ k I))` of a spring's
  stiffness per radian over an inertia) is no quantity, with no powers:
  it is refused against a frequency or a rate. Say the radians:
  `(* 1rad (sqrt (/ (* k 1rad) I)))` is the turning rate, and that over
  `360deg` its cycles a second.
- A joint's motion over t says its units, t being seconds: a rate where
  the number is written (`(* 60rpm t)`), an amplitude and the sine's
  turning (`(* 45deg (sin (* 180deg/s t)))`), a speed and a radius theirs
  (`(* (/ v r) 1rad)` is the turning rate). A number times t is a time,
  and a turn's or a slide's drive refuses it. A pose held is a bare
  number, in degrees or mm.
- A temperature in K, degC or degF is a point on its scale: multiplying,
  dividing or raising it is an error, in every scale alike. A temperature
  less a temperature is a difference, an amount in kelvins whatever the
  scales (`(- 100degF 50degF)` is 27.8): it scales and multiplies like
  any quantity, `(* 1W/m/K (- 300K 290K))`. A difference added to a
  temperature is a temperature. A form that takes a temperature cannot
  tell a difference from a point.
- When a parameter default contains a number with a unit or its value
  carries a unit, give units on command-line overrides, import arguments,
  selected cases, and tolerance deviations. For example,
  for either `(* 200 1GPa)` or `(+ 200GPa 0)`, write
  `--param modulus=210GPa` to override the default with 210 GPa.
  Bare values are accepted when the default's known unit and all its
  written units are native, as in `(param wall 2mm)`. Bare zero is also
  accepted on scales with a common zero. The zero exception applies to a
  scalar or a zero-width range at zero. If either command-line endpoint
  has a unit, write one on both. A bare default accepts an override in the quantity
  expected by the consuming form.
- An explicit pressure can exceed 1 MPa in magnitude. Bare pressure
  must be strictly between -1 and 1 MPa. A bare nonzero term in a sum,
  difference, minimum or maximum makes the result count as bare. A bare
  constant zero preserves the other term's unit in these operations.
- A bare value uses the form's documented native unit. Ink cannot detect a
  mistaken conversion, or a wrong unit of the same quantity, if the result
  is plausible. For example, bare `200` in an `E` clause means 200 MPa.
- Body, study and mass-objective densities are checked in g/mm³. A uniform
  density must be zero or in 5e-8..0.023. A graded or ranged density can
  fade to zero. It must stay in 0..0.023 and either be zero throughout
  or reach 5e-8 somewhere in the material and parameter range. A fluid
  density must stay in 5e-8..0.023. A published mass's implied density is
  checked when measured. A claim needs its measurement bounds inside the
  allowed range. `ink mass --density NAME` checks the named
  attribute on each body it weighs. A fluid's viscosity is checked in
  1e-7..1e9 Pa·s, thermal conductivity in 1e-5..1e5 W/(m K), and
  specific heat capacity in 0.001..20000 J/(kg K). During assertion,
  a material check on a placed field follows it to its body (a field a
  claim itself moves, rotates or mirrors is not followed). An invalid constant or a range on a setting fixed at load
  time can prevent the file from loading.
- Command options that are lengths or times take units (`--res 0.01in`,
  `--param wall=0.25in`, `--density 0.284lb/in3`). A `--param` value or
  range in a unit (a range's ends one quantity, as a sum's terms) is the
  param's, wherever the param goes: checked against its default's quantity
  and every form that uses it, at every value a run tries. `--points` and
  `--rays` are mm.

Worked imperial example — native length and angle units flow directly through
user-defined helpers, `std` geometry and motion drives with no `(inch ...)`
conversion wrappers:

```lisp
(import "std")
(t-span 0 1s)
(def width 10.5in) (def thick 0.5in) (def pitch-r 0.75in)
(fn bracket (w th) (subtract (box-bounds 0 w (- th) th 0 2in) (rod-z 0.1in -1in 3in (* 0.5 w) 0)))
(body arm (shape (bracket width thick)) (attr material "aluminum-6061") (frame tip (face-at +z width 0 2in)))
(body drum (shape (schematic-pulley pitch-r 0.5in)) (attr material "steel"))
(def spin (* 90deg/s t))
(assembly root
  (instance d drum (at +x) (turn z spin))
  (instance a arm (at (move 0 2in 0)) (slide z (* pitch-r (/ spin 1rad)))))
(require reach (value (nth (get (frame-of root/a tip) "origin") 2) >= 2in))
```

Notice `(* pitch-r (/ spin 1rad))`: dividing the angle `spin` by `1rad` gives a
pure number (radians), so multiplying by `pitch-r` (`0.75in`) yields a length
directly accepted by `(slide z ...)`.

Answers are in the same units and don't name them: areas are mm²,
volumes mm³, inertia g mm², angles deg, and a joint's values deg (a turn)
or mm (a slide), its speeds deg/s or mm/s. Some keys name their unit
(`mesh_ms`). A claim's `value` and `accuracy` are in its quantity's unit
(a clearance's mm, a volume claim's mm³, a metric's), else the model's
own numbers.

## Angles

Angles are degrees wherever a form takes or reports one: placement steps
(`rot-x`, `rot-y`, `rot-z`, `rot`), std's `rotate-x/y/z` and `twist-z`
(degrees per mm), gear pressure angles, a turn joint's drive and limits.
Turns are right-handed: 90 about x takes +y to +z, about y +z to +x, about
z +x to +y. A turn by a constant multiple of 90 is exact.

Radians are the exception:

- `sin`, `cos` and `tan` take radians; `atan` and `atan2` return them.
  Of an angle said with its unit, `(rad->deg a)` is its number of
  degrees and `(deg->rad a)` its number of radians, pure numbers:
  `(rad->deg 1rad)` is 57.29578.
  `(deg->rad d)` converts, with pi exact where d reads x, y, z or t
  (constants and params are their floats, as everywhere but a value
  claim on constants): an angle
  wrapped at a whole turn (`(mod d 360)`) reads the same either side of
  the wrap, so motion across it is proven continuous (`(* d (/ pi 180))`
  rounds pi: not). A wrap counts as whole turns only where it is 360 k
  degrees exactly (1e20 is not).
- `path-arc`'s sweep, and the angles std's belt and chain tools return
  (`sync-belt-theta`, `roller-chain-theta`, `belt-route-entry-angle`,
  `belt-route-sweep`).

`sin`, `cos` and `tan` take a pure number, in radians, or an angle with
its unit, which they convert: `(sin 30deg)`, `(sin (* 360deg/s t))`. A
time is neither: `(sin (* 2 t))` is an error that says to write the rate.

## Fields

A field is a real-valued expression over the inputs `x y z t` and any
declared parameters. A **shape** is a regular solid: the interior of the
closure of where its field is `< 0`. So a 0 with the shape on every side
(faces placed flush, inside the material) is inside, a 0 with outside on
one side is the surface, and a region where the field is 0 that has volume
is outside: the closure does not reach across it. Two blocks written flush
are one solid, a cut that ends exactly on a face leaves no skin, and
`subtract` keeps a point where the cut is exactly 0 on a sheet with
material round it (a cut of no thickness removes nothing). `subtract` is `max(a, -cut)` on
the fields: the regular difference wherever the cut's field is not 0 over
a volume. Where it is, the result's field is 0 over that volume, which
by the definition is outside, and a claim reads it so: `ink check` warns
where a body has one, naming a point in it. A cut meant to be empty
somewhere is written positive there, not as `(min 0 g)`.
A slit is a gap with a width: `(subtract part (box 0.2 50 50))`, not two
blocks written flush. The shape need not be an exact distance, though distance-like fields
(|gradient| near 1) mesh best. The `clearance` claim is sound for any
field (Claims).

`(offset-shape f d)` grows f's shape by d: everything within d of it (for
d < 0 it shrinks it: what lies farther than -d inside). It is f - d,
exact where its construction shows f is that distance: x, y and z moved
by constants, slabs, spheres, cylinders and boxes along the axes (std's,
or a max of slabs, built as `emax`, the same shape), a union grown, an
intersection or subtract shrunk. Elsewhere `ink check` warns: with f's
slope at most L (the kernel's bound, promises included), a growth holds
everything within d / L and may reach farther (mitred corners, a 0 the
shape keeps out filled). Of samples of a distance (`import-stl`,
`redistance`) it is approximate, to within their error plus sqrt 3 / 2 of their
spacing, and `ink check` says so. `(- f d)` is the field's own growth.

The kernel's operations are the whole vocabulary; everything else is
library code:

```
(+ a b ...)  (* a b ...)  (min a b ...)  (max a b ...)   variadic
(- a b)  (- a)  (/ a b)  (atan2 y x)  (pow a b)
(neg a) (abs a) (sqrt a) (square a) (exp a) (ln a)
(sin a) (cos a) (tan a) (floor a)
(deg->rad a) (rad->deg a)  degrees in radians and back, pi exact
(sin-cos-deg a)         [sine, cosine] of a turn in degrees
(select c a b)          a where c < 0, else b
(== "a" "b")            1 for byte-identical strings, else 0 (case-sensitive, no normalization); broadcasts over vecs; a string and a number are a load error
(real a)                use the value of a as an operand of real arithmetic
(emax a b ...)          Euclidean max: sqrt(a^2 + b^2) where both are > 0, else max
(warp e fx fy fz [ft])  e with x:=fx, y:=fy, z:=fz (and t:=ft)
(lipschitz k f)         f, promised |grad f| <= k in x y z
(tag name f [opaque])   f, its construction named (Names)
(probe x y z)           a point, for claims that it is in a shape or not (Claims: Points)
(by-body PATH KEY [d])  each body under PATH's KEY where it is (its attr, else its material's; else d)
(corner-reach a b r [g])  std's blends' corner test: a and b at the centres of r-balls along each other's gradients, where g < 0
pi inf x y z t          constants (inf: +infinity) and inputs
```

On shapes, `min` is the union and `max` the intersection. std's `(subtract a b)` is `(max a (neg
b))`. `emax` is the exact intersection of exact fields with orthogonal
gradients: `(emax qx qy qz)` is an exact box, `(emax g dz)` an exact
extrusion.

### Conditional estimates

`(estimate-when value condition "reason")` returns the numeric field
`value` with its units. A finite, nonzero condition (positive or negative)
admits an estimate. Zero or a nonfinite condition makes a claim reading
the result unknown with the given reason. Over a parameter range the
condition must be shown to hold throughout the range. The condition may
read parameters and time and must be independent of position. A time
`warp` substitutes for explicit `t` in the condition and value. A
derivative retains the condition and estimate status. Over a motion the
condition is shown over the span, or over each step between the moments
read (Motion, below): a step where it is not shown is not settled, naming
the step and the reason. What reads the value at other times than the
model's moment (a transient study on its own clock, a model that steps
the whole motion) has the condition shown at every one of those times,
or it has no answer, whatever the moment asked. Beside tolerances, the
condition is shown over their ranges too, at each moment and over each
span of t. One limit: a `warp` of a solved parameter can check the
condition at the wrong moment.

### The one promise

`(lipschitz k f)` promises f's slope in x, y, z is at most k, for every t
and param value. Proofs (clearance, distance) trust it instead of bounding
the slope from the formula's parts (interval arithmetic), and so does f's
bound over a box: within k times the box's reach of f at its centre. A false promise makes proofs unsound;
std makes it only for its exact primitives. A k that is not positive
promises nothing.

- A `warp` keeps a promise, scaled by how much it stretches space; rigid
  moves keep it as is. Any other rewrite under a promise drops it.
- A promise in a function holds for fixed inputs. Where the promised field
  reads an input that depends on x, y or z (`(sphere (+ 10 (* 9 (sin
  x))))`), it is dropped. Put a coordinate map in a warp, `(warp
  (lipschitz 1 (g x y)) s n z)`, not in the promised field.
- A promise holds for its constants as computed: a proof does not use it
  where one is infinite or comes of an undefined case (`inf / inf`).
- A k that reads x, y or z, under a warp whose coordinates jump (a
  `select`, a `floor`), is not used: over a box the frame's coordinates
  between the centre's and a point's may be ones the warp never reaches,
  where k is not read.

### Value rules

Every op is total and the same on every implementation: its IEEE-754
double result, except that there is one zero, `x / 0` is 0, and anything
else undefined is 0 (`inf - inf`, `ln` of a negative). `sqrt` of a negative
is 0 too, but defined: `sqrt(max(a, 0))`.
Infinities are values: overflow gives ±inf, `ln 0` is -inf. JSON has
none, so an answer gives an infinite number as `null`. The
transcendentals are Rust's `libm` everywhere. conformance/README.md
states the rules exactly.

`ink check` warns where its sampled survey of a body's field finds it
passing through an undefined case, naming the construction (a 0 in a
shape is not inside it). `ink eval` lists them per point under
`undefined`; one in a number used while the file loads is reported at its
line. Only a branch taken counts. Proofs cover every value an undefined
case could take.

An expression of constants and params only is its f64 value; one reading
a ranged param, x, y, z or t is proven as a real number. Arithmetic on
x, y, z or t that cancels as written, `(- x x)`, `(* 0 x)` or
`(* 0 (cos (* 90deg/s t)))`, is an exact 0: a constant to everything that
reads it, folded with other constants only where the float is the real
value, else into a band about the float that covers it, so
`(- (+ 1e16 (+ (- x x) 0.5)) 1e16)` is 0.5 within its rounding, never 0.
`ink eval` says inside by the field's outward-rounded bounds at the
point, as a probe claim does: where they reach across 0 it gives them as
`band` and `inside` null.

Use `(real top)` before computing a phase length such as
`(/ (real top) acceleration)` to keep subsequent products and quotients
in real arithmetic. Wrapping an already rounded result keeps that value.
At an affine time switch the rate checker can compare the two one-sided
values exactly, even when the switch lies between representable times.
Any nonzero gap still precludes a finite speed.

Std's `(trapezoid-position elapsed acceleration top-speed distance)`
gives a rest-to-rest move with positive acceleration and speed, and
distance at least `top-speed² / acceleration`. It holds zero before
the start and the requested distance after deceleration.

### Derivatives

`grad`, `diff` and `ink eval`'s gradient take each op's
derivative on the branch its value took, by the chain rule, and agree bit
for bit. At an exact tie (`min` or `max` of equal values, `abs` at 0) a
derivative is the average of both sides. `select`'s is its branch's,
`floor`'s 0. Proofs bound a derivative over a region by its
formula's range (Resolution: where a slope switches branch). That formula
is each branch's own slope, and says nothing of a jump between branches: a
`select` stepping 80 mm reads 0 either side. So a claim that bounds
`(diff f p)` over a range of the param `p` is not settled where `f` may
jump within the range (a `select`'s branches parting, a `floor` stepping,
or a switch ink cannot place, as one two ranged params set together);
branches that meet, and a range clear of the switch, are bounded as ever.

## Values

- **field**: a number or number expression. A literal outside a double's
  range (`1e999`) is an error.
- **string**: `"text"`, with escapes `\n`, `\t`, `\"` and `\\`; any other is
  an error (write a path with `/`).
- **vec**: `(vec a b ...)` of any values; `(nth v i)` picks one.
- **data**: `(data ...)`, opaque structured data kept verbatim as JSON
  (symbols become strings, lists arrays); `(data KEY VALUE ...)`, bare-name
  keys, is a record of the values (constants, strings, vecs, records), read
  by `get`.
- **frame**: a rigid placement, an origin and unit x, y, z axes. A point,
  an axis (its z line) and a plane (its xy plane) are all frames.
  - `(at step ...)` builds one. Steps: `(move dx dy dz)`, `(rot-x deg)`,
    `(rot-y deg)`, `(rot-z deg)`, `(rot ax ay az deg)`, `(mirror-x)`,
    `(mirror-y)`, `(mirror-z)`, or any frame.
    `(at)` is the identity. Steps may read params, t and local names, never
    x, y or z. Each moves what is placed about the outer axes and origin,
    first step first. `(at (rot-x -90) (move 0 6 20))` turns a part, then
    puts it at (0, 6, 20). `(at (move 0 6 20) (rot-x -90))` puts it there,
    then turns it, offset and all, about the outer x axis, to (0, 20, -6).
    So turn first, then move, unless the turn should carry the offset (a
    bolt circle: `(at (move 20 0 0) (rot-z 60))`). Likewise `(at (move 0 0
    5) F)` is 5 mm along F's own z; `(at F (move 0 0 5))` is F moved along
    the outer z. `(mirror-x)`, `(mirror-y)` and `(mirror-z)` reflect an
    instance or subassembly across that plane (`(instance left right-sub
    (at (mirror-x)))`), carrying its shapes, frames and contact zones;
    use std's `(right-handed F)` when mounting an un-mirrored catalog part
    onto a reflected frame.
  - `(axes (origin ox oy oz) (x xx xy xz) (z zx zy zz))` writes one by its
    origin and directions, in any order, as `ink check` prints it. z keeps
    its direction (a face's normal). x is made square to it (x along z is
    an error). y is z cross x. Neither needs unit length. A clause takes 3
    numbers or a vec of them, in params, t and local names (A part on a
    tilted face).
  - Convention: a frame where parts touch sits on the touching face, z out
    of the part. x is the part's reference direction (a bolt pattern, a
    rail), as its family states.
  - `(frame-of PATH [NAME] [STEP ...])`: frame NAME of the body or assembly
    PATH ends at, placed (Assemblies); without NAME, PATH's placement. Any
    trailing `at` steps apply in that frame's local coordinates, so
    `(frame-of part anchor (rot-z 90) (move 0 0 5))` is equivalent to
    `(at (rot-z 90) (move 0 0 5) (frame-of part anchor))`.
  - `(attr-of PATH NAME)`: attribute NAME of the body PATH ends at, as
    written, read at load time (a catalog part's record: `(attr-of
    root/screw spec)`).
  - `(met-by PATH)`: the name of the child frame placing instance PATH
    (its CFRAME, Assemblies). An error for one placed by none.
  - `(get F "origin")` is a vec of 3 fields; so are `"x"`, `"y"`, `"z"`.
  - `(select c F G)`: F where c < 0, else G, c of params and t. A part
    that changes hands: `(instance cup cup (select (- t 1) (at (move 40 0
    0)) (frame-of gripper grasp)))` rests at (40, 0, 0), then rides the
    grasp frame from t = 1.
  - `(place SHAPE F)`: SHAPE, written in F's coordinates, put at F (a
    keep-out at a shaft tip, a hole at a frame).

## Load-time programming

Loading a file (load time) builds a finite math graph. The language that
builds it is small and functional:

```
(vec a b ...)                  a list of any values (Values)
(data ...)                     structured data kept as JSON; (data KEY VALUE ...) a record (Values)
(material NAME)                a material's record: its properties and their evidence (Bodies)
(lambda (a b) body)            function value; captures local names; (lambda (a rest ...) body)
                               takes the arguments after a as the vec rest
(map f list ...)               element-wise (equal lengths)
(reduce f list)                balanced tree; f must be associative (min, max, +, * or any fn)
(fold f init list)             left fold, sequential
(apply f list)                 call f with the list as arguments
(range n) (range a b [step])   numbers known at load time (std's (linspace a b n): n of them from a to b)
(len l) (concat l ...) (slice l a [b]) (flatten l) (nth l i)    negative indices count from the end;
                               concat of strings is a string; counts and indices are whole numbers,
                               never rounded; a list made here has at most 1e6 elements, a string
                               1e6 bytes; a load holds at most 2.25e6 values in lists and 5e7 bytes
                               of text and records at once, and lists nest at most 512 deep
(char-codes "text")            a string's characters as their Unicode code points
(if c then else)               c must be known at load time; use select for spatial choice
(< a b) (<= a b) (> a b) (>= a b) (== a b)                    1 or 0 (as fields)
(read-json "file.json")        numbers, strings, arrays; objects become data (found as an import
                               is: beside the file the expression is written in, else Libraries)
(get data "key" [default])     default (evaluated only then) where data has no such key
(bounds f [default])           proven bounding box, as (vec (vec x0 y0 z0) (vec x1 y1 z1)); default
                               (evaluated only then) where f is empty, else that is an error; of a
                               field that reads t, over its file's (t-span) stated before it and t = 0,
                               and of a ranged param, over its band and value: runs beyond are refused
(grid-bake f [(res mm)])       sample a field onto a grid (trilinear; a cache for expensive fields)
(import-stl "part.stl" [(res mm)] [(region (x0 y0 z0) (x1 y1 z1))])
                               a triangle mesh as a signed distance field (sampled; with a
                               region: only the part of the mesh inside it, sampled finer)
(offset-shape f d)             f's shape grown by d, everything within d of it (Fields)
(redistance f [(res mm)])      signed distance to f's surface, sampled on a grid (approximate)
(diff f v)                     derivative with respect to x, y, z, t or a param, or a def that is one:
                               symbolic, a field like any other; std's (grad f) is (vec dfdx dfdy dfdz)
(unit v)                       v / |v|, the unit vector along a vec of fields
(check TEST value)             value, with a condition on what built it, which ink check reports where it fails
(error "text" [v ...])         a load error saying text, then each v, where it is evaluated
(profile-reach f)              how far a 2D profile reaches from its origin, proven (to 1/1000 of its size); over t and bands as bounds
(ranged lo hi [at])            a variable every claim reading it ranges over [lo, hi] (Tolerances)
(polygon pts [drafts z0 z1])   a closed profile of lines, arcs and rounded corners (Standard library, Curves)
(revolve-z g)                  a 2D profile turned about z (Standard library, Turned profiles: revolve-z)
```

- Function names are values: `(map square l)`, `(reduce min ds)`. So are
  the built-in forms that are functions (`vec`, `map`, `range`, ...). The
  syntax forms (`let`, `if`, `lambda`, `tag`, `read-json`, ...) are not:
  wrap one in a `lambda` to pass it.
- Kernel operations broadcast over vecs element-wise: `(- here a)`, `(* v
  2)`, `(dot a b)`. Vec lengths must agree.
- A `fn` or `lambda` cannot repeat an argument name. A sequential `let` may
  rebind one.
- There are no runtime loops and no recursion: functions expand at load
  time, so every model can be bounded and differentiated. For generative
  designs, write a program that emits IR.
- Load-time computations use the current `--param` values; the fields stay
  differentiable in their params. What a ranged param cannot be used for
  is under Tolerances.
- A direction must not be zero: where it reads no x, y or z, `(unit v)`,
  a `rot` axis, a `(normal ...)`, `(axis ...)` or `(slide ...)` refuse a
  zero length. One over space is a field, its zero reported at samples
  like a division by zero.

**Conditions on what a function builds.** A valid field can still be a
wrong thing (a hose through itself, a hole that leaves no wall). `(check
TEST value)` is `value`, with a condition on the inputs it was built
from. `ink check` warns where one fails, and a
model passes only with no warnings. TEST takes numbers (constants, params,
t):

- `(value E CMP V)`: E compared with V (`<`, `<=`, `>`, `>=`);
- `(path-thickness PTS >= R)`: the path PTS (a list of `(vec x y z)` or
  `(vec x y)`) is at least R thick, R being how far what is swept along it
  reaches from it.

A condition is evaluated once, at the params and moment `ink check` runs
at (`--param`, `--t`), not over ranged params or a motion: check a
moving part at the corners of its travel. It is reported in the file that
states it and in every importer.

```lisp
; A tab with a hole: the hole must leave 1.5 mm of wall each side.
(fn tab (w t hole)
  (check (value (- w hole) >= 3)
    (subtract (box w w t) (cylinder-z (/ hole 2) (* 2 t)))))
```

The warning names the form, the call and the params' values.

**Paths.** A body swept along a path overlaps itself where the path is
thinner than the section reaches. std's `tube`, `pipe`, `sweep` and
`sweep-varying`, and the catalog's path builders, state this rule with
their section's reach, so what they build is checked. Build your own
path-following body on them, or state the rule in it, with R the farthest the
body reaches from the path (`profile-reach` gives a 2D profile's). A
path's thickness is the least of half the distance between two of its
stretches that face each other and, at each turn, what keeps the mitres
at its segment's ends apart (a U-turn needs segments of at least 2R). The
check allows half the model tolerance on the section's reach (0.025 mm at
the default tolerance). A path whose first and last points coincide is a
loop. The warnings say where it fails and how to fix it. For a path in a plane and a body
extruded square to it, R is the reach in the plane:

```lisp
; A flat strap along a path in the xy plane: its section is 1.2 mm thick.
(fn strap (pts width)
  (check (path-thickness pts >= 0.6)
    (extrude-z (- (polyline-distance-2d pts) 0.6) (* -0.5 width) (* 0.5 width))))
```

**Make fields boundable.** Interval arithmetic must be able to prove where
a shape is not, out to infinity (Where analysis looks). Products of
signs, selects between far-reaching pieces, infinite extrusions,
and a mix `a + (b - a) k` (use std's `blend`) can defeat it. Intersect
such fields with a containing shape, and clip each piece a `select`
chooses to its own region. `ink check` warns about bodies not proven
bounded.

### Sampled fields

`grid-bake`, `redistance` and `import-stl` make sampled fields: values on
a regular grid, read by trilinear interpolation, with exact interval
bounds and derivatives of the interpolant. They behave like any field.
Outside their grid they continue as the
boundary value plus the distance to the grid. Sampled data enters a model
only this way.

- `redistance` is approximate, with no error bound. It needs a bounded
  field whose surface its grid resolves (default res: the largest extent
  / 128).
- `import-stl` imports the solid the mesh encloses, by even-odd crossings:
  overlapping shells cancel, so import overlapping parts separately and
  take their union. The mesh should be closed; an open one is sampled as
  its facets face, and `ink check` warns. Binary and ASCII STL are read,
  ASCII strictly (anything else is an error at its line). `(region ...)`
  samples only that part of the box, finer, and cuts the solid to the
  region: use it where a fit matters, beside a coarse import of the whole
  part.
- A `(res h)` here (and a package form's) is a cell size known at load
  time. A grid's spacing is at least 1e-4 of its box's largest extent (a
  finer res is coarsened, with a warning), so sample a small fit over a
  small `region`. A grid holds at most 64 million values, as f32.

A claim that reads a sampled field is an estimate (Results: `samples`);
one that reads a result whose form measures a band it did not measure for
it is unknown, saying so.
Sampled data cannot shape the model at load time (a `for` list, an `if`,
a count, a form's setting): that is an error. `(bounds f)` of it bounds the samples, its
numbers measured like them: size and place shapes with them. Found empty,
it is an error, default or not.

## Repetition: `for`

`(for var list form ...)` repeats forms, once per element of `list`
(evaluated at load time), with `var` replaced by it and `$var` in names by
its text. A nested loop's list can read the outer variable. In its body,
the inner binding shadows an outer one of the same name. `$i2` names
`i2`; punctuation can follow a placeholder (`bolt-$i-head`). Text inserted
for a placeholder is used literally. It nests, and works:

- at top level;
- in assembly, body, relation and package form clauses;
- among an instance's clauses after its placement (WHERE), its list
  reading the assembly's arguments;
- among an `except`'s paths (Paths).

A top-level `for` expands where it is read: its list reads the
names defined before it.

```lisp fragment
(def n 6)
(for i (range n) (param bolt-d-$i 5))                         ; params, defs, bodies, asserts
(assembly root (for i (range 6) (instance bolt-$i bolt (at (move 20 0 0) (rot-z (* 60 i))))))
```

## Top-level forms

```
(import "file.ink")                    load another file, by a path relative to this one or absolute;
                                       else from $INK_PATH's directories (Libraries, below)
(import "file.ink" as p)               ... under a namespace: its names read p.name here (p.bracket,
                                       p.root/arm, --param p.size=4), so files never clash. std stays
                                       global; files p imports without `as` join p's namespace
(import "file.ink" (name v) ...)       ... setting its params' defaults for the whole load, so one value
                                       per name, known at load (a param here passes its value); (name v
                                       (tol lo hi)) sets the band too. --param overrides
(import "std")                         load the standard library (see: ink std)
(members spec [its-name])              the file draws a family, a part for each member of its table in
                                       families.json; spec is the member's record (Families)
(param name default)                   design parameter; override with --param name=v
(param name default (tol lo hi))       ... with a tolerance, proven over (Tolerances)
(param name default (cases v ...))     ... and other values ink require asks every claim at (Cases)
(param name "text" [(chars S)] [(len lo hi)] [(cases "..." ...)])
                                       a text param (Text params)
(def name expr)                        named value; names are immutable. A def whose value is a
                                       lambda is called by name, like a fn
(fn name (a b ...) body)               function, expanded when the file loads
(fn name (a rest ...) body)            ... whose last argument collects the rest, as a vec
(let ((a e1) (b e2)) body)             local names, bound in order; usable anywhere
(t-span A B)                           the motion: require checks this file's claims that read t at
                                       every moment from A to B; interfere checks pairs that read t over
                                       the least span holding every file's (Motion)
(body name (shape f) (attr k v) ...)   a part: one shape and any attributes (Bodies)
(body (name (p default) ...) ...)      ... with arguments, which instances pass
(assembly name clauses...)             a tree of placed instances (Assemblies)
(assembly (name (p default) ...) ...)  ... with arguments
(require name claim [options])          a checkable design claim; options (res r), (accuracy x) (Claims)
(require name (within-ratings PATH [(excluding P ...)]))
                                       asks whether every rating of every part at or under PATH holds,
                                       less the parts P left out on purpose (Facts and requirements)
```

Packages add more forms (Data for other packages).

**Sizing a part.** A part is sized by its arguments: a file's size
params are its body's and root's arguments, defaulting to the params,
`(body (rail (length length)) ...)`. An instance passes another size,
`(instance r (p.rail 470))`, so a part at two sizes is two instances of
one import. An import's value sizes the whole file, its claims and
studies too: `(import "rail.ink" (length 470))`.

Write dimensions from the params, `(probe 0 0 (+ base-t 1))` not `(probe
0 0 6)`, so claims follow a new value. x y z t pi inf cannot name a
param, def or fn. A file's own may take an operation's or form's name
(`tag`, `len`): what the file writes after it reads its own, and std and
its imports the built-in. Reading the built-in where it is written
before it (a function's body too), or an import's own one unnamespaced,
is an error.

**Reading order.** Each form sees only the names defined before it: in the
file, in files imported before it, and in std. A name read before its
definition is an error saying where it is defined.

**Names are lexical.** A `fn` or `lambda` reads the names of its own file,
its imports and std. Local instance paths in assembly clauses belong to
that assembly. Functions and default arguments read the frames in their
defining scope. When a frame path is read outside the scope of the
assembly being built and its first name denotes both an instance of that
assembly and a body or assembly in the defining file, ink reports an
ambiguous frame. To use the instance's placement, read its frame in the
assembly and pass it as an argument. To use the file's frame, bind it in
a top-level def or rename the conflicting instance. So a part's `(box ...)` is std's
box whatever its importer calls `box`, and a path a function reads
(`read-json`, `import-stl`) is relative to its own file (else Libraries, below). A file may define
a name std defines, once: it shadows std's for that file and its
importers, while std's functions keep reading std's. Any other name is
defined once. An import cycle is an error.

Each namespace loads its own copy of an import, including its parameters,
cases, and values read from files beside the import path. Repeated imports
in one namespace refer to one copy. If two paths to the same source have
different directories for relative reads, give the second copy its own namespace.

**Libraries.** An import not found beside its file is read from the
first directory of `$INK_PATH` (separated as `$PATH`'s are) holding it,
and named by its path there in errors, claims' sources and `ink check`'s
imports. A parts catalog is `parts/` in such a directory. Every file a
model names is found so: `(read-json "parts/DIR/PART.json")` is that
part's record wherever the design is.

Where none of these holds a parts catalog, a `parts/...` file is asked of
the catalog's server, https://ink.parts (`INK_PARTS_URL`), with all it
loads, and kept in `~/.ink/catalog` (`INK_CATALOG_CACHE`, a directory). Kept
parts load with no network. Once a day the first load to use one asks
whether the catalog changed, and if so every kept part is replaced together;
a server that does not answer, or not in full, changes nothing. One load
reads one state of the catalog, and loads again if that changes under it. A part the
catalog has no more stays as it was. `INK_OFFLINE=1` or
`INK_NO_REMOTE_CATALOG=1` asks no server and uses what is kept. Asking needs
`curl`. A kept part reads only the files kept with it.

With a catalog installed no server is asked, even for a part it lacks,
unless `INK_REMOTE_CATALOG=1` says to. A model in a catalog's checkout, or
in a project that holds one, is the same: a `parts/` or `catalog/parts/`
above it with the catalog's `LICENSE.txt`. Without that notice, a `parts/`
above a model is its project's own.

**What a model may read.** A file it names must be a regular file, not a
folder, device or pipe, of at most 16 MiB (a mesh or a font, 256 MiB). A
folder that holds `.ink/origin.json` is a published project, maybe a
stranger's: a model in it, at any depth, reads only what is inside that
folder, `$INK_PATH`'s directories and kept catalog parts, and so do the files it imports. An
absolute or network path, a `..` or a link that leads elsewhere is an
error, and nothing at the other end is touched. (Of an `$INK_PATH`
directory the project itself lies in, only `parts/` counts.) Any other
model reads what its user can.

### Families

One file can draw many parts: a family, each part a member of its
table. `(members spec)` in `F.ink` makes it one: the `families.json`
beside it holds, under `F`, its table, each member by its name and
record, and `spec` is the record of the member the file is drawn as
(data, as `read-json` gives it). A member is named by a path of its
own: `DIR/NAME.ink`, where `DIR/families.json` names member NAME, is
that member, the family file loaded with `spec` its record, and
`DIR/NAME.json` is its record to `read-json`. So a member is imported,
checked and found like any part (`(import
"parts/fastener/ISO4762-M3x8.ink" as s)`, `ink check
parts/fastener/ISO4762-M3x8.ink`), its path its identity and its name in
errors and imports, though no file holds it. A name is one part: a
file of a member's name (`NAME.ink` or `NAME.json`) beside it is an
error. The family file loaded as itself is its table's first member.
`(members spec its-name)` also names the member's own name, a string
(`"ISO4762-M3x8"`): what a file of its own would have written out.

```lisp fragment
; cube.ink
(import "std")
(members spec)
(def size (get spec "size"))
(body part (shape (box size size size)) (attr spec spec))
```

<!-- not run: the families.json beside cube.ink -->
```json
{"cube": {"record": {"family": "cube", "size": 1},
          "members": {"cube-S": {"name": "small cube"}},
          "groups": [{"record": {"size": 3}, "members": {"cube-L": {"name": "large cube"}}}]}}
```

`cube-S.ink` is a 1 mm cube, `cube-L.ink` a 3 mm one. families.json
holds an entry for each family file beside it, by its name less
`.ink`. A table is a group: `record` (what each of its members' records
has), `members` (each name's own) and `groups` (groups within it), each
optional. A member's record is its groups' records, outermost first,
then its own, merged: objects key by key, the outer's keys first and in
their order, an inner value over an outer one; any other value
replaced. Its members come in order: a group's own, then its groups'. A
member's name, and a family's, is a file name less `.ink` in that
directory; a member's is once there and no family's. What a member is read from (its hash, `ink parts --export`) is
its family file and its own record, not its table's others.

### Text params

`(param name "Ada" (chars "ABC...xyz -") (len 1 12))`
is a text read while the file loads: a name, a label, what a customer
types. `--param name=Grace` sets it (a value a number param takes is text
here too: `--param code=042`); a text holding a comma, or starting with
`"`, is written as a JSON string, `--param 'name="Lovelace, Ada"'`
(over MCP, `{"param": ["name=\"Lovelace, Ada\""]}`). An import sets one as
it does a number, `(import "sign.ink" (name "Grace"))`. `(chars S)` is
the characters it may hold, `(len lo hi)` how many; a value outside them,
the default included, is refused at load, saying which character or how
long. `ink check` lists each with its `value`, `chars` and `len`, which a
client asking a customer checks first. It is a string everywhere it is
read (`char-codes`, std's lettering), never a field, so no claim ranges
over it: each answer is at its value, and `ink require` says which
(`texts`). A claim about every text it allows reads a bound over all of
them (std's `lettering-max`: the widest any n of the allowed characters
can be set), or is asked at worst cases the file names (Cases).

### Cases

Add `(cases v ...)` to a numeric or text parameter to have `ink require`
check alternatives such as peg counts or sign text. It tries every
combination of the given values and alternatives, up to 256 combinations
besides the given inputs. Each case can read other parameters. Setting
a parameter with `--param` fixes it for the run. For a continuous range
use a tolerance or `(ranged lo hi)`.

A requirement applies wherever the file declares it, including a rating
introduced in an alternative. One failure suffices.
A pass needs every applicable case to pass. Otherwise the answer is unknown.
`--name` selects declarations at the given inputs. Without a selection the
report also includes requirements declared only in alternatives
(`at_values` is false). Each row's `covers` counts distinct values where the
requirement applied. A count of 1 can cover every applicable case.
The text `"one value"` means only one value of a range was checked.
The row gives the worst `status` and `accuracy`, and
`cases` lists individual answers with their overrides in `case`. If the
selected failure has a different expression, its `claim` follows the
failure and `at_values_result` keeps the original answer.

The report lists combinations checked in `cases`, invalid text combinations
in `cases_not_allowed` and combinations that timed out before loading in
`cases_not_loaded`. Unloaded cases leave every requirement unknown there.
Each parameter with alternatives must exist in every combination and
declare the same number of alternatives. Their values can vary. If two
cases read different revisions of the same file, the run returns an error.

```lisp
(import "std")
(param n 1 (cases 2 3))            ; how many pegs
(def pegs (apply min (map (lambda (i) (move (cylinder-z 2 10) (* i 10) 0 0)) (range n))))
(require fits (within pegs (-3 -3 -6) (27 3 6)))   ; holds at 1, 2 and 3
```

### Bodies

```lisp
(import "std")
(body bracket
  (shape (box 40 20 5))
  (attr color (vec 0.1 0.1 0.12))  ; sRGB numbers or fields in 0..1, or "#RRGGBB"
  (attr metallic 0)              ; 0 (default) .. 1
  (attr roughness 0.4)           ; 0 polished .. 1 matte, default 0.4
  (attr transmission 0.9)        ; 0 opaque (default) .. 1 clear
  (attr density 1.24g/cm3)        ; any name; numbers or fields (density: g/mm^3)
  (attr material "pla")           ; a std/materials.ink name, or data
  (attr material-note "matte black, 40% infill")
  (attr tolerance 0.2mm)          ; as made: its claims' accuracy (Claims)
  (attr spec (data (tensile 50 "MPa")))
  (frame mount (at (move 0 0 5)))  ; a named frame, in the body's coordinates
  (mark scribe (vec (- x 20) (box 40 20 5))))  ; a curve drawn on it (Marks)
```

An attribute has any name and a number, string, data or field (a graded
material) as its value. One read as a number (`(attr NAME)` in a claim,
`by-body`, `ink mass`'s density) is the body's own `(attr NAME ...)`, else
its material's NAME: a body given only `(attr material "pla")` has pla's
density. An envelope (a body modelling only a part's outside) may give its
published `(attr mass 199g)` in place of a density, and an assembly the
published mass of the bodies it places (Assemblies). A body with none of
these has no mass: `ink mass` says so, and a claim reading its `(attr
density)` is an error naming it.

**Making and buying.** Tools that list what to make and buy (inkbuild.com's
`ink bom` and `ink buy`) read the attributes below, beside `material` and
`mass`; ink's own checks ignore them. A part to make names its material
and process (`process`: `"cnc"`, `"turn"`, `"laser"`, `"sheet-metal"` or
`"3d-print"`).
A bought part drawn as its envelope says so, and where to buy it: an
unknown vendor or SKU is listed as unknown, never guessed. A body tagged
`(attr role "reference")` stays in the model and its checks, and out of
the lists.

```lisp
(import "std")
(body deck                                ; made
  (shape (box 80 40 6))
  (attr material "aluminum-6061")
  (attr process "cnc"))
(body belt                                ; bought, as its envelope
  (shape (box 680 6 1.4))
  (attr process "buy")
  (attr supplier "VENDOR")                ; the seller, as its catalog names it
  (attr sku "VENDOR-SKU")                 ; the seller's part number
  (attr manufacturer "MAKER")
  (attr mpn "MAKER-PART-NUMBER")
  (attr mass 12g))
```

Material names resolve to the grades and conditions in `std/materials.ink`;
accepted legacy aliases are listed in `std/README.md`. `(material NAME)`
returns numeric properties plus `name` (as requested), `canonical-name`,
`condition`, `evidence` (a `std/material-sources.json` reference), and
`strength-kind` where a strength is supplied. Each property's adjacent
comment and manifest entry give its source, kind and test conditions.
Specification minimum yield applies only to the named temper, product form
and size range; physical values and maker coupon strengths are typical.
Brittle strengths retain their test name (`bending`, `tensile`,
`compressive`); none is interchangeable with ductile `yield`.

A strength (`yield`, `tensile`, `compressive`, `bending`) read by `get`
whose `strength-kind` is not a specification minimum is a maker's typical
coupon result: a claim that reads it is an `estimate`, naming it in
`typical_strengths`, so it never holds as a guarantee. Typical physical
values (E, density, conductivity) do not mark a claim so: inspect their
evidence before resting a limit on them.
Printed defaults apply only to their
stated process and direction; stock-shape data does not qualify prints.
Explicitly `UNSOURCED` physical reference
values remain unqualified inputs.

**Looks.** `color`, `metallic`, `roughness` and `transmission` only change
how a body is drawn. Each may be a field, clamped to 0..1, that follows
the instance's placement: `(attr metallic (select (- z 20) 0 1))` is a
plastic housing with a steel shaft in one body; std's `paint` gives each
piece of a body its own look. A number outside 0..1 (`(vec 200 30 30)`) is
an error. Without a colour, a body gets a palette colour. A colour
reading a package form's result shows how the result varies over the
body.

**Marks.** `(mark NAME CURVE ...)` draws curves on a part that are not
its shape: a sheet's bend lines, a scribe line. A CURVE is `(vec g r)`,
where field g is 0 inside field r < 0 (r: where the curve runs), or a vec
of them. A mark is where g changes sign within r < 0, as a part's
outline is where f does: a g that only touches 0, or a mark lying in the
slice's plane, draws nothing there. `ink slice` gives a mark's slice within
the part's bounds as curves, open or closed, written to a DXF dashed on
layer NAME, which no target's layer may share.

**Arguments.** A body takes arguments as an assembly does: `(body (spring
(length 30)) (shape (compression g length)) ...)`. Its shape, attributes
and frames read them like local names. An instance passes values of params
and t: `(instance s (spring (- 30 travel)) ...)`. So a part that deforms
with a mechanism (a spring compressed by its joint, a belt running with
its pulley) is one shape driven by its input. An argument that reads t
makes the shape read t (Motion). Instances are shared and named as an
assembly's are (Assemblies: Arguments). A body's clauses read only its
arguments, and their `frame-of` paths start from the top level. See
`examples/spring-press.ink`.

### Assemblies

```lisp fragment
(assembly name
  (instance NAME CHILD)                       ; CHILD: body or assembly, at the identity
  (instance NAME CHILD WHERE [CFRAME] [MOTION] [(limits LO HI)] [(speed-limits LO HI)] [CLAUSE ...])  ; CLAUSE: a package's
  (instance NAME (CHILD ARG ...) ...)         ; a body or an assembly given arguments
  (instance NAME CHILD WHERE (swap INST NEW))  ; CHILD an assembly, its instance INST made NEW
  (frame FNAME F)                             ; a frame, in this assembly's coordinates
  (contact A B ZONE)                          ; overlap of A and B inside ZONE (in A's local frame) is intended
  (relate A B KIND)                           ; what A and B are to each other: a zone, claims, data
  (bolt-pattern NAME FRAMES-OR-STACK (bolt B [CF]) [(nut N [GRIP [PITCH]] [CF])] [(nylock [M])] [(contact [T] Z)])
  (drive NAME MEMBER STATION ... OPTION ...)   ; one belt, chain or cable drive: its body, its runs' couplings, its wheels' turns, its claims
  (attr mass 280g))                           ; the published mass of the bodies it places
```

For a published assembly mass, `ink check` reports `met: null` when
the known bodies' bounds still straddle the total after refinement, or an
input has no proven bounds. An enclosing assembly uses the proven density
bounds of each inner published mass. If an inner mass's feasibility is
undecided, the enclosing assembly's check also reports `met: null` and
names the inner mass it depends on.

**Placement.** WHERE is any frame in this assembly's coordinates: `(at
...)`, `(axes ...)`, `(frame-of ...)`, a def. Without CFRAME the child's
own axes line up with WHERE: `(instance n c (at (rot-z 90) (move 10 0
0)))` turns the part, then moves it 10 mm along this assembly's x. CFRAME
names a frame the child declares, met face to face with WHERE, exactly:
origin on origin, z opposite z, x along x. An assembly exports a frame by
declaring one, usually `(frame tip (frame-of l2 tip))`.

**Swaps.** `(swap INSTANCE CHILD)` on an instance of an assembly
places that assembly with its own instance INSTANCE made CHILD instead (a
body or assembly, or `(CHILD ARG ...)`, read where the swap is written):
a bought servo whose case is cut for its leads, its output still turned
by its argument under its speed limits and joint clauses. The assembly is
built again for it: frames and placements that read INSTANCE read CHILD,
which must declare the frames they name, and its claims are this
placement's. Swap one level down; a deeper instance is swapped in the
assembly that places it.

**Bolt patterns.** `(bolt-pattern NAME FRAMES-OR-STACK (bolt BOLT [CFRAME])
[(nut NUT [GRIP [PITCH]] [CFRAME])] [(nylock [MARGIN])] [(contact [TARGET]
ZONE)])` expands a list of bolt-head face frames — or a `std`
`(fastener-stack frames grip hole-r [pitch [depth]])` — into `NAME-bolt-0` ..
`NAME-bolt-k` (mated via `CFRAME`, defaulting to `seat` when declared),
optional properly flipped in-phase `NAME-nut-0` .. `NAME-nut-k` at distance
`GRIP` along each bolt's shank, and per-fastener contact zones. A `PITCH`
not written (nor given the stack) is the catalog nut's or bolt's record's
(`dimensions` `pitch` or `p`), so a catalog pair's threads mesh in phase; a
nut and bolt of different pitches, or a stack's pitch not theirs, is an
error. When a nut
body tags `nylon-insert` (all catalog nylock nuts), `(bolt-pattern ...)`
automatically attaches the `nylock-zone` contact (`margin` default `0.1 mm`)
between each nut and bolt unless an explicit `(nylock [MARGIN])` or
`(contact ...)` is given.

#### Drives

`(drive NAME MEMBER STATION ... OPTION ...)` is one whole drive by a
belt, a roller chain or a cable, written once, after the wheels it runs
round. Its stations are instances already placed, in the order the member
meets them: their frames give its path, so no centre, wrap or phase is
typed twice. MEMBER says which:

- `(timing-belt PROFILE WIDTH)`, a synchronous belt on pulleys;
- `(chain STANDARD)`, a roller chain on sprockets;
- `(cable DIAMETER ROPE)` (or `tendon`), a wire rope or cord on sheaves
  and capstans, whose axes need not be parallel.

A belt and a chain run in one plane, every wheel square to it. Such a
member keeps one face to one side, so it runs one way round every wheel on
its front (a belt's teeth: its pulleys; a chain's sprockets) and the other
way round every wheel on its back (an `idler`, a sprocket marked `back`).
Which way is worked out: a belt cannot cross itself, and mostly only one
way does not. So nothing says that a CoreXY's teeth face out of its loop:
its toothed wheels stand outside it. Where both ways run (a belt weaving
between two wheels, clamp to clamp), the front faces into the stations'
own order, `closure` says that there is another way, how long it is and
whether it closes, and
`cw` or `ccw` last in one wheel's station picks: the way the member runs
round that wheel, about its z, going from the first station to the last,
`(pulley motor 20 cw)`. The rest follow. A member that crosses itself both
ways is an error. The way is settled as the model loads; a wheel that lifts off
its belt or goes through it later in the motion fails `way`, which says
when. The solved drive says each wheel's way (`wraps`). A cable
leaves the plane, so each of its wheels says its own (the sign of RADIUS).
Never draw
any of them as a slab, a ring or a tube laid where it should run: the
drive makes the body and proves it fits.

##### A timing belt

```lisp fragment
(drive belt (timing-belt gt2-2mm 6)             ; MEMBER: a belt profile and its width
  (pulley motor-pulley 20)                      ; a toothed wheel and its teeth
  (pulley driven 60)
  (idler tensioner 8)                           ; a smooth wheel of radius 8 on the belt's back
  (teeth 140)                                   ; the loop bought: it must close on them
  (tension 15lbf 0.95)                          ; each run a coupling at this tension, this efficient
  (attr density 1.31g/cm3) (attr sku "..."))    ; the belt body's attributes
```

From it come:

- **the belt**, a body placed as the instance NAME: its shape, and
  `(attr carried ...)`, the same profile along the same path, for what
  bends one mesh along it (Paths and power transmission);
- **a coupling a run**, `(relate A B (belt-span ...))` from each station
  to the next at the tension given, the runs' ends the exact tangent
  points (with `(tension ...)`; an ink with no dynamics package refuses
  couplings, as it does a written one);
- **each free wheel's turn**: a wheel the design leaves still is turned
  with the belt, as `(turn z ...)` would, so place what rides it (a shaft
  in a pulley) below the drive, on `(frame-of WHEEL)`;
- **its claims**, `drive:ASSEMBLY/NAME/...`: `closure` (a loop's path is
  its teeth's length, an open belt's its `(length MM)`, within `(fit MM)`,
  0.01 mm unless given; its answer gives `path`, `belt` and their `gap`), `mesh-PATH` for each pulley the design turns
  itself (a motor's pulley on its shaft: its teeth stay in the belt's
  over the whole motion, so a carriage written to travel wrongly fails),
  `in-plane-PATH` (a pulley's origin within half the belt's width of its
  plane), `seats-PATH` (the belt drawn all the way round each wheel where
  the drive puts it touches the wheel's shape: its lands on a pulley's
  tips and its teeth in the grooves, its back on an idler's drum, no
  overlap and no gap, so a groove too shallow or too narrow, or a wheel
  larger or smaller than its numbers, fails) and `clamp-PATH` (a loop's
  clamp stays on its run);
- `(attr drive ...)` on the belt's body: the solved drive as data (its
  stations, each with its wrap and a pulley's teeth in mesh, runs, length
  and plane).

Stations: `(pulley PATH TEETH)`, a toothed wheel, read where the belt
runs: a rim without TEETH lands at the belt's pitch (a slab, a wrong
count) is an error; `(idler PATH RADIUS)`, a smooth wheel on the belt's
back; `(clamp PATH POINT)`, the belt held on PATH at POINT, a frame of
PATH's or `(vec x y z)` in its coordinates. A wheel turns about its
frame's z, or with `(pulley PATH TEETH FRAME)` that of a frame on it. An open belt runs from a clamp to a clamp and states
`(length MM)`; any other is a loop and states `(teeth N)`, a positive whole number.
A parameterized count gets its own requirement, independent of the fit
allowance. The count cannot read time. One clamp may hold the loop
(a carriage on a strand), whose material then follows the clamp. A free loop circulates by `(advance MM)`, which may read t. Its
teeth start where the first pulley the design turns puts them, or at
`(phase MM)`.

What stays the design's to write:

- **The belt's motion.** A motor turns its pulley; a free loop follows
  only by `(advance MM)`, the same coordinate times the pulley's pitch
  radius a radian: `(advance (* (sync-pitch-r 2 20) (deg->rad a)))` for a
  motor at `a` degrees. Without it `mesh-PATH` fails by the slip it
  finds. Pass the stage one coordinate, not an angle and an advance in
  step: `ink effort` refuses a coupling whose two ends move by different
  arguments.
- **Where the loop closes.** `closure` reports `gap = path - belt`, its
  path round the stations as placed less the belt's own length. Two
  pulleys close at `(sync-belt-center-distance PITCH TA TB TEETH)`; with
  an idler, `(belt-loop-solve CIRCLES I AXIS LENGTH)` estimates circle I's
  x (AXIS 0) or y (AXIS 1) using six Newton steps from its given position.
  Use four entries per circle (x, y, pitch radius, direction). Start near
  the solution where moving along the axis changes the length and every
  run has a tangent. The drive's `closure` claim checks the resulting fit.
- **The mesh as contact.** `(drive ...)` declares the mesh contact band
  for each wheel it runs on (a pulley's tooth zone, an idler's drum face,
  a sprocket's tooth ring) from the belt profile or chain standard, so
  `ink interfere` proves valid meshing clear over the motion while still
  catching flange or hub collisions outside the band and wrong ratios or
  phases via `mesh-PATH`. Inside its wrap the member and the wheel move
  as one, so whether its teeth seat is `seats-PATH`, a static claim: the
  band leaves only the teeth entering and leaving the wheel unchecked,
  and its pair in `ink interfere` says so (`relations[0].skipped`, kind
  `drive-mesh`). A custom `(contact WHEEL MEMBER ZONE)` written by hand
  still unions with the drive's band.
- **What rides a wheel.** A wheel the drive turns stands where the
  belt's teeth put it, so a part placed on `(frame-of WHEEL)` takes that
  angle too: read it (`ink inspect FILE --targets root/WHEEL --frames
  --world --pose 0`) and clock the part against it.
- **What is bought.** The belt's `(attr sku ...)` is not read against
  `(teeth N)`: check the loop ordered is the loop drawn.

##### A roller chain

```lisp fragment
(drive chain (chain ANSI-25)                    ; MEMBER: a chain standard
  (sprocket motor-sprocket 16)                  ; a sprocket and its teeth
  (sprocket driven 32)
  (sprocket tensioner 13 idler)                 ; one that passes no power; (... back) on the chain's back
  (clamp carriage pin)                          ; what it moves, held at one of the chain's pins
  (links 54)                                    ; the loop bought: it must close on them
  (tension 0N 0.98)                             ; each run a coupling: slack side none, 98% efficient
  (connecting-link master.part)                 ; the link that closes it, as a part on the chain
  (attr sku "WCP-0764"))
```

STANDARD is a chain standard's record: std's `ANSI-25`, `ANSI-35`,
`ANSI-40`, `ANSI-50`, `ANSI-60` (ASME B29.1) and `ISO-04B` to `ISO-10B`
(ISO 606), or a catalog's (`(ch.chain-size "25")`). From the drive come:

- **the chain**, a body placed as the instance NAME: every link drawn,
  inner and pin links in turn, plates, pins, bushes and rollers, each
  rigid, a chord of the pitch polygon round a sprocket (pitch radius
  `p / (2 sin (180 / N))`). Its mass is its standard's a metre unless the
  drive gives `(attr mass ...)` or a density;
- **a coupling a run** with `(tension T0 MORE ...)`, `(relate A B
  (chain-span ...))` on the chain's mean line, where a sprocket of N
  teeth passes N pitches a turn: the ratio of two sprockets is their
  teeth's, exactly. T0 is `0N` for a chain hung slack (the tight side
  carries the load) or `(held T0)` under a sprung tensioner; a chain
  drive is about 98% efficient (Renold);
- **each free wheel's turn**, as a belt's;
- **its claims**: `closure` (the loop round its sprockets is its links
  long, within `(fit MM)`, 0.01 mm unless given; `(slack MM)` lets it be
  that much shorter, a chain hung slack on fixed centres), `mesh-PATH`
  (a sprocket the design turns keeps its gaps under the chain's pins),
  `wrap-PATH` (a sprocket that passes power holds 120 degrees of chain or
  more, Tsubaki's and Martin's minimum), `in-plane-PATH` (its teeth
  between the chain's inner plates) and `seats-PATH` (the chain drawn all
  the way round each wheel where the drive puts it is clear of the
  wheel's shape: a roller seats with clearance by standard, so a fat or
  misplaced tooth, or a rim in the links' way, fails). A wheel with a moving axis also
  claims `axis-PATH` (it stays square to the drive plane);
- **what is bought**, on the body: `links` (one short of the loop, which
  a connecting link closes), `process "buy"` and a `description` saying
  both, unless given; `(connecting-link PART)` places that link, a part
  from the catalog, on the chain as the instance NAME-connecting-link.

It is refused when the model loads if: a sprocket's rim, read on its
pitch circle where the chain runs, has not TEETH gaps a pitch apart (a
slab, a disc, a wrong count, another pitch's sprocket); its gaps are
narrower than the chain's rollers (another standard's sprocket of the
same pitch); a sprocket has fewer than 7 teeth (the fewest cut: Martin);
the links are not a whole, even number (an odd loop needs an offset
link, which is not drawn). A centre distance that does not close on
whole links fails `closure`: move a sprocket to
`(roller-chain-center-distance STANDARD ta tb links)`, or add an idler
sprocket where it takes up the difference. Makers advise 17 teeth or more
on the small sprocket at speed, and centres 30 to 50 pitches apart.

Stations: `(sprocket PATH TEETH)`, inside the loop; `(sprocket PATH TEETH
idler)`, one that passes no power (its wrap is not claimed); `(sprocket
PATH TEETH back)`, an idler on the chain's back, outside the loop;
`(idler PATH RADIUS)`, a smooth roller on the plates' edges, outside. A
sprocket's tooth plane is its frame's z = 0 and its axis z; one whose
teeth are elsewhere on it, a hub's length up, says where after TEETH:
`(sprocket PATH TEETH FRAME)`, FRAME a frame of its part or `(at ...)` in
its coordinates. A belt's wheels take one too.

A chain that lifts or pulls is clamped to what it moves, `(clamp PATH
POINT)`, and its links then go with that part:

- **a loop held by one**, on the run where it is written. A clamp grips a
  chain by a pin (an extended pin, a plate bolted on), or by a link's
  middle with `(clamp PATH POINT link)` (an attachment link's tab). The
  chain stands where the first sprocket the design turns has its pins, and
  `clamp-PATH` claims that the clamp is at one, within 0.01 mm, and stays
  on its run; with no such sprocket, its pins stand where the clamp is.
- **an open chain**, a clamp first and last, both on one part where the
  loop is closed through what it carries. It is `(links N)` whole links
  from a pin at the one to a pin at the other, any whole number, its
  first an inner link and none to close it. `clamps` claims that the link
  at each end is straight, clear of the sprocket beside it.

Either follows its clamps, so it takes no `(advance ...)` or `(phase ...)`.
`(roller-sprocket-2d STANDARD TEETH)` is a sprocket's teeth for a body of
the design's own.

##### A cable or tendon

```lisp fragment
(drive tendon (cable 0.6 wire-rope-7x19)        ; MEMBER: its diameter and what rope it is
  (anchor drum (vec 0 9 0))                     ; an end, fixed on drum at that point of it
  (capstan drum 9)                              ; a wheel that grips it, tread radius 9, wrapped counter-clockwise
  (sheave idler -8)                             ; a free wheel, wrapped clockwise about its own z
  (fairlead guide eye 3)                        ; a fixed guide it turns round at its frame eye, radius 3
  (anchor link tip)                             ; the other end, at link's frame tip
  (tension 20N 0.97)                            ; each run a coupling at this tension
  (attr density 7.85g/cm3))
```

A cable runs from wheel to wheel in space: each wheel turns about its own
frame's z, in its own plane, and the planes need not be parallel (a
tendon over the joints of an arm, a wrist, a gimbal). ROPE is a record of
what it may be bent round, std's `wire-rope-7x19`, `wire-rope-7x7`,
`wire-rope-7x49` and `braided-rope` (Dyneema and other braids), or the
design's own from its maker's sheet: `(data name "..." min-sheave-ratio 25
max-fleet-angle 4)`. From the drive come:

- **the cable**, a body placed as the instance NAME: a round section
  swept along its path, straight between the wheels and tangent to each
  where it leaves and meets it, wrapped round each from the one point to
  the other; and `(attr carried ...)`, the same along the same path;
- **a coupling a run** with `(tension T0 MORE ...)`, `(relate A B
  (cable-span ...))`: a line that pulls and never pushes. Two tendons
  pulling one joint against each other are two drives, each at the
  tension it is installed at;
- **each sheave's turn**: a sheave that is an instance of this assembly
  with no joint of its own turns on its mount as the cable passes (place
  what rides it below the drive). A capstan the design leaves still is
  turned the same way;
- **its claims**: `closure` (it keeps its length over the whole motion,
  within `(fit MM)`: a tendon's joints move as its wraps and runs let
  them, so a joint written to turn further than its drum winds fails),
  `bend-PATH` (a wheel's tread diameter over the cable's, D/d, is the
  rope's `min-sheave-ratio` or more; a fairlead's its
  `min-surface-ratio` where it has one), `fleet-PATH` (it meets and
  leaves each wheel within the fleet angle of the wheel's plane, the
  rope's `max-fleet-angle` or `(fleet DEG)`), `grip-PATH` (a capstan
  the design holds or turns does not slip) and `seats-PATH` (the rope
  drawn all the way round a wheel's groove where the drive puts it, at
  RADIUS plus half the rope and at FRAME where given, touches the wheel's
  shape: a 4 mm pin written as a 12 mm sheave, or a 20 mm wheel, fails;
  `bend-PATH` is true given the radius, `seats-PATH` proves it). A
  fairlead's radius is taken as written;
- **what is bought**, on the body: `cut-length-mm`, its routed length,
  `process "buy"` and a `description` of the rope, its diameter and that
  length, unless given.

Stations: `(anchor PATH POINT)`, an end fixed on PATH at POINT, a frame
of PATH's or `(vec x y z)` in its coordinates; `(sheave PATH RADIUS)`, a
wheel free on its mount; `(capstan PATH RADIUS)`, a wheel that grips the
cable (a motor's drum, a joint's pulley); `(fairlead PATH POINT RADIUS)`
(or `eyelet`), a fixed guide: the path's corner at POINT, rounded to
RADIUS. RADIUS is to the groove's tread, where the cable lies: above 0
the cable wraps the wheel counter-clockwise about its z, below 0
clockwise. A wheel's groove is at its origin, square to its z; `(sheave
PATH RADIUS FRAME)` and `(capstan PATH RADIUS FRAME)` put it at a frame
of the part instead, so one drum carries a groove for each of two
tendons. An anchor written beside a wheel of the same PATH ends the
cable on that wheel: its wrap starts at the anchor's angle and winds on
or off as the wheel turns (a drum, a joint's pulley the tendon is fixed
to). With two anchors, first and last, the cable is open and its
material follows them; with none it is a loop, which circulates by
`(advance MM)`. `(length MM)` states a positive, fixed cut length. Without it, the length is as
routed where the model loads.

Between two wheels whose axes are not parallel the tangent is found by
taking each end's from the other in turn until neither moves; it is
refused where a point lies inside the circle the cable wraps, or two
wheels are too near to run between. On a moving run, `tangent-N` checks
that the last iteration still gives a common tangent. At a fairlead,
`run-N` checks that rounding the corner leaves room for the straight
run. Runs are numbered from 1 in station order, including seated ends.
A cable is not drawn wound more than
once round a wheel: a wrap is under a turn.

### Facts and requirements

An instance may state numbers about the part
it places, among its clauses: `(fact WHAT VALUE)`, or `(fact WHAT WHERE
VALUE)` on a frame the child declares, on a part under it, or on that
part's frame (`shaft`, `arm/motor`, `arm/motor/shaft`), e.g. `(instance
motor motor.drive (fact radial-load shaft door-weight) (fact speed shaft
22rpm))`. VALUE is any number of params and units, not of x, y, z or t.
(A file that defines a `fact` of its own keeps it: the clause is not read
there.) A part carries its ratings as data (`(attr ratings ...)`, written
by its generator). `(require NAME (within-ratings PATH))` at the top
level asks whether each rating of each part at or under PATH holds
against the facts stated where the part is placed. The file is all yes only where every rated or loaded part of
the design is under some requirement or left out by name
(`parts_under_no_requirement`). `(within-ratings PATH (excluding P
...))` leaves the parts P under PATH out of the question on purpose,
and the answer says so. What a part works out, a formula's fact or a
duty's (`mean-speed`, `duty-load`, `rms-torque`), is not the design's to state: an
error, where it is written. A frame an assembly
writes as exactly `(frame NAME (frame-of INSTANCE ITS))` is that
instance's frame ITS (a fact on a motor's `shaft` is on its rotor's); a
frame and an instance of one name cannot both be meant, and a fact that
could be on either is an error.

A fact has the unit of what its value is, by the language's rules
(Units): a number written with its unit, a name of one, a sum of such,
and a product or quotient, which is the quantity it makes (`(* door-weight
pitch-radius)`, a force times a length, is a torque). A bare number, a
sum with a bare term and what is no quantity of the language's have
none, and are refused against a rating, with the line and why; so is
another quantity's. Never read in the rating's unit. A rating its data marks `sizes` reads its facts without
their sign. A fact that reads a ranged param (a tolerance, `(ranged lo
hi)`, `--param name=lo:hi`) is a band over it. A fact whose value is no
number is refused: an operation in it has no result there or may have
none over its range (a division by 0, ln of a negative, a negative to a
fractional power, the square root of a negative), a number in the model
is outside ink's range, or it reads a value ink works out at a run (a
solve, an estimate). Facts and requirements of ratings are data:
loading and `ink check` do not work them out, and a file that
requires no ratings pays nothing for them. `ink check` lists them:
`facts` (each stated fact's name, place, value and unit as read, its
line, and `read`: whether a rating or formula at its place takes that
name) and `takes` (by place, the names taken there). A fact nothing
reads is a warning there, and under each requirement over its place in
`ink require`: a misspelled name changes no answer, so it is said, with
the names that place does take. `ink require FILE` answers
every requirement, of ratings and of claims (Claims), the claims its
limit clauses and relations make among them, each with what it rests on
down to the line stating each number (`--plain`: in words), a claim
with the prover's witnesses and hints (Claims). `within-ratings` is no
where one rating fails, else open where one is, else yes; not available
where PATH carries none.

**Verdicts.** Each answer is yes, no, not settled (something could still
decide it: the design lacks something, a source could not decide, the
band reaches across the limit, or sources disagree, each shown with its
number and line) or not available (nothing here can answer it as asked:
nothing states or offers it, it is outside what its source covers, it
rests on itself, it checks nothing, or it compares different units). The
reason is the one the code that could not answer gives, never read from
its words. A yes or a number resting on an open fact is open for the
same reason; a no stands on the one thing that fails. `strength`,
weakest first: estimated (a method that can be wrong), as stated (only
numbers the design or a record states), proven to its accuracy, proven;
an answer is as strong as the weakest thing it rests on. `covers`: for
each variable a fact reads (t, a ranged param), whether it was shown at
one value, at so many, or at every value. A stated fact is held beside
what the design's own model works out about it (a distribution's
solvers): stated at or past the model's worst it stands (an allowance);
short of the model's least, they disagree; inside the model's band, the
fact is the model's, saying what was typed. A typed number never makes
an answer better than the model's.

**What a yes covers.** A requirement of ratings never answers a bare yes
while anything is uncovered, assumed or unchecked: its `headline` says
what its verdict is of, and a yes that leaves anything not covered is
`INCOMPLETE` (`INCOMPLETE, estimated, at 142 values of t from 0 to 2: all
10 ratings checked hold, but 1 thing is not covered (below); placement not
checked`), a no how many of its ratings fail, an open one why. Its row and the answer say what it did
not cover:

- `parts`: those under the path carrying a rating (`rated`); those the
  model loads with none (`not_rated`, each with why it counts: it drives
  the motion, a coupling passes force through it, or `(supports ...)`
  names it), which leave the file not all yes; those whose maker states no
  limit, `(attr no-rating "WHY")` on the body (`no_limit_stated`: nothing
  could check them); those left out on purpose (`left_out_on_purpose`). `loads_no_rating_reads`: a
  rated part holding a pull or a side load none of its ratings reads.
- `span`, and `motion_goes_on`: the written motion is not over at the
  span's end, or nothing proves it at rest for good.
- `not_driven_or_held`: what the motion needs that nothing in the design
  drives or holds (an actuator that drives nothing, a support in mid-air,
  a coordinate no actuator moves, a load on a part on no joint), each
  saying what to write.
- `books_do_not_balance`: where the solver's own accounting does not add
  up; a requirement resting on it is not settled.
- `not_checked_here`: what another command proves (a mesh's teeth at
  their phase: `ink interfere`).
- `assuming`: what the answers assume where the design does not say (a
  coupling stating no efficiency loses nothing); an answer resting on one
  is an estimate.
- `loads_not_applied`: a load an imported file states on its own root,
  which the design does not place.

**Placement.** Where a file asks ratings and states a motion, `ink
require` first checks the start pose as `ink interfere` does: parts that
overlap in solid are not covered and the file is not all yes
(`placement`). A catalog fastener's contact that `ink interfere` allows
is no clash here either: the answer then says "no unallowed clashes (N
fastener contacts accepted)" rather than that no two parts overlap, and
`placement.auto_fastener_contact` lists each accepted `pair` with its
`allowed_overlap` (`placement.auto_fastener_contact_pairs` counts them).
Parts nothing outside their group comes within 1 mm of
and no relation or joint joins are named (`placement.loose`) and change
no verdict. Over 60 parts only the loose parts are found and the clashes
are left to `ink interfere`, saying so (`placement.clashes_not_checked`,
no `placement.clashes`); a file with no motion or no root is not checked,
saying why. The rest of the motion is `ink interfere`'s.

A life asked at a still pose is refused: a life is of a duty. Not yet: a
fact about no single part (a bolted joint's preload); a formula on
anything but a body, or one giving a band of its own.

A part may work out facts from other facts about it: its body's `(attr
derives (vec (vec NAME FN UNIT ...) ...))`. The fact NAME, on the part
where it is placed, is FN of the facts its parameters name there
(`(lambda (radial-load speed) ...)` reads those two), each read in the
quantity of the UNIT written for it after FN (`1N 1rpm`; a bare `1`, a
pure number; none for a function of nothing, a number from the part's
record). It is worked out when a requirement asks for it, from each
fact wherever that was stated (the instance that places the part, an
assembly above it, an earlier entry): open, with the reason, where one
is not stated or is stated two ways, and refused where one is in
another quantity than its parameter reads (a speed in Hz, a bare
number). FN is the language's own arithmetic, so the fact has its
units, a band from the bands of what it reads, and its refusals. FN
says where it holds by giving `(vec VALUE OK WHY)`: where OK is not 1
for every value read the fact is refused, and says WHY. FN is called
once, on variables: one that cannot take its units (a sum of a force
and a length) or decides on a fact at load (`if`, where a `select` is
meant) is an error when a requirement is asked. A design does not state
a fact a part works out, and a rating has neither a stated fact's name
nor a worked-out one's at its place: each is an error, since one would
answer for the other.

**`frame-of` paths.** In an assembly's clauses a path starts at one of its
instances placed so far (`b`, `l1/servo`), in its coordinates. Elsewhere
it is a body (its coordinates) or a path from a top-level assembly
(`root/arm/l1`, world coordinates).

**Joints.** MOTION is the connection's one degree of freedom, about or
along an axis of WHERE, applied after the faces meet:

- `(turn z a)` spins about the face normal (a shaft, a hinge);
- `(slide x s)` slides in the face plane (a carriage on a rail);
- `(slide z d)` moves along the normal.

The value is an expression of params and t: a constant is a fixed
setting, a param a slider, `(* 360deg/s t)` motion (an angle for a turn,
a length for a slide: Units). Other fixed offsets go in
WHERE: `(at (move 0 0 -8) (frame-of m shaft))`. One motion per instance.

**Arguments.** An assembly takes arguments as a function does, each with
a default: `(assembly (motor (angle 0)) ...)`. Its clauses read them like
local names. An instance passes values in order, `(instance m (motor (*
3000rpm t)) ...)`, reading params and t but not x, y or z; omitted ones
take their defaults. A part's interface is its argument list: catalog
motors, steppers and servos export `(drive (angle 0))`, rod actuators
`(drive (extension 0))`.

Instances passing equal values to the same body share one build.
Instances of a parameterized assembly also share a build when their
arguments are passed in the same file copy. Across file copies they get
separate builds so each checks its generated claims over the motion at
its argument site. A new build is named after the first instance path for
that combination (`root/m`, so its joint's claim is `limits:root/m/rotor`). `ink
check` lists each one's `params` and what it is `of`.

```lisp fragment
(assembly (motor (angle 0))                   ; a rotor in a housing, driven by angle
  (instance housing housing)
  (instance rotor rotor (frame-of housing axis) base (turn z angle) (speed-limits 0 6000rpm))
  (frame shaft (frame-of rotor shaft)))
(def motor-deg (* 3000rpm t))                 ; t in seconds, 3000rpm in deg/s
(assembly root
  (instance m (motor motor-deg))
  (instance p pulley (frame-of m shaft) hub)  ; rides the shaft
  (instance g gear (at (move 40 0 0)) (turn z (* -0.5 motor-deg))))  ; a 2:1 pair: a multiply
```

**Limits.** `(limits LO HI)`, numbers or params in degrees or mm, adds
the claim `limits:ASSEMBLY/NAME`: LO <= value <= HI, a value claim
checked over the tolerances and the motion (Claims: Bounds and
comparisons), exact unless it states `(limits LO HI (accuracy x))` in the
joint's units. A failure gives the t and params where it fails, and its
`terms` the drive, LO and HI there. A joint outside its limits fails the
claim; it is never a load error and never clamped.

`(speed-limits LO HI)` bounds the joint's rate, `(diff drive t)`, in deg/s
or mm/s: the claim `speed-limits:ASSEMBLY/NAME`, checked the same way. A
motor states its speed range on its rotor's joint, so every assembly
driving it faster fails that claim. An assembly built with arguments has
its limits claimed by the file and line that passed them.

**Published mass.** `(attr mass M)` on an assembly, such as a part's
record mass on its root, is the total mass of the bodies it places, each
counted as often as it is placed. Bodies with a density of their own weigh
what it says; the rest share the density that makes up M, found from
their volume at the params' defaults, or at those `(attr mass-params
(read-json "mass-params.json"))` gives; params the mass expression reads
keep their current values there. So mass scales with volume. Where a body
sharing it deforms (its shape reads t), the mass is published at t = 0:
each body keeps the mass it has there, a deforming one's density its mass
over its volume at each moment, so a spring that shrinks does not pass its
mass to the rigid base beside it. An
envelope body's `(attr mass M)` works the same way. A mass less than the
bodies with their own density weigh is an error; one that gives no body a
density is unused, and `ink check` warns. The derived density is an
estimate (Geometric queries: `ink mass`). M as written is exact, as every
number is; where M is nearly all known bodies a small error in it is a
large one in what is left (a 4.19 g assembly really weighing 4.1909 g
moves a 1.2 mg remainder to 2.1 mg), so write what it is known to:
`(param m 4.19g (tol -0.5mg 0.5mg))` and `(attr mass m)`. A claim reading
the shared density is then asked over the tolerance, the density found
again at each mass (a tolerance on a param a shape reads is not carried:
the claim is refused, as for any solve); `ink mass` and `ink check`
report at M's value.

**Contact.** `(contact A B ZONE)`: A and B are instance names or paths
into sub-assemblies (`left/shelf-l`); **ZONE is evaluated in instance A's
own local coordinates** (the coordinates of A's body before A's placement
or motion — never assembly/world coordinates and never B's coordinates).
Because ZONE is attached to A (the first argument), it moves and rotates
with A automatically: if A is placed at `(move 40 0 15)` or turned with
`(rot-y 90)`, write ZONE around A's own origin and axes, not at `(40, 0,
15)`. Reversing the arguments to `(contact B A ZONE)` attaches ZONE to
B's local frame instead.

`interfere` (and any plugin that reads contact zones) leaves overlap of A
with B inside ZONE out of their pair's proof, as for a screw's thread in a
nut or a bearing pressed into its bore. A zone that is A's own feature (a
tag, or an offset of one) leaves out exactly that feature, at no cost.
Any other zone must hold all of the overlap with margin: use a simple
bounded shape clearly larger than the overlap, clipped to it.

```lisp fragment
(assembly drive
  (instance motor x60 (at (move 40 0 0) (rot-y 90)))
  (instance pinion gear16 (frame-of motor shaft))
  ; ZONE is in `pinion`'s local coordinates (bore along pinion's z in [0, 12.7]),
  ; NOT assembly coordinates — it follows `pinion`'s placement and rotation.
  (contact pinion motor/rotor (extrude-z (circle-2d 4.6) -0.2 12.9))
  ; Or clip a tagged feature of the first instance `bolt` in `bolt`'s own frame:
  (contact bolt plate (max (shape-of screw thread) (slab-z -10 0.5))))
```

Keep zones tight: a zone hides any clash inside it. It must be proven
bounded at every moment and every value of the ranged params.
`disjoint` and `clearance` claims ignore zones. A contact holds for any
`--target` holding both its ends.

Catalog tapped holes and nuts have thread clearance, so a catalog screw
needs no zone when its thread is in phase with theirs, as it is when
placed on their thread frame (a part's `tap-0` ..., a screw's and a nut's
`seat`): `(instance s screw (at (along-thread h p) (frame-of plate tap-0))
seat)` seats a screw h out from the tap, turned with the thread; in
phase, its engagement is proven clear outright on one cross-section a
pitch tall (two threads of one pitch on one axis are the same at every
turn). Threads placed by hand can be out of phase and overlap (an M3
screw in its nut, turned 180 degrees, 0.08 mm deep). Faces seated by
CFRAME need no zone: touching faces are proven to the accuracy.

**Relations.** `(relate A B KIND)` says what A and B (named as in
`contact`) are to each other: claims and data, checked where it is used,
and a zone where the parts are meant to overlap. Gears in mesh are
related by std's `gear-mesh`, `bevel-mesh` or `rack-mesh` (Standard
library, Paths and power transmission). A mesh has no zone, so the teeth
are proven with the rest of the pair, over the pinion's angle (Motion).

```lisp fragment
(instance w wheel (at (move (mesh-distance 15 45 1) 0 5)) (turn z (mesh-turn 15 45 0 motor-deg)))
(relate p w (gear-mesh 15 45 1 20 0.2))          ; std: teeth, module [, pressure angle [, backlash]]
(relate p (g (at (rot-y 90))) (gear-mesh 16 50 1.27 14.5))  ; g's axis is its own x
```

KIND is a function written in `.ink` (std's or a part library's); ink
knows no kinds. It is called with A's and B's placements in this
assembly's coordinates and their shapes, each in its own coordinates;
one of six arguments also gets their bodies' attributes, a record each
(an end that is an assembly is refused: relate its body by its path),
as `(get attrs "gear" (vec))` reads them: numbers at load (a param's
value: a run ranging it refuses the relation's claims), strings, lists
and data; any other attribute is an error. A number that is not known at
load (a colour painted by x y z, a density solved from a published mass)
is text there saying why, so a kind reading it as a number is refused and
one reading only other keys is not. An end written `(PATH FRAME [STEP ...])` is read at FRAME (a frame its part
declares, with optional local `at` steps, or an inline frame/steps in the
part's coordinates), so couplings such as `(cord ...)` and `(chain-drive ...)`
attach directly at named frames (`(relate (idler sprocket) (stage1 clamp-tie)
(cord rs 0.98))`) without wrapper assemblies. A relation never places or moves
anything.

`(relation NAME [(zone WHAT ZA [ZB])] (claim CNAME VALUE LO HI
[(accuracy x)]) ... [(data KEY VALUE ...)] [CLAUSE ...])` is what the
kind returns:

- zone: overlap inside both ZA (in A's coordinates) and ZB (in B's;
  omitted, everywhere) is intended, as a contact's. WHAT says what it
  leaves unchecked.
- claim: the value claim `relate:ASSEMBLY/A~B/CNAME`, LO <= VALUE <= HI,
  checked like a joint's limits, exactly or to `(accuracy x)`. VALUE
  reads numbers, params, t and the frames.
- data: shown with the pair.
- CLAUSE: a package's (Data for other packages).

`ink check` lists an assembly's relations; `interfere` names them in the
pair's row with what a zone left unproven (`"skipped"`).

**Held parts.** A part touching nothing passes check, require and
interfere (require and interfere name one proven more than 1 mm from the
rest, `loose`, and pass it). `ink check --stage proof` fails it
(`checks.connectivity`). There a `(contact ...)` zone holds nothing, since
it only allows overlap: a part is held by what comes within 1 mm of it, by
a joint, or by a `(relate ...)`. A body written as a union of solids whose
boxes stand apart is asked solid by solid (`split` boxes them, largest
first). The largest keeps the part's name, joint and relations, and each
of the rest (`root/screw (piece 2)`) must come within 1 mm of something:
a screw's detached tip fails while inserts seated in their bores pass. A
part severed another way (a cut through it) is not seen: claim
`(single-solid (shape-of part) > 0)`. Where what holds a part is not in
the file, say so: `(relate base arm (lambda (fa fb sa sb) (relation
carriage)))`. Solids that something outside the file holds apart are two
bodies with such a relation, not one.

#### Interference

`ink interfere` claims that no two instances overlap outside declared or
automatic contact zones, each pair a `disjoint` claim to a micron at
rest and over a motion, or finer where its parts ask for it, or to
`--accuracy x`: the answer's `accuracy`. `overlap_passed`, twice that, is
how far one flat face may be pushed into another and still pass. A pair
passing only by that allowance says how deep it came (`held`, `near`). Without root it checks every body, unless an
assembly places one: then it refuses; name one with `--target`.

**Read `verdict` for the result, or the exit code.** `passed`, exit 0,
means everything asked was proven. `failed` and `incomplete`, exit 3,
mean something fails or was not settled, and an error exits 1. `ok: true` only says
that Ink answered. `all_pairs_proven_clear: true` means every pair
in `verification_scope` was proven clear outside declared and automatic
contact zones, to the accuracy asked for that pair. Check the selected
`target`, `instances`, `at_time` or `t_span`, and any `param_spans`.
A pose covers only that moment. Loose parts are a separate check.

A proof needs every pair accounted for by proven bounding boxes or a
guaranteed hold. An overlap, an unknown, an estimate (including estimated
boxes), a missing pair or a stopped call makes the result false.
MCP grouping and filtering change which rows you see. The result still
covers the whole requested scope.

`pairs` lists the pairs whose bounding boxes overlap, those failing
first, then those unknown, each row the answer of its `disjoint` claim
(Results) with the contacts it used. The
summary counts `overlapping_pairs` (`overlapping_pairs_estimated` of them
estimates), `near_pairs` (holding, with a `near` depth above 0) and
`undecided_pairs`. Pairs placed alike (every copy of a
sub-assembly) are asked once.
If the deadline stops planning before the pairs can be listed, the answer
has `planning_incomplete: true`, an empty `pairs` list and no summary counts.
After planning, pairs left unchecked by the deadline are listed as unknown
and included in `undecided_pairs`.

`depth` is how far inside both solids the deepest point is, at `depth_at`
(at `witness` where that is absent): half of how far one flat face is
pushed into another. `parted_by` on a failing row is
a straight move of one part proven to part the two (`move`, `by` mm,
`along`), left out where none was found: a thread, a pin in a hole. It is
not always the shortest, and only these two were checked. An unknown row with an `overlap` is no failed
search: the parts overlap by about the accuracy asked, by `overlap.depth`.

`--min-clearance MM` asks more: that every two parts keep that far apart,
over the same pose or motion, as `(clearance A B MM)` claims it. Where the
file says two parts meet, in the zone of a `(contact ...)` or of a kind they
`(relate ...)` by, they may, and so may what lies within twice MM of that zone
(write its field as a distance: a steeper one is read short, a flatter one by
the slope it is proven to have); everywhere else the gap counts. A relation with no zone says no place and
excuses none: two pulleys on one belt still keep apart. A catalog fastener
in its hole is left out. Two that touch and say nothing are too close.
Each pair within it has the claim's answer under `clearance` (its `gap`
where it fails), and `min_clearance` counts those `too_close` and
`undecided`, and apart from those `on_limit`: pairs drawn exactly MM apart,
which are neither proven nor too close. A gap within about the accuracy of MM may stay undecided.
Undecided is never clear: `all_pairs_proven_clear` is then false. To state
a gap for good, write the requirement.

`--keepout-box NAME:X,Y,Z:X,Y,Z[:MM]` and `--keepout-cyl
NAME:X,Y,Z:DX,DY,DZ:R:LENGTH[:MM]` name a volume that every part must stay out of, by
MM if given: a hand, a cable's path, a wall. It stands in the whole design's
coordinates, where the parts are placed, whatever `--target` picks.
`keepouts` gives each a `status` and the `parts` that come too near, are not
shown to stay out, or are in it by less than the accuracy (`near`).

`near_note` says when pairs, or parts and a keep-out, pass only by the
accuracy: they overlap, by less. A smaller `--accuracy` is stricter.

No contact, declared or automatic, lets a catalog screw into a modelled thread of
another pitch or hand, wherever the motion has them. The pair is asked as if none
were declared, and its row says why in `contact_set_aside`.

`--no-contact-zones` asks of the solids alone: what the file declares and what
Ink allows a fastener both excuse nothing. `sources` is the fingerprint of the
files the answer was read from, as `ink check` gives it.

A row a declared contact holds has `allowed_overlap`, the deepest point
found of what the zone hides (`depth` 0: nothing), or `{"status":
"unknown"}` where that was not settled; those rows come deepest first. These explanations come after every
verdict, in at most half the time the pairs took (or half a second). A plain
`(contact ...)` its pair passes without, or any zone whose parts no
longer meet, is named in `contacts_holding_nothing`: at this moment and
these values, never over a motion.

`auto_fastener_contact_pairs` counts pairs that hold only because their
overlap falls inside an automatic contact zone for a catalog fastener.
Each such row has `auto_fastener_contact: true`, and `allowed_overlap`
keeps what the allowance covers: a `witness` point inside both bare
solids and its `depth`. A pair whose bare solids were too close to call
(a nut whose thread just grazes its screw's) is allowed the same way,
and has no `allowed_overlap`: none was found. Declared contacts do
not count. Over a `--t-span`, a pair keeps its allowance only where both
parts ride one rigid carrier: the same moving instances, or one an
instance the other rests on directly or through others (a screw on a
plate on a sliding block rides the block), or two that each name the same
`(slide AXIS DRIVE)` along one line, with nothing
between them that reads `t`. The overlap is then shown inside the zone
once, in the carrier's frame, and the row carries `rigid_carrier_proof`,
a number for everything that proof depends on. A pair that moves any
other way is asked over the whole motion and gets no allowance. When the
count is positive, `auto_fastener_contact_note`
explains how to check the full shapes. For example, a screw out of phase
with its tap can overlap inside the zone even when `overlapping_pairs`
and `near_pairs` are both zero. The zone runs the length of a plain
tap-drill bore, which stands for a thread all the way down. Where the
part models its thread (`thread-iso`), the zone ends half a pitch under
the thread's last groove: a screw driven on into the plain pilot under a
blind thread overlaps there, and fails. Use the two instance paths from the row
and the accuracy you need, then run `ink require FILE --name fit`.

```lisp fragment
(require fit (disjoint (shape-of root/plate) (shape-of root/screw)) (accuracy .005))
```

After the pairs, `loose` lists, as require's `placement.loose` does, the
groups of parts nothing outside the group comes within 1 mm of and no
relation joins, nor a turn or slide whose WHERE gives a frame made from
another's (a frame read and left unused joins nothing), at the start of
the motion (`loose_note` says them in words); it changes no count. It is
asked of a whole design (no `--target`, or one naming a top-level
assembly nothing places, by name or with arguments), not of a part of
one. Where the
deadline comes first or it cannot be asked, `loose` is left out and
`loose_note` says why; the pairs stand.

`ink check` lists each body's and assembly's frames (origin and axes at
the current params and t) and each instance's joint (kind, axis, drive as
written and its value, limits).

#### Paths

Paths name placed parts: `root/left/bracket`.

- `(shape-of path)`: the world-space field of a body, an assembly (the
  union of its parts) or an instance path, for claims and other shapes.
- `(shape-of path name)`: a named construction inside it (a def or tag
  of the body), placed where the instance is: `(shape-of root/bearing
  inner-ring)`.
- `(shape-of path (except P ...))`: the union of its parts but those at
  or under each P, a path from the same top, such as a tool's
  surroundings but the screw it turns. A `for` may write the paths:
  `(except (for q (vec "a" "b") root/$q))`.

#### A part on a tilted face

1. Write a frame on the face, z out of it, as `(axes ...)` with the tilt
   in its directions (as ink prints frames).
2. Build the body's slanted piece flat in that frame and put it there
   with `place`, so face and frame cannot disagree.
3. Meet the part's own frame with it (CFRAME).

From examples/phone-stand.ink, a phone leaning back at 65 degrees:

```lisp fragment
(def phone-height 149.61)                          ; the phone's body: frames back, front
(def a (deg->rad 65))
(def face (axes (origin 0 0 8) (x 1 0 0) (z 0 (neg (sin a)) (cos a))))  ; its y runs up the plate
(def plate (min (move (box 80 100 5) 0 50 -2.5)    ; in the face's frame, the face at z = 0
                (move (box 80 6 12) 0 -3 1)))       ; a lip below the phone
(body stand
  (shape (min (move (box 90 110 6) 0 15 3) (place plate face)))
  (frame seat (at (move 0 (+ (/ phone-height 2) 3) 0) face)))
(assembly root
  (instance stand stand)
  (instance phone phone (frame-of stand seat) back))   ; back on the face, x with x
(require apart (disjoint (shape-of root/stand) (shape-of root/phone)))
```

`(at (move ...) face)` moves along the face's own axes (up the plate).

#### Placement by example

Claim where each part must be, as these examples/ do:

- motors-on-radius.ink: motors on pads round a circle (Values: turn
  first, then move). Each motor `touches` the frame, and a probe along a tap's frame, `(place (probe 0 0 2) (frame-of
  root/motor-0 tap-0))`, is `disjoint` from the frame where the holes
  line up.
- two-link-arm.ink: servos met face to face on seats; value claims hold
  the tip frame's origin where the angles put it.
  ```lisp
  (instance e (servo elbow) (frame-of upper seat) mount)
  (require elbow-on-link (touches (shape-of root/e) (shape-of root/upper)))
  ```
- frames.ink: a bearing seated by its face on a shoulder `touches` the
  housing below the seat (failing afloat or sunk) and is `within` the
  bore.
- sliding-drawer.ink: a box rides a slide's moving frame; the other slide
  is the same part met to a seat facing the other way.

#### Tool access

Tool reach and swing are claims about the tool placed on its fastener: a
catalog fastener's `drive` frame (z toward the tool) met by a hand tool's
`engage` frame:

```lisp fragment
(def out (ranged 0 50))                     ; withdrawn 0..50 mm along the axis
(def swing (ranged 0 60))                   ; turned through 60 degrees
(assembly root
  (instance axis axis.root)
  (instance key key.part (at (move 0 0 out) (frame-of axis/rail-screw-0 drive)) engage-short (turn z 60)))
(assembly turning
  (instance axis axis.root)
  (instance key key.part (frame-of axis/rail-screw-0 drive) engage-short (turn z (+ 60 swing))))
(require reach (disjoint (shape-of root/key) (shape-of root/axis)))
(require swing (clearance (shape-of turning/key)
  (shape-of turning/axis (except turning/axis/rail-screw-0)) 0.05))
```

Reach is the tool withdrawn along the socket's axis; swing the tool
turned, against every part but its fastener. The hand is not checked.

#### Assembly order

A build order is checked step by step: each part comes in from outside
the parts placed before it, along a straight path clear of them. The
order is a list of std's

- `(build-step PART FROM [INTO ...])`: the part (a path under the
  assembly, as text), the direction it comes in from (a unit vec), and
  the parts its thread turns into;
- `(build-laid PART)`: a part laid in place by hand (a belt), checked
  only where it lies.

The claims are one loop over the order: copy it from
examples/build-order.ink. Per step it claims the part, moved out along its
path by every `out` in 0..1 (`build-along`, `build-length`), is disjoint
from the parts placed before it but those it turns into (`build-later`,
`build-left-out`), and disjoint from each of those but std's
`(thread-band d p)` about the screw's axis (`build-into`), so a screw
longer than its blind tap fails.

A failing step gives `out` and the point where its part meets one
placed before it. The order is for an assembly at rest. ink checks the
order and directions written; it searches for neither. A part that turns
into place, or one joined off the assembly, is not checked as such.

## Claims

`(require NAME CLAIM [(accuracy x)] [(res r)])` states a requirement; no
two share a name. `ink require` decides it by the cheapest method that does: a witness
point, an interval proof refined only where undecided, or a measurement.

```
(empty f)                     f has no interior
(disjoint a b)                a and b do not overlap
(subset a b)                  a lies inside b
(within f (x0 y0 z0) (x1 y1 z1))
                              f lies inside the box (corners: constants and params, each
                              written (x y z) or a vec of three, as (nth (bounds g) 0))
(clearance a b d)             no point of b within d of a; (clearance a b 0) is (disjoint a b)
(touches a b)                 a and b sit against each other
(overlaps a b)                a and b overlap
(range f lo hi region)        lo <= f <= hi everywhere inside region
(value expr < v)              a number from params and t (also <=, >, >=)
(volume f < v)                the integral of 1 over f (any comparison)
(integral target g < v)       the integral of g over target's bodies, summed
(mean target h [(weight w)] < v)   the (w-weighted) mean of h over target
(METRIC FORM < v)             a package's metric: (min-thickness part > 1), (cavities part < 1)
(METRIC FORM < v (of NAME))   of one part of its form, where the form names its parts
```

A claim is a form written in a `require`, not a value, so a function
cannot return one; it may compute what a claim reads (its shapes, points
and bounds). `for` writes many claims: `(for p (vec (vec 1 2 3) (vec 4 5
6)) (require solid-$p (subset (probe (nth p 0) (nth p 1) (nth p 2)) B)))`.

**Accuracy.** A claim's accuracy is how far its answer may be from the
truth. For a claim about shapes it is a length: the claim's `(accuracy
x)`, else the finest of the parts its shapes are made of, each its
`(attr tolerance x)` (how far the made part may differ from it, a
constant), or 0.05 mm where it declares none. A shape is made of every
body it reaches at any depth, through unions, assemblies, placements,
warps and other bodies' shapes; a named piece (`(shape-of p tip)`) is of
its body; a shape of no body (a box written in the claim) counts as
declaring none. A part printed to 0.2 against a shaft machined to 0.01
is checked to 0.01, two printed parts to 0.2, a part declaring none
against either to 0.05 or finer. `accuracy_given_by` says which
(`require`, `--accuracy`, or `tolerance` with each part's `tolerances`).
A param's tolerance is its band (Tolerances). `holds` and `fails` are
shown under the claim's accuracy rule; `unknown` means ink could show
neither, and is never a wrong `holds` or `fails`. The rule, by claim:

- `(clearance a b d)`, d above 0, is exact on d. It holds where no point
  of b is within d of a, and fails on a pair of points closer than d. The
  accuracy is how fine the search goes, so a gap within about it of d may
  be `unknown`: at 0.05, `(clearance a b 0.09)` fails with a gap of 0.06,
  holds with 0.2, and may hold or be unknown at 0.095. Two parts drawn d
  apart are `unknown` whatever the accuracy. The same claim is then asked of
  a hair less and a hair more: where the first holds and the second fails,
  `on_limit` gives the one `proven` and the gap found, and the hint says to
  ask the first or draw more room.
- `disjoint`, `subset`, `within`, `empty` and `touches`' overlap allow a
  violation no deeper than the accuracy. Parts touching, or overlapping by
  less, are disjoint; across two flat faces that is an interference up to
  twice the accuracy thick. A pin may stand proud of its bore's face by
  up to twice it and be a subset. So a `within` shows no gap (exact on
  its corners, a part flush with them would be unknown); claim a
  clearance for one.
- `(overlaps a b)` (shapes that must meet, as in a weld) holds by a
  witness point whose cube of half-side the accuracy lies inside both.
  It fails only where no point is inside both: a press fit 0.04 deep at
  0.05 is `unknown`; faces that only touch fail (claim `touches`).

A claim is asked once, at its accuracy. So a shape no thicker than twice
the accuracy can pass as absent: at 0.05, `(empty ring)` holds for a ring
0.04 thick, and `(overlaps f (box 0.02 0.02 0.02))` cannot hold, since no
point of the box is that deep (the `hint` says so). State a smaller
`(accuracy x)`, under half the thinnest part's thickness, or check points
(`probe`). The accuracy is a length whatever the fields' scale.

**Points.** `(probe x y z)` is a point (constants and params). Check a
dimension with a probe pair, one point that must be material and one
that must be clear: `(subset (probe x y z) part)` and `(disjoint part
(probe x2 y z))`.

A point is decided exactly (`"accuracy": 0`): inside where the field is
below 0 there, outside where above. Where it is 0, inside where the shape
is on every side of it (faces placed flush), outside where air is beside
it (a point on a surface), read within a few billionths of its size.
Its `value` is the field's bounds there; it is `unknown` only within
rounding of the surface, or at a 0 neither reading shows.

`(place (probe x y z) F)` is the point at (x, y, z) in frame F. A `warp`
of a point (std's `move` and `rotate-z` are warps), a min of points or
arithmetic on one is an error: use `place`.

**The other claims.**

- `(touches a b)`: parts that sit against each other, a nut on its
  washer. It holds where they overlap no deeper than the accuracy and
  come within it of each other (`contact`), and fails where they overlap
  deeper or float off. See Motion for sliding contact and Tolerances
  for ranged parameters.
- `(range f lo hi region)` bounds a field. Slopes and normals (a moulded
  part's draft) are a `range` of `(diff f z)` or a `grad` component,
  right where the field is an exact distance. Overhangs are read by signs
  instead, for any field (Manufacturing checks).
- `(value expr < v)`: any number from params and t (ratios, design
  rules, solved values), exact unless it states an accuracy.
- `(integral target g < v)` and `(mean target h < v)`: mass properties
  and any other integral over material. The target is a body, an
  assembly, an instance path (its bodies, placed) or a field. In g, h and
  w, `(attr NAME)` is the attribute of the body being integrated. h may be
  a `vec` of fields, each one's mean claimed in one pass: a centre of mass
  over a convex footprint is one claim, one field per side
  (examples/desk-lamp.ink).

  ```lisp
  (require light (integral root (attr density) < 2500))           ; mass
  (require low (mean root z (weight (attr density)) < 80))        ; centre of mass height
  (require over-foot (mean root (vec (- x 40) (- -40 x) (- y 30) (- -30 y))
                       (weight (attr density)) < 0))            ; over a 80 x 60 footprint
  ```

  Integrals, means and volumes are estimates. The `accuracy` field describes
  the comparison and gives no error bar for the estimate. Estimates are
  measured as `ink mass` measures a mass (Geometric queries), or at cells
  `(res r)` sets. Over ranged params they are estimated at evenly spaced values
  (`sampled_values`) and fail where one fails (`params`). A body not
  proven bounded is not integrated and returns `unknown`, `unbounded`.
  A row's `value` is the estimate where the search stopped. The interval
  `value_bounds` encloses the result at that resolution. The same bounds
  appear beside each `integral` or `mean` estimate and the mean's `weight`
  has its own bounds. The search can stop as soon as the comparison is
  decided, so the interval may be much wider than the one from `ink mass`.
  Outward rounding can extend the published interval across the limit.
  Motion and sampled parameter ranges omit these intervals.
- `(METRIC FORM < v)`: a package's metric of one of its forms, or of a
  shape such as `(min-thickness part > t)`, `(single-solid part > 0)`
  or `(cavities part < n)` (Manufacturing checks). The form must come
  before the claim. After the bound, in
  either order: `(of NAME)`, the part of the form it is of, where the
  package's form names parts for that metric (a flow's drag of one piece,
  `(drag tunnel < 5N (of car))`; a name it lacks is an error listing
  those it has, and so is `(of ...)` on a metric of the whole or of a
  shape); and
  `(excluding KEY ...)`, what the metric leaves out that the claim leaves
  out on purpose (the package's keys). Over a motion, a part's metric is
  not summed from runs at a few moments as the whole's may be: it is read
  at the one moment the loads are largest, and is no answer for the
  motion (Motion). The package measures it
  by running the form, so the claim is an estimate, and `estimate` says
  what it rests on: its cells and its grid error (`grid_error`), read
  over three successively coarser grids (`res` says which). One that
  holds or fails by less than its grid error and what its read may miss
  where its package states it (a peak stress's, SIM.md), whose grids
  diverge (no grid error), or whose run failed (`unavailable` says why)
  is `unknown`. A metric measured with a band (where the value may lie,
  an estimate) is answered on the band widened by that grid error on
  each side: it holds only where both ends hold and fails only where
  both fail; else `unknown`, naming the part that dominates.

**Bounds and comparisons.** A claim's bound (the `v`) is any expression
of constants and params, at the current `--param` values (solved params
at their solved values): `(min-thickness part > (* 2 nozzle))`. It may
not read x, y, z or t, and only a value or mean claim's may read a ranged
param.

A comparison (`value`, `volume`, `integral`, `mean`, a metric) may state
an accuracy in its own units: how far past its bound it may be (a void
count's is a length on its shape: Manufacturing checks). `(require
reach (value angle < 90) (accuracy 0.01))` holds where `angle - 0.01 <
90` everywhere. Generated value claims (`limits`, `speed-limits`, a
relation's `claim`) take one too. An exact value claim that meets its bound (a joint at
its limit) over a motion or a ranged param may stay `unknown`; with an
accuracy it decides. Where a value of the range fails only in its floats
(54.05 + 1 - 50.15 - 4.5 against 0.4, its numbers as written meeting the
limit) that is no violation: a violation either side of it is still found
and given, and with none the claim stays `unknown`, `on_limit` saying
where it sits on its limit. A value claim on constants is decided in real
numbers, not by their floats: a decimal and a unit written as one are
exact fractions, and their sums, differences, products and quotients
stay exact (`(value (/ 1ft 12in) > 1)` is a proven no, `(value (+ 0.1
0.2) <= 0.3)` a proven yes); anything else (pi, a degree, a sine, a
square root) is the interval its rounding cannot leave, and a
comparison within it is `unknown` (`(value (sin 30deg) >= 0.5)`, and
`(value (* (sqrt 2) (sqrt 2)) > 2)`: an interval bounds, it does not
know that sin 30 deg is 1/2). Everywhere else a constant is its float: in
a shape (e.g. `12in` is `304.79999999999995` mm while `304.8mm` is
`304.8`, so a zero-accuracy claim on faces meeting across those units
can see the rounding), and where the model needs a number when it loads (a loop's
count, an `if`, a tolerance's or a range's ends, a case). A number
computed by the program, not written in the file, is its float too. A
value claim reading a param takes it at its one value. A param written
in digits (its default or a case) is the fraction they write, as a
literal is, and so are the numbers written beside it: `(- (+ big 1)
big)` with big 1e16 is exactly 1, not a float's 0, and 334 mm is
exactly twenty links of 16.7. One computed through something inexact (a square root) is
its float, its arithmetic rounded outward as a range's is: not settled
there.
Points and ranges are exact and refuse `(accuracy x)`.

### Results

`ink require` gives each requirement a row: its `verdict` (`yes`, `no`,
`not settled`, `not available`; `why`, for the last two), `strength`,
`covers` (over how much of each variable it reads it was shown), `from`
(`file:line`), `notes` and `left_out` (Facts and requirements). A claim's row
carries the prover's evidence beside them: its `status` (`holds`,
`fails`, `unknown`) and `accuracy`:

- a number: guaranteed to it, under the claim's meaning (0: exactly).
  Points, ranges and value claims are exact by default.
- `null`: `unknown`, or an estimate with no guaranteed bound: package
  metrics, integrals over sampled values of a ranged param (an integral,
  mean or volume claim is otherwise decided by its proven bounds, and
  exact to them), a claim measured at moments of a motion, and any
  claim that reads a sampled field or a solved value (not a certified
  root), directly or through defs, bodies and placements.

Its other fields say what the answer rests on:

| field | when | meaning |
|---|---|---|
| `witness`, `witness_pair` | a shape claim fails, except by being apart (a failing `overlaps`, or a `touches` too far off, has none) | the violating point (or pair). For an emptiness claim (the `depth` row's), every point within the accuracy of `witness` violates the claim. A failing clearance guarantees only its pair: two points, one in each shape, `gap` apart. A probe's is `point` |
| `at_witness` | a shape claim or a probe fails at a point | Instance paths of bodies containing the witness, in operand order. Compare these paths when the exact point can move. For clearance, each side uses its own point at the reported time. A side can be empty, as when a subset witness lies outside the second body. |
| `value` | fails; a number claim | a positive clearance's witness distance rounded up for a conservative upper bound, a shape claim's field at the witness, negative (`-depth`), or a value, volume, metric, integral or mean claim's number (a mass is an integral). Of several fields, each is under `integrals` or `means`, with its status |
| `gap`, `gap_note` | a positive clearance fails | `gap` estimates the distance between the points in `witness_pair` and can round down. The search stops as soon as one pair violates the clearance. Only `value` rounds up to bound the minimum separation from above. Even a positive gap can occur during overlap. Neither `gap` nor `value` measures penetration depth. `gap_note` explains how to get distance bounds at the witness pose. |
| `depth` | an emptiness claim fails (`empty`, `disjoint`, `subset`, `range`, a clearance of 0) | how deep the deepest point found lies in what violates the claim (inside both shapes for disjoint; inside a and outside b for subset), as the fields measure distance: the field walked down from `witness` as far as it leads. The overlap is at least this deep (two blocks overlapping 2.5 mm: 1.25). `depth_at` is that point, where it is deeper than `witness` |
| `held`, `near` | an emptiness claim holds, guaranteed (over a motion, with t ranged; an `interfere` pair as placed, with its zones) | `held`: `outright` (nothing violates it) or `to the accuracy` (some cells held only by its allowance). Then `near`, where measured: `depth`, the deepest violating point found in those cells, by bounds of the field as placed there at one moment and value of the ranged params (to a µm: seated faces read 0), and where above 0 `at` and `params`, those values (t's over a motion) |
| `params`, `t` | fails over ranged params or a motion | the params' values and the moment there |
| `hint` | unknown, where it can say; measured over a motion | what would decide it: a smaller `(accuracy x)`, a finer `(res r)`, a probe. Over a motion, why ranging t did not, and that search's hint (`motion.t_ranged`) |
| `undecided_cells`, `undecided_volume`, `undecided_cell` | unknown, by a search that kept them | how many cells it left undecided, their total volume, and one of them (the cell that ended the proof, where one did): `centre` and `size` |
| `hunt` | unknown, after a hunt | the cells (a value's pieces) searched for a violation once the proof ended, none found (`cells`), and what stopped it (`stopped_by`): `cap` (as many as the proof tested), `budget`, `time limit`, or `refinement limit` (every cell left at it) |
| `on_limit` | unknown, a value claim over ranged params | `params` and `value` where the claim's numbers as written meet its limit and only their floats miss it: it sits on its limit there |
| `on_limit` | unknown, a clearance | the two are as far apart as asked, as near as can be told: `proven`, a hair less, is a gap this claim holds at, and `gap` is between the points of `witness_pair`, found at `t` and `params` where it moves or is ranged |
| `accuracy_asked` | unknown | the accuracy it was undecided at |
| `accuracy_attained` | unknown shape claim, where found | the accuracy it does hold to: `(clearance a b 0.29)` unknown with 0.003 means `(clearance a b 0.287)` holds. `accuracy_attained_in_window` where only the window was examined |
| `unbounded`, `in_window` | a shape not proven bounded | only the window was examined, and what was settled there |
| `res`; `res_given`, `res_given_by` | a claim searched on cells (not a value or a probe); where a res is given | the finest cells the search used, coarse where their bounds decided it before refining; the cell size asked, and by `require` (the claim's own) or `--res` |
| `accuracy_given_by`, `tolerances` | the accuracy is not the default | `require` (its own), `--accuracy` (interfere's), or `tolerance`: its parts' (Claims) and each one's |
| `of` | a metric asked of a part | the part, as `(of NAME)` names it; beside the form's name, under its head (`study`, `tunnel`) |
| `band` | a metric measured with one | the interval the claim was decided on: `low`, `high` (widened by `grid_error` where one was measured), each part's half-width (`half_widths`, `grid` among them), the largest `dominant`, and `basis` |
| `samples` | reads a sampled field | each field's source, where, spacing, its error bound where one can be derived (`grid-bake`'s; none for `import-stl`, `redistance` or a package form's result) and the error measured at probe points (`measured_error`) |
| `solved_inputs`, `unsettled` | reads a solved value | the solves it rests on; those short of their accuracy, and why |
| `param_spans` | reads a ranged param | the params and their ranges; not a `(ranged)` no def names (`hidden`'s views) |
| `texts` | the model has text params | the answer's, at the top: each one's value, which every claim was asked at |
| `cases` | a param declares cases (Top-level forms: Cases) | in a row, each case's answer, `case` its values; at the top, the combinations asked |
| `motion` | over a span | how the motion was checked (Motion) |
| `unavailable` | unknown, not checked | why: a solve with no value, or a model outside ink's range (docs/CORE.md Answers; interfere, distance and bounds refuse there) |
| `declared_at` | placed motor effort claim | `file:line` of the underlying rating |
| `ms`, `cached` | always | wall time; whether the proof was reused from disk or from an identical generated check in this run |

The summary gives `all_yes` (every requirement yes, and none of them
shown at one value only of what it reads: `yes_at_one_value` names
those; and no requirement of ratings leaving a part its model loads
unrated, a stated load unapplied or the rest of a motion unread:
`parts_not_rated`, `parts_with_no_limit_stated`, `loads_not_applied`,
`motion_goes_on`: Facts and requirements), `all_proven` (and each proven, none an estimate or only as
stated) and `counts` by verdict. A declared limit that a package could not check gets an
`unknown` row and appears in `not_checked`, with the reason in
`not_checked_note`. When ratings ask for a placement check, a clash or
`placement.incomplete: true` makes `all_yes` false. An interrupted
placement check is reported in `not_checked_here`. Placement covers the
start pose at the given inputs only. Ratings use the assembly's motion
in each applicable case, even when an imported claim has its own span.
When declared cases are run, each default row keeps
its original status and accuracy in `at_values_result` alongside the
overall verdict and the individual case results. If the same name has
different declarations, each case includes its own `claim`. When the worst
case uses a different claim, its measurements accompany it in the summary
row and `at_values_result` keeps the default answer. A pass carries the
weakest strength across cases. A failure carries the strength of its
counterexample. An open answer has no strength.
The list covers the requested claims across all allowed cases. Any such
limit, or a case the time limit prevented loading, makes both summary
fields false and the exit status 3. An empty request gives null for both
fields (`nothing_required`) and exits 0. All yes (including estimates)
exits 0, one that is not exits 3, and an error exits 1 (`ok` false).
`ink require FILE` asks what FILE itself requires, including every generated
`effort-limits:root/...` for an actuator placed under its root. This includes
placements without arguments and roots inherited from imports. Each uses the
run's gravity, loads, motion and parameter cases. Unchecked limits under that
root are reported as unknown. The claims its imports require are counted
in `imported_not_run`, and asked too with `--imports`. `--name NAME` asks
one requirement; given again (`--name a --name b`), each named, the file
loaded once.

The `sources` fingerprint identifies the model at the given inputs, as in
`ink check`. When loading other cases reaches additional files, `case_sources`
maps their paths to content keys, with null for an unavailable file.
Keep an answer only while both the model and those files still match.
A case that fails to load also reports the paths it tried so an editor
can retry after a repair. The error carries no verdict.

`ink check` lists what the file defines, each def with its value
(shortened where long), and each import in brief (`--imports`: all they
define). `has_cases: true` means a parameter in the loaded design declares
cases, including in an import. `--name NAME` gives one def's value whole: to see a value, def
it. Given again, each named def's, in `values`. Warnings cover every body, imported or
not. `ink check --load` skips surveying the bodies' surfaces: a quick
look at a large model. `--stage edit` checks one pose (`--pose`, alias
`--t`, default 0; default budget `--deadline-ms 2000`, optional
`--dfm-process PROCESS`, which also asks what `ink verify dfm --process`
asks, and `--min-bend-radius MM`); `--stage
proof` runs the declared motion, requirements, loose-part and (with the
verify plugin) screw checks, and lists in `not_checked` what it leaves to
ask, with the command for each that one settles (adding `--readiness` runs offline attachment, sheet-bend and order
preflight and reports scope in `coverage` and `coverage_line`).

`ink inspect FILE` inspects named bodies, assemblies and instance paths
(`--targets`, repeatable or comma-separated) at one pose (`--pose`,
default 0): `--frames` includes local frames, `--world` adds world
frames, and `--bounds` adds placed outer bounds in mm. Each instance
says its `material`, the `catalog` part it is and that it `moves`, where
that is so.

For interactive motion, `ink check --load --imports` also reports when
an instance's placement follows a joint through `frame-of`. On the
instance, `"parent_joint": "pan/rotor"` names the nearest such joint
relative to the containing assembly, before the instance's own turn or
slide. Prefix it with the path of each occurrence of that assembly.
Follow the links through fixed joints too. An absent field inherits the
assembly's motion. A null means no single local parent was resolved,
as with a frame passed from outside the assembly, a choice of supports,
or a move in outer coordinates after a moving frame. The placements
and joint anchors are still in the containing assembly's coordinates.

Each claim `ink check` lists has `cost_estimate`, what `ink require` will
spend on it, said before it runs: `basis`, the work counted (cells, and
the instructions an evaluation runs there; each case it is asked at), and
`class` (`under a second`, `seconds`, `tens of seconds`, `minutes`,
`over ten minutes`, on this machine's threads) where what that work costs is
measured: a body's thickness (good to about its class; classes from `minutes` up
are extrapolated), a value at one point, a refusal. `class` is null
where the work is counted but its time is not known: a proof (its basis
gives its budget and its field's size), a value over ranged params or
the motion (a search), an integral, and a thickness of a shape no body
is. The key is left out where nothing is
estimated (a package's solve, a shape not proven bounded) and with
`--load`. A thickness estimated at minutes is cheaper at a coarser
`(res r)`.

**The cache.** The kernel's answers (proofs, searches, masses, walls'
thickness, meshes, solves, `ink check`'s survey) are cached in
`~/.cache/ink`, keyed by the question as the kernel sees it and the code
that computes its answer: an unchanged question is answered from the cache
whatever else changed (`cached`), by any ink built from that code; a build
that changes that code computes it again.
It is kept to 8 GB, the least recently used out first; `INK_CACHE_MB=n`
keeps it to n megabytes. `INK_NO_CACHE=1` disables it. A process that
loads a file again (the viewer, the engine) starts the load from where the
last load of that file left it after its last `import`, when the file up to
there, its params and import directories, and every file read by then are
as they were, byte for byte: what it makes is what a load from the start
makes. `INK_NO_CACHE=1` turns that off too.

**Time limits.** `--timeout S` (seconds, or a time such as `2min`) stops
searches after `S` seconds so a long command (`ink interfere`, `ink
require`, `ink mesh`, ...) answers with what finished, marked `stopped`
(on `ink interfere`, `holding_pairs_estimated` counts moving pairs whose
yeses stayed measured rather than upgraded to proven over ranged `t`).
When `ink interfere` stops during planning, it also marks
`planning_incomplete` and omits the pair summary counts.
The same call with a larger `--timeout` goes on from the cache.

**`ink mcp`.** The MCP server (MCP 2.0 `2026-07-28` via `server/discover` and
per-request `_meta`, plus `initialize` for `2025-11-25` back to `2024-11-05`)
lists by default (`--tools=default`) a compact set of common tools
(`ink_help`, `ink_inspect`, `ink_check`, `ink_render`, `ink_run` for
specialist reads, and `ink_write` for file-writing or state-changing
operations, plus catalog lookup tools when a parts package is installed).
`--tools=full` lists the generic pair (`ink` for reads and
`ink_write` for file-writing calls, each refusing the other's), Shop
Profile tools, and a typed `ink_` tool for each command of ink's and its
packages' (not a plugin's: `ink_require`, `ink_mesh`), taking
`file` and the command's options as typed arguments beside it
(`{"file": "plate.ink", "param": ["hole=6.2"]}`). `--tools=minimal` lists
only `ink` and `ink_write` while still routing `ink_*` calls. On `2025-06-18` and newer, JSON answers
also carry `structuredContent` and file-writing calls attach `resource_link`
blocks for their written artifacts. Clients advertising the `2026-07-28`
`io.modelcontextprotocol/tasks` extension get async task handles (`tasks/get`,
`tasks/update`, `tasks/cancel`) for slow commands (`mesh`, `require`,
`interfere`, `solve`, `topology`, `sensitivity`, `effort`). `server/discover`
also advertises the MCP Apps extension (`io.modelcontextprotocol/ui`,
`text/html;profile=mcp-app`) and serves `ui://ink/viewer`, `ui://ink/bom`,
`ui://ink/topper`, and dynamic `ui://ink/artifact/<id>` views for written HTML
artifacts via `resources/list` and `resources/read`, attaching
`_meta.ui.resourceUri` alongside standard `content` fallbacks.
A call stopped at its `timeout_s` answers with what finished, marked
`stopped`; the same call with a larger `timeout_s` goes on from the
cache. A load it stops (sampling a grid: `redistance`, `grid-bake`) is
an error there, marked `stopped`. A `min-thickness` it stops is not
settled (`unavailable` says the limit passed if stopped before the asked
cells finished, or `undecided` if stopped during its coarser-grid check):
it is never answered on coarser cells than it asked. Of a `require` or
`interfere`,
`finished.left_estimated` lists up to five claims or pairs left (running,
at any case, or not begun), costliest first, each with its
`cost_estimate`, and the message gives the one running's. A call's
estimates never cost it time: a thickness whose body `ink check` has not
surveyed (cached) has class null, "no survey yet; ink check computes it".
An answer too long for clients comes back shortened, still whole JSON;
`shortened` names the file holding all of it.

### Resolution

Without `--res`, a search halves its cells down to half the claim's
accuracy: 0.025 mm at the default 0.05, whatever the model's size. Faces
that touch by design (a lid on its base) are proven in a few cells,
whatever their area; curved contacts (teeth in mesh) at cells of about
the accuracy. A cell undecided at the refinement limit (space at the
finest cells; a ranged param halved 8 times in a shape claim's cells, 32
in a value claim's pieces) ends the proof: the claim is not proven at that
refinement; so does a search that would test over four million cells.
The search then hunts a violation in the rest, the largest cells first,
until it has tested as many cells again as the proof did: one found fails
the claim; else it is `unknown`, with `undecided_cell`,
`accuracy_attained`, and `hunt`. A hunt that finds no violation does not
show there is none: the cells it did not reach may hold one.

- `--res r` (to `require`, `interfere`, `distance`) lets the search halve
  undecided cells down to r, if r is finer than half the accuracy. Cells
  settled earlier need no refinement. A coarse `--res` costs no answer.
- `(res r)` after a claim does the same for that claim, or the run's
  `--res` where finer. It is for claims checked on cells; a package
  form's cells are its own `(res ...)`.
- Small things (MEMS, optics, a fit in hundredths) ask a finer
  `(accuracy 0.0005)`.
- A finer res decides a cell whose bounds narrow with its size. It does
  not decide a claim at its boundary (its value reaching the bound), nor a
  slope over a cell where a min, max, abs or clamp switches, nor across a
  `floor` or atan2's cut, unless the bounds see the field continuous
  there: an angle read by its sine or cosine, turns (degrees / 360) less
  their floor, a wrap read by its distance from 1/2 (std's thread-iso,
  a belt's teeth), however many of its steps the cell crosses. A
  `select` whose condition reads only t or params takes one branch over
  the cell at each moment.
- Elsewhere `--res` is the sample size, used as given: `ink mesh`,
  `render`, `slice` and `components` sample at it, `ink mass` measures
  at it.

### Where analysis looks

Claims and queries cover all of space: each shape's bounds come from a
search that cannot miss material, so a part placed 20 km away is found.
A shape the search cannot prove bounded (a half-space, an unclipped
lattice, a field interval arithmetic cannot bound at infinity) is
examined in the window, the 1 m cube centred on the origin. A result
that needs all of the shape is then `unknown`, `unbounded`, with what was
found there (`in_window`):

- emptiness, subset, `within`, `range` and clearance proofs, and
  `overlaps` disproofs, need all of it; a witness does not (a point
  inside disproves emptiness, proves an overlap);
- volumes, integrals, means and shape metrics are `unknown`.

A 2D profile (a field of x and y alone) is a prism, the same at every
height: a claim of profiles alone that is the same at every height
(emptiness, `subset`, `disjoint`, `overlaps`, `touches`, `range`,
clearance, `min-thickness`, `cavities`: none) is asked in the plane, of
the profiles' extent in x and y, so `(subset letters face)` and
`(min-thickness letters > 0.8)` of 2D letters cost a search of the plane.
One shape read with z (an extrusion) makes it a search of space; an
emptiness proof (emptiness, `subset`, `disjoint`, `overlaps`) or a
clearance of extrusions costs about the plane's inside their spans, a
`min-thickness` a few times the plane's.

The claim's own field must be bounded: `(empty (max x ball))`, a
half-space cut by a ball, proves outright. A union is bounded by its
members' bounds, an intersection by its cheapest member's. To limit a
claim to a region, intersect with it.

A twist keeps height along its axis and distance from it, so a twisted
part is bounded wherever the part untwisted is: by the cylinder round the
untwisted part, between its ends. That holds at any size and with the axis
moved or turned (`(twist-z (sphere 1800) 1)`, a twist of a leaning bar, one
twist inside another). It needs the untwisted part to read a point through
the two turned coordinates and one more, and the angle to stay finite
wherever the part is solid: an angle that overflows there reads sin and
cos as 0, and the part has no bound.

On a shape not proven bounded, `ink bounds` and `ink mass` say
`unbounded`; `ink distance` proves a lower bound only where a target is
bounded; `ink interfere` checks it against every other item
(`unbounded_items`); `ink ray` searches only to the window's edge;
load-time `(bounds f)`, `grid-bake` and `redistance` are errors.
`ink mesh`, `render`, `slice` and `components` refuse the command if
any selected target lacks a proven bound. A closed surface or outline
at the edge of the window can hide missing material, and a sealed cavity
can lie entirely outside it. These commands exit with an error before
writing a file or reporting whole-part counts. To specify a finite part,
intersect its field with a bounded shape that encloses the intended design.

"Proven" holds for real numbers: bounds round outward, so rounding cannot
fake a proof or a witness (CORE.md).

## Names

- Every `def` of a spatial field (one reading x, y or z), every body and
  every `(tag name f)` names a construction. The name is a symbol, a
  string, or an expression giving a string (`(tag (concat "rim-" n) f)`).
  `(tag name f opaque)` hides the names inside it (a blend is one piece).
- std's blends are named: `fillet-union` and `fillet-intersect` name
  their rounded edge `fillet`, `chamfer-union` its bevel `chamfer`,
  `smooth-union` its blend `blend`.
- At a surface point, the kernel follows the min/max/select branches that
  decide the value and reports the names passed (`ink ray`).
- `ink check` warns about a named construction proven to form none of a
  body's surface, and about one it never saw deciding a patch of it where
  it searched (undecided: it may form only an edge, where it ties with
  what covers it, or a blend's weighted-out side, or a face the sampled
  search missed; the warning says how many cells it searched). A body
  that moves (reads t) is judged over the t-span: hidden is proven at
  every moment, and a name is seen if seen at any of up to 16 moments
  (the span halved again and again). Another body used in this one
  (`shape-of`) counts as one construction.
- `(shape-of path name)` gives a named construction inside a placed part
  (Assemblies).
- `ink check` also warns about a body with no interior: proven empty, or
  a sheet of no thickness, as from intersecting two shapes that only
  touch (`(max a b)` written for a union). `ink render` and `ink mesh`
  warn about a target that meshed to no triangles.
- Mathematically identical constructions share names.

## Geometric queries

Each but `ink distance` (which takes two names) takes `--target`:
a body, assembly, def or instance path. The default is root, else the
first top-level assembly with instances, else every body. `ink help`
gives each command's options.

- `ink bounds`: each target's proven box (`min`, `max`, `size`) and the
  size of the cells its search ended on (`cell`). The box is an outer
  envelope, as `envelope` says in the answer: it encloses a bounded target
  and stands off it (a 30 x 30 x 4 plate reads 30.03 x 30.03 x 4.15 on
  0.12 mm cells). `cell` is the search's resolution, not the padding: a
  face may stand a cell or several off the part (a sweep's, a part turned
  in its place). It is not a dimension to cut or order by: measure a face
  with `ink ray`, or see `ink mesh`'s `mesh_extents` for the exported
  dimensions.
- `ink eval --points '[[x,y,z], ...]'`: at each point, the field's value,
  inside, gradient and rates (along t, and each param that moves it at
  one of the points: `d_dparams`, a param it does not move left out
  unless `--keys` names it, `d_dparams.w`, or `--all-params` asks for
  every one), the undefined cases met (`undefined`), and attributes
  `--keys` names (`attrs.color`, `attrs.spec.mechanical`).
- `ink ray --from '[x,y,z]' --dir '[dx,dy,dz]'` (or `--rays '[[[o],[d]],
  ...]'`, many in parallel): where each ray first enters material, none
  skipped: the point, distance, normal (null where the field has no
  gradient) and the name there (`name`, the innermost; `path`, outermost
  first). A ray that only touches or runs along a surface does not hit
  it, but where only rounding decides which side of a surface it runs
  (a face turned at an angle, the ray in it) its hit is where that
  begins, with `rounding`: how far from 0 the field may be along it. One
  starting inside material answers its origin (`starts_inside`),
  so start outside the material and inside the window (Where analysis
  looks). `--points`, `--from`,
  `--dir` and `--rays` also take `@file.json`, or `-` for stdin.
- `ink distance FILE A B` (or `--a A --b B`): the minimum distance as a
  bracket, to `--accuracy` or else the model's, by the clearance search. `upper_witness` is the
  distance between a witness pair of points, each confirmed inside its
  target, with the names there (`name_a`, `name_b`); null where no pair
  is confirmed (a target with no inside). `lower_proven` is what the
  search proves: 0 where neither target is proven bounded, or they read
  inexact inputs. Overlapping targets report distance 0 with an overlap
  witness, its `depth` (at least that) and an `overlap_volume` estimate.
  `--min-clearance MM` adds `clearance`: whether the two keep that far
  apart, decided as `(clearance A B MM)` is (Claims), so a gap within about
  the accuracy of MM may stay `unknown`, never clear, and so does one to a
  sampled shape. At 0 it asks for no
  overlap deeper than the accuracy, and `note` says when one passes. To investigate a failed clearance, use the same two shapes as
  targets (give inline expressions names with `def`). Match the witness
  time with `--t T` and each named input with `--param NAME=VALUE`.
  This measures one configuration. Other moments or parameter values
  may bring the shapes closer.
- `ink slice [--axis x|y|z] [--at VALUE] [--accuracy MM] [--cut-only]`: the loops
  where the plane (default: through the middle of all targets) cuts each
  target, each with its kind (`outer`, counter-clockwise in `plane_axes`,
  or `hole`), area, perimeter and bounds. `--cut-only` omits marks and
  requires resolved, closed cutting contours. `--keys kind,points` gives their
  points, simplified to `--accuracy` (default half the cell). `--out
  FILE.dxf` writes the loops as an outline to cut (DXF R12, mm, a layer
  per target), and the targets' marks (kind `mark`, Bodies) dashed on
  their own layers. Each closed loop is drawn to the exact section: sharp
  corners where the section's faces meet, and a side that would leave
  material where there is none (a chord across a hole) moved into the
  material, so a cut narrows no opening; a side straying past
  `--accuracy` is split (not below an eighth of a cell). Each closed loop
  and the whole report `max_inward_intrusion_mm` (material left where the
  section has none) and `max_outward_deviation_mm` (material cut away),
  and `warnings` names a loop that still leaves any material or cuts past
  `--accuracy`, as one finer than the cell can (give a finer `--res`).
  `unresolved` (where there are any): samples reading exactly 0 that
  nothing near them decides (no surface crossing them, no air beside
  them by bounds, and not material all round them on a 0 of no volume,
  where pieces meet flush, drawn as material); drawn as air.
- `ink mass [--density NAME|NUMBER]`: each target's mass, volume and
  centre of mass; with `--keys` naming them, its `inertia` tensor about
  the centre of mass, `principal_moments` and `principal_axes`. `total`
  sums the targets.
  - The density is the bodies' `density` attribute (Bodies) unless
    `--density` names another attribute or gives a number.
  - A target with no density has null `mass` and `center_of_mass`, its
    volume measured; `total.without_mass` names such bodies, `total.no_mass`
    what would give them one.
  - Mass, volume and a claim's integrals are estimates within proven
    bounds (`mass_bounds`, the volume's `bounds`; none for a target not
    proven bounded, whose mass is the window's). For a published density,
    the mass bounds include the uncertainty in the known bodies' mass and
    in the shared volume. When subtraction leaves little mass, the known
    bodies are refined toward 2% of the remainder, within the integration
    budget. A quantity depending on a measurement with no
    enclosure has no proven bounds. Integration bounds boxes of the body's
    box, halved until the mass (a claim's: each part's first integral) is
    proven within 2% of its estimate (a flat face exactly, however thin
    the wall); `res` the smallest box side. Where the bounds narrow too
    slowly for that (a field that jumps, features smaller than its boxes)
    the mass is estimated on cells halved until it moves under 1%
    (`sampled`; the bounds the proof reached). The mass and volume given
    are estimates, proven to lie within their bounds (`mass_bounds`, the
    volume's `bounds`), which are the only error stated. One that did
    neither says so (`unsettled`), as does every answer reading a
    published mass's density that did not. A claim measures to 32%, 8%,
    then 2%, and stops where its bounds decide it; one they do not decide
    is `unknown`, whatever its estimate (shown as its value) says.
    `--res` halves every box whose bounds differ to sides of at most it
    instead.
- `ink components`: each target's cavities, as the `cavities` metric
  counts them (Manufacturing checks; `proven`: its bounds, null where they
  differ), and a mesh's shells (an estimate): `solids`, each shell's
  volume, area and box, `watertight`, and what the mesh missed
  (`unresolved`).

**Answers as tables.** Each list of samples (eval's points, ray's rays, a
slice's loops) is a table, `{"columns": [...], "rows": [[...], ...]}`.
Objects open into columns (`d_dparams.r`); arrays stay whole (`grad`). A
ray that misses has null `nearest` and empty `hits`. `--keys
value,grad,d_dparams.wall-t` keeps only those keys (a dot steps into an
object); some appear only when named (a slice's `points`, a mass's
`inertia`). `--compact` prints a row a line.

**Threads.** `RAYON_NUM_THREADS` caps the threads (default one per core);
results do not depend on it.

**Options.** An option a command does not read is an error naming the
commands that read it, else suggesting a spelling; so is an extra
argument. Every JSON command takes `--compact` and `--timeout`.
`-o FILE` is `--out FILE`, after a flag too; given no file, it is
refused. What `--out` writes is its extension's format
(`mesh`: .stl, .3mf or .glb; `slice`: .dxf; `render`: .png); there is no
`--format`. `ink spec`, `ink std`, `ink shop`, `ink plugins`, `ink doctor`
and `ink capabilities` take no model file.

## Meshes

`ink mesh` (STL, 3MF or GLB), `ink render` and `ink components` work from
a triangle mesh of each target. A mesh approximates the field, and its
report says how far to trust it.

- **Export checks.** `ink mesh` returns `ok: true` when it writes the file.
  Check `watertight` and `warnings` before using the mesh. Each file report
  counts `boundary_edges` (one incident triangle), `nonmanifold_edges`
  (more than two) and `non_watertight_instances` (placements with either
  defect). Totals count each placement. A warning names the first affected
  placement of a shared mesh and says how many others share the defect.
  Edge counts in the warning are per placement. The check uses the mesh
  before file rounding. A closed mesh can still miss detail.
  Add `--strict` (or `"strict": true` on `ink_mesh`) to reject an export
  if any mesh has either edge defect or omits confirmed material
  (`unresolved.material > 0`). A failed check leaves all output files
  untouched, including paired STL and 3MF destinations. Strict exports
  use the same file replacement rules as paired exports. Other warnings,
  including closed gaps and undecided cells, remain advisory.
- **Sampling.** The field is sampled on a grid of cells `--res` wide.
  A feature thinner than res can go missing, and the report
  says where: each cell bounds do not show holds nothing the mesh leaves
  out is searched finer while a budget allows, and counted: those holding
  material or a gap the mesh leaves out (`material`; `thinnest` across),
  those undecided (`undecided_at_least`, nothing ruled out down to
  samples `searched` apart; of them `seams_at_least`, where a select
  switches between two fields, as at a sweep's mitres; at least, since a
  cell no search could change but in its counts is left `untried`), those
  beside the drawn surface (`beside`) and the undecided ones not
  (`away`), with one `at`; and warns. `regions` are boxes covering them
  (past 16, merged into larger covers), each with its counts, the
  coarsest spacing searched, the thinnest found and a point in it.
  `thinner_than`, in each region and the report: what may hide there
  holds no ball that wide. `drawn_within`: where the mesh draws the
  surface, the surface lies within this of it (2 sqrt 3 res, or more
  where drawn whole). A mesh whose grid would take more samples than its
  budget pays for is made at twice the res until it does not
  (`refused`: the res asked). `--max-res R`: no coarser than R.
- **Drawn whole.** A mesh made to an accuracy (not `--accuracy 0`) is
  not sampled where bounds show the surface one flat sheet (a height
  field whose slopes vary little, one paint): such regions are meshed
  round their rims and triangulated inside, within `drawn_whole.within`
  of the surface, no more than half the accuracy.
- **A mesh for a file** (STL, 3MF): res is the target's size / 256, no
  finer than all the targets' / 2048 (mesh a small part beside a large one
  alone, or give `--res`). It is simplified to `--accuracy` (default
  res / 30; `0`: uniform), topology kept and every vertex of the uniform
  mesh within it. `components`: size / 160, made again finer where it
  leaves material out.
- **A mesh for seeing** (GLB, render): each body's res gives its surface
  as many cells as a cube 128 across has (a render's, its box: its size /
  128), coarsened so the whole model fits a triangle budget, and made
  again finer under the
  thinnest material it leaves out, most material drawn per triangle first,
  while the budget lasts (a render's no finer than half a pixel); `--res`
  replaces it. It
  is simplified to `--accuracy` (default res / 4); shading turns at the
  shape's creases only.
- **Folded faces**. For each STL or 3MF target, `folded_faces` gives
  one pair of triangles (numbered from one within that target) proven to
  overlap on the same side of a shared edge. This raises a warning even
  on a watertight mesh. STL uses equal placed binary32 positions and 3MF
  uses shared indices at the precision chosen for the file.
  Standalone `ink print-check` checks its unrounded triangles and counts
  a fold as an issue. Absence of this warning says nothing about other
  intersections, near folds, or fit.
- **The report** (each object of `ink mesh`): `res`;
  `uniform_triangles` (before simplifying; a region drawn whole as
  triangulated) and `triangles` (in the file);
  `watertight`; `unresolved`; and `deviation`:
  - `max`: the largest distance from the mesh to the surface, sampled at
    points at most res apart, and where (`at`). A sample, not a bound. It
    includes the sampling's own error, largest where edges, steps or walls
    lie closer than res.
  - `simplified_within`: what simplifying keeps to, bounding only what it
    adds; `simplification`, the farthest it moved a vertex.
  - `beyond`: samples with no sign change within 2 res (`beyond_at`). The
    mesh strays there, or two solids meet face to face.

  The STL header (`ink NAME: res R dev D (sampled)`) and the 3MF's
  metadata give the resolution and sampled deviation.
- **Both print files.** `ink mesh part.ink -o part.stl -o part.3mf`
  selects and places the targets once. The two reports in `outputs` follow
  argument order and share one `mesh_ms`. Read each file's own dimensions
  and quality. The 3MF may have different triangles along colour boundaries.
  With `ink_mesh`, pass `"out": ["part.stl", "part.3mf"]` to get both file links.
  Use writable regular files without links for both paths. If a path uses
  `..`, the preceding directory must exist. Ink stages both before replacing either,
  then replaces them in order. If the second replacement fails, the error
  names the first file already written.
- **Print dimensions** (STL and 3MF only). Each object's `mesh_extents`
  gives the `min` and `max` XYZ of its exported triangles in mm, including
  file rounding and placement at `--t`. For example, `--target lid` uses
  the body's own coordinates and `--target root/lid` uses its assembled
  position. Subtract min from max for the mesh size along each axis.
  This measures the approximation at the chosen resolution. An object
  with no triangles has `mesh_extents: null`.
- **Print advice.** Add `--print-check` to an STL or 3MF export
  (`"print-check": true` on `ink_mesh`). Each file's `print_check.targets`
  uses its exported triangles, rounded and placed, with +z up and a bed
  at each part's lowest point. The FDM settings and checks are the same
  as for `ink print-check`, including surface normals from the model.
  A slicer loads a multi-part STL as one
  object. File warnings flag checked parts that start more than one
  layer above the lowest checked part. Check their support in the slicer
  or export them separately.
  - `status` is `issues` for FDM findings, `unchecked` for incomplete
    analysis, `review` for detail warnings alone, or `clear` when neither
    check flags anything. These are advisory. Export still succeeds.
  - `detail` reports `loss_detected` for missed material or closed gaps,
    `unverified` for uncertainty, or `no_loss_detected`. See the matching
    object's `unresolved` regions. A sampled deviation above the
    simplification setting alone does not show lost detail.
- **GLB** (`--out FILE.glb`): the assembly, moving, for a person to view
  in any glTF viewer (three.js, Blender).
  - One mesh per body in its own frame; one node per instance, named by
    its path (`extras.body` its body), placed by its placement's numbers.
    In mm with Z up, under a root node `ink` that scales to metres and
    turns to glTF's Y up.
  - An instance whose placement reads t is animated over the file's
    `(t-span)` (else 0 to 1). A body whose shape reads t is meshed at
    `--t`, and the answer says so.
  - `extras.ink` holds the file, the span and each body's attributes.
- **`ink render`** draws orthographic views, `--size` pixels across
  (default 1024, clamped to 64..4096).
  - Default: iso, top, front and right in a 2x2 grid. `--view NAME` draws
    one (iso, top, front, right, back, left, bottom; front looks from -y);
    `--view '[x,y,z]'` looks from that direction.
  - Views are labelled (`TOP: FROM +Z`). Lines mark silhouettes, creases
    over 30 degrees and steps in depth.
  - It draws meshes for seeing, each body's res by its box (a GLB's by
    its surface). `legend` gives each target's res (`--verbose` expands
    each entry's `unresolved.regions` in full). The PNG is clean by
    default: where a mesh may leave material out or close a gap (thinner
    than its res, or undecided), `left_out` lists the first affected
    target per mesh, the number of `instances` when shared and what each
    may leave out (`ink mesh`'s GLB carries the same list in its scene's
    `extras.ink.left_out`), and `warnings` say it too.
    Naming no target, it names the assemblies it left out
    (`other_assemblies`).
  - `transmission` is drawn as surface transparency, without refraction.
  - `--at-time S` sets the moment to render in seconds (alias for `--t`;
    cannot be combined with `--t`).
  - `--cut AXIS[=AT]` cuts every target by the plane AXIS = AT (default
    the middle) and removes the half toward the camera (`cut` says which).
    Cut faces show in the part's colour, not hatched.
  - `--only NAME` (repeatable) draws only an instance and what is under
    it, named as `--hide` names; `--hide` then leaves out of those, and
    the views frame what is drawn.
  - `--hide NAME` (repeatable) leaves out an instance and what is under
    it. A whole path (`root/top/lid`) takes precedence over a path from
    the target drawn (`top/lid`). A single name matches every instance
    so named or of that body. Each selector is read against every target
    drawn, so their order does not matter. `hidden` lists what they left out.
  - `--show-unresolved` (alias `--diagnostics`) draws a magenta box round
    each region where the mesh may miss material and a caption counting
    them. `--clean` is the default, kept for older callers (cannot be
    combined with `--show-unresolved` or `--diagnostics`).
  - `--highlight-overhangs` draws in red the faces `ink print-check`
    reads as overhangs or bridges: leaning past `--max-overhang` (default 45 deg
    from vertical) and above the first layer of the lowest part drawn
    (`overhangs` gives both). Without `--view`, the sheet's top view
    becomes an iso from below.

## Manufacturing checks

A part's makeability is a few claims on its field, the same for any
process, each taking the process's limit as its number (published ones
below). std gives the regions they read (`ink std --section
manufacturing`, `printing`). e is the claim's accuracy: how far off its
answer may be.

| Check | Claim | Answer |
|---|---|---|
| walls, webs, fins | `(min-thickness part > t)` | estimate: rays from surface samples |
| gaps, slots, holes | `(min-thickness (air-around part m) > g)` | estimate, the same rays across the air |
| undercuts from a set of directions | `(empty (hidden part stock (clear-air part stock lo) views))` | guaranteed for undercuts deeper than lo plus twice the accuracy |
| overhangs, printed along +z | `(empty (overhangs part z0 a h))` | proven to the claim's physical distance accuracy `δ` (below) |
| bridges at most l long | `(empty (unbridged part z0 a h l w))` | continuous span `<= l` and bearings `>= w` wide, `h` deep, to accuracy `δ`. Along x or y, or not settled; `unbridged-along` takes a direction and can fail (below) |
| one connected part | `(single-solid (shape-of lid) > 0)` | proven to the accuracy, or unknown (below) |
| enclosed voids | `(cavities part < 1)` | proven to the accuracy, or unknown (below) |
| a flat outline to cut | `ink slice --out FILE.dxf` | its loops (Geometric queries) |

examples/machining-access.ink, mould-undercut.ink, print-checks.ink and
sls-hollow.ink show each holding and failing.

Can a part be made? `ink verify dfm FILE --process 3d-print` (or `cnc`,
`sheet-metal`, `molded-plastic`) is the check, on the exact surface. A wall
under one line of the nozzle fails. One under two lines warns: it prints as
a single line, and is weak. A bridge past `--max-bridge` warns: it prints,
and may sag.
`ink print-check` is an older name for the print case, and `ink mesh
--print-check` asks it of the file it writes. Both answer with that check's
verdict where `ink` has verify, and with their mesh's numbers either way. What
only a mesh shows stays an issue: a fold, or material that is detached. An `ink` without verify judges by the mesh alone, which
measures no wall and fails a long bridge.

`ink print-check` makes its own unrounded mesh for each target, as
placed, +z up. Its FDM checks give advice, not proof
(`--max-overhang` deg, `--max-bridge`, `--layer-height` and
`--bead-width` mm; default 45, 15, 0.2, 0.4). Each target gives
`bed_contact_area` (flat underside in the first layer), `overhang_area`
(what leans past the limit and is no bridge) and its largest
`overhang_clusters`, its longest `bridges`, `floating_islands` (outlines
starting in mid-air), `floating_rings` (a hole whose rim starts over
air), a `lifted_face` (a plate held off the bed by something small),
`issues` in words and `printable` (none found).

A ceiling is a bridge, and no issue, where parallel strands a bead apart
cross it in one direction, each at most `--max-bridge` long. They are
read on the planes the part is sliced at, half a layer over the bed and
every layer up: one layer closes each strand, landing at both ends on
the layer below. A slot may have rounded corners for up to a quarter of
the way across, no layer of them reaching more than 1.5 beads past the
one below, so a corner may pass at one layer height and not at another.
`span` is the longest strand, wall to wall. A ledge, a roof that slopes
or crowns through one of those planes, a
ceiling with a slit or a hole through it, too wide a ceiling and a round
hole's crown stay overhangs. 15 mm is `ink verify dfm`'s limit too; a
printer that sags sooner takes a lower one, and 0 allows none.

Within each target, `shells` counts outward and inward surfaces joined
along exact edges. Inward cavity walls do not count as extra pieces.
Several outward shells prompt a check for detached material, even when
all pieces sit on the bed. The example point is on the second largest
outward shell. A null count means the surface could not be classified.
Check for intersections and gaps hidden by meshing before relying on
a joint. Plain STL and 3MF exports give a per-object `hint` for a split.

- **Walls.** `(min-thickness f > t)`, a metric of the shape package:
  rays along the inward normal from surface samples; `value` is
  the thinnest, `at` where. Corners take their faces' thickness, so sharp
  edges are not thin. A thin spot between samples is missed: `(res r)`
  sets how fine a feature it sees, and walls no sample falls on make it
  `unknown`. A field very near zero inside material can start a ray there
  and report too small a thickness, including for a comparison labelled
  as decided without a grid check.
- **Gaps.** `(air-around f margin)` is the air out to margin past f's
  box. Its thickness is f's gaps, slots and holes narrower than margin,
  so give a margin above the gap claimed. A through hole's length is no
  gap. Between separate parts, `(clearance a b d)` is exact.
- **Line of sight.** `(hidden f stock band views)` is the points of band
  with material of f ahead of them along every view (a direction `(vec
  dx dy dz)`), looking past the stock's far side.
  - The band is `(clear-air f stock lo)`. The point and six axial probes
    at distance lo must all be air. A thin wall between probes can put
    points closer than lo in the band.
  - `(empty (hidden ...))` holds where every point can be reached from a
    setup, or pulled along the mould's pull (views +z and -z; a side
    action is one more view). A failure's witness is a hidden point.
  - Only signs are read, so the answer does not depend on how the field
    is written.
  - A line of sight has no width: cutter fit is not checked.
- **Overhangs**, built up along +z from the bed at `z0`. The bed height
  `z0` must be spatially constant (it may depend on params or `t`, not on
  `x`, `y`, or `z`). Together the part `S = {p : f(p) < 0}` and the bed
  `{p : p_z <= z0}` form the support medium `M = S ∪ {p : p_z <= z0}`.
  Both printability checks use the claim's `(accuracy δ)` as an explicit
  physical distance tolerance `δ > 0` (default `min(2·finest, 0.05 mm)`
  or the parts' finest declared tolerance; requires `0 < δ < h`): a point
  `q` is supported within `δ` when its Euclidean distance to `M` (to its
  closure, so boundary distance `dist(q, M) <= δ` counts) is at most `δ`
  (some proven solid point lies within `δ` of `q`, or `q_z <= z0 + δ`).
  - For each material point `p` inside `S`, `(overhangs f z0 a h)` checks
    whether some direction `d = (ux, uy, -1)` in the continuous cone at
    most `a` degrees from vertical (`sqrt(ux² + uy²) <= tan(a)`, including
    straight down `ux = uy = 0`) keeps the whole segment
    `{p + s*d : s in [0, h]}` within `δ` of `M`, stopping on the bed if
    it reaches `z0` first. Use `h > 0` and `0 < a < 90`.
  - `(empty (overhangs part 0 45 1))` proves every material point has a
    valid support segment within `δ`. The same applies when clipping with
    `max` or comparing the mask with another shape using `disjoint` or
    `subset` (where `subset` treats zero values of the target as outside,
    matching ordinary `subset`). Only signs of `f` are read (never raw
    field values as distances), so the answer does not depend on how the
    field is scaled or encoded.
  - **Tolerance stackup.** A pass reports `"held": "outright"` when every
    settled cell held with zero tolerance slack and `"held": "to the
    accuracy"` when `δ` was used. The rules below are special-case
    illustrations of the general Euclidean `δ`-neighborhood definition
    `dist(q, M) <= δ`:
    - *Gaps and flush seams:* a parallel gap of width `g <= 2δ` can be
      covered by `δ` from each side, so floating-point rounding gaps (such
      as a box 0.8 mm tall centred at 5.4 mm meeting a 5 mm wall, or a
      rotated face) hold even at nanometre tolerance. A gap `g > 2δ`
      exceeds the tolerance and never holds (failing with a certified
      witness once resolved, or staying `unknown` near the threshold or on
      thin layers).
    - *Bed clearance:* points with `z <= z0 + δ` are within `δ` of the
      bed directly; a uniform air gap `g` between the bed and a part
      follows the same `2δ` gap threshold (`g > 2δ` never holds).
    - *Overhang angle:* for a planar face with a full vertical descent `h`
      above `z0 + δ` (i.e. `z >= z0 + h + δ`) and nominal angle `a`,
      distance tolerance `δ` widens the effective overhang angle by at most
      `arcsin(δ cos(a) / h)` (about 2.0° at `δ = 0.05 mm`, `h = 1 mm`,
      `a = 45°`; 0.4° at `δ = 0.01 mm`; 0.04° at `δ = 0.001 mm`). Below
      `z0 + h + δ`, segments clip at `z0 + δ` over a shorter vertical drop,
      so the effective angle slack is larger there.
    - *Scaling to micron/nanometre designs:* every distance parameter
      (`z0`, `h`, `l`, `w`, and `accuracy`) is explicit with no hidden
      millimetre constants, so sub-millimetre and metre-scale parts scale
      directly by setting units and accuracy, e.g. `(accuracy 0.2um)` or
      `(accuracy 1e-6mm)`.
  - A failure certifies a concrete witness point `p` inside `S` (and the
    clipping region, if any) above `z0 + δ` where every direction in the
    entire continuous overhang cone `sqrt(ux² + uy²) <= tan(a)` meets a
    certified air point strictly farther than `δ` from `M`. Thin or
    tightly bounded regions that neither prove nor certify a witness stay
    `unknown` and report the undecided cell.
- **Bridges.** `(unbridged f z0 a h l w)` checks that every material
  point is supported within `δ` either by an overhang segment (above) or
  by a continuous horizontal bridge along `x` or `y`: a roof row
  `{p + u*e : u in [u-, u+]}` (`u- <= 0 <= u+`) of clear span
  `u+ - u- <= l` bounded at both ends by bearing patches
  `{p + u*e - s*ẑ : u in [u- - w, u-] ∪ [u+, u+ + w], s in [0, h]}`
  (clipped at `z0`) that stay within `δ` of `M`. A ceiling whose rows
  along `x` and `y` both fail to bridge stays `unknown` (never failed),
  because a bridge may run along another direction.
  `(unbridged-along f z0 a h l w dx dy)` checks bridges along `(dx, dy)`
  alone (including rotated directions given as plain numbers or
  `(sin-cos-deg A)`) and never holds where neither overhang support nor a
  bridge along `(dx, dy)` exists (certifying a witness when resolved, or
  staying `unknown` near thresholds or on thin layers / turned tunnels).
  - **Bridge tolerance stackup:** under the same Euclidean `δ` definition,
    for isolated sharp-edged vertical bearings the tolerance allows up to
    `δ` per bearing end (so clear spans up to `l + 2δ` can hold while spans
    `> l + 2δ` never hold; similarly, isolated bearing widths down to
    `w - 2δ` can hold while narrower isolated bearings never hold) and
    absorbs floating-point rotation drift along turned side faces. Bearing
    columns descend the caller's `h` (clipped at `z0`), with no hardcoded
    depth.
  - A hole's diameter alone does not determine its bridge span. A
    teardrop has support along both flanks. In a round hole, a horizontal
    row just below the crown enters the opening before its far bearing,
    so even a 3 mm round hole fails a 10 mm `unbridged-along` check.
  - Support is local: a solid bearing column `h` deep under a row counts
    as support (including on a hanging rib, whose own underside is
    checked in turn). A pass does not trace a continuous load path all
    the way to the build plate. Use the bridge region as the argument to
    `empty`.
- **One solid.** `(require one-piece (single-solid (shape-of lid) > 0))`
  checks a bounded 3D shape. The metric is 1 for exactly one connected
  component of material at the requested accuracy, 0 for none (including
  an empty part) or several. A hollow part can be one solid. A path must
  run through the interior. Faces flush over an area can join pieces.
  Edge or point contact cannot. A region of constant zero is air.
  - As for cavities below, a component that contains a closed ball of
    radius δ cannot be ignored. A cube of half-side δ inside it suffices
    to establish depth. A thinner detached piece can be set aside, so
    lower `(accuracy x)` to check smaller pieces. A bridge can connect
    even when thinner than 2δ. This check imposes no minimum wall.
  - Interval bounds on the field decide the claim independently of mesh
    shells. Proving at least two separate components suffices to fail.
    Unresolved gaps, seams or depth, or reaching the cell or time limit
    before the bounds decide, give `unknown`. A finer `(res r)` can
    resolve a gap. The field needs a certified finite slope bound over
    the search box so that a jump across a sheet cannot fake a gap.
    Without that bound, for planar or unbounded shapes, or for ranged
    parameters read by this metric, the result is `unknown`.
- **Enclosed voids.** `(cavities f < n)` counts f's enclosed voids, air
  no path leads out of (trapped powder or resin), with air deeper than
  the accuracy δ (a length, as for shapes: Claims). A shape metric of the
  shape package, counted by interval bounds on cells halved where they
  do not decide, down to its box / 20000, or `(res r)`, within a budget of
  1 M cells and the call's time: a void sealed by a wall at least a cell
  thick is found, however steep its field. A proven count is exact.
  - A void holding a closed ball of radius δ entirely in air is never
    ruled out; it counts once a cube of half-side δ in it is shown to be
    air (a void between radius δ and `√3·δ`, or behind a wall thinner than
    the finest cells, can stay `unknown`, never falsely 0). Air thinner
    than 2δ (a slit, faces placed 100 nm apart or meeting flush inside the
    material, a film) is set aside as `empty` sets aside a shape so thin:
    the claim holds `to the accuracy`, `set_aside` saying where. A wall
    seals however thin it is. A smaller `(accuracy x)` counts thinner
    voids, at a box (or a cropped region) of that scale.
  - Where the bounds leave it undecided, the count is bounds: the claim
    is `unknown` where they straddle its bound (`undecided-cells`: where,
    the undecided cells' sizes, and what stopped it). At the finest cells:
    a wall or gap thinner than them. A flush mouth (0 across it, air
    either side) is air, but faces a turn writes as two formulas, rounded
    apart (a part converted from other CAD, each face in its own frame),
    stay undecided at any res: write the face once, or overlap the pieces.
    At the budget (or forecast past it) or the time limit, a finer res
    does not help: count a smaller region.
  - An escape hole's width is a gap.
- **Draft** is a `range` on a slope (Claims: The other claims).

Published minimums, in mm (read 2026-10-31):

| Process | Walls | Holes | Parts that move | Overhangs, bridges | Escape holes | Smallest feature |
|---|---|---|---|---|---|---|
| FDM | 0.8 | 2 | 0.5 | 45 degrees; 10 | | 2 |
| SLA | 0.5 supported, 1 unsupported | 0.5 | 0.5 | supports always | 4 | 0.2 |
| SLS, MJF | 0.7 | 1.5 | 0.3 (0.1 for a connection) | none needed | 5 | 0.8 |
| Material jetting | 1 | 0.5 | 0.2 | supports always | | 0.5 |
| Binder jetting | 2 supported, 3 unsupported | 1.5 | | | 5 | 2 |
| DMLS | 0.4 supported, 0.5 unsupported | 1.5 | | supports always; 2 | 5 | 0.6 |
| CNC milling | 0.8 metal, 1.5 plastic (0.5, 1.0 feasible) | 2.5 for standard tools (drilled: over 1) | | | | |
| Laser cutting | | half the sheet's thickness, at least 0.38 | | | | |

Sources:

- Protolabs, Design Rules for 3D Printing
  (https://www.protolabs.com/media/viknghfd/pl_3dp_design_rules_en.pdf).
- Protolabs Network (Hubs), How to design parts for CNC machining
  (https://www.hubs.com/knowledge-base/how-design-parts-cnc-machining/):
  also pockets at most 4 times as deep as wide, inside corners rounded to
  a third of the depth.
- SendCutSend, minimum geometry
  (https://sendcutsend.com/faq/what-are-best-practices-for-minimum-geometry/).

## Motion

Time `t` is an input like x, y and z, in seconds. Placements and fields
may read it: `(instance arm arm (at) (turn z (* 360deg/s t)))` turns once a
second. A joint's rate is in deg/s (turn) or mm/s (slide); `3000rpm` is
18000 deg/s, and a speed in rpm is a multiply, `(* r 1rpm)`. `--t T`
evaluates any command at one moment.

`(t-span 0 1s)` in a file makes `ink require` and `ink interfere` check
every claim and pair that reads t at every moment of the span;
`--t-span 0:1` or `--t T` replaces every file's span. A claim takes its
own import's span. In `ink check`, `import_t_spans` lists them by file;
a single copy with a span gives a pair of numbers, e.g. `[0, 1]`. Two or
more copies with spans give an object keyed by namespace, e.g.
`{"short":[0,1],"long":[0,10]}` (the empty key names a plain import). An
`interfere` pair, the hull of the model's spans, whatever the target. A
claim reading t under no span is asked at one moment (its `one_moment`,
named in the answer's `note`; `ink check` warns, with `--load` of claims
only). One that does not read t, or whose fields do not change over the
span, is checked once: at `--t` where in the span, else at its start
(`ink check`: `t_span`).

A claim that reads t is asked with t ranged over the span, as a
tolerance band is (Tolerances; `param_spans`: `t`): a hold the search
decides covers every moment, a failure gives a moment that violates it.
What it leaves undecided in the call's time, or cannot range, is
estimated (`"accuracy": null`) at sampled moments (`steps`, `step`,
`basis`: 17 moments evenly spaced, the span's ends included, as a band's
17 values; or a package's own steps; sampling stops at a failure or the
time limit), and the `hint`
says why (`motion.not_ranged`, `motion.t_ranged`). A failure at a sampled
moment is guaranteed only when its `accuracy` is a number; a moment where
what the claim reads has no value (a solve that does not solve) makes it
`unknown`.

A hold at every sampled moment is never a yes by itself: each step
between two of the moments is then asked with t ranged over it, halved
where undecided, within a fixed budget, the same on every machine. When
every interval holds, `motion.how` is `t ranged` and `motion.intervals`
counts the intervals covering the span, excluding parents that were split.
The least accurate interval sets the accuracy. If any interval is an
estimate, the whole result stays an estimate. A witness in a step gives
a failure, as any t ranged gives. A step left: the claim is
`unknown` (not settled), `motion.loose` the steps and the `hint` where
and why, and `ink require` exits 3. `ink interfere` asks its moving pairs
the same once every pair has an answer. A claim read at a package's own
steps is the package's to cover between them (it marks the steps it does
not follow, and they are not settled); what such a claim reads of t
besides is shown over each step by interval bounds, or that step is not
settled.

A claim about shapes read at a package's own steps (a part a simulation
moves) is asked with t ranged over each step, the part moving about that
moment as the package says it does: a witness there is a failure, and a
step not shown is not settled.

For an overlap over time or a tolerance band, Ink can split the range
and find a witness cube for each piece. Interval bounds must put the
whole cube inside both shapes for every value in that piece, including
its ends. A collision at one moment alone says nothing of the rest.

For sliding contact (`touches`), Ink checks the overlap over the whole
span and looks for two points closer than the accuracy in a moving
frame. Interval bounds must keep a box around each point inside its
part for the whole span or piece, including both ends. For example,
a point on a washer can follow the solid strip beside a slot.

Metrics, integrals and means stay unsettled when the shape deforms or
its parts move apart. For rigid bodies the exceptions are listed below.
A value that a package sets from t also stays unsettled if the package
chooses no steps.

A body that only moves rigidly is asked in its own frame: its field is a
shape that reads no t, put where it is by placements and warps (`move`,
`rotate-z`, an instance's `turn`) each a rotation exactly with a finite
translation at every moment of the span (a turn through a fixed angle of
floats is no rotation exactly, nor a mirror or a stretch). Its `motion`
says `how`: `rigid`.
- Thickness (`min-thickness`), connectivity (`single-solid`) and the
  count of voids (`cavities`) stay the same however the body moves.
  Each answer at one moment covers the entire span.
- An integral or a mean whose weight reads no t (and, of a body that
  moves, no x, y or z) and whose integrand is affine in x, y and z (`1`,
  a density, `x`, a direction's dot with the point; its coefficients may
  read t; read as real numbers, each finite over the span and each
  divisor apart from 0) is its own frame's integrals measured once, carried by its
  placement: the mean of x over `(move (box 10 10 10) (* 10 (/ t 1s)) 0 0)`
  is 10 t, bounded over pieces of the span: proven, or failing at the
  middle of a piece every moment of which fails (its `t`). Undecided, it is asked as
  above. `(mean b (* x x) ...)` is not carried: not settled over a motion.

- **Name the moving part first.** Two shapes (`disjoint`, `clearance`,
  `subset`, `overlaps`, `touches`) are searched in the frame the first
  rests in, so gears or a carriage on its rail are one search and a pin
  turning in its hole does not move: a pin's `subset` of its hole, a
  link's `disjoint` of the sprocket. Where in the second's frame, or the
  world's, nothing of the claim moves, there instead (a shaft turned
  about its own axis, any axis, however placed, in a still bore: asked
  once). Two shapes riding one moving
  instance rest together in its frame and are asked there: neither moves,
  and what moves the instance is not read. Witnesses are given in the
  world. A part turning about a pivot the motion holds still (a coupler
  on its rocker's pin) is searched about it, its bounded drift charged
  to the claim (a clearance d asked at d plus it); what rides with the
  frame cancels (the run a jaw clamps does not move in the jaw's frame).
  A turn rounded off in floats (a CAD converter's) may leave a pair
  measured.
- **Speeds** (`speed-limits`, `diff` along t) require a bounded drive
  rate. A claim reading a speed is `unknown` where the drive may jump,
  including at a single requested moment or either end of a span. A
  further derivative or arithmetic cancellation still reads that speed.
  A speed cannot be materialized at load time (in `if`, `bounds` or
  `grid-bake`), because baking it to numbers would drop the drive's
  domain before a claim can check it.
  A warp checks it at the original drive's local coordinates and clock.
  Any speed used as a warp coordinate must itself be defined. A probe
  checks the speed wherever the probe can be. A simulated coordinate and
  its speed are continuous over completed integration steps. Their claims
  are estimates and still check the commands used to reach that state. A turn's speed limit
  reads the turn, so its angle wrapped by `mod` at a whole turn (`(mod (* 360deg/s t) 360)`), or switched by a
  `select` between branches a whole turn apart, is decided. A repeat
  its drive moves (a rack slid along its `repeat-x`, a `repeat-polar`
  turned) does not jump where copies symmetric about their cell's or
  wedge's middle meet, so its speed is decided; a copy off that middle
  jumps there, and its speed is `unknown`. Write
  a trapezoidal position profile with `(trapezoid-position time acceleration top-speed distance)`
  from std. Its phases meet exactly in real arithmetic.
- **Repeating motions** are searched over one period (a gear by its
  teeth, a wheel with a flat as what repeats and what is added, planets
  in their carrier's frame, a belt every pitch; a rounding between
  periods charged to the accuracy): a claim reading t
  only through a drive (t, or one value all its reads of t pass through:
  a spin-up's angle) and, through it, only through the sine and cosine
  of turns at constant rates of it, over a span where the drive travels
  past their common period, taken from their exact values (`(* 3600deg/s t)`
  and `(/ (* 2 drive) 3)` share a turn; floats such as 0.3 and 0.7 share
  only a period of about 1e16 s). A shape turned about its own z that is
  the same turned by 1/n of a turn (a gear's teeth) repeats whenever the
  drive turns it so: a gear pair at mesh-turn by one pinion tooth, its
  rounding (about 1e-13 mm) charged to the accuracy. Through a drive
  other than t only a hold is an answer; else t is ranged. `ink
  interfere` asks a pair whose own field moves (a belt) so, once every
  pair has an answer.

The answer's `motion` block gives `how` (`t ranged`, `rigid` or `measured`), the `undecided` t ranges, and for `measured` the moments
checked (`steps`, and `step` or a package's `basis`). A failure gives its
moment, `t`.

```lisp
(import "std")
(t-span 0 1s)
(body crank (shape (move (box 40 6 4) 20 0 0)))
(body post (shape (move (cylinder-z 3 20) 35 35 0)))
(assembly root
  (instance post post)
  (instance c crank (at) (turn z (* 90deg/s t)) (limits -10 100) (speed-limits 0 100deg/s)))
(require clear (clearance (shape-of root/c) (shape-of root/post) 1))
```

`clear` and the joint's `limits:root/c` and `speed-limits:root/c` are
checked over the whole turn.

## Data for other packages

Packages add top-level forms, values, metrics, commands and clauses. The
`shape` package owns the metrics of Manufacturing checks. Others (simulation, dynamics) come in distributions
built with them: `ink spec` lists theirs after this reference, `ink help`
their commands. They read a body's attrs (`(attr spin-inertia J)`) and
clauses of their own: in an assembly, on an instance with a motion after
its limits (an actuator's `(effort-limits LO HI)`), or in a relation (a
belt's `(couple ...)`).

A form, clause or command no package of the running `ink` defines is an
error naming it.

`(study-field FORM RESULT [(mode k)])` is a package form's result as a
field (a study's stress, a layout's density; of its mode k where it gives
modes), the results its package names: sampled, so what reads it is
measured.

In a relation or an instance, `(optional CLAUSE)` is dropped
where no package owns CLAUSE; std's gear meshes give their coupling so,
and their claims stand without it, and the catalog's actuators their
`effort-limits` and `stiffness`, so the kernel alone places their joints. Only a
package's clause may be optional: a kernel clause in it, a `for`'s
included, is an error. Where a loaded package reads that kind of clause
(dynamics: joints' and relations'), an optional clause none reads warns,
naming it (a misspelling would drop its check). A dropped optional joint
clause ending in `-limits` appears in `not_checked` for each placement
under the run file's root, including in a kernel-only build.

## Tolerances

A tolerance, how far a real part may differ from its drawing, is declared
on the param as deviations from its value, as a drawing writes it:

```lisp
(param bore-d 8 (tol 0 0.022))            ; 8 H8: 8.000..8.022
(param shaft-d 7.98 (tol -0.008 0.007))   ; 8 f7: 7.972..7.987
```

The sizes it allows are the param's band. Give a value inside it, which
commands that work at one value measure at: a value outside its band
(`(param shaft-d 8 (tol -0.028 -0.013))`) is warned of by `ink check` and
flagged `outside_band` by the others.

- `ink require` and `ink interfere` prove every claim for every value of
  each ranged param (one with a band) it reads; other commands work at
  the values. `--param bore-d=8.1` moves the band with the value;
  `--param k=lo:hi` gives an absolute range; `--param k=v:v` pins k;
  `--nominal` drops the declared bands. `ink check` lists each param's
  `tol` and `band`, and of one an import sets, its `written` default and
  `set_at`.
- `(ranged lo hi [at])` is a range of the question, not the part (how far
  a tool is withdrawn, every angle from 0 to 90). It is ranged as a band
  is, but `--nominal` keeps it, and `require` and `interfere` refuse
  `--param` on it, so a claim over it is never decided at one value.
  `eval`, `render`, `mesh` and `distance` take it at `at` (default lo),
  or at `--param NAME=V` within the range. It is named by its def, else
  by its form and a number (`--param "a 0=0.25"`).
- Each claim lists `param_spans`, the ranged params it reads and their
  bands. A failure names `params`, each one's value at the witness.
- By claim kind:
  - shape claims, ranges and values hold for every value
    (`(value (square p) >= 0.25)` over p in [-1, 1] fails at p = 0);
  - `overlaps` can use a different witness on each piece of the range.
    Its accuracy cube must fit inside both shapes throughout that piece.
    The reported witness is one example at the listed parameter values.
    The claim fails only if the shapes are apart at every value. A mix
    of overlap and separation gives `unknown`.
  - `touches` fails where apart at every value or too deep at one.
    A moving frame can prove contact across the band (Motion).
    A pair at just one value leaves it `unknown`. For a fit, check the sizes with
    `(value (- pin-d hole-d) > 0)`.
  - volumes, integrals and means are estimated at evenly spaced values;
  - shape and package metrics whose form reads one are `unknown`: check
    them at one size (`--param name=v:v`, or `--nominal`).
- Refused, with an error naming why, never a proof at one value labelled
  as covering the band:
  - a ranged param used at load time, while the file is read (an `if`, a
    count, a sampled field, a package form's settings), or beyond the band
    a `(bounds f)` was found over;
  - a direction not proven nonzero over the bands and the motion;
  - a bound that reads one, except in value and mean claims.
- Ranges are boxes: a round positional zone written as dx, dy in [-r, r]
  is a square. Write round zones in polar params.
- Statistical tolerancing (root-sum-square, Monte Carlo) is not covered.

## Standard library

std is written in ink (std/std.ink, std/materials.ink).

- `ink std` lists its sections and definitions' signatures, then the
  forms built into the language.
- `ink std --section NAME` prints, with comments, the section whose
  banner (heading comment) is NAME, or the definitions it names; a
  built-in form's name (`polygon`) gives this reference's entries for it
  and the sections writing it, the one writing it most whole; else what
  holds the name (`gear`: every gear builder). `--all` prints all of std.
- `ink spec --section NAME` finds this reference's sections the same way,
  by title or path (`Claims/Results`), else looks
  in std and the text of both.
- A call of an unknown function suggests std's name for the CAD word
  (`hole`: subtract a `cylinder-z`; `union`: `min`;
  `extrude`: `extrude-z`) and near spellings.

Sections: scalar helpers (`clamp`, `mix`, `blend`, `atan`,
`acos`, `asin`); combination (`subtract`, smooth blends, fillets,
chamfers, shells); appearance (`paint`, `color-map`); warps (`move`,
`rotate-z`, `scale`, `twist-z`, `extrude-z`, mirrors,
repeats and patterns, thread frames); assembly & CAD helpers (`+x`/`-x`/`+y`/`-y`/`+z`/`-z`,
`face-at`, `offset-frame`, `offset-frames`, `frames-at`, `flip-z`/`-x`/`-y`,
`mate-face`, `right-handed`, `angle-frame`, `angle-bar`, `angle-at`,
`gusset-x`/`-y`/`-z`); FRC box tubing (`frc-tube`, `box-tube-2x1`, `box-tube-1x1`,
`tube-face-frame`, `tube-hole-frame`, `tube-hole-frames`); bolted joints
(`hole-frame`, `drill-holes`, `nut-frame`, `nylock-zone`, `fastener-stack`,
`stack-drill`, `stack-cutter`, `stack-nut-frames`, `stack-at`, `stack-offset`,
`fastener-min-length`, `fastener-pick-length`, `schematic-bolt`,
`schematic-nut`); schematic mechanisms (`schematic-gear`, `gear-pair-distance`,
`gear-pair-turn`, `schematic-pulley`, `schematic-belt-path`, `schematic-belt-run`,
`rope-span`, `rope-path`, `cascade-rope-visual`); primitives (2D and 3D, exact
distances including `box-bounds`, `rod-x`/`-y`/`-z`); lattices; manufacturing;
printing; sheet metal; paths; belts and chains; power transmission (gears,
threads, pulleys).

Common std conventions to watch:

- `extrude-x` and `extrude-y` use cyclic right-handed axis permutations:
  `extrude-x` maps 2D `(x, y)` to world `(y, z)`; `extrude-y` maps 2D
  `(x, y)` to world `(z, x)` (2D width becomes world height `z`, 2D height
  becomes world width `x`; for an XZ wall cutout with width along `x` and
  height along `z`, swap `(rect-2d height width)` or use
  `(rotate-x (extrude-z g ...) 90)`, noting that `rotate-x 90` maps `+z`
  extrusion to `-y`).
- `extrude-z-chamfer` and `extrude-z-round` shape only the `z1` (top) edge;
  the `z0` edge stays sharp. Use `extrude-z-chamfer-ends` to bevel `z0` or
  both ends.
- `smooth-union` bulges up to `k/4` mm past flush/coplanar flat faces within
  `k` of the seam; use `corner-fillet` / `fillet-union` or clip with a
  half-space where flat mating faces must stay crisp.
- `loft-z` blends 2D field values linearly in place without translating
  centres, so profiles with offset centres can pinch at mid-height.

### Lettering

Solid letters from outline fonts, for names, signs and labels to print,
cut, emboss or engrave: `ink std --section lettering`.

- `(font NAME [(AXIS v) ...])` (built in): `"sans"` (Lexend), `"rounded"`
  (Fredoka), `"serif"` (Bitter), `"script"` (Pacifico, joined), vendored
  under open licences (std/fonts), or a .ttf or .otf file, at a point of
  its variation axes: `(font "sans" (wght 700))` is bold. A variable
  font's overlapping and self-crossing contours are joined into what it
  fills.
- `(lettering text F h)`: a layout, cap height h, centred;
  `(lettering-styled text F h tracking leading align)` sets the spacing,
  lines and alignment. The text is shaped as HarfBuzz sets it
  in that font: ligatures, a script font's joining forms, accents composed
  or placed on their letters, kerning. `(lettering-2d L)` is its letters,
  a 2D profile as `polygon` is (each glyph's lines and arcs within 4e-4 em
  of the font's curves); `(lettering-box L)` their box. For a layout std
  does not make, the glyph forms below are built in.
- Styles compose as fields: raised or engraved (`extrude-z`, `subtract`),
  `extrude-z-chamfer` and `extrude-z-round` tops (z1's edge only), or
  `(extrude-z-chamfer-ends g z0 z1 c0 c1)` bevels each end by its own
  width. A width of 0 or less disables that end's bevel. Widths may be
  ranged or move with t. Both bevels trim the extrusion
  independently. If they overlap, the wider bevel can reach the opposite
  end. With fixed end heights and widths and an exact distance profile g,
  the field is exact inside and may underestimate distance outside.
  Spatially varying widths have no distance guarantee. Outlined (`shell`:
  ink check warns that its corners mitre),
  grown into a backing plate (`(- g d)`), along a path (`lettering-along-2d`:
  the layout's x = 0 at a station, its y = 0 on the path), round a circle
  (`(lettering-around-2d L r a out)`: centred at a degrees, tops outward
  reading clockwise, or inward), round a cylinder (`wrap-cylinder-z`, any
  flat design).
- Claims of the 2D letters are asked in the plane (Where analysis
  looks): that they fit (`(subset g face)`), their strokes
  (`(min-thickness g > 0.8)`, an estimate), their gaps (`clearance`). For
  every text a text param allows, `(lettering-max chars n F h tracking)`
  bounds the box of any line of up to n of its characters, soundly, over
  every glyph the font has (whatever it substitutes), their advances,
  outlines and all the font's kerning: loose, never short. An error, saying
  why, where it is not counted simply (a combining mark, a script with its
  own shaping rules, mark, cursive or contextual positioning, a table or
  format it does not read): ask such texts as cases. A specimen of them all,
  `(lettering-styled chars F h h 1 0.5)`, is every letter at once.
  examples/name-ornament.ink.
- A line is ordered as the Unicode bidirectional algorithm (UAX #9)
  orders it, bracket pairs as one: the letters of a right-to-left script
  (Hebrew, Arabic) right to left, a number or a Latin word among them left
  to right, each run shaped in its own script (Arabic after Hebrew joined)
  and a bracket in a right-to-left run mirrored. Marks of direction (LRM,
  RLM, ALM) and explicit embeddings, overrides and isolates
  (U+202A..U+202E, U+2066..U+2069) are followed and draw nothing, not even
  tracking. Each Unicode paragraph break (Bidi_Class B, including `"\n"`
  and U+2029) starts a new line with its own direction. CRLF counts as one
  break. Empty lines are preserved. `(glyph-metrics F a b)` of two characters of
  opposite directions kerns by 0. No vertical text.

The glyph forms, in ems:

```
(glyph-run F text)        the shaped text: each line (vec glyphs advance clusters), each glyph
                          (vec outline data): a 2D profile at its pen, and its "x", "y" from
                          the line's start, "cluster", "advance" and "box"
(glyph-2d F code)         character code's outline, its pen at the origin on the baseline
(glyph-metrics F code [next])  its advance, kerning before next, box and a point in each hole
(glyph-reach F chars)     bounds on any line of the characters chars
```

### Curves

- `polyline-distance` (3D and `-2d`): exact.
- `(polygon pts)` (built in): a closed profile of lines and arcs, any
  simple one, either winding. Each point is:
  - `(vec u v)`, a corner;
  - `(vec u v b)`: the edge to the next point is an arc of bulge
    b = tan(sweep / 4), positive counter-clockwise (DXF's convention);
  - `(vec u v b r)`: the corner rounded to radius r.

  Its numbers are read at load time (a param in them is baked, not
  ranged). Its value is 1-Lipschitz, never over the distance. A flat,
  simple polygon with up to 96 corners and all edges along the axes
  takes no allowance when its field matches the original loop in every
  cell between and beyond the edge lines. Otherwise it keeps the polygon
  allowance. Some concave outlines are rebuilt as unions of rectangles.
  Their exterior field then gives Euclidean distance. This can change
  raw values away from the boundary and thus the shape of `(- f d)`.
  For geometric growth use `offset-shape` (Fields).

  The profile must be simple. Before checking crossings, the general
  solver merges corners within 1e-9 of the bounding-box diagonal.
  It drops a corner or an arc's bulge within that tolerance of the line
  that would replace it (drops in a row add up). A crossing hidden by
  this simplification can pass validation, but the original loop must
  also pass an exact intersection check to drop the allowance. At a
  shared corner the solver permits a sliver within 100 times that
  tolerance to accommodate rounded data at tangent joints.
  The shape so read carries that allowance as a band: a claim on it, or
  a value read at a point, holds or fails proven where it does so over
  all of the band, and is not settled where the band could change it,
  saying it reads a shape built within an allowance. An integral, a
  mean, a metric, or what reads the shape through a solve (a motion's
  efforts) is an estimate and does not carry it.
- `(polygon pts drafts z0 z1)`: a moulded or drafted wall. pts is the
  profile at z = 0; each edge's wall leans outward by its draft (degrees;
  one for all, or one per edge) as z rises; rounds keep their radius;
  straight beyond z0 and z1.
  - Straight walls are exact: each wall the plane through its drawn
    edge, each corner where two meet, a round between two moving with its
    corner. Arcs too: each arc's wall a cone (its circle growing or
    shrinking with z), each corner beside one where its walls meet, its
    segment read as undrafted (at its chord, or its cone within a kite
    moving with it). What it cannot build so (a round beside an arc, a
    flat arc, a kite it cannot place, and as undrafted an arc of half a
    turn or more or two corners) is read by its allowance, as above.
    Drafts all 0 are the profile undrafted.
  - Load time proves the construction holds from z0 to z1, else refuses
    the profile, naming the corner: a round no longer fits or an edge
    would vanish (where CAD would trim the walls), or "ink cannot
    certify" (coordinates far larger than the profile, walls meeting
    nearly tangentially).
- `(polygon-distance pts)`: corners only (a bulge or rounding is
  refused), no `lipschitz` promise, exact outside, so an outward offset
  rounds convex corners.
- `bezier3-points`, `spline-points` (Catmull-Rom), `helix-points`,
  `regular-polygon-points`.

### Turned profiles: `revolve-z`

`(revolve-z g)` (built in) turns a 2D profile g(x, y) about the z axis:
g read with x the radius, sqrt(x² + y²), and y the height, z. Draw the
profile from x = 0; the axis is inside where the profile touches it.

- An edge on the axis is no surface. Read at the radius (never below 0)
  it is a term at most 0, and 0 only on the axis: -k x + c with k > 0 and
  c <= 0 (its coefficients proven, not rounded), or k x + c, c >= 0,
  negated. Such terms are left out of the profile's maxes (and their
  negations out of its mins), read through names, `lipschitz`, `neg`,
  `min`, `max`, `emax`, multiplying or dividing by a positive constant, and
  `select`. So `polygon`, a moved or scaled one, `polygon-distance` and
  `subtract`s of them read inside along the axis. Every sign off the axis
  is the profile's; only values inside, near an edge left out, change
  (they read the remaining walls). Values are the profile's kind
  (`polygon`: never over the distance), not distances to the turned
  surface.
- A profile reaching the axis some other way is not inside along the
  axis: an edge on x = 0 written with `abs` (a `rect-2d` moved to touch
  it) reads 0 there, so a probe is not inside and a ray along it meets a
  surface; one offset inward, `(+ g r)`, reads r, a hole of radius r.
  Write it as a `polygon` from x = 0, or carry the profile past the axis,
  to x = -1.

### Sheet metal

A sheet-metal part is designed flat and folded from it, so its folded
body and flat pattern agree.

- `(sheet outline holes th k bends)`: the flat (outline, holes,
  thickness, K-factor, bends).
- `(sheet-bend a b angle r)`: the material left of a -> b folds by angle
  toward +z at inside radius r. At an angle to an edge, a and b lie past
  it, so the bend spans the material. Its flange is all the flat beyond
  its zone.
- `(sheet-tab a b angle r)`: a bend whose flange is only the flat abreast
  of a -> b, so one of two tabs on an edge folds and the other stays. Put
  a and b at the tab's sides; slots at least th wide cut it free.
- `(sheet-lance a b angle r l)`: a tab folded out of a plate's interior,
  its flange ending l past its line, where the holes (a U-shaped slot)
  cut it free.
- `(sheet-hem a b angle r)`: a fold of 180 to under 360 degrees: an open
  hem (r > 0), a closed hem (r 0, its return pressed on the sheet), a
  teardrop or curl past 180.
- `(sheet-k B k)`: bend B with its own K-factor (so its own allowance).
- `(sheet-folded S)`: the folded part. `(sheet-flat S)`: the flat pattern
  (`ink slice --out FILE.dxf` is its cut file). `(sheet-bend-lines S)`:
  each bend's centre line, a to b within the outline, a body's marks:
  `(mark bend (sheet-bend-lines S))` puts them in the cut file.
- `(sheet-frame S u v side)`: a frame at a point of the flat, carried to
  the folded part.
- Bend rules, regions a design leaves empty: `sheet-short-flanges`,
  `sheet-holes-near-bends`, `sheet-unrelieved`, `sheet-collisions`; and
  `(value (sheet-min-radius S) >= th)`. `ink std --section 'sheet metal'`
  gives each rule's source.
- Not built: crossing bends, closed corners, formed features (louvers,
  beads, embosses). A bend runs straight; a jog is two opposite bends.

```lisp
(import "std")
(def S (sheet (polygon
 (vec (vec 0 0) (vec 60 0) (vec 60 40) (vec 0 40)))
              (vec (move (circle-2d 2.5) 48 20 0)) 2 0.4
              (vec (sheet-bend (vec 30 40) (vec 30 0) 90 2))))   ; x > 30 folds up
(body bracket (shape (sheet-folded S)) (frame upright (sheet-frame S 48 20 -1)))
(body flat (shape (sheet-flat S)) (mark bend (sheet-bend-lines S)))   ; the cut file
(require flanges (empty (sheet-short-flanges S 4)))
(require reliefs (empty (sheet-unrelieved S)))
```

See examples/sheet-metal.ink.

#### Press brake

`ink check` reports `press_brake.parts` for bodies whose shape directly calls
`sheet-folded` or `sheet-flat` on a named sheet. A folded part and flat sharing
that value appear once, under the first body. Bend numbers start at 1 in
declaration order. Looking from `from` to `to` on the flat, bend the left side
by `angle_deg` from flat. UP moves toward +Z. Read `steps` in sequence.
For both punches, left/right names the relieved side looking along that same line.
A candidate order can have design findings. Always read `issues` too.
The verdict answers for them, with or without a brake flag: a part with a
finding fails it, and a part with no verified plan (an `Unverified:`
issue, or fewer steps than bends) leaves it incomplete.
`coverage.manufacturing` says the same.

Use `--brake-profile oshcut-5052` for the recorded 0.063 inch 5052-H32
stock (0.039 inch inside radius, K = 0.4). The standard profile asks for
an inside radius of at least one thickness. Both use a nominal V opening
of eight thicknesses, a shop assumption. Pass `--die-opening 10` to test
a specific 10 mm die. A smaller die may change the radius or forming force.
The straight and gooseneck sections come from
[OSH Cut’s punch profiles](https://www.oshcut.com/design-guide/brake-sheet-metal-tooling).
Ink models a 30° V (Wila OZU), a 55 mm die with a 40 mm minimum body
width (8 mm minimum lands), an assumed 88×80 mm punch clamp, 200 mm
upper ram and lower bed envelopes, and 0.5 mm clearance for free flanges. A clash with an assumed machine envelope
is inconclusive. OSH Cut's public
[design guide](https://www.oshcut.com/design-guide/metal-bending-design-rules)
explains lost die support and relief. Their actual die selection and allowed
loss of support are unknown. Ink checks both sides to half the opening,
2.5 thicknesses of flat to a hole and four to a slot running along the
bend. Relief extends one thickness beyond the end and one thickness plus
the radius past the bend zone. These are design checks, not vendor approval.

For parallel full-width bends on a rectangular blank the planner sweeps a
cross-section. On a polygon it splits the blank at straight bend zones.
Each zone joins two faces along their tangent edges. At each press step,
Ink aligns that mark with the die and follows the face tree in both
directions. Previously formed zones turn through their signed angles at
the specified radius. Unformed zones still occupy their flat allowance.
The two sides of the active bend rotate toward the punch. Ink checks
thick panels and curved zones against the opposite side, the measured
punch sections extruded along the mark, and a continuous V-die. It
subdivides the stroke until clearance exceeds the possible motion plus
the chord error and free flange margin, or reports unresolved clearance.

Read `steps` in press order. Each `bend` indexes the original `bends`
array starting at 1, where the angle, UP/DOWN and inside radius are
given. L/R is the punch relief side looking along the directed mark.
When a full-length punch cannot be cleared, `segmented: true` calls for
a punch spanning exactly the marked segment. Confirm available segment
lengths and holder clearance with the shop. The search tries straight
punches before adding goosenecks. Failed moves give the preceding bends,
tool and obstruction. Flanges count from 1 in increasing X or Y on a strip
and in polygon split order on a tree.

A blocked result applies only to this tooling. Unsupported geometry,
unresolved clearance and search limits are unverified. The check covers
nominal parameter values and forming motion. It excludes springback,
tonnage, backgauge, handling and extraction. Relief checks cover geometric
clearance. They do not predict cracking or material failure.

### Mechanical features

Holes, moulded features, frame members and shaft features, each exact
where it says (`ink std --section holes`, `moulded`, `frame`, `shafts`).

- **Hole cutters**, subtracted from a part whose face is at z = 0, axis
  on z, running on above the face at their widest; depth inf is through:
  - `(drill-hole d depth tip)`: tip the drill's point angle (118), 0 flat;
  - `(counterbore-hole d depth cb-d cb-depth)`, and of any 2D sections
    `(counterbored g depth gb cb-depth)` (a counterbored slot);
  - `(countersink-hole d depth cs-d angle)`: 90 (ISO 15065) or 82;
  - `(slot-hole w l depth)`, `(slot-2d w l)`, `(pocket g depth)`;
  - sizes: `(iso273-clearance d "medium")` (also `"fine"`, `"coarse"`).

  The round and slot cutters — and `pocket` / `counterbored` when given
  profiles with exact exterior distances — are unions of exact pieces:
  exact outside, so the part reads its exact distance to the hole's walls
  and growing the cutter (shrinking the part at the hole wall) is exact;
  inside the hole, the field is a distance bound short of the true
  distance near a step's re-entrant edge, so eroding the cutter (growing
  the part into the hole) can over-fill there.
- **Moulded features** stand on a floor whose top is z = 0, their walls
  drafted in by draft degrees as they rise: `(boss od id height draft)`
  (its bore blind at the floor), `(rib len height thickness draft)` along
  x, any `(drafted-column-2d w h draft)` turned or extruded.
  `(on-floor floor features fillet-r draft)` joins them, filleting their
  roots. `(cantilever-snap length base-th tip-th width hook-h hook-len)`
  is a tapered snap-fit beam along x with its hook: its retention face
  hook-h deep, its entry ramp to the tip. An enclosure's halves meet at
  z = 0 on `(enclosure-lip g wall lip-w lip-h)` and the rebate cut by
  `(enclosure-groove g wall lip-w lip-h clearance)`, clearance clear on
  every side, g the outline's exact 2D distance.
- **Frame members**, a 2D profile along z: `(miter-cut g len a b)`, its
  ends at z = x tan a and z = len - x tan b (two 45s close a corner
  flush); `(cope-tube g len target-r angle)`, fish-mouthed to sit on a
  cylinder whose axis crosses its own at the origin at angle degrees.
- **Shafts**: `(stepped-shaft (vec (vec d len [c0 c1]) ...))` up z from
  0, chamfered c0 and c1; `(keyway d w t1 len)` and `(hub-keyway d w t2)`
  with `(din6885-key d)`, (vec b h t1 t2); `(retaining-ring-groove
  groove-d width)` (DIN 471); `(spline-2d n d D b)`, an ISO 14
  straight-sided spline.

```lisp
(def base (move (box 60 40 3) 0 0 -1.5))
(def housing
  (subtract (on-floor base (min (move (boss 8 3 10 1) -20 0 0) (move (rib 16 8 2 1) -17 0 0)) 0.8 1)
            (move (counterbore-hole (iso273-clearance 4 "medium") inf 8 4.4) 20 0 0)))
(def shaft (subtract (stepped-shaft (vec (vec 20 30 1 0) (vec 25 40 0 1)))
                     (move (keyway 25 8 4 25) 0 0 40)
                     (move (retaining-ring-groove 19 1.3) 0 0 25)))
(body housing (shape housing))
(body shaft (shape shaft))
```

### Paths and power transmission

- **Paths of lines and arcs**, what a belt, chain or cable runs along:
  - pieces `(path-line a b)` and `(path-arc c u r f sweep)` (sweep in
    radians), each tangent to the next, which may read t; `(path-helix c u
    r f sweep climb)`, an arc climbing climb mm along u per radian;
  - `(path pieces up)` open, `(path-loop pieces up)` closed;
  - `(path-length P)`; `(path-at P s)`, the frame s mm along it (x along
    the path, z `up`); `(path-point P s)`;
  - `(path-link-at P s len)`, a rigid link from s to s + len: instances
    at `(path-link-at P (+ (* i pitch) shift) pitch)` with a shift that
    reads t circulate (examples/chain-drive.ink);
  - along a planar path, `(path-sweep SECTION P)` bends a 2D section;
    `(path-repeat F P PITCH SHIFT)` places F whole at every station
    k PITCH + SHIFT (a belt's teeth).
- `(attr carried (carried PROFILE P LENGTH SHIFT))` marks a body that is
  a profile carried along a path (a belt, a chain, a hose), so a viewer
  may bend one mesh along the moving path and a dynamics package counts
  its moving material (Dynamics: Carried bodies).
- **A belt, chain or cable drive** is `(drive NAME MEMBER STATION ...
  OPTION ...)` in an assembly (Assemblies: Drives), MEMBER `(timing-belt
  PROFILE WIDTH)`, `(chain STANDARD)` or `(cable DIAMETER ROPE)`: its
  body, its runs' couplings, its wheels' turns and its claims from the
  stations it lists. The forms below are what it is built from.
- **Belts and chains**: `(belt-along b P width side shift)`, a
  synchronous belt of any tooth profile along any planar pitch path;
  std's profiles `gt2-2mm`, `gt2-3mm`, `htd-3m`, `htd-5m`, `htd-8m`. Its
  paths: two pulleys (`sync-belt-path`); wheels and back-side idlers
  (`belt-loop-path`, `sync-belt-around`); an open route (`belt-route`); a
  roller chain (`roller-chain-path`). `ink std --section belt`.
- **Roller chains**: `(roller-chain-around r circles links shift)`, a
  chain of standard r (`ANSI-25` ... `ISO-10B`) round any sprockets,
  every link drawn; `roller-sprocket-2d`, `roller-chain-center-distance`,
  `roller-chain-phase`. `ink std --section "roller chain round"`.
- **Cables**: `(cable-along d P)`, a round section along a path in space;
  `cable-run`, the tangent between two wheels on any axes; ropes
  `wire-rope-7x19`, `wire-rope-7x7`, `wire-rope-7x49`, `braided-rope`.
  `ink std --section cable`.
- **Gears**: `(involute-gear-2d z module pressure-angle backlash)`,
  `involute-gear-shifted-2d`, `involute-rack-2d`,
  `straight-bevel-gear`. A negative z is an internal gear's (a ring's)
  teeth, filling all beyond its roots: clip it with a circle. A gear
  body declares the numbers it is built from, `(attr gear (vec z module
  pressure-angle))`, z as a mesh writes it; a rack `(attr rack (vec
  module pressure-angle))`; a cluster (gears on one body) none.
  `(mesh-distance za zb module)` and `(mesh-turn
  za zb bearing a)` place a pair. In these, and in `gear-mesh` and
  `rack-mesh`, a gear (za, zb, z) may be `(vec teeth centre-teeth)`, one
  cut to run at another count's centre distance; `bevel-mesh` refuses
  it.
- **Gears in mesh** are relations, A the input:
  - `(gear-mesh za zb module [pa [backlash [efficiency]]])`: spur, each
    axis its gear's z, a ring's pair with the ring's negative count
    (`(gear-mesh 12 -36 1)`, mesh-distance and mesh-turn alike; two
    rings, or a ring of no more teeth than its pinion, refused); the
    efficiency is its coupling's, read by a dynamics package;
  - `(bevel-mesh za zb module face ...)`, `(rack-mesh z module ...)`. A
    rack's `faces-meet` reads its teeth from its shape (`rack-teeth`: its
    tooth spaces, with metal half a pitch either side, and the teeth
    beside them), so a rack cut along part of a larger body is as long
    as its teeth, and a body with no tooth spaces is refused.
  - pa is the pressure angle (degrees, default 20). Under 10 is an error
    (likely a backlash written in its place).
  - Its claims say the gears sit as a mesh, pitch surfaces parted by no
    more than the backlash allows: `centre-distance`, `parallel-axes`,
    `faces-meet`; a bevel's `pitch-cones`, `square-axes`, `apexes`; a
    rack's `pitch-line`. And the gear an end declares is the mesh's,
    every number exactly: `a-teeth`, `a-module`, `a-pressure-angle`,
    `a-centre-teeth` where either is shifted, B's alike (the terms give
    both). Numbers declared any other way (the other kind's, of another
    shape) are refused.
  - It has no contact zone: interfere checks the teeth over the pinion's
    angle, so a wrong ratio or phase is a clash. It reads no tooth's
    shape: a body that declares no numbers meets the mesh's only there.
- **A carriage on a rail**: `(relate CARRIAGE RAIL (rail-guide))`, the
  rail along its x. `on-rail`: how far inside the rail's ends the
  carriage's own ends lie, along it, so a carriage run past an end fails
  over the motion that runs it there; `along-rail`: the sine of the
  angle between their x axes. Both lengths are read from the shapes'
  bounds, a box up to about a 256th of each part's size too big:
  holding, the carriage is on the rail but for the rail's share of that
  slack. The carriage's ends are its whole shape's (end seals, a grease
  nipple); relate at a frame of its block where only the block must stay
  on the rail. Nothing relates a carriage to its rail unless written.
- **Fits**, two parts meant to share space, for `interfere` to allow just
  that much: `(relate INSERT PART (heat-set rx.spec [HOLE-D]))`, a heat-set
  insert by its catalog record in a hole of HOLE-D (mm; the record's if not
  given), claimed to suit the insert (`ink verify fastener-fit` measures
  PART's own);
  `(relate SCREW PART (self-tapped D HOLE-D [ENGAGED]))`, a screw of major
  diameter D cutting its own thread in a plain hole, which `ink verify
  fastener-fit` measures, with ENGAGED mm of thread in it (2 D if not
  given). An insert in an undrilled or smaller hole, or either part off its
  axis, still overlaps.
- **Belt and screw relations**: `belt-drive`, `chain-drive`,
  `belt-span`, `cord`, `lead-screw`, `shaft-coupling`, `held`, `tensile-stiffness`,
  `share`: couplings read by a dynamics package; an ink without one refuses
  them (Data for other packages). Pass `(share WEIGHT)` on parallel couplings
  (such as twin left/right ropes or parallel belts) to split load proportionally
  to their positive weights.
- **Threads**: `(thread-iso d p)`, an ISO metric external thread along
  +z. Its field is the distance to the profile, so `(- (thread-iso d p)
  clearance)` is a tapped hole's void. Pulley grooves
  (`gt-pulley-teeth-2d`, `htd-pulley-teeth-2d`) are nominal, with no
  running clearance.

### Routed wiring

Use `(port-at (frame-of chassis/plug pins) 4)` for a 4 mm straight lead.
The frame's +z points out and +x runs from first pin to last. Or specify
`(cable-port centre exit lead row)` directly, with perpendicular directions.

```lisp
(import "std")
(def a (cable-port (vec -50 0 0) (vec 1 0 0) 4 (vec 0 1 0)))
(def b (cable-port (vec 50 0 0) (vec -1 0 0) 4 (vec 0 1 0)))
(def keep-out (box 16 18 12))
(def power (wire-bundle a b keep-out 2.5 .8 .35 8 (vec "#C82D26" "#1E2024")))
(body loom (shape (cable-shape power)))
(def cuts (cut-lengths power))
```

- `(wire-bundle a b obstacles pitch radius gap bend colors [bias] [(length MM)])`
  routes one wire per colour in pin order. Pitch must exceed diameter plus gap.
- `(ribbon-cable a b obstacles width thickness gap bend color [bias] [(length MM)] [(folded RADIUS)])`
  carries a flat section, twisting along the straights to meet the far row,
  or with `(folded RADIUS)` folding flat (below).
- `(route-path a b obstacles radius gap bend [bias] [(length MM)])` returns a
  single path. Bend is the minimum centreline radius, greater than the wire
  radius or the ribbon's half diagonal. Gap is surface clearance. Dimensions
  are in mm. The options may come in either order.

Use `inf` for open space. Omit mating housings. Route the next cable
around `(min keep-out (cable-shape power))`. The search tries direct runs
and rounded detours, favouring bias (default +z). It can miss a feasible
route and fails if it cannot establish clearance.

The router relaxes the corridor with a bounded downward load, keeping
the specified straight leads. Wires gather into staggered rows between
the plugs. The smooth guide is fitted with tangent circular arcs, so
the sweep and cut list use the same analytic lengths. Curvature can
change at arc joins. If the fit violates bend or clearance constraints,
the original checked route stays in place. The downward load estimates routing
slack. It does not predict material stiffness or flex life.

`(cable-shapes power)`, `(cable-colors power)` and `(cut-lengths power)`
give one entry per wire or one for the ribbon. Read centreline lengths
with `ink check model.ink --name cuts`. Add trim and service slack separately.
Changing a pose reroutes on load, as in [the controller](../demos/controller.ink).

#### Bought cables

A bought cable comes in one length. Give it, and every wire is cut to it:

```lisp fragment
(def flex (ribbon-cable camera board keep-out 12 .2 .5 10 "#DFD6C7" (length 150)))
(def jumper (wire-bundle gps uart keep-out 1.25 .43 .2 10 colors (vec 0 -1 0) (length 200mm)))
```

The length runs from pin centre to pin centre, as `cut-lengths` reads it,
so place the ports where the cable's contacts sit. Without the option the
route is the short one above.

Between its straight leads the cable is a chain of equal circular arcs,
each tangent to the next and the end ones to the leads. Only their
curvatures are solved, so the length is exact by construction: the cut
list and the solid use the same arcs. The chain settles to least bending
and twist under a strong pull toward bias, within the bend radius, and is
pushed clear of the obstacles. The pieces are then checked like any route's. If
the slack meets an obstacle, the next directions round the span are
tried, as for detours. It is a layout, not a model of the cable's
stiffness or weight.

A bundle's wires keep their pin order and pitch side by side. The row
turns from one socket's to the other's where the bends across it cancel,
so each wire can be the same length. A wire may bulge in depth to take
up what twisting leaves over. A lone wire or ribbon runs straight for a
quarter of each piece after its arc, so a ribbon twists along its whole
run rather than at its ends.

A cable too short to reach is refused with the shortest length that laid
out, to 0.1 mm: `cable length 90.0 mm is too short: the shortest clear
route found needs 112.4 mm`. The search can miss a shorter route. So
much slack that it cannot bow clear within the bend radius is refused
too.

The layout is made on load, like any route. Moving a port with a param
keeps the length and reroutes. Nearby poses give nearby shapes, except
where the slack snaps to another resting shape, as a real cable can.
Twisting costs it, so it keeps away from a half turn of the row, where
which way to twist is a toss-up.
Run `ink interfere --require-proven` and `ink require` at each pose.

#### Loose wires

`wire-bundle` and `ribbon-cable` lay out a cable and know nothing of its
weight. `settle-wires` lets wires go. Each is an elastic rod with a weight,
a bending stiffness and a length, held by its leads, and it rests on the
parts and on the others.

```lisp
(import "std")
(def bench (box-bounds -10 90 -30 30 -4 0))
(def post (rod-z 6 0 20 40 0))
(def pins (cable-port (vec 0 0 12) (vec 1 0 0) 4 (vec 0 1 0)))
(def plug (cable-port (vec 80 0 12) (vec -1 0 0) 4 (vec 0 1 0)))
(def leads (settle-wires
  (vec (loose-wire pins plug (fep-wire 24) (length 130) (called "sense"))
       (loose-wires (cable-port (vec 0 10 12) (vec 1 0 0) 4 (vec 0 1 0)) (cable-port (vec 80 10 12) (vec -1 0 0) 4 (vec 0 1 0))
         2.5 (silicone-wire 20) (vec "#C82D26" "#1E2024") (spare 15)))
  (min bench post)))
(body wires (shape (cable-shape leads)))
(body stand (shape (min bench post)))
(def cuts (cut-lengths leads))
(assembly root (instance stand stand) (instance wires wires))
```

A wire's make is its radius, tightest bend, weight and stiffness.
`(fep-wire AWG)` runs from 14 to 30, `(pvc-wire AWG)` from 16 to 28 and
`(silicone-wire AWG)` from 12 to 30. `stranded-wire` works one out from its
strands and jacket, and `(wire-make RADIUS BEND GRAMS-PER-METRE LEAST MOST)`
takes measured numbers. Both take last the stock the wire is cut from, a text (`"H07V-K 1.5 mm2"`) or its AWG and a text
(`24 "FEP"`), for `ink bom`'s cut list; the AWG makes say theirs. Weights come within 8% of one maker's sheet for PVC.
**The stiffness is calculated, not measured.** Strands may slide on each other
or stick, and hook-up wire is 3 to 50 times stiffer stuck. A wire is taken
midway, and `(stiffness 0)` to `(stiffness 1)` runs over the range. Lay a wire
at both when it matters. In the example no wire moves over 0.5 mm; hung
level between two clamps, from 60 mm to 1.5 m of wire, each make sags within 2%
of the same at its least and its most.

Each wire has a `(length MM)`, exact by construction, or `(spare MM)` over the
way it is laid. It finds its own way round the parts. `(via X Y Z)` says
another, and is let go of. `(clipped FRAME)` is an eyelet it slides through, and a `hold` clamps it (below).
`(tied WIRES MM)` and `(tied-at WIRES FRAME)`, options of `settle-wires`, draw
wires into a bundle. The part a wire's very end is in or on, to 0.05 mm, is its
terminal, and it may touch it along its lead. What stands nearer than its
clearance and is not touched is no terminal. Name what else it comes out of or
goes into, or is in for longer, with `(out-of SHAPE MM)` and `(into SHAPE MM)`:
MM over 0, and less than the whole wire. `ink std --section "loose wires"`
lists every option. The result is a cable, so `cable-shape`, `cable-paths` and
`cut-lengths` read it, and `ink check --cable-clearance` sees it.

What is shown is what is proven. The shape is drawn as tangent arcs within a
tenth of the wire's radius of where it rests, and those arcs are proven to be
within the bend, clear of the parts by the sign of their fields, and clear of
each other to a nanometre. Clips and ties are measured on them, and each must
be passed through, in the order given. At rest means that a full step to where
the forces left would balance is under a twentieth of the wire's radius, by any
wire that friction does not hold, and that a wire on end, which a knock of its
own radius tips over, has fallen. A set of wires that comes to no such rest is
refused, with the wire, the place and what might help. So is a model too large
to lay out: over 100,000 points along the wires, or 4 million cells near them.

What it is not:

- A crowded bundle has several rests, which friction holds it in, as a real one
  does. Two found for eighteen wires, four deep, lie 2.5 mm apart at most and
  0.5% in energy. Moving the plug 0.1 mm moves a wire up to 2.4 mm. Tie it, or
  lay its wires by vias, where which one matters.
- No twist and no set from earlier bending. Friction only stops a slide that
  would gain less than rubbing takes.
- It is settled once, where the model loads. A port that reads `t` is refused:
  use `wire-bundle` there.
- A few wires settle in under a second, eighteen in contact in some seconds.
  The shape is kept, so the next load is quick.

#### Holds: clamps, mounts and tied places

A wire in a machine is clamped every so often. Say where with a **hold**, written among the wire's options where
the wire meets it:

```lisp
(import "std")
(def deck (box-bounds -10 210 -40 40 -3 0))
; Where a wire ends: a name, a frame whose z points the way the wire leaves, and how far it is held straight, here 4 mm.
(fn end (name px py faces) (terminal name (axes (origin px py 12) (x 0 1 0) (z faces 0 0)) 4))
; Two tie mounts stuck on the deck. The frame's z runs along the wires and its y points off the deck; its x is then across them.
(fn mount (px) (tie-mount (axes (origin px 0 0) (x 0 1 0) (z 1 0 0))
                 (rows (vec "0V" "24V") (vec (vec "m1" "m2" "m3" "m4")))))
(def way (vec (mount 60) (mount 140)))
(def loom (settle-wires
  (vec
    ; from, to, what of, then its options: name, colour, and its way in order from the first end
    (loose-wire (end "supply -" 0 -9 1) (end "board GND" 200 -9 -1) (pvc-wire 18) (called "0V") (coloured "#1C1D20") (spare 4) way (spare 4))
    (loose-wire (end "supply +" 0 -5 1) (end "board 24V" 200 -5 -1) (pvc-wire 18) (called "24V") (coloured "#C42A1E") (spare 4) way (spare 4))
    (map (lambda (name k) (loose-wire (end name 0 (* 2.5 k) 1) (end name 200 (* 2.5 k) -1) (fep-wire 24) (called name) (spare 4) way (spare 4)))
      (vec "m1" "m2" "m3" "m4") (range 4)))
  deck))                                                     ; what they lie on and go round: (min PART PART ...)
(body deck (shape deck))
(assembly root (instance deck deck) (harness wiring loom))
```

**The kinds.** `(tie-mount FRAME)` is the common 19 mm adhesive mount, its frame on the face it sticks to, with a 2.5 mm
tie through it. `(tie FRAME)` is a tie alone, about its frame, through a slot or round a bar. Both are drawn for you, and
have to have room where they stand: one that would be in a part, a wire or another is refused, with what is in its way.
`(hold FRAME GRIP)` is any other clamp, drawn as a part of your own; GRIP mm of each wire are held straight in it.

What each word does to a wire:

- `(hold FRAME GRIP ...)` clamps it. What it does on one side is nothing to the other.
- `(clipped FRAME)` is an eyelet: it passes through, and slides.
- `(tied WIRES MM)`, an option of `settle-wires`, draws wires together MM along the first of them, from its first end and on
  past its holds, wherever they hang. Its lock turns to where there is room.
- `(tied-at WIRES FRAME)` does so at a place, and they still slide and turn there.
- `held` is no word for wires: it is a relation, one part gripped by another.

**It parts a wire.** Each stretch is settled by itself on the wires laid before it, and the wire is its stretches
end to end, one path of one length. Settling is quicker and surer so, and moving a hold changes the two stretches
beside it and what lies on them. Stretches between the same two holds, in the same row, settle together; the rest
in the order they are written, so write first what a builder lays first, against the deck.

**A hold needs a clear way for its wires.** Only a wire's own two ends may be in a part, the terminals they go into. What a
hold grips has to be clear of everything, so cut the part there, or move the hold.

**Wires share a hold** by naming the same `(def ...)`. Two different holds in one place are refused, and so are two mounts
that two cables each bring: settle those wires together, or give one cable the mount, with a number in its rows for the
other's wires, and the other cable a plain `(hold ...)` there. Write the holds in the order the wire meets them; one that comes from
the other end writes them the other way round, and runs through them backwards by itself.

**Options go by where they stand** among the holds. `(spare MM)` and `(via X Y Z)` are for that stretch. From a wire's end
to its first hold you must say a spare, since a wire pulled tight there pulls on its terminal: 4 mm is a neat one, more where
the wire turns. Between two holds say none: it is drawn tight, as a builder pulls it through, with the least it comes to rest in, from
0.02 mm. One mm more over 55 already sags 4.5.
`(length MM)` is the whole wire's, and the stretch it stands in takes what the others leave.

**Every wire has a place in a hold**, clear of the others by a fortieth of its size and 0.05 mm at least. `(rows ROW ...)` says it, from the
face out: each row lists wires by name across the hold, along its x. A list within a row is a round bundle of up
to seven, and a number keeps room that wide, for wires another cable brings. A bundle is turned to lead each wire on from
where it comes, and keeps that turn in every hold. A row wider than the mount is refused with both widths; `(wide MM)` lets one hang over its edges. Without rows they lie side by side as they come to it and go on, so that none cross,
with a new row when the mount is full. `(seat NAME X Y)` gives one its place by hand. For a `hold` of your own, `(on-face MM)`
is how far off its origin the wires begin and `(wide MM)` how wide a row may be; without a face they lie about the origin, up
to seven as one round bundle. `(cable-holds CABLE)` gives each hold's frame with `(vec X Y RADIUS NAME)` for every wire in it.

**A wire's ends.** `(terminal NAME FRAME LEAD)` is `(port-at FRAME LEAD)` with a name. Take the frame from the part that
carries the terminal, `(terminal "J2 pin 3" (frame-of board/j2 pin-3) 4)`, and the end is where the pin is, wherever the
part goes. `ink bom` lists each wire from its one terminal to its other, so that the pin meant can be read against the
maker's pinout.

**A wire that runs on through a drag chain** is drawn in stretches, in a cable on each part. `(stretch-of NAME K N)` says it
is the K-th of the N stretches of wire NAME, and `(also MM "through the x chain")` what lies in the chain, so that the bill has one wire as long as
all of it. Where a stretch is not placed, or two are not of the same stock, thickness and colour, the bill keeps them apart and says so.

#### Harness: cables as parts

`(harness NAME CABLE ... [(attr KEY VALUE)])`, in an assembly, makes parts of what `settle-wires`, `wire-bundle` or
`ribbon-cable` gives: `NAME/0V`, a body for each wire by its name, with its colour, stock and cut length, and a body for
each mount and tie, drawn round the wires that lie in it. An attribute is put on every wire,
and none may say again what is known of it: its length, section, make, terminals or stretch. So `ink bom` lists the wires
with their lengths and counts the mounts and ties, `ink interfere` asks each wire of each part, and a claim can name one:
`(require mains-apart (clearance (shape-of root/mains) (shape-of root/signals) 6))`.

`ink pcb harness SPEC.json` makes a harness too, from a list of pins: it routes wires tidily, checks current and voltage,
and knows no weight. Both are cut from one bill.

#### Cables between ports that move

Where a port of a `wire-bundle`, `ribbon-cable` or `route-path` reads `t`,
after a `(t-span A B)`, the cable is a formula of `t`. It starts from its
layout where the model loads and is followed from pose to pose, each
settled from the last. It keeps one length and bows one way, and a twist
past half a turn stays the way it went. Obstacles may read `t` too: it
keeps clear of where each is at the moment, not of all it sweeps, and of
all that a param's `(tol LO HI)` allows it there.

The joints of its arcs are fitted by polynomials in `t`, and between two
joints it is a pair of tangent arcs. At every moment it is an unbroken
run of arcs, its ends on the ports. The rest is proven over intervals
that cover the motion, never sampled, as the model loads: each conductor
within 0.02 mm of its length, no bend under the radius, every piece clear
of the obstacles and of the other wires. The first is a claim,
`cable:FILE:LINE/length`, with the bound found. `cut-lengths` gives the
length it is cut to. Give each wire a body of its own: `ink interfere`
and the viewer then ask less at once. Where cables run close together,
`interfere` over the motion can need a longer `--timeout`, and says it is
incomplete until it has it.

With no `(length MM)` it is cut to the longest of its routes over the
motion plus 3%, to a whole millimetre, or more where that does not lay
out. A cable that cannot follow is refused with the moment and the
reason: too short, with a length shown to follow; pressed past its bend;
no room; a jump from one resting shape to another; or a port whose row
does not stay square to its exit, which is proven of both over the motion
too.

A param that moves a port does the same for a viewer: `ink check` reports
it `"live": "sweep"`, and a sweep loads the model with the cable followed
over the range asked, `t` held, from the value the param has. A sweep the
cable cannot follow is refused with the same reasons. Everywhere else the
cable is laid out at the param's one value, and the param cannot be
ranged (`--param p=lo:hi`) in a claim.

A port that reads `t` but stays, one read before any motion is stated,
and a folded ribbon's are read once, where the model loads: the point,
the exit and the row. Each such end is claimed to stay on its port,
`cable:FILE:LINE/from` or `/to`, and where one line makes several cables
each has its own: `/to`, `/to-2` and so on.

#### Folded ribbons

`(folded RADIUS)` lays a ribbon as a flat flex is laid by hand: never
twisted, bent only about its own width, and turned in its own plane by
folding flat over a crease at 45 degrees.

```lisp fragment
(def flex (ribbon-cable camera board keep-out 12 .3 .5 5 "#DFD6C7" (folded 1mm) (length 150)))
```

A fold rolls half round a cylinder of that radius along the crease. The
ribbon comes off it a quarter turn to the side, two radii up and its other
face out. RADIUS is to the middle of the ribbon, as bend is, and more than
half the thickness; bend stays the least radius of every other bend, and
need only be more than half the thickness here, not the half diagonal.

The rows decide how many folds, and pin 1 always meets pin 1:

| rows | folds |
|---|---|
| parallel, in one plane across the ribbon | none |
| square to each other | one |
| parallel, set apart across the ribbon | two: at least pi sqrt 2 RADIUS + thickness apart, and a width more where the rows run opposite ways and the ribbon turns back |

Rows at another angle, or opposite ways in one plane, are refused.

Where the folds sit and how the runs between them bend is searched for the
shortest clear route, as for wires: it can miss one. The strip itself is
held to gap from the obstacles by their solid, creases and all, and may not
cross itself. A straight half a width long lies either side of each crease,
and past each port's lead, so the leads stay flat in their sockets.

The length is the ribbon's middle, pi sqrt 2 RADIUS round each fold. A
bought length's slack is laid as waves of tangent arcs in the ribbon's own
bend plane, toward bias first and as few as clear, or by moving a fold out.

`(cable-paths flex)` lists the fold as a `path-helix` piece, so `path-at`
follows it: x along the ribbon, z its pin row. The field is that of the
strip, its slope at most 1 everywhere, so a clearance read from it is never
more than the real one.

#### Moving parts near wiring

Run `ink check model.ink --cable-clearance 4 --require-proven` at each
operating pose. Choose the surface gap in mm for the expected slack and
vibration. This checks the default assembly at the loaded pose. It does
not simulate deflection or certify the motion between poses.

- Place the routed wires or ribbon as bodies. For a custom jacket use
  `(attr flexible-cable true)`. Ink includes drives, jointed parts, their
  mounted loads and time-dependent shapes and placements. Mark a static
  representation of moving equipment (e.g. a fan rotor) with
  `(attr moving-hazard true)`. Check the returned inventory for omissions.
- A fixed guide can declare `(attr cable-guide (vec 6 4 12))` for a box
  centred at its local origin, 12 mm along local Z. Put all four long
  faces **inside the walls**. Ink checks the full faces by interval
  evaluation. Only jacket inside that box counts as retained. Model the
  fasteners and check attachment separately.
- For a lead clamped to a moving connector, declare
  `(attr cable-plug "tool")` on the cable and
  `(attr cable-seat (vec "tool" zone))` on the connector. The bounded field
  is in connector coordinates. This is an explicit design assumption about
  that pair only. Limit it to the seated end and its constrained lead.

In `cable_clearance.findings`, the minimum lies between `lower_mm` and
`clearance_mm` (the separation of two witness points in world mm).
A witness below `required_mm` fails. An unresolved search without a
violation is unknown. Empty cable or motion inventories cannot pass.
Keep running `ink interfere` on the complete solids, including the seats
and guides. Retention gives no exception to the collision check.
