# Changes

## 0.3.10

The parts catalog and the `ink verify` and `ink bom` plugins ship with the bundled runtime. Building the standalone CLI from this repository leaves them out.

### Commands and compatibility

- **One command for each question about parts.** `ink distance FILE A B` takes its two parts as plain names, `--accuracy` for how closely its bounds meet, and `--min-clearance` to say whether they keep that far apart: closer fails, and what is not proven is unknown. `ink inspect` says each part's material, catalog part and whether it moves. `ink doctor` tests the arithmetic. `ink check --cable-clearance` takes `--target`. The old names `ink verify pair`, `info`, `cables` and `doctor` still answer, in the CLI and over MCP, and are no longer listed (`ink capabilities` has them under `old_names`). One answer changes: `ink verify pair` now judges an overlap by its depth, to its `--precision`, as `ink interfere` does, not by its volume. It says when one passes. Ask with `--precision press_fit`, or `ink distance --accuracy`, for a stricter answer.
- **One command for whether parts clash.** It is `ink interfere`, at rest and over a motion. `ink verify check`, `ink verify poses` and `ink-verify FILE` are gone, and each says what to type instead. They had provers of their own and could answer otherwise. A manifest's gates for static fit and poses are now one, `interfere`, whose fields are the command's options and whose answer is the command's.
  - **`ink interfere` looks to a micron**, at rest and over a motion, where it looked to 0.05 mm. `accuracy` says so, and `overlap_passed` how far one flat face may be pushed into another and still pass: 0.002 mm. Clashes of a few hundredths that used to pass now fail. `--accuracy` still sets it. A gap asked with `--min-clearance` passes only where it is proven, so it is still looked at to 0.05 mm, and `min_clearance` says so.
  - **Exit 0 means proven.** Where a part clashes, where time ran out, or where anything was left undecided, `ink interfere`, `ink verify report` and a manifest exit with something else: `interfere` exited 0 whatever it found, unless `--require-proven` was given. `verdict` says which.
  - **A screw in a thread of another pitch or hand is a clash**, whatever contact is declared and whenever in the motion it gets there (`contact_set_aside`). A mirrored screw is of the other hand. That holds for every place the motion or a ranged value can put the screw, and for a row of holes written as one. Where the part has a thread there that cannot be read, a contact excuses nothing of it: an overlap leaves the pair undecided, and says why.
  - **Faces that meet along an edge settle at once**, however they are turned: a tube on a hub with a sloped groove takes 16 ms, not 12 s, and a robot of imported parts under half the time. Where a search ends with a few cells too close to call, those alone are looked at more finely, so an answer no longer hangs on where its grid fell. An undecided pair says what stopped it, and names the widest of the allowances it reads and how many there are, not all of them.
  - `--no-contact-zones` asks of the solids alone. `depth_at` says where an overlap is deepest. `sources` says which files were read. Two parts on one slide, each with its own `(slide ...)`, are known to keep their place on each other.
  - `ink verify retention FILE` says what comes off when it is lifted, which was `verify check --require-retained`. `ink verify report FILE --report OUT.html` draws the answer as a page, and `.json` for the viewer. Loose parts are in `ink interfere`'s `loose`, and `ink check --stage proof` fails them.
  - Not carried over: `--precision` (use `--accuracy`), `--ignore A:B` and `--skip-fasteners` (declare the contact in the design with `(contact ...)`), lists of poses and joints swept by angle (write the motion with `t`, or range a parameter), and the hint to turn a hex by 30°.
- **One name for the shop.** `ink shop` is the user's shop profile. `ink bench`, which ran the same command, and its eight MCP operations are now old names: they still answer as they did and are no longer listed.
- **Help that agrees with itself.** `ink help wiring` covers loose wires beside routed ones. `ink help chain` gives the `(drive ...)` form `chain-drive` gives, not an older library's calls, and `ink help elevator` points to the catalog, not one maker's block. The guide tells wiring once, with one example, and leaves the rest to the reference.

### Design and wiring

- **Volts, amps and ohms.** Current is a base quantity, so a number can say `A`, `V`, `ohm`, `C`, `Ah`, `F` or `H`, with the usual `mA`, `kohm`, `mAh` and `uF`, wherever a unit goes: params, facts, ratings and claims. `(* 12V 2A)` is 24 W, `(/ 12V 2A)` is 6 ohm, `(* 2A 1h)` is 2 Ah, and `(+ 5V 2A)` is an error. A comparison in an expression is now held to one quantity too, `(< 5V 2A)` being an error, as is a power that has a unit or a root like `(sqrt 9V)` beside a value that has one. Converting between units no longer rounds what a proof reads: `(/ (* 1H 1A) 1s)` was proven under 1 V. `J` and `Wh` are read too. An energy and a torque are one quantity to ink, a force times a length, so its answers give an energy in N mm.
- **Loose wires that behave like wire.** `(settle-wires (vec (loose-wire a b (fep-wire 24) (length 130)) …) obstacles)` lets wires go and finds where they come to rest, by their weight and stiffness, on the parts and on each other. They find their own way round what is between their ends. Give a length or some spare, clips, ties and what each comes out of. FEP, PVC and silicone hook-up wire come by AWG, with their stiffness calculated and its range stated. Lengths are exact, and what is drawn is proven clear and within its bend, or refused with the wire and the place. `wire-bundle`, `ribbon-cable` and `route-path` are unchanged. A `hold` among a wire's options clamps it there: Ink settles it from hold to hold, gives every wire a place in the pack and joins the stretches into one wire. `(harness NAME CABLE …)` in an assembly makes a part of every wire, mount and tie. `(terminal NAME FRAME LEAD)` names a wire's end, and the bill says from where to where each one runs. `ink bom` cuts them from the reel: each wire by name, with metres per gauge and colour.
- **A loom is laid in one pull.** Wires between the same two holds settled row by row, each row on those before it, so in a tight turn or past a part a row could find its place taken. They now settle all together, and row by row only where that finds no rest. In a printer's electronics bay, 25 wires that took half a minute row by row take 3 s.
- **Flush cuts stop no wire.** A cut that ends flush with a part's face leaves a sheet there where the part's field reads 0 and nothing is made. Routed and loose wires near one were refused. Now they are shown to be clear of it. A real foil 0.002 mm thick still stops them.
- **Belts that run the way a real CoreXY's do.** `(drive ...)` took a belt's teeth to face into its loop. It now works out which way the belt runs round its wheels, the way it does not cross itself, so toothed wheels outside the loop with bearings inside, as on a CoreXY, need nothing said. Where both ways would run, `closure` says so, and `cw` or `ccw` at one wheel, `(pulley motor 20 cw)`, picks. A belt or chain that crosses itself both ways is refused. The solved drive gives each wheel's way.
- **Chains clamped to what they lift.** `(drive ...)` takes `(clamp PATH POINT)` on a roller chain as it does on a belt: one holds a loop by a pin (or `link`, by a link's middle), and one at each end makes an open chain of whole links from pin to pin, closed through what it carries. The chain follows the part, stays one body, and claims that it closes, meshes, seats and is held where it says. A wheel whose teeth are not at its part's origin says where, `(sprocket PATH TEETH FRAME)`, as a cable's sheave does. A held loop, belt or chain, now counts in its motor's effort however true its carriage runs: a few microns out of line used to leave its mass out, and the motor without a rating.
- **SplineXS pinions slide on.** The Kraken X60 and X44 are drawn with their shafts' real teeth, 0.740 mm at the pitch circle where they were 0.911, so a pinion, pulley or sprocket goes on with nothing to excuse. `ink verify check`, now `ink interfere`, took these bores' clearance for a press fit and passed any overlap of another catalog part up to 0.05 mm. It no longer does.

### Collision and clearance checks

- **A machine that crashes says so in seconds.** Over a motion, `ink interfere` and `ink check --stage proof` first look at every pair at the moments its parts come closest, and name each clash at once. Then they prove the far pairs clear, and take the hard ones last. A part that one frame holds and then another, a rope or a belt is boxed piece by piece in time, where one bearing in a gripper could take the whole time limit. A run that is stopped keeps every clash and proof it found, and lists the pairs left open nearest first (`seen_apart`). A pair that touches within the accuracy asked says so, and what to do.
- **How close is too close.** `ink interfere --min-clearance MM` asks every two parts to keep that far apart, over the whole motion, but where the file says they meet. `--keepout-box` and `--keepout-cyl` name volumes that parts must stay out of. What is not proven counts as undecided, never as clear. When an overlap passes because it is within the accuracy asked, the answer now says so. Every pair is looked at first and beside the others, so a design with hundreds of parts too close is answered in about the time its overlaps take.
- **A gap drawn as asked is said to be that.** Ask 0.2 mm of a rail block drawn with 0.2 mm of running clearance and no search can say yes or no. `ink interfere --min-clearance` ran to its time limit and said undecided. It now stops at once and says what to do: exactly at the 0.2 mm asked, never under 0.199, found at this moment; ask 0.199 to have it proven, or draw more room. Such pairs are counted apart, as `on_limit`. Gaps in motion are also proven faster and more often: a part's holes and ends that slide past the other cost no time, and a pin in a hole cut a little beyond its face is settled.
- **Parts drawn with arcs are checked beside the rest.** A pair that stands still and reads a tolerance (an arc drawn as chords has one) had a slower way of its own through `ink interfere`. It now goes the way every pair goes. In 50 s, a robot of 1,157 parts has 1,800 more of its pairs proven.
- **A rough offset stays rough when it is moved.** An `offset-shape` of a field not shown to be a distance is known only roughly, and answers that read it are estimates. Moved, scaled, mirrored or placed in an assembly, it lost that: two parts could pass by a contact zone that was not the size it said. It now keeps it everywhere.

### Manufacturing and fasteners

- **Can it be made: one check.** `ink verify dfm FILE --process 3d-print|cnc|sheet-metal|molded-plastic` decides it. `ink check --stage edit --dfm-process` now asks the same check, for any of the four, and `ink print-check` and `ink mesh --print-check` give its verdict beside the mesh's own measurements. Two answers change. Walls are measured, where the mesh checks passed them unmeasured: under one nozzle line (0.4 mm) fails, and under two warns, since it prints as a single weak line. A bridge longer than `--max-bridge` now warns, where they failed it: it prints, and may sag. `print-check` is no longer listed where `verify` is built in. An `ink` without `verify` answers from the mesh, as before.
- **Turned parts are judged as turned.** `ink verify dfm --process cnc` asks a lathe's questions of a part that says `(attr process "cnc-turn")`: is it round, does some tool you can buy get to every space in it, does the wall stand, can it be held. A space none gets to is named, with the nearest tool and what stops it. Flats and cross holes are named as a second operation. A milled part is no longer failed for a hole in its side: that is one more setup, a warning that says which. Metal walls from 0.5 to 1 mm, and plastic ones from 1 to 1.5, now warn where they failed. A modelled thread is recognised by its helix, declared or not. `ink check --dfm-process` takes `cnc-turn` and `cnc-mill` too. `--setups` still means only those setups.
- **No process given, no verdict.** `ink verify dfm` took a part that does not say how it is made for a milled one, and could bury a design in errors about its wires. It now lists such a part as not asked, and `ink check --stage proof` names it among what is left open. Say how with `(attr process ...)`. The only part there is to make is still judged as asked, and so is a filament's plastic for printing.
- **A key seat is no breakout.** `ink verify dfm --process cnc` read the round blind end of a key seat or a slot, open along its flat sides, as a bore breaking out through the part's side with a knife edge.
- **Thin washers read at their own size.** `ink verify fastener-fit` read a shim of 0.3 mm or less as 7.8 mm wide and 1 mm thick, and failed it for clashing with what is round it. It now measures halfway up the thickness the part's record gives.
- **One answer to what a screw is in, and whether it holds.** `ink verify fastener-fit`, `attachments`, `check --require-retained` and `draft-sequence` now read one measurement of each screw's thread. A screw that cuts its own thread as the model states holds for all four, where only the first saw it hold. A part joined to another only by a screw not known to hold is listed as unproven: it was called held, because the screw's head stood in its way. A thread is the screw's own when one turn of the screw puts it in every groove it meets, in all the parts it passes: a screw drawn a third of a turn round is no clash, and an M3x0.5 in a 0.52 mm pitch, an M5x0.8 in a #10-32 or a lid tapped out of line with its base is no fit. A bearing's bore, or a hole tighter than the screw's core, no longer counts as thread for having a contact stated.
- **A screw's thread is judged by its strength.** `ink verify fastener-fit` works out what the engaged thread holds before it strips and compares it with what the screw is rated for, in place of 1, 1.5 or 2 diameters by kind of material and 85% of a bought part's tap. A thread under one turn is an error. One weaker than its screw is a warning that names the screw to use, or a note with the load it holds where nothing better can be done. `--min-steel-ratio`, `--min-alum-ratio` and `--min-plastic-ratio` are gone. `std/materials.ink` gains the tensile strength of thirteen metals.

### Model loading

- **A model cannot fill memory with lists.** A few lines could keep list after list, or share one level after level until writing it out took all of a machine's memory. A load now holds at most 2.25 million list values at once and 50 MB of text and records, in lists at most 512 deep, at least ten times what any model in the catalog needs, and says so where a model passes it.

## 0.3.9

### Design and wiring

- **Cables that follow moving parts.** Put a port on a part that moves and a wire bundle, twisting ribbon or route flexes with it as one cable of one length. Ink proves over every moment of the motion, not at samples, that each wire stays within 0.02 mm of its length, inside its bend radius and clear of the obstacles given. A cable that cannot follow is refused with the moment and, where one works, a length that would do. A slider (a parameter with `limits`) that moves a port now sweeps live in the viewer instead of rebuilding.
- **Ribbons that fold.** `(ribbon-cable … (folded 1mm))` lays a flat flex as you would by hand: bent only about its width and folded flat over 45° creases, with no twist. The ports decide whether it takes no fold, one or two. The length counts every fold, and the strip is kept clear of obstacles and of itself. Folded ribbons do not follow a moving port.
- **Flat in the connector.** A twisting ribbon now keeps the lead inside each connector flat and twists only between them. A turned ribbon with no straight to twist along is refused.
- **Stated fits.** `(relate INSERT PART (heat-set SPEC))` and `(relate SCREW PART (self-tapped D HOLE-D))` let `ink interfere` allow just the bite of a heat-set insert's knurl or of a screw that cuts its own thread. An insert in an undrilled hole, or either part off its axis, still overlaps.
- **Materials.** `acrylic` (`pmma`), `pa12` and `pa66` load by name. `nylon` could be any of three materials, so it now warns with their names instead of stopping the load.
- **Construction records (opt-in).** `ink inspect FILE --construction` returns how each shape was built as structured JSON: primitives, profiles, transforms, booleans, cables, threads and materials. Rust callers get the same from `ink_lang::construction`. Shapes it cannot describe exactly are marked opaque.
- **What a model may read.** Files a model names must be regular files of at most 16 MiB (256 MiB for a mesh or font), and a list it builds holds at most a million elements. `read-json` and `import-stl` now search the library folders as imports do. A folder marked as a published project reads only its own files and those libraries.

### Verification

- **One check, and what it leaves.** `ink check FILE --stage proof` now lists in `not_checked` the questions it did not answer, each with the command that settles it or the reason there is none. `ink --help` opens with the same questions.
- **Overlaps explained.** `ink interfere` says how deep an overlap a declared contact hides, names contacts that hold nothing, and for a failing pair gives a straight move proven to part them, where it finds one.
- **Faster motion proofs.** On one 56-instance assembly, continuous interference over a 45° sweep fell from 276 s to 84 s, with the same results. `--timeout` is now respected while a proof is being prepared. Parts that ride the same ranged travel can be proven clear even where they touch.
- **Joints.** A joint that wraps a whole turn is no longer reported as a jump, and position limits are judged on the values a joint actually takes.

### Meshes and printing

- **Folded faces fixed.** Meshing could fold two neighboring triangles flat onto each other at a re-entrant corner, and rounding could do the same to an STL placed far from the origin. Both are fixed, and sharp creases are kept. `ink mesh` and `ink print-check` now report any fold they still find.
- **Bridges are not overhangs.** `ink print-check` passes a flat ceiling held at both ends, up to `--max-bridge` (15 mm by default, 0 for none), and lists it under `bridges`. Ledges, slit or sloping roofs and round hole crowns still fail.
- `ink render --no-labels` leaves the view names off a picture.

### Simulation

- **Magnetics.** `(magnetics …)` and `ink magnetics` give the field of permanent magnets and coils, how even and well aligned it is over a region, and the forces between them. There is no mesh to choose. Claims are decided on error bounds, and one that cannot be bounded is not settled. Iron and steel are not modeled, so do not rely on it near either. Start with the [bias-field example](../sim/examples/bias-stage.ink).
- **Failed solves are errors.** `ink solve` and `ink topology` now exit 1 with the reason when a solve does not converge.

### Viewer and live engine

- **Large models open sooner.** Each still body shows at once as a coarse stand-in and is refined in the background. On an RTX 3080, a printer with 238 fitted bodies showed its first picture in 5.0 s instead of 27.8 s, and its motion played at 59 frames a second instead of 28. The longest single GPU submission in that first picture fell from 2.2 s to 0.2 s. Long submissions can make a driver reset the GPU.
- **Zoom where you point.** In the browser viewer, the wheel, a trackpad pinch and Safari's gestures zoom at the pointer. You can zoom back out to the whole scene after focusing a part, Shift-scroll pans, and clicks and measurements pass through ghosted parts to the solid behind.
- **OpenGL.** Shaders now compile one at a time. On a slow driver, parallel compiles could queue past a 6-second lock limit and crash the viewer.
- **A smaller engine.** `engine/` is now two crates, `ink-engine` and `ink-bin`. The unused `ink-agent` and `ink-app-core` crates are gone. The HTTP, event-stream, MCP and command-line interfaces are unchanged.

### Research

- **Ink Silicon (public alpha).** [research/silicon](../research/silicon/README.md) holds analog and mixed-signal chip blocks on the open SKY130A process, checked from schematic to extracted layout. It runs locally with Docker and is not part of the default `ink` binary. Nothing in it has been fabricated.

## 0.3.8

### Design, wiring and live controls

- **Bought cables at their real length.** Give a wire bundle, ribbon or route a fixed length, as in `(ribbon-cable … (length 150mm))`, and Ink cuts every wire to it, measured pin centre to pin centre. The slack bows out in 3D as a chain of tangent arcs, so the length is exact by construction. It settles to the least bending and twist, stays within the bend radius and is pushed clear of obstacles. A length that is too short is refused with the shortest length that does route (`cable length 90.0 mm is too short: the shortest clear route found needs 100.4 mm`). Leave the length out and routing is unchanged.
- **Cables in tighter places.** Routes can now leave open-top boxes, connect pin rows that are turned or face each other, and end on moving parts. A new claim checks that each end stays on its port throughout the motion.
- **Parameter limits and live sliders.** `(param wall 2mm (limits 1.2mm 4mm))` refuses values outside the range, whether they come from overrides, imports or `cases`, including both ends of a range. `ink check` reports each parameter's limits, how it can update live, and where it is defined. When the kernel can prove the geometry stays valid across a parameter's whole range, the viewer and live engine sweep it the way the timeline plays motion, with no rebuild (engine `POST /params` and `/params/sweep`). Otherwise they fall back to a fast rebuild and say why.
- **Viewer.** Formula shader text is now identical across whole rebuilds, so the browser no longer recompiles every shader after an edit. In one large model, this removed 4.8 MB of shader code and 0.96–1.35 s of compile time. Default `ink render` no longer drops a thin routed ribbon whose bounds overstate its size.

### Verification

- **Racks, rails and wheels.** A rack is judged by its teeth, so a pinion that runs off the end or into a toothless gap is caught. `(relate CARRIAGE RAIL (rail-guide))` checks that a carriage stays on its rail and in line with it throughout the motion. Each belt or chain wheel is checked against its real shape all the way around the arc the member wraps, so one good contact can no longer stand in for the rest.
- **No pass on what was not shown.** Press-brake checks fail a U-channel that no die can form and a punch nose wider than the drawn inside radius. A joint that jumps between the moments searched is reported (`joint 'root/a' jumps by 90 degrees at t = 0.5`), not passed. Claims that read an inexact `offset-shape` are now estimated at the moment, span and parameter values asked, not at load values. A moving part inside a cable guide is no longer hidden from the cable-clearance check.

### Parts and manufacturing tools

These highlights cover optional tools and parts available separately from the core source release.

- **Fixed-length cables you can buy.** New catalog parts include Molex Premo-Flex FFC jumpers (15 and 22 conductors, 102–305 mm) and JST GH pre-crimped leads. Each comes from a dated DigiKey listing. A finished cable is bought by the piece at the shortest listed length that covers the run. A run longer than every listed length is held rather than spliced. Cut-to-order MISUMI extrusions get real part numbers for each cut. A cut off MISUMI's 0.5 mm step or outside 50–4000 mm stays a quote and gives the reason.
- **Honest slicing.** Without supports, a flat ledge or a finger hanging off a bridge now fails `--verify` instead of slicing "verified". With `--supports`, every ledge must be held up where it hangs farthest. The printed CoreXY motor mounts and all eleven printed parts of the Voron reference now slice without supports.
- **STEP and drawings.** STEP verification now catches a missing hole down to Ø0.5 mm or a missing 0.1 mm chamfer where Ink's own mesh is coarse. Earlier versions could pass both. Racks and lead-screw steppers from std now export. Drawings check each thread against its bore and cut narrow DXF slits finer, or refuse them.
- **Faster verification.** Cold runs of the verification tool on a reference assembly were 1.85× faster at the median, with unchanged results.
- **Electrical checks.** Mains clearance now covers unnamed and fused live copper. Reversed supplies fail, and flyback diode polarity must be proven from the board. Each fuse is checked against the wire it protects. Exports are byte-identical across runs. Over MCP, agents can run `simulate` and `catalog-board`.

### Desktop

- A featured six-axis camera cable harness starter (Kestrel) opens with its motion playing and all six sliders live. Its three stock-length cables are priced, and nothing needs to be cut or spliced.
- The model, camera, Measure points and selection stay on screen while the same file rebuilds. Verdicts arrive 0.7–0.9 s sooner when you reload the scene already on screen. Each bundled example opens as your own writable copy, so updates cannot wipe your edits.
- Windows finds installed slicers and ffmpeg, and cancelling a job stops its whole process tree. Labs settings now link to Workflows.

## 0.3.7

Versions 0.3.5 and 0.3.6 were desktop-only releases. Both shipped with Ink 0.3.4.

### Design and inspect

- **Faster meshes and measurements.** Ink spreads more work across CPU cores. Across ten assemblies, the average speedups were 1.52× for STL export, 1.62× for 3MF export and 1.51× for evaluating ten points. All ten meshes stayed watertight in both formats, with unchanged measured deviation.
- **Less memory and deterministic Apple Metal frames.** The viewer stops subdividing painted surfaces when it can prove that smaller regions will not simplify the paint (cutting one stress case from 12.05 s / 6,257 MiB to 0.09 s / 32 MiB), cuts peak viewer memory roughly in half on large assemblies (3.57 GB to 1.72 GB), and fixes a 2-pixel raymarching nondeterminism on Apple M4 Metal 4.
- **Wiring and checks.** Route wire bundles and ribbon cables around obstacles. Move the second board in the [controller example](demos/controller.ink) and Ink recalculates all eleven cut lengths. Run `ink check model.ink --cable-clearance 4` to check for a 4 mm gap around cable jackets at the current pose. Threaded screws on moving carriages now pass continuous interference proofs, blind-thread contact stops at the end of the thread, and load-time validation catches multi-entry thread strings cleanly.
- **Simulation.** Heat, vibration and buckling studies reuse work across time steps or mesh refinements. Rendering also uses multiple CPU cores.

### Parts and manufacturing tools

These highlights cover optional tools and parts available separately from the core source release.

- **Off-the-shelf hardware.** Place motors, rails, pulleys and fans using their mounting points. New parts include LAPP cable glands, WAGO and Phoenix Contact rail stops, Omron proximity sensors, an SMC elbow fitting, Mean Well 24 V supplies, a MISUMI shaft coupling, E-Switch panel controls, LDO steppers, Keenovo bed heaters, a Sunon 4010 fan, and Octopus Pro and DM542T boards.
- **Verified STEP.** Export the Raspberry Pi 5, Pico 2, Teensy 4.1, WAGO 249-116, and standard pointed drill holes (cylinder plus conical surface) as analytic AP242 solids. With freeform surfaces enabled, a complete DIN-rail controller exported as 57 closed solids within 0.002 mm of the model, and a 300-instance CoreXY machine averaged 64.9 seconds to export and verify all 572 solids.
- **Shop drawings.** Regenerating an industrial control cabinet's drawings took 6.76 seconds instead of 65.02 seconds with a warm cache (9.6× faster), and flush-seam sections run roughly 60× faster. Off-grid retries cover 45° chamfers and R1 cutouts without relaxing blind-slit refusals, broken-through holes and hub/edge threads are flagged, and sheet-metal checks distinguish a measured tool collision from an unresolved clearance.
- **Ordering and printing.** Reprice a saved bill of materials for a batch using pack sizes, minimum orders and volume discounts, with surface-area shell-plus-infill print-weight estimates. Dual-nozzle and single-nozzle slicing verify walls, holes, and unsupported mid-air starts, with `--orient auto` rotating parts onto a clean build face.
- **Electrical protection and circuit boards.** Check fuse ratings, MOSFET switching limits, flyback diodes, per-load relay protection, drill clearances, silkscreen over copper, differential-pair return paths, and thermal pads. Board builds produce repeatable digests, exports reuse and snapshot the checked board, and electrical checks gate fabrication export with segment coordinates and per-pin current budgets.
- **Agents.** Ask for help over MCP to discover available operations. Agents can use saved hardware contracts, import boards and select a press-brake profile for sheet-metal checks.

### Desktop and sharing

- Smoother CAD mouse orbit/pan and parameter sliders, coupled joint sliders, perspective/orthographic toggle (`P`), clean PNG capture without UI chrome, and interactive browser share links.
- Narrow panels keep drawing controls and simulation results legible, exploded views refresh after reassembly, cancelling a job stops its background tools on macOS and Linux, and late previews cannot overwrite newer ones.

### Reference designs

- **Commercial hardware.** All 20 reference assemblies pass their stricter design, bearing-seat, and fastener-engagement checks.

## 0.3.4

- **macOS project path checks.** `ink-agent` now resolves symlinked ancestors such as `/var` pointing to `/private/var` on macOS when checking whether an absolute path stays inside the project. It still rejects dangling links and symlinks that escape the project.
- **Dependency maintenance.** Updated the lockfiles to replace the yanked `serde` 1.0.229 release so `cargo install --locked` runs without yanked-crate warnings.

## 0.3.3

- **OpenGL and GLES viewer fix.** The viewer now keeps a scene's geometry overflow texture a true 2D texture array on every backend. On OpenGL and GLES, a single-layer overflow texture read back as all zeros, so large scenes could render empty across the geometry chunk boundary. Native and WebGPU now allocate at least two layers, and a GPU test checks exact reads across both single-layer and multi-layer overflow.
- **Snapshots on Apple Metal.** A snapshot now adopts a finished Proving shader before its first sample, then keeps that shader for the rest of the picture. Before, snapshot-only callers held the Sampling shader forever, and on an Apple M4 a snapshot could time out after 120 seconds.
- **Built-in tools find the catalog.** A tool built into `ink`, such as `ink engine`, now gets the catalog `ink` finds beside its binary as `INK_PATH` when none is set, as an external plugin already did.
- **macOS Clippy.** A test-only field in `ink-app-core` is now compiled only for the Linux tests that read it, so Clippy is clean on macOS.

## 0.3.2

- **Open-source 3D viewer and live engine (MIT).** The repository now includes `viewport/`, the wgpu 3D viewer with its WebGPU web player, and `engine/`, the live engine that serves it over HTTP, server-sent events and MCP, with its app core, agent side and schema. Building `engine/` gives you an `ink` binary with `ink engine` built in.
- **Deterministic raymarching and faster heavy-body frames.** Snapshots are now byte-identical from run to run on native and WebGPU. Box subdivision no longer depends on how the frame is split into bands, concurrent hits no longer shorten a ray's step span, and shader swaps wait until a snapshot finishes. Background refits now fit clear and heavy bodies first, which cuts the first resting frame of a full robot from 31.2 s to under 0.1 s on an NVIDIA L4.
- **Reliability.** `ink engine` now exits within about 2 seconds when its parent closes, even with open event streams or model loads still running.

## 0.3.1

- **Meshing and simulation.** Meshing and rendering the filleted benchmark parts uses 9 to 18% fewer CPU instructions with byte-identical output. FEA solves with pins and rollers run up to 17% faster. Convection films now need about a third of the peak memory on the heat sink example (0.45 GB, down from 1.25 GB). The everyday CPU simulation tests run 15% faster.
- **Belt drives.** Ink reports wrap angles and teeth in mesh. Use `belt-loop-solve` to estimate the idler position that closes a belt loop using the exact slope of its length curve.
- **Assemblies and flow.** `(swap INSTANCE CHILD)` replaces one placed part and keeps its motion, actuators and speed limits. `ink flow FILE --setup` previews the lattice, ports and warnings in about a second without advancing the simulation.
- **CI and reliability.** Simulation checks now scale to four-core runners. Pushes to the project's main branch and release tags use Blacksmith. Pull requests and forks use free GitHub runners. We fixed a build-order bug and stopped parallel tests from clearing each other's cached imports.
- **Examples.** The shorter README shows seven refreshed studio demos, including a planetary gearhead, a walking linkage, a cutaway gyroid heat exchanger, a speaker grille, two pick-and-place clearance checks and a PCB enclosure.

## 0.3.0

Ink 0.3.0 is the first release with GPU fluid flow, chains, cables, timing belts and the full simulation stack. An agent can design a mechanism, prove clearance through its motion, estimate the forces it needs and export parts to make.

### Drives and assemblies

- **Roller chains.** Ink draws each link, checks for a whole number of links and verifies sprocket geometry, engagement and wrap. On inkbuild.com, `ink bom` counts the links and connecting link. Standard sizes span ANSI #25–#60 and ISO 04B–10B.
- **3D cables.** Route wire rope or cord over sheaves, capstans and fairleads on different axes. Ink reports cut length and checks length through the motion, bend radius, fleet angle and capstan grip.
- **Timing belts.** One drive definition builds the belt, couples its spans and turns free pulleys. Ink checks tooth count and engagement for closed loops and cut length for open runs. The standard library includes GT2 and HTD profiles.
- **Assembly tools.** Offset and mirror frames, drill matching bolt patterns, check thread compatibility and share loads across parallel paths. Sheet metal gains tabs, lances, hems and per-bend K-factors.

### Simulation on the design itself

- **Meshless FEA.** Finite cells sample the implicit solid for stress, deflection, buckling, vibration modes and steady or transient heat. Refine around a fillet or use a solved field to vary a lattice. Study claims compare three grids to estimate numerical uncertainty.
- **Fluid flow and heat.** `ink flow` solves incompressible flow and conjugate heat transfer by lattice Boltzmann on Vulkan and Metal GPUs or the CPU via lavapipe. Compare port pressures, flow rates, drag and temperatures across lattice placements and resolutions.
- **Topology optimization.** Find a stiff layout for a set of supports and loads within a material budget.
- **Inverse dynamics.** Compute joint reactions, speeds and actuator effort along a motion and check motor, gearbox and bearing ratings. Closed linkages, tension bounds, coaxial couplings and torque sharing across parallel planets cover more drivetrains.

### Checks and manufacturing

- **Continuous motion.** Clearance and interference checks can prove a full interval or return a point and time for a clash. Proofs now cover more flush contacts, angled faces, periodic teeth and rotated coaxial parts. Timed-out requirements report `stopped`, and partial ratings checks say `INCOMPLETE`.
- **Printability.** `ink print-check` uses exact surface normals from the field for overhang angles. A curved 45° chamfer passes at the limit while steeper slopes and unsupported hole roofs still get flagged.
- **Exports.** DXF sections preserve sharp corners and report inward and outward deviations for each loop. Painted GLB and 3MF meshes stay watertight across colour boundaries.
- **Soundness.** Requirements report bounds around mass estimates. Accepted fastener contacts retain their overlap evidence, and a disjointness check still tests the bare solids. Disk caches verify 128-bit checksums.

### Agent tools

- **MCP 2.0.** `ink mcp` supports the 2026-07-28 protocol and 2025-11-25 clients. Choose a compact default tool set, two minimal tools or a typed tool per command. Slow checks run as cancellable tasks. Connection instructions shrink from 5.2 KB to 0.6 KB.
- **Shop memory.** `ink shop` saves machines, stock, suppliers and preferences in Markdown, with project overrides and starter profiles.
- **Installation and extensions.** `ink doctor` diagnoses setup problems and suggests fixes. `ink plugins` manages commands available through the CLI, language reference and MCP.
- **Rendering.** `ink render` defaults to studio lighting. Choose a moment, isolate instances or turn on diagnostics for unresolved regions.

### Performance on measured designs

- Evaluating 1,155 targets at three points on a robot fell from **70 s to 3.3 s**. Batched motion evaluation ran up to **13.2× faster**.
- Parallel bounds checks ran up to **52× faster** on multi-part claims. On a 1,081-pair CoreXY interference check, all pairs resolved within the 60 s budget that previously left 39 undecided.
- End-to-end finite element solves ran **1.74–2.39× faster**. Cold study setup fell from 6.4 s to 0.55 s on a bracket and from 43 s to 21 s on a truss bridge.
- Peak memory for a robot’s dynamics requirements fell from **29.9 GB to 5.0 GB**. Reusing an MCP worker sped up repeated checks by **1.8–3.5×** across three designs.

## 0.2.2

### New
- **`ink print-check`** checks an FDM print mesh for bed contact, steep overhangs, mid-air islands, and unbridged holes in ~35 ms and returns a single `printable` verdict (with `--max-overhang`, `--layer-height`, and `--bead-width`).
- **`ink render --highlight-overhangs`** highlights steep overhangs in red and swaps the top view for an underside view; renders also get studio lighting, ambient occlusion, and smoother edges.
- **Tolerance-based printability & cavity claims:** `overhangs`, `unbridged`, `unbridged-along`, and `cavities` now decide within each claim's `accuracy` instead of demanding exact zeros, settling flush seams, cones, countersinks, and rotated walls cleanly, with concrete failure witnesses.
- **`ink solve --setup`** (and MCP `"setup": true`) runs study setup without solving, caches setups, and returns support reactions right away when a matching solve is already cached (~0.1 s instead of 6.5 s on a multi-part arm).
- **Local mesh refinement:** `(refine field h)` lets a simulation study request finer cells around a feature like a fillet.
- **CLI & stdlib quality of life:** repeatable `--name` on `ink check` / `ink require`, `-o FILE` short flag, repeatable `--hide NAME` and `--clean` on `ink render`, `extrude-z-chamfer-ends` in `std`, right-to-left Hebrew/Arabic lettering, and source file fingerprints in `ink check` JSON.

### Faster
- **Assembly checks (`ink check`):** 2.8× faster on multi-instance assemblies by surveying each distinct part once (13.1 s → 4.6 s on a 292-body swerve module).
- **Swept-surface renders:** 1.6×–2.6× faster with half the CPU instructions (`examples/curves.ink` 13.2 s → ~5 s; swept pipe 1.85 s → 1.14 s).
- **Outline lettering:** 2.5× faster `require` (`examples/nameplate.ink` 8.2 s → 3.2 s) and ~1.35× faster renders.
- **Simulation holds & corners:** ~10× fewer solver iterations on holds ending just short of a part face (eliminating artificial edge stiffening), and >2× faster cold sharp-corner surveys on the truss bridge.
- **STL grids & extrusions:** up to 2× faster dense STL distance grids (byte-identical), ~4× faster constant-span extrusion thickness, and reused kinematics across dynamics ratings.

### Fixed
- **Simulation soundness:** detect thin union branches missed by FEM samples; weight buckling search starts by occupancy and compressive strain (recovering the real mode on fine helical-spring grids); separate singular sharp-corner stress from the rest of the part; keep loads on held material from moving adjacent free material; fix off-axis layered materials.
- **Drivetrains & motion:** chain planetary stage losses properly, compute carrier-frame friction, bound shared-coordinate drives, recognize skewed-axis spinners and belt gantries, remove spurious clamp velocity jumps, and pin motion failures to the exact drive period.
- **Kernel & CLI:** always report why overflow/underflow/cancellation value claims cannot decide (while ignoring untaken `select` branches), keep flat faces flat during mesh simplification, enforce `--timeout` on `ink interfere` / `ink require`, and fix twist-overflow bounds, distant thin-wall thickness, and degenerate STL sliver NaNs.

## 0.2.1

**A bridge over walls at an angle holds.** `unbridged` and
`unbridged-along` can now read a roof over upright walls at any angle to x
and y (a slanted channel, a closed channel turned with `rotate-z`) using an
exact polynomial roof certificate, so one bridged along the directions
asked holds, where before only a failure could be shown. `unbridged-along`
holds only by bridges along its own direction: a roof of boxes no longer
passes it by a bridge along x or y, and diagonal directions no longer pass
when folded-constant rounding loses an edge.

**`ink require` names the parts that touch nothing.** Where it checks
the parts' placement at the start of the motion, it names each group of
parts no other part comes within 1 mm of, and no relation joins
(`LOOSE`; `placement.loose`): a plate lifted off its standoffs, a lid
whose hinge pin was deleted. It changes no verdict.

**Every simulation prints a setup receipt.** Finite-element studies now
record their boundary conditions, loads, material properties, and mesh
settings alongside the answer, so a silent setup mistake is visible on the
first read.

**Stricter FEA and dynamics soundness.** Studies refuse to settle when a
thin needle, material film on a graded field, thin foil dropped as slivers,
or material missed beside a seen face could change the answer; inverse
dynamics and ratings bound carried and published mass uncertainties
through the equations rather than using point estimates alone, and zero-
inertia rows no longer blow up on floating-point rounding.

**Cavity proofs decide placed CAD parts.** `voids` now follows each term's
air individually across faces written twice and waits past an eighth of
its budget before trusting an early forecast, proving 0 voids on placed
bearings and toothed gears that previously stalled.

**Faster checks and motion analysis.** Link-by-link swept boxes and
pipelined moving-pair checks speed up `ink interfere` up to 10–22× on
large assemblies; `ink require` ratings runs are 2–3× faster via cached
lookups and factored mass-uncertainty perturbations; cold STL grid
sampling is ~3× faster; and `ink-core` tape compilation and gradient
evaluation are 22–48% cheaper with identical results.

## 0.2.0

### Upgrading a 0.1 file

Each line is a change that stops a 0.1 file loading or changes what an
answer means, the message 0.2 gives, and the fix. The messages are quoted
as `ink require FILE --plain` prints them.

**`assert` is `require`.** The form is the same; only the word changed.

    a.ink:3: `assert` is now `require`
      write (require big (volume (shape-of b) > 500)): the form is the same, only the word changed

**`ink assert` is `ink require`.** One command asks every requirement,
the ones a joint's limits and a relation make included. Separate
`ink-require` programs, where a build had them, are this command too.

    unknown command 'assert'
    `ink assert` is now `ink require`: the same file, with (assert ...) written (require ...)

**A number that is not a length says its unit.** A bare number is a
length in mm (an area, a volume), a pure number, or an angle in degrees
where a pose is taken. A mass, a force, a torque, a time, a speed, a
pressure, a temperature and the rest say theirs: `(attr mass 12g)`,
`(gravity 0 0 -9.81m/s2)`, `(t-span 0 2s)`, `(speed-limits -10mm/s
10mm/s)`, `(elastic (E 200GPa))`. A bare 0 stands. A value worked out
says it by a product: `(* 1g (get spec "mass-g"))`.

    a.ink:3: attr mass takes a mass, and 12 is a bare number: say its unit (12g, if it is in g)
      a bare number is a length in mm or a pure number; a mass says its unit: g mg kg lb oz
    a.ink:2: gravity takes an acceleration, and -9.81 is a bare number: say its unit (-9.81m/s2, if it is in m/s2)
    a.ink:2: t-span takes a time, and 2 is a bare number: say its unit (2s, if it is in s)
    a.ink:3: speed-limits takes a speed, and -10 is a bare number: say its unit (-10mm/s, if it is in mm/s)
    a.ink:3: E takes a pressure or stress, and 1000000 is a bare number: say its unit (1000000MPa, if it is in MPa)

**What the model works out says its unit.** `(reaction PATH)` gives
forces and torques, `(tension A B)` forces and
`(effort-rms PATH)` a torque or a force, where 0.1 gave bare numbers a
design typed the unit of (`(* 1N (nth r 2))`). That product is now a
force times a force; drop it. What a model number is compared with says
its unit, and so does a load handed to std's bearing, carriage and belt
helpers, which read their records' ratings in newtons themselves.

    a.ink:13: '-' takes values of one quantity, but a torque worked out at a.ink:13 is a torque and 330 is a bare number: say its unit (330N*mm, if it is in N*mm)

A bare number beside such a quantity in a sum is refused the same way
(`(- t 300)` beside a time, `(+ p 0.2)` beside a pressure), and so is a
bare value given to a param whose default is one (`--param m=50` where
`(param m 5g)`: write `m=50g`).

    a.ink:3: '-' takes values of one quantity, but a time worked out at a.ink:3 is a time and 300 is a bare number: say its unit (300s, if it is in s)
    param m is written 5g; give m=50 a unit

The message offers the unit 0.1 read the number in. If the number was
meant in another, write that one: 0.1 read it wrong.

**`t` is seconds, and a motion is written with units.** A joint's drive
is an angle (a turn) or a length (a slide). A number times `t` is a time,
so say the rate: `(* 360deg/s t)`, `(* 20mm/s t)`. A time is taken from
`t` with its unit, `(- t 0.3s)`; a share of a time is a pure number, `(/ t
0.5s)`. A formula that works in bare numbers takes `t` out as its number
of seconds: `(/ t 1s)`.

    a.ink:4: a turn's drive takes an angle (deg), and (* 360 t) is a time (its t is written at a.ink:4)
      t is in seconds, so a number times t is a time: say the rate's unit, (* 360deg/s t), or the travel's, (* 90deg (/ t 0.5s))

**A sine takes an angle, not a time.** `(sin (* pi t))` was radians a
second: write `(sin (* 180deg/s t))`.

    a.ink:4: 'sin' takes an angle, and (* pi t) is a time: t is in seconds, so say how fast the angle turns
      write the rate with its unit, (sin (* 180deg/s t)) or (sin (* 2rad/s t)); a bare number here was radians a second

**Angles are `deg` and `rad`.** `30deg` and `1.2rad` are numbers with a
unit, which 0.1 refused. A sine converts one: `(sin 30deg)` is 0.5. A
bare number is read as it was: degrees where a pose is taken (`rotate-z`,
a turn), radians in `sin`, `cos` and `tan`, so `(sin 30)` is still -0.988.
The warning that a sine's number "looks like degrees" is gone. A turning
rate is `deg/s`, `rpm` or `rad/s`, a turning acceleration `deg/s2` or
`rad/s2`, and `std`'s profile takes them: `(trapezoid-position t
9000deg/s2 1800deg/s 4500deg)`.

**`(solve ...)`, `(optimize ...)` and `ink optimize` are gone**, until
the constraint solver and optimiser return as a package. Give the value
as a `param` and state what it must meet as a `require`. (`ink solve`,
which runs a study, stays.)

    a.ink:3: unknown top-level form 'solve'
      (solve ...) left in 0.2: the constraint solver and optimiser return as a package. Until then give the value as a param and state what it must meet as a (require ...)
    unknown command 'optimize'
    `ink optimize` left in 0.2 with (solve ...) and (optimize ...): the constraint solver and optimiser return as a package

**A yes says what it covers.** `ink require` exits 0 only where every
requirement is yes over everything it reads; 3 where one is no, unknown,
or yes over part of it; 1 on an error. A requirement that reads `t` in a
file with no `(t-span)` is asked at one moment and says so:

    clear: YES, proven, at one value of t  (a.ink:4)
      note: asked at t = 0 only: it reads t, and no (t-span) covers it

and the file is not all yes (exit 3). Add the span the motion runs over.
`(require NAME (within-ratings PATH))` says the parts under PATH it found
no rating for (`NOT COVERED`) and what it assumed (`ASSUMING`), and
every answer over a design's parts says first what it checked of where
they sit (`PLACEMENT`: no clash at the start, and what `ink interfere`
and a picture are still owed): below.

**A yes over a motion covers what lies between the moments read.** An
answer read at moments of the motion (`YES, estimated, at 17 values of
t`) was a yes wherever every moment passed, whatever happened between two
of them. Now each step between two moments is asked too, with `t` ranged
over that step alone; a clash found there is a no, and a step nothing
shows is not settled, saying where (exit 3). The same holds of
`ink interfere`'s moving pairs, of a study whose load the model works
out (read at the model's own steps, which follow how fast its loads
change, not at even ones), and of an estimate's condition
(`estimate-when`), which is shown over every moment its value is read at.
A file whose parts pass through each other between two moments, or whose
load swings faster than it was sampled, changes its answer; an
`overlaps` that holds through a motion (a pin that stays in its hole) is
now proven, by a point that stays in both. A `touches` over a motion
whose shapes move is not settled: claim a clearance or an overlap.

    clear: NO, proven, at every value of t  (a.ink:7)

    on: not settled: a source could not decide  (a.ink:5)
      note: not settled between the moments read, over t 0 to 10: what it reads may move further within a step than the room the claim has at the moments. A yes at the moments says nothing of what lies between them there: ask a shorter span (--t-span A:B), or slow what changes. A contact found at one moment says nothing of the next, so no step between them is shown: claim what can hold at every moment (a clearance, an overlap, disjoint, a value), or ask it at rest with why the motion can't change it

**A polygon is built within an allowance of the one written.** Every
`polygon` is one construction, which may be off the profile written by
its allowance (a ten-millionth of its points' box). A claim decided
within that of it is not settled, never read the wrong way: a point
exactly on a drawn corner or edge, a fit closer than the allowance at
an accuracy finer than it. Claim a point a little inside, or at an
accuracy coarser than the allowance.

    corner-in: not settled: a source could not decide  (a.ink:3)
      note: it reads a shape built within an allowance of the one written (polygon allowance 0 0.000000 within 0.000004), a bound on how far the shape built may be from it. It neither holds at every value in that band nor fails at every one, or it reads the band through a solve, which carries none

**A drafted polygon whose section changes within its span is refused.**
Walls that lean in until they meet, an edge drafted until it vanishes,
or a round that shrinks to nothing within z0..z1 are refused, saying
where. Draft it over the span where its section keeps its edges, and
write what lies beyond as its own shape (a polygon over the next span,
or the closed end as a cap).

    b.ink:2: the polygon's edge from (10, 0) (point 2) to (10, 1) (point 3): its corners' rounds overlap, or its walls cross, at z = 2.8356409098088546

**The least time is held back.** 0.2 leaves it out until it decides
claims: a `(least-time ...)` value and `ink effort --least-time` are
refused, saying so.

    a.ink:3: (least-time ...) is not in this release of ink: the least time to run a path within its actuators' limits is held back until it is ready to rely on

**Flow is held back.** 0.2 leaves flow (lattice Boltzmann on the GPU,
with conjugate heat) out until it is ready to rely on: a `(flow ...)` form
and `ink flow` are refused, saying so.

    a.ink:3: (flow ...) is not in this release of ink: flow (lattice Boltzmann on the GPU, with conjugate heat) is held back until it is ready to rely on

### What is new

**A fix holds its region's material, and no more.** A fix held each cut
cell its region touched whole, so a hold reached up to a cell past where it
was written, and three grids, rounding its edge alike, agreed on the wrong
answer. Now a fix holds the material inside its region, traced at its edge
(Nitsche's method), and a part held there reads as written. A hold thinner
than two cells with free material on both sides, or one just inside a face
with a sliver of free material beyond it, is refused, saying what to write
(make it two cells thick, or extend it to the face). Some deflections and
temperatures near a hold change; a hold slab inside a bar is often not
settled where it was answered.

**A peak displacement or temperature is read on the part's face.** It was
read at the last node inside the part, up to a cell short of its surface,
and every grid short alike. A bar's end now reads its stretch, and a
heated face its temperature.

**Three grids are trusted only where they converge, or where nothing could
run away.** Differences no larger than what the solves resolve are noise,
not a trend. Three grids converging faster than their elements can are
luck: their grid error is three times their whole movement, not their last
difference. Three grids moving apart, or swinging wider, are given three
times their larger change, unless the solve finds something that could make
the value grow without bound as the cells shrink (a load or hold under a
cell across, a peak stress at a hold's edge or a sharp corner, a mode that
shrinks with the cells): then the claim is not settled, saying which. What
the solves resolve is taken of what a displacement or temperature varies by
over the part, not of an offset it carries whole: a small temperature rise
on a hot part, or a small deflection on a part a hold moves far, now asks
for finer cells where it is still growing. Some claims that held on three
grids now ask for finer cells.

**A held temperature may vary over its face and in time.** `(temperature
NAME REGION VALUE)` takes a value of x, y, z and params (a cylinder's side
at 80 cos(theta) degF), as a fix's move does, and in a transient of t: each
step holds it as it is at the step's end, and the steps end where it may
jump. A held temperature that reads t outside a transient is refused.

**A mass is proven, not estimated.** A body's mass, centre and inertia, and
an integral, mean or volume claim, are decided by their proven bounds, and
`ink mass` states them. An actuator's effort carries how far those bounds
move it, so an effort within them of its limit is not settled.

**A value claim is decided in real numbers.** A number as written is the
exact fraction its digits write (`0.1 + 0.2 <= 0.3` is yes; `1 ft / 12 in
> 1` is no), and so is a record's number and a param written in digits; an
arithmetic step that rounds is the interval its rounding cannot leave. A
claim that was decided by a float's rounding either way now reads as the
numbers do. A band through an estimate's condition is carried where the
condition holds over it.

**Ratings.** A part can carry what its maker rates it for (a motor's
torque curve, a gearbox's permissible torque and shaft loads, a bearing's
load ratings and life), and `(require NAME (within-ratings PATH))` asks
all of them of everything under PATH at once, against what the model
works out: the efforts, speeds and reactions of the motion written.

**The model's own numbers are facts.** A design no longer types the
torque its motor sees. Simulation works out each joint's effort, speed
and reaction from the bodies, gravity, loads and motion, and the ratings
read those. `(reaction PATH)`, `(effort-rms PATH)` and the rest are
values a requirement can use.

**Couplings.** `(relate A B KIND)` joins two parts' motion and passes
force between them: `gear-mesh`, `belt-drive`, `chain-drive`,
`lead-screw`, `cord`. A coupling that states no efficiency loses nothing,
and the answer says it assumed so.

**Simulation ships.** `sim/` is public for the first time: studies
(static, modal, buckling, steady and transient heat; a modal study of a
part held in part or not at all finds its elastic modes), topology
optimisation (`ink topology`) and dynamics (`ink effort`), as packages
built on the kernel the way a third party's would be. Flow and the least
time are held back (above).

**Units throughout,** as above: a quantity carries its unit through
arithmetic, and one read where another belongs is an error, not a number
a thousand times off.

A hoist, whole: a geared stepper, a 20 mm drum on its shaft, and 12 kg
hanging from the drum by a cord. `MOTOR.ink` stands for a rated motor
with a `drive`, from a part library (here a NEMA 17 stepper with a 5:1
planetary gearbox, 17HS19-1684S-PG5).

```lisp
(import "std")
(import "MOTOR.ink" as m)
(gravity 0 -9.81m/s2 0)
(t-span 0 1s)
(body drum (shape (cylinder-z 10 60)) (attr material "aluminum-6061"))
(body weight (shape (box 100 100 100)) (attr mass 12kg))
(assembly (hoist (angle 0deg))
  (instance motor (m.drive angle))
  (instance drum drum (frame-of motor shaft))
  (instance weight weight (at (move 10 -200 30)) (slide y (* 10mm (/ angle 1rad))))
  (relate drum weight (cord 10mm)))
(assembly root (instance h (hoist (* 10rad/s t))))
(require ok (within-ratings root))
```

`ink require hoist.ink --plain` answers (its notes and some of its lines left out here):

```
PLACEMENT: no two parts overlap at the start of the motion. Not checked here: the rest of the motion (`ink interfere FILE` proves it), and whether each part touches what it mounts on (`ink render FILE --out look.png` shows it)
ok: NO, estimated, at 18 values of t from 0 to 1: for the 4 ratings checked; 2 things not covered; 1 assumed; no clash at the start pose; not all yes  (hoist.ink:13)
  NOT COVERED: 2 of the parts the model loads under it carry no rating, so nothing here checks them: root/h/drum (a coupling passes force between it and root/h/weight); root/h/weight (a coupling passes force between it and root/h/drum)
  ASSUMING no loss in root/h/drum~root/h/weight (cord): it states no efficiency, so the efforts through it are the least the motion can need. To count its loss, write the share of power it passes last in its kind, after what is there: (cord ... 0.95), with the maker's number in place of 0.95
  the 4 ratings its parts carry, each checked:
  side-load on root/h/motor/rotor: NO, estimated, at 18 values of t  (17HS19-1684S-PG5 gearbox shaft-radial-load-N-max)
    the size of radial-load on root/h/motor/rotor shaft: 118.304 N, between 115.937 and 120.67 N, estimated  (ink effort on root)
    at most
    100 N
  thrust on root/h/motor/rotor: YES, estimated, at 18 values of t  (17HS19-1684S-PG5 gearbox shaft-axial-load-N-max)
  permissible-torque on root/h/motor/rotor: YES, estimated, at 18 values of t  (17HS19-1684S-PG5 gearing rated-torque-Nm: the maker's Max. Permissible Torque)
    the size of torque on root/h/motor/rotor shaft: 1177.2 N*mm, between 1177.186 and 1224.302 N*mm, estimated  (ink effort on root)
    at most
    2000 N*mm
  pull-out-torque on root/h/motor/rotor: YES, estimated, at 18 values of t  (17HS19-1684S-PG5 motor curves 0: pull-out, 24 V, 1.69 A, 2000 steps per revolution, DM542T; ...)
```

The torque is the hand sum, 12 kg x 9.81 m/s² x 10 mm = 1177.2 N mm, and
the motor has it. The no is the one thing nobody typed: the weight hangs
on the gearbox's shaft, 118 N across it where the maker allows 100. Two
bearings and a `(supports ...)` clause take that load off the shaft.
