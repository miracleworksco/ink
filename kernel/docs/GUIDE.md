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

For local work, use the [full Ink runtime](../../runtime/README.md). Give
your agent these instructions in a new folder.

> Clone https://github.com/miracleworksco/ink and run
> `cargo build --manifest-path runtime/Cargo.toml --locked --release --features step --bin ink`
> from the checkout root with Rust 1.95 or newer. Add `runtime/target/release`
> to PATH. Run `ink require kernel/examples/frames.ink`, show me the result,
> then add `ink mcp` as a local stdio server.

You can design, simulate, verify, make drawings, export STEP and plan
purchases locally without an account. Search [Ink Parts](https://ink.parts)
with `ink parts`. Ink downloads missing catalog models as you use them and
caches them locally under [separate terms](https://inkbuild.com/terms).
Set `INK_OFFLINE=1` to use local and cached parts only. Live supplier
checks need an Ink account and your approval.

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
- **The parts it mates with**, by brand and model number. The agent can
  search Ink Parts for models based on the makers' published data.
  Check critical sizes against the datasheet.
- **Fits and tolerances** ("H8/f7", "±0.1 mm"). ink can check every size
  a tolerance allows.
- **How it moves**, and **how it will be made**: material, process and
  the process's limits.

Then ask the agent to list every size it chose that you didn't give.
Those choices are yours to check.

## 2. Look

Read the source to see how a design is built. For a picture, use
`ink render model.ink --out model.png` or MCP `ink_render`.
You can also request a cutaway or another pose.

For measurements and file requirements in one answer, run
`ink describe model.ink`. In MCP call `ink_run` with
`{"operation":"describe","input":{"file":"model.ink"}}`.

- The box encloses the model. Each face may be loose by up to
  `max_face_slack` mm. The estimated volume in mm³ sums the placed parts,
  counting any overlap twice. Read the bounds with the estimate.
- Features are hints from the construction. Centres are approximate.
  When the opening is uncertain, Ink reports the cutter shape.
  A missing hint does not rule out a feature. Genus and unresolved regions
  describe the mesh at the reported resolution. They can change with `--res`.
- `--target` selects geometry at one pose. The nested `require` result
  still covers the file’s claims. Read warnings even on a pass.
  No claims gives `nothing_to_check`. Use `ink check model.ink --stage proof`
  for the assembly.
- Add `--contacts` for distances and overlaps between all selected pairs.
  In MCP add `"contacts":true` to `input`. For one pair use
  `ink distance model.ink A B`.

### Match fidelity to the stage

- **Concept / living skeleton:** Explore geometry, linkages, and reach
  with fast moving skeletons and rough stand-ins tagged
  `(attr status "concept")`. Run only fast envelope and motion checks —
  never waste minutes on bolt-level interference or DFM for stand-ins.
- **Build-ready:** Once the layout is locked, swap stand-ins for real
  parts and fasteners from the catalog, ground every load path (zero floating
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

Each claim's row also carries the prover's own word, `status`: holds,
fails or unknown, the words `ink interfere` uses for each pair of parts.

**Exit codes follow the verdict.**

| Asked | 0 | 3 | 1 |
|---|---|---|---|
| for proof: `check` with `--stage proof`, `--cable-clearance`, `--brake-profile` or `--die-opening`, `require`, `interfere`, `print-check`, `verify` | `passed`, `passed_on_estimates` or `nothing_to_check` | `failed` or `incomplete` | an error |
| how work stands: `check`, `check --stage edit`, `inspect` | it could answer | some targets are `not_available` | an error |
| any other command | it could answer | some targets are `not_available` | an error |

`passed` means proven. Where some yes is only an estimate (a strength, a
motor's load), the verdict is `passed_on_estimates` and `estimated_yes` names
each: read its value and band before you rely on it. One
that leaves something out (a part with no rating, one value of `t`) is
`incomplete`.
With `--require-proven` an estimate does not count, nothing to prove is
`incomplete`, and `check` and `inspect` exit by their verdict too. What is
only not settled about the wiring fails no run: `wiring_not_proven_safe`
says it, and `all_yes` is still false. A wiring claim that says no fails.
`ink interfere` never takes an estimate for a proof.

### Check an assembly

**`ink check FILE --stage proof`** checks whether any two parts overlap
during the motion (`t-span`), whether a part is left loose, whether your
requirements hold and whether the screws fit. `blockers` says what is
wrong and where. `not_checked` names
the questions it leaves (how it goes together, making it, strength, what to
buy), with the command for each that one settles, every motor that no
requirement holds to its speed and torque, and what the design never
states: what moves or holds a joint, its travel and speed, whether one
that names its feet stands, and ratings nobody asks. The proof fails
where the motion asks such a motor for more than its maker says it
gives; where it does not, it says what the motor has in hand at its peak
load, on an estimate, or why it cannot tell. Whether a motor stays cool
is a requirement to write. `headline`, beside the verdict, names what was
not looked at. A design is checked when both are dealt with.

In a file with several assemblies, `--target NAME` asks it of one. `covered`
says which, whether anything is left open in it, and what of the file was not
checked. Such an answer is never `passed` and exits 3: it is of a part of the
file. The file's requirements are all asked either way.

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

The full Ink runtime also includes the following tools. Run
`ink capabilities --json` to see what your installation supports.

- **STEP** (`ink step export`) produces solids for other CAD software and
  reports how closely they match the model. For a modeled thread, choose
  a tap-drill bore (`--threads tap-drill`) or a major-diameter cylinder
  (`--threads nominal`). Check the thread callout on the drawing.
- **Shop drawings** (`ink drawing`) show dimensioned views, sections and
  hole callouts. Check each thread designation against the design. For a
  plain bore that needs tapping, supply the thread with `--thread`.
- **Print files** (`ink print`): G-code or a Bambu package sliced
  straight from the part, re-read and measured against it before it is
  written, with a report of overhangs, floating islands and thin walls.
- **Parts lists and buying** (`ink bom`, `ink buy plan`) use the parts'
  [attributes](IR.md#bodies) to list what to buy, make and print. Prices
  come from the catalog unless you request a live check. You review the
  order and pay the supplier yourself.

## What ink can't do yet

- **Machining toolpaths.** Ink can slice print files and export DXF
  profiles and STEP solids. Prepare CNC and laser toolpaths in CAM.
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

### Wiring

Let each part say where its pins are and what they do, `(port ...)`, and the
assembly what is wired to what, `(wiring ...)`. Ink hangs every wire from hold to
hold, round all the parts, gives each its place in the ties, and looks for faults
in the circuit. `ink spec --section Wiring` begins with a supply, a switch, a lamp
and a fan, whole, and `ink spec --section Ports` says what a part can say of its
pins. [A wired control box](../demos/control-box.ink) is a bigger one.

For one cable by itself, put a port at each end and say how it lies. `wire-bundle` and
`ribbon-cable` hold them to a route clear of the parts. `settle-wires` lets
them go, and finds where they come to rest:

```lisp
(import "std")
(fn socket (x y z exit) (cable-port (vec x y z) (vec exit 0 0) 4 (vec 0 1 0)))
(def bench (box-bounds -10 100 -30 40 -24 -20))
(def jumper (wire-bundle (socket 0 0 0 1) (socket 90 0 20 -1) bench
              1.25 .43 .2 10 (vec "#C82D26" "#1E2024" "#F5F2EA") (length 150)))
(def lead (settle-wires (vec (loose-wire (socket 0 20 0 1) (socket 90 20 0 -1) (fep-wire 24) (length 130)))
            (min bench (cable-shape jumper))))
(body wires (shape (cable-shape jumper)))
(body loose (shape (cable-shape lead)))
(def cuts (concat (cut-lengths jumper) (cut-lengths lead)))
```

`(length 150)` cuts every wire to a bought cable's length, its slack bowed
clear of the parts. One too short is refused, naming the shortest that lays
out. A port on a part that moves takes its cable with it, proven clear and in
one length over every moment. A ribbon in a tight box folds like a flat flex,
with `(folded 1mm)`.

All of it is in the reference: `ink spec --section "Routed wiring"` for
routes, bought lengths, folds and moving ports, `ink spec --section
"Holds"` for what clamps wires, and `ink spec --section "Loose wires"` for
clips, ties and ways round.

The language reference is `ink spec` ([docs/IR.md](IR.md)): how to write
claims, and what every field of an answer means.
[docs/guide/walkthrough.md](guide/walkthrough.md) follows one project from
the first request to a part ready to make, with every model and answer.
[docs/CORE.md](CORE.md) says what ink's answers promise.
