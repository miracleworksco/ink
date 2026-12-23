# Designing with ink

You tell an AI agent what you need, and it designs the part in ink. You
don't need to write ink's language or read its raw answers. Each design
goes round one loop: **ask**, **look**, **check**, **make**. ink is in
beta: its language and answers may still change.

## Set it up

Connect your agent to inkbuild.com with one command from the kernel
README's [Try it](../README.md#try-it); another MCP client must support
remote servers with sign-in. inkbuild.com is free up to a weekly limit, and each
ink call reports what is left.

To run ink on your own machine instead, start your agent in a new folder
and paste this:

> Clone ink from https://github.com/miracleworksco/ink and build its
> kernel with `cargo build --release` in its `kernel` folder (Rust 1.95 or
> newer). Put `kernel/target/release` on the PATH, run
> `ink require examples/frames.ink` in the `kernel` folder and show me the
> answer. Then add `ink mcp` as an MCP server for yourself.

The local build has no parts catalog, share links, STEP, shop drawings
or parts lists (those come with inkbuild.com: Make, below). It writes STL
and 3MF for you to print yourself; neither build orders a print for you.

## 1. Ask

Brief the agent as you would a designer, with every requirement
measurable: "sturdy" can't be checked; "at least 6 mm of material around
each hole" can.

> Design a 6061 aluminium pivot bracket: a 90 × 20 × 5 mm base with two
> M5 clearance holes 70 mm apart, and a 6 mm lug with an H8 bore for an
> 8 mm pin, 25 mm above the base's top face. At least 6 mm from each hole
> to the edge; under 40 g.

Hand over:

- **Drawings and datasheets**, not photos: a photo has no sizes.
- **The parts it mates with**, by brand and model number. On inkbuild.com
  the agent searches a catalog of over 36,000 real parts, which ink drew from
  what their makers publish. They are not the makers' CAD: check a
  critical size against the datasheet.
- **Fits and tolerances** ("H8/f7", "±0.1 mm"). ink can check every size
  a tolerance allows.
- **How it moves**, and **how it will be made**: material, process and
  the process's limits.

Then ask the agent to list every size it chose that you didn't give.
Those choices are yours to check.

## 2. Look

Ask for a picture every time: a model can be valid and still not be
what you meant. The agent can draw a part from any side, cut open, or
at any moment of its motion (`ink render`).

### Match fidelity to the stage

- **Concept / living skeleton:** Explore geometry, linkages, and reach
  with fast moving skeletons and rough stand-ins tagged
  `(attr status "concept")`. Run only fast envelope and motion checks —
  never waste minutes on bolt-level interference or DFM for stand-ins.
- **Build-ready:** Once the layout is locked, swap stand-ins for real
  parts and fasteners (on inkbuild.com, from its catalog), ground every load path (zero floating
  brackets), run full clearance and DFM checks, remove
  `(attr status "concept")`, and review the agent's **Assumptions &
  Open Items** list before ordering.

To see it in 3D, ask the agent to share it: the link opens in a browser,
where you can turn the model and watch it move. Sharing makes every file
in that version of the project public, given to the public domain
(CC0), and anyone with the link can remix it. Sharing again updates the
link; unsharing takes it down, but not copies already made.

## 3. Check: can you trust it?

Ask the agent to turn each requirement it can check into a **claim**,
which ink checks like a test checks code (`ink require`). Each answer is
either **guaranteed** (ink proved it, to the accuracy the answer states:
`accuracy` is a number) or **estimated** (ink measured it, and nothing
bounds the error: `accuracy` is `null`).

<img src="media/pick-and-place.webp" alt="A pick-and-place arm moving bearings over a guard" width="49%"> <img src="media/check-fail.webp" alt="The same arm with a taller guard: the check finds where the gripper passes through it" width="49%">

*The arm clears its guard (left). With a taller guard, the check shows
where and when the gripper hits it (right).*

| `ink require` says | For your part | What to do |
|---|---|---|
| **yes**, guaranteed | The requirement is met. | Trust it, if the claim says what you meant. |
| **yes**, estimated | Met as measured. Wall thicknesses and hole sizes are estimates. | Leave a margin, and check the number by hand where it matters. |
| **no**, guaranteed | The requirement is broken. ink usually shows a point that breaks it, the moment it happens, or the value it found. | Look at where, then change the design or the requirement. |
| **no**, estimated | A measured value missed its limit. | Check the number before you redesign. |
| **not settled** | ink couldn't decide, and stopped rather than guess. It often says what would decide it. | See below. |
| **stopped** | The time limit came first. | Ask the slow claim alone (`--name NAME`), or give it longer (`--timeout`; a rerun goes on from what was already proven). |

Some reasons a claim is not settled: the design sits exactly on its limit
(decide your margin); a feature is smaller than ink looked (ask for a
finer cell size); a fit is finer than the claim's accuracy (ask for a
finer accuracy). **not available** means nothing in the design can
answer the claim as written (no part states that rating, say): rewrite
it.

`ink require` exits 0 when every answer is yes (`all_yes`), 3 when any
is not, and 1 on an error. Each claim's row also carries the prover's
own word, `status`: holds, fails or unknown, the words `ink interfere`
uses for each pair of parts.

### Check an assembly

**`ink check FILE --stage proof`** is the check. In one answer: whether any
two parts overlap at any moment of the motion (`t-span`), whether a part is
left loose, whether your requirements hold and, on inkbuild.com, whether the
screws hold. `blockers` says what is wrong and where. `not_checked` names
the questions it leaves (how it goes together, making it, strength, what to
buy), with the command for each that one settles. A design is checked when
both are dealt with.

`ink interfere` and `ink require` ask its two slow parts alone, while you
fix one. If [`auto_fastener_contact_pairs`](IR.md#interference) is positive,
some pairs hold only because a screw's thread may overlap its hole.

A slow claim against a detailed moving part, such as gear or pulley
teeth, proves much faster against a plain envelope: claim clearance to a
cylinder that holds the teeth, which is the stricter claim, and leave
tooth-level overlap to `interfere`.

### Push back

A design passes only what it checks. Ask:

1. **"What did you check?"** Each claim in plain words, with its
   numbers.
2. **"What didn't you check?"** The proof's own `not_checked` is the list.
   A minimum wall is not a strength check.
3. **"Guaranteed or estimated?"** Ask to see ink's own answers, not
   only a summary.
4. **"Over the whole motion?"** A guaranteed hold covers every moment.
   An estimate was read at sampled moments, with each step between them
   shown to hold too; where a step is not shown the answer is not
   settled, never a yes.
5. **"Is the tight fit checked on its own?"** By default the check that
   no two parts overlap can pass a shaft up to about 0.2 mm over its
   bore's diameter: four times its 0.05 mm accuracy.
6. **"Is every part where it belongs?"** A part floating beside its
   shaft, or sunk into it, still loads cleanly.
7. **"Break it on purpose."** Change a size until a claim fails. A claim
   that can't fail checks nothing.

## 4. Make

Ask the agent to check what your process cares about: walls and holes it
can produce, overhangs and bridges for printing, and what a cutter can
see from each setup. ink doesn't check whether a cutter of real width
fits. Then ask for the file:

- **STL or 3MF** to 3D print (`ink mesh`); 3MF keeps colours. ink
  reports whether the mesh is closed (watertight).
- **DXF** (`ink slice`), a flat outline for laser or waterjet cutting:
  one cut through the part, not a drawing for a machinist.
- **GLB** (`ink mesh`) for any glTF viewer, such as Blender. Moving parts
  move; a part whose shape changes over time is shown at one moment.

On inkbuild.com, plugins add four more (the open-source build has none of
them; `ink help` lists what yours has):

- **STEP** (`ink step export`): analytic solids for other CAD, each
  checked against the model, with how far apart they are. Shapes with
  no exact solid (lattices, smooth blends) are refused; mesh those. A
  thread is refused unless asked for as its plain bore (`--threads
  tap-drill`); the drawing calls out the thread.
- **Shop drawings** (`ink drawing`): an SVG sheet and a DXF with views,
  dimensions and hole callouts. ink never guesses a thread: name each
  tapped hole's (`--thread`), then check its callout on the sheet.
- **Print files** (`ink print`): G-code or a Bambu package sliced
  straight from the part, re-read and measured against it before it is
  written, with a report of overhangs, floating islands and thin walls.
- **Parts lists and buying** (`ink bom`, `ink buy`): what to buy, make
  and print, from the parts' [attributes](IR.md#bodies), as files and
  vendor carts. Prices are the catalog's as last seen unless `ink buy`
  asks the vendor; nothing is ordered or paid for you.

Ordering a print through inkbuild.com isn't available yet: export the file
and print it yourself, or send it to a print service.

## What ink can't do yet

- **The open-source build reads and writes no STEP and draws no shop
  drawings**; inkbuild.com does (Make, above, and `ink step import`). Without
  them, a part you already have comes in as STL.
- **Simulation is a separate build.** Strength, stiffness, heat, flow,
  topology and dynamics are packages beside the kernel (../sim/): the
  kernel's own `ink` has none of them.
- **No machining toolpaths.** Printing is sliced on inkbuild.com (`ink
  print`, above); nothing writes a CNC or laser cutter's paths.
- **Materials** state their grade, condition and evidence in
  `std/materials.ink`: specified strength minimums where available,
  otherwise labelled typical values or explicit sourcing gaps. Give the
  agent qualified data for your actual stock or printing process.

On inkbuild.com, ask your agent to send the ink team feedback on anything
that gets in your way.

## For the agent

### Native units (no conversion wrappers)

Write metric or imperial literals directly (`10.5in`, `0.5in`, `90deg/s`) —
units flow safely through user-defined functions, `std` primitives and motion
drives with no `(inch ...)` wrapper:

```lisp
(import "std")
(t-span 0 1s)
(def width 10.5in) (def thick 0.5in) (def pitch-r 0.75in)
(fn bracket (w th) (subtract (box-bounds 0 w (- th) th 0 2in) (rod-z 0.1in -1in 3in (* 0.5 w) 0)))
(body arm (shape (bracket width thick)) (attr material "aluminum-6061") (frame tip (face-at +z width 0 2in)))
(body drum (shape (schematic-pulley pitch-r 0.5in 0 pitch-r)) (attr material "steel"))
(def spin (* 90deg/s t))
(assembly root
  (instance d drum (at +x) (turn z spin))
  (instance a arm (at (move 0 (+ pitch-r thick) -1in)) (slide z (* pitch-r (/ spin 1rad)))))
(require reach (value (nth (get (frame-of root/a tip) "origin") 2) >= 0.9in))
```

The drum's rim drives the arm's face, a radius of travel a radian. Divide an
angle by `1rad` before multiplying by a radius (`(* pitch-r (/ spin 1rad))`)
so the drive stays a clean length.

### FRC box tubing, opposing mates & declarative bolt patterns

Use `std`'s cut-to-length FRC tubing, opposing-face mates, and single-source-of-truth
bolt patterns instead of hand-coding hole arrays, `180°` flip matrices, or repeated
fastener loops:

- **Perforated FRC box tubing (`frc-tube`, `box-tube-2x1`, `box-tube-1x1`):**
  `(box-tube-2x1 24in 0.125in "grid")` cuts 6061-T6 2×1 tubing to any length with
  the standard `0.5in` FRC hole grid (`0.196in` #10 clearance; pass `0.201in` or
  `5mm` if needed, or `"center"`/`"wide"`/`"narrow"`/`"none"`). Each tube
  exposes named frames (`base`/`end-0`, `end-1`, `+x`/`right`, `-x`/`left`,
  `+y`/`front`, `-y`/`back`). Snap gussets, blocks,
  and bolts onto tube holes by integer index with `(tube-hole-frame ...)` and
  `(tube-hole-frames ...)`.
- **Face-to-face mating (`mate-face`, `flip-z`/`flip-x`/`flip-y`):**
  `(instance child part (mate-face (frame-of parent front) deg dz) back)` meets
  `child`'s outward `back` face against `parent`'s outward `front` face with
  opposing normals, axial twist `deg`, and outward gap `dz`. When placing without
  a child frame (`CFRAME`), wrap with `(flip-z ...)` to oppose normals cleanly.
- **Declarative bolt stacks (`fastener-stack` + `(bolt-pattern ...)`):**
  Define hole frames, stack grip, clearance radius, and thread pitch once with
  `(fastener-stack frames grip hole-r pitch)`, drill every plate with
  `(stack-drill plate stack)`, and place all bolts, properly flipped in-phase
  nuts, and automatic `nylock-zone` contacts in one `(bolt-pattern ...)` clause
  (with plain frames, `(nut NUT GRIP)` of catalog parts reads their pitch):

```lisp
(import "std")
(def gusset-th 0.125in)
(def joint-stack
  (fastener-stack
    (vec (hole-frame +z -0.5in 0 gusset-th) (hole-frame +z 0.5in 0 gusset-th))
    (+ 1in gusset-th) 0.1005in (/ 1in 32)))
(body upright
  (shape (box-tube-2x1 12in 0.125in "grid"))
  (attr material "aluminum-6061")
  (frame front (tube-face-frame 2in 1in 12in "front")))
(body gusset
  (shape (stack-drill (gusset-z (vec (vec -1in -0.5in) (vec 1in -0.5in) (vec 1in 0.5in) (vec -1in 0.5in)) 0 gusset-th) joint-stack))
  (attr material "aluminum-6061")
  (frame back (flip-z)))
(body bolt (shape (schematic-bolt 0.19in 1.5in 0.16in 0.12in)) (attr material "steel") (frame seat (flip-z)))
(body nut (shape (schematic-nut 0.375in 0.187in 0.096in)) (attr material "steel") (frame seat (flip-z)))
(assembly root
  (instance u upright)
  (instance g gusset (mate-face (tube-hole-frame (frame-of u) 2in 1in "front" 2)) back)
  (bolt-pattern j (stack-at joint-stack (frame-of g)) (bolt bolt) (nut nut)))
```

- **Local bindings and optional instances:** `(let ((name expr) ...) clause ...)` works
  at top level and inside assemblies, bodies, and `bolt-pattern`s. Assembly clauses are
  still declarative — there is no conditional `(instance x (if ...))`; make an instance
  optional with a conditional `for`:

```lisp fragment
(def with-guard 1)
(assembly root
  (instance base plate)
  (for k (if with-guard (vec 1) (vec)) (instance guard-$k guard (at (move 0 0 5)))))
```

- **2D vs 3D opening:** `(opening-2d profile r)` rounds off features thinner than `2r` on a
  planar profile; `(opening solid r)` is for bounded 3D solids.

### Bought cables keep their length

A cable from a catalog comes in one length. Give it to the router and every
wire is cut to it, so the cut list matches the part you buy:

```lisp
(import "std")
(fn socket (x y z exit) (cable-port (vec x y z) (vec exit 0 0) 4 (vec 0 1 0)))
(def jumper (wire-bundle (socket 0 0 0 1) (socket 90 0 20 -1) inf
              1.25 .43 .2 10 (vec "#C82D26" "#1E2024" "#F5F2EA") (length 150)))
(def flex (ribbon-cable (socket 0 20 0 1) (socket 90 20 20 -1) (cable-shape jumper)
            12 .2 .5 10 "#DFD6C7" (vec 0 0 -1) (length 150mm)))
(def cuts (concat (cut-lengths jumper) (cut-lengths flex)))
(body wires (shape (cable-shape jumper)))
(body ribbon (shape (cable-shape flex)))
```

Each cable's slack bows toward its bias direction (default +z; the
ribbon here hangs down) and around obstacles. If a cable can't reach, the
error gives the shortest length that lays out; buy that or longer.

#### A flat ribbon folds instead of twisting

In a tight box you crease a flat flex at 45 degrees. Add `(folded RADIUS)`,
the radius each crease is rolled at, and the ribbon never twists:

```lisp
(import "std")
(def camera (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0)))
(def board (cable-port (vec 40 30 0) (vec 0 -1 0) 4 (vec 1 0 0)))
(def flex (ribbon-cable camera board inf 8 .3 .5 3 "#DFD6C7" (folded 1mm) (length 80)))
(body ribbon (shape (cable-shape flex)))
```

It bends only about its own width, no tighter than the bend radius (3 mm
here), and lies flat in both sockets. The ports decide the folds: none
where the rows are in one plane, one where they are square, two where the
ribbon must step sideways. It clears obstacles by its real thickness and
width, folds included, and the length counts every fold exactly. Rows at
any other angle, ports too close to fold between and lengths too short
are refused, saying what is needed.

A cable leaves an open box through its mouth, and a bundle runs between
headers whose pin rows are turned or face each other: each wire then
bridges the ones before it. Where no route is clear, the error names
where the straight run meets material.

#### A cable follows a part that moves

State the motion, put a port on the part, and the cable flexes with it,
one cable of one length throughout:

```lisp
(import "std")
(t-span 0 1s)
(def slide (* 40 (/ t 1s)))
(def pod (at (rot-x (* 1.5 slide)) (move (- 100 slide) 0 10)))
(def host (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0)))
(def plug (cable-port (get pod "origin") (neg (get pod "x")) 4 (get pod "y")))
(def loom (wire-bundle host plug inf 1.25 .43 .2 10 (vec "#C82D26" "#1E2024") (length 150)))
(body wires (shape (cable-shape loom)))
```

Ink proves, over every moment and not at samples, that each wire stays
within 0.02 mm of its length, inside its bend radius and clear of the
obstacles given. `ink require` lists the first as `cable:FILE:LINE/length`
with the tightest bend. Check the finished assembly over the motion with
`ink interfere --require-proven` as usual: where cables run close to each
other it can need a longer `--timeout`, and says incomplete until it has
it. Give each wire a body of its own to keep that, and the viewer, quick.
If the cable can't follow, the
model is refused, saying when and what length would do:

    cable length 100.0 mm is too short for its motion, from t = 0.4948:
    over t in [0, 1] the shortest clear layout found needs 120.5 mm (at t = 1)

Without a `(length MM)` it is cut to a little over the longest route of
the motion. A `(folded RADIUS)` ribbon doesn't follow: it is laid out once
and claimed to stay on its ports, which fails once the part moves.

A slider works the same way. Give a param that moves a port its
`(limits lo hi)`, and the viewer sweeps it live instead of rebuilding.

The language reference is `ink spec` ([docs/IR.md](IR.md)): how to write
claims, and what every field of an answer means.
[docs/guide/walkthrough.md](guide/walkthrough.md) follows one project from
the first request to a part ready to make, with every model and answer.
[docs/CORE.md](CORE.md) says what ink's answers promise.
