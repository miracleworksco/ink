# Changes

## 0.3.13

**One Ink runtime.** The CLI, local MCP server, desktop app, private workspaces and hosted service now use the same engineering code. The full open-source build includes the viewer engine, verification, simulation, drawings, STEP, slicing, bills of materials and purchase planning. Electronics and hardware contracts are optional local plugins.

### Using Ink

- **Plan offline and choose what to share.** `ink buy plan assembly.ink` works without an account. So do parts search and downloads. Ink caches downloaded parts with their separate license. Set `INK_OFFLINE=1` to use local and cached parts only. Live supplier checks run on Ink’s servers and require your approval and an Ink account. A fabrication quote can send CAD to the selected shop. Ink never places a paid order or submits payment.
- **Measure a model in one call.** `ink describe model.ink` reports placed bodies, box and volume bounds, feature hints, sampled topology and the file’s requirement results, including warnings. Add `--contacts` for pairwise gaps. Local MCP offers the same operation through `ink_run`.
- **Windows x64.** Download `ink-windows-x86_64.zip` and its SHA-256 checksum from the release. The same executable runs the CLI, viewer engine and local MCP server, including drawing and STEP export.
- **Quick edits to imported files.** Ink now picks up changes to JSON and catalog files even when the size and timestamps stay the same. This matters on drives that record changes only once a second.

### Making parts

- **Cable chains export to STEP.** Ink can now export a design containing `(drive NAME (cable-chain ...))`. Each link appears at its position at the selected time, and the file stores each distinct link shape once.
- **STEP exports are faster, and more lofts build.** The first export of a controller enclosure with its board fell from about four minutes to two. The CoreXY printer export fell from 90 seconds to 78. Large exports use about a fifth more memory. Of 96 random lofts between rounded rectangles, 72 build where 67 did.
- **Shop drawings.** Ink dimensions edge notches and hidden bosses or marks the sheet HOLD and lists missing dimensions under `undimensioned`. You can include a revision history, issue date and simplified metric threads.
- **Panels and printing.** Cuts go through the verified panel thickness. Mirrored panels keep their orientation on export. Moving a part within an assembly leaves its print rotation unchanged.
- **`ink render --picture-only` skips mesh diagnostics when you only need the image.** This can speed up previews of complex assemblies. Some simple models take longer because Ink samples parts twice. The report lists the skipped checks under `not_checked`.

### Wiring and motion

- **Check a pinout.** `(require NAME (pin-map (PIN PIN) ...))` catches swapped or missing connections and shorts between listed pairs in the drawing, even when the electrical ratings match.
- **Ink follows a moving wire from the part that carries it.** The wired gimbal's proof finished in just over three minutes on a 16-core machine where it used to time out after 110 minutes. Wire clearances are still estimates. If the search spots a possible clash between samples, Ink checks the original parts again at that instant before reporting it. A wire that cannot pass through its grips now names them instead of stopping the parts list.
- **Wire routes.** Ink rejects wires that are too short to make the required bends before searching for a path around other parts. It also avoids routing the same wire twice near a prewired subassembly.
- **Lead screws.** Ink compares screw rotation with nut travel and flags drives it cannot verify.

### Rechecking earlier results

- **Recheck JST GH plugs against the board.** The 4, 5 and 12 circuit housings had their wire axes on the centreline. The corrected `mate`, `wire` and `cavity-N` frames sit 0.815 mm closer to the back. Ink warns when a design uses a corrected frame, including `feedback` and `spi` on the ODrive Micro.
- **A screw grips only where its thread reaches the hole wall.** `ink verify fastener-fit` used to count the pointed tip in the length of thread holding a part. In a 4.5 mm jack boss, for example, only 2.88 mm of a tapered screw grips the wall. Check any screws that now come up short before assembly.
- **Thin threads on screws for plastic.** `ink verify fastener-fit` can now read the narrow threads on DELTA PT and PT screws at lengths where it previously missed every turn. Ink no longer assumes that a plain hole gives a self-tapping screw the strength of a machine thread. State the pilot diameter for the material with `(relate SCREW PART (self-tapped D HOLE-D))`. Pull-out strength still needs separate evidence.
- **Ink shows overlaps within the requested accuracy.** Two parts can overlap by less than the tolerance and still pass `disjoint` or `touches`. When Ink finds such a point, `ink require --plain`, the JSON field `near_note` and the proof report now show the location, depth and tolerance. The verdict and default tolerance of 0.05 mm are unchanged.
- **A clearance can stay open where it used to pass.** Ink checks that a wire's route stays valid throughout the stated allowances, even for a stationary wire. It also follows the parts that make a moving fillet or chamfer when checking the gap beside it.
- **A missing dimension leaves fewer clearance questions open.** For example, if the width of a retaining ring groove is unknown, `ink interfere` and `ink require` can still prove that a bearing at the other end of the shaft stays clear throughout its motion. The ring's own fit in the groove remains an estimate.
- **Clearance summaries.** A known overlap now prevents a passing minimum clearance result. Collision depth bounds account for the placed shapes and their allowances.
- **Simulation.** Pressure and convection loads follow rims, steps and tangent faces. Ink reads slide reactions at the guide’s load frame, distinguishes directional loads and bounds stationary screw loads at passive guides without assuming motor torque. Unfinished buckling searches report bounds instead of a single factor.

## 0.3.12

**Check a fit through a full turn.** Ink can now follow two parts rotating about the same axis and factor out motion they share. For example, it can distinguish a keyed shaft that turns freely in a hole from one that catches a flat once per turn. When several pairs collide, Ink can tell you why it could not locate the first contact and which pair to check with `--target`.

- **Get useful results from a short check.** A timed proof can report a broken requirement or wiring fault even while clearance checks are still running. Interrupted checks retain the failures they found and identify unfinished work. A plain `ink check FILE` tells you when it skipped requirements and wiring.
- **Try a tight wire route before changing the design.** Ink now finds more ways to leave a socket and untangle crossed leads. It can reuse settled wire paths after a cosmetic edit while checking changed requirements again.
- **See what weighs on a motor.** A wire can rest on a moving part even when both ends attach elsewhere. `ink effort` lists these possible loads under `wires_not_counted`. Their weight can leave a close motor rating open, including while the motor holds still.
- **Check the load as well as the battery.** Ink warns when a charger could exceed the voltage rating of another input on the same rails. A 4.2 V charger can match the pack and still exceed a connected device’s 4.1 V limit.

### Rechecking earlier results

- **Power and wiring.** Check the voltage at light load as well as at full load. A camera rated for 5.25 V may see all 5.5 V from its supply when it idles. With a shared return, switching off one load can raise the current in the wire or the voltage at another device. Recheck connectors and fuses in each operating state. A wire between open clamp jaws can still miss both contacts.
- **Strength.** Recheck parts with narrow grooves or layers of different strengths. Ink now compares stress with each layer’s strength and can withhold a safety factor when the mesh misses a feature. For loads applied to a thin rim, compare the loaded area and force against the drawing at several mesh sizes. A mesh can miss part of the load without a warning.
- **Drive loads.** A stopped motor may still be holding up an arm. Ink checks holding effort, changes of direction and loads between sampled positions. It leaves more limits open when it cannot determine how the drive shares a loss.
- **Moving assemblies.** If `ink interfere FILE` previously passed without a declared range of motion, rerun it over the intended travel. Set `(t-span A B)` in the design or pass `--t-span A:B`. An implicit check at one pose can miss a collision and now returns `incomplete` with exit code 3 when it finds no clash. A clash still fails. Use `--t` for a deliberate single-pose check.
- **Wire and motor loads.** The nominal effort omits the possible wire loads listed above. For continuous ratings, inspect `motion.partial` and compare the upper estimate `rms + rms_band` with the motor limit. Check how the real cable is supported and how hard it pulls through travel. Before cutting a lead, verify the bend and reach at both ends.
- **Decisions at an edge.** If a point on a polygon boundary selects a port, obstacle or wire gauge, one possible outcome can hide a collision or a poor fit. Ink now leaves more of these cases open. Specify the intended value or check both alternatives.

### In the desktop app

The desktop package also includes the catalog and tools for drawings, ordering and fabrication. You can export the same sheet as a vector PDF and a 300 dpi PNG, keep first- and third-angle versions side by side, and see warnings for missing dimensions. Parts checks saved lists against the requested design and accounts for stock once. These tools are distributed separately from the public kernel source.

## 0.3.11

**Before running the 0.3.10 OSH Cut drive again, reduce the belt tension from 15 to 3 lbf (13.3 N) per run.** The old tension overloads the motor shaft. Change both the real machine and your saved design. An update leaves existing copies unchanged.

The desktop app includes the parts catalog and the tools for fastener checks, parts lists, ordering, drawings, STEP export and slicing. Building the standalone command line tool from this repository leaves those out.

### What changed

- **Motor limits.** A proof now checks for overloaded shafts and motors driven beyond their torque curves. With the updated motor data, it catches more than 133 N of sideways pull in the old OSH Cut drive. An old local motor file can leave the rating unknown. Stall torque alone can no longer confirm that a motor can sustain a load.
- **Motion and fit.** A proof now checks whether a catalog carriage stays on its matching rail through the full motion when Ink can identify the pair. Ink also checks mirrored pulleys against their actual teeth. On a 2 mm pitch belt it used to accept a pulley shifted by 1 mm and reject its aligned twin. A screw that appears to reach its thread at rest can now come back incomplete if spring travel could pull it clear.
- **Belts, ropes and chains.** If a point on a polygon edge decides where a wheel sits, Ink 0.3.10 could approve a rope drive even though one possible orientation leaves the rope unsupported. Ink now leaves affected checks open. Check each possible position separately.
- **Spur gears.** Recheck saved gear pairs across their full travel. Ink 0.3.10 passed two gears with 8 mm faces separated by 0.01 mm along the shaft, even with `--require-proven`. The same check now rejects that gap and faces that only touch. Recheck torque as well. Ink 0.3.10 applied the full rating to a pair with only 0.2 mm of their 10 mm faces engaged. The strict proof stayed incomplete for other reasons.
- **Strength.** A small groove can fall between the points used to estimate stress. A bar that passed a 110 MPa limit at 96 MPa reached 126 MPa in a finer calculation. Ink now leaves that result open. Check that stresses settle as you refine the model.
- **Batteries and electrical loads.** A 3-cell pack rated at 11.1 V can supply 12.6 V when full. Ink now flags that voltage on the Arduino Uno R3’s 12 V input and catches an 8.4 V charger paired with a 12.6 V pack. Where several current ratings apply, Ink keeps the range until it knows which one to use.
- **Shop drawings.** The desktop app now saves a PDF with the SVG and reference DXF. A part drawing made with `--no-hidden` could leave holes out of the table. On the OSH Cut chassis, two 2.9 mm through-holes were missing. All 30 entries now appear with either setting.
- **Checking an assembly.** In the command-line tool included with the desktop app, `ink check FILE --stage proof --target NAME` checks the selected assembly’s screws. Add `--readiness` to check its sourcing. The desktop Parts list covers the whole design. If a proof reaches its deadline, recorded failures still count and unfinished checks stay open.
- **Weight.** Two assemblies that share a part now keep their own weights. A 38 g rail lengthened from 100 to 250 mm now weighs 95 g whether you set its length on import or on the command line. Check the assumptions when a dimension describes motion. If Ink identifies an omitted lead or a separate product weight, it treats the density calculation as an estimate.

### Before reusing a design

Back up your projects, your current desktop app and its full catalog before you start the update. One robot starter and some parts have been withdrawn. Keep the originals private. Work in a copy, review missing imports and regenerate parts lists, drawings and machine files before using them.

Run `ink check FILE --stage proof` again. Review what the proof covered and what it left open. Use `--require-proven` when estimates are insufficient. For automated checks, require a JSON `verdict` of `passed` and inspect `not_checked`. Even with `--require-proven`, a result of `nothing_to_check` exits with code 0.

**Before applying power**, isolate all supplies and batteries. Check battery voltage across its full range, capacitor polarity against the schematic and whether each terminal accepts the wires fitted to it. Some older wired desktop CNC designs connect two wires to one lamp lead. [Check both returns](https://github.com/miracleworksco/ink/blob/v0.3.11/kernel/CHANGELOG.md#before-changing-a-wire-length). Have a qualified electrician review mains wiring.

Read the [upgrade guide by part and operation](https://github.com/miracleworksco/ink/blob/v0.3.11/kernel/CHANGELOG.md#upgrading-to-0311) and [known limits](https://github.com/miracleworksco/ink/blob/v0.3.11/kernel/CHANGELOG.md#known-limits) before building from an earlier design. They include corrections to drilling patterns, mounting faces, fire ratings and wiring.

## Upgrading to 0.3.11

[Before wiring](#before-wiring-a-supply-or-safety-circuit) · [Before ordering a board](#before-ordering-a-circuit-board) · [Parts from earlier releases](#recheck-parts-from-releases-032-through-0310) · [Known limits](#known-limits)

[Commands and compatibility](#commands-and-compatibility) · [Ordering and fabrication](#ordering-and-fabrication) · [Fasteners](#fasteners) · [Simulation](#simulation) · [Wiring](#wiring)

These part warnings apply on **all platforms** using the affected catalog data. We checked the earlier catalog versions in the Linux packages. If you use a different installation or copied a part into your project, check the part itself.

### Updating designs and scripts

- **Missing parts in a saved project.** For exact reproduction, keep the original installation with its matching catalog. To try a project with missing imports in 0.3.11, make a separate private copy. If it has no `parts` folder, copy the entire old catalog’s `parts` folder and notices beside the entry file, such as `demo.ink`. Do not overwrite project files or redistribute the old catalog. Compare part numbers, quantities and weights with the original. Check every unclassified item. A new installation cannot restore withdrawn files.
- **Belt drives copied from earlier examples.** Check the installed tension and the design before running the machine. The old 15 lbf setting can overload the motor shaft. [Find the setting for your specific drive](#before-running-a-belt-drive).
- **Front-mounted Neutrik NE8FDP and NE8FDP-B jacks.** Set the panel thickness in millimetres, for example `(panel 2)` for a 2 mm panel. The maximum is 4 mm. The flange sits on the front face and the body is positioned from the rear. Recheck both screw bosses, mounting screws and nuts against nearby hardware. Without the thickness, fit remains open.
- **Saved orders.** Confirm pack size and minimum order before buying. For 101 pieces sold by the hundred, order two packs. A saved price missing its pricing unit and pack size can look like a price per piece. If sizes disagree or a pack has no count, stop and confirm with the supplier. Check again after changing the batch size or seller. Regenerate the parts list before copying it or exporting an order. Older lists can lack a warning. A held item’s price can still count toward the overall cost estimate. After an edit, wait for the desktop app to load the revised list before copying items or following shop links.
- **Orders for imported parts.** An unused part in a parent file could supply the order number for a part of the same name in an imported assembly. A 50-tooth belt became a 40- or 60-tooth belt on an order marked complete. Ink now holds suspect saved lines and excludes their weights from the total it can confirm. Regenerate the list from the design and compare the dimensions and manufacturer’s number with the item you intend to order.
- **Parts that use another part’s dimensions.** Regenerate older parts lists and check small items against the assembly. In one tensioner, two cable ties used a clamp dimension. Ink flagged their part numbers as a mismatch. With the names and numbers removed, Ink listed four clamps and no ties. Ink now lists two clamps and two ties and leaves the ties open if their supplier is unknown. Check the seller’s order code and pack size before buying.
- **Parts that borrow another part’s shape.** Regenerate the parts list from the design and compare the manufacturer’s number with the proposed order. For example, a design calling for a 15-conductor Molex 151660839 could produce an order for the 22-conductor 151660247 used for its shape. Ink now holds that line for review. An older list may have lost the original number.
- **Pan-tilt gimbal.** The torque margins assume straight lines between catalog figures. Available torque through each reversal is unknown. The wired example runs on 12 V. The GL60 and GL40 free speeds were specified at 24 V and 16 V respectively. Check speed under load at the actual voltage.
- **Wired pan-tilt gimbal.** For the MEAN WELL GST36B12-P1J 5.5 × 2.1 mm plug and PJ-005A-5.5x2.1-PANEL jack, change only that plug in saved `outside.ink` to `(pins (pin center (ring 1.05)) (pin sleeve (ring 2.75)))`. This restores the contact match. Recheck power, ratings, wire ends and moving bends. In the separate wired example, contact remains unverified at 34 of 70 wire ends. Check the metal contacts in the JST housings and WAGO terminals and the connections beyond the USB cable model. A lead reaching the plastic housing does not establish continuity.
- **OSH Cut gimbal.** The goBILDA 1908 hub model’s counterbore floor moved from 5.5 to 4.5 mm. Recheck washer seats and both keeper screws in saved designs. Measure the servo hub before machining.
- **Nuts you draw yourself.** State the material and grade of the metal around the thread. A nut drawn in A36 or 6061-T6 can pass the strength check. A generic “steel” or “nylon” can give an estimate. Missing stock, a coating alone such as “zinc plating”, or a mixture such as “brass insert in nylon66” leaves the strength open. For a locknut with a nylon insert, use a matching catalog part such as DIN 985. Recheck tall nuts that passed on thread depth alone in 0.3.10.
- **Screws in plastic.** Recheck joints that passed on thread depth alone. The proof can now give an estimate or leave the result open. For a self-tapping screw, a fit check covers hole size and engagement. You still need evidence of pull-out strength for that thread in the actual material.
- **Screws of unknown strength.** The thread check can now say “incomplete” for a screw of ungraded stainless steel, aluminum or PA66GF30, or a steel screw you describe with its coating, such as “steel (black zinc)”. Your design hasn’t changed. Use only the property class the maker confirms. Neither “stainless” nor “18-8” means A2-70. Never pick a class just to get a pass.
  - For a drawn ISO 4017 M4×10 with the thread modelled, specify A2-70 on the screw body with `(attr spec (data family "ISO4017" dimensions (data d 4 p 0.7 length 10) property-class "A2-70"))`.
  - For a catalog screw, import the matching part. For example, `(import "parts/fastener/ISO4017-M4x10.ink" as bolt)` gives `bolt.part` class 8.8.
  - **A2-70 on a screw** now sets the screw’s proof strength even when given as its material. A shorter thread can pass because the required load is lower than for class 8.8. Check that the screw itself is strong enough for your actual load.
- **Pointed countersinks.** The viewer could hide part of a countersink that narrows to a point, making clicks miss the surface. Reopen the design to rebuild the view. The model dimensions are unchanged.
- **Scripts that read proofs.** Failed and incomplete proofs exit with 3. By default, `passed`, `passed_on_estimates` and `nothing_to_check` all exit with 0. Use `--require-proven` to leave estimates open. Check for a JSON `verdict` of `passed` and review the scope and `not_checked`. A proof deadline can leave unfinished checks open. A desktop timeout can leave you without a report.
- On the Adafruit TMF8801 board 6522, replace GPIO0 and GPIO1 in saved connections with IO0 and IO1. Check the physical pin positions before wiring.
- **Moving parts and wiring.** Rerun earlier proofs. A gap that a spring could close or a possible wiring fault can now leave a proof incomplete. Read `not_checked` even after a pass and run `ink require FILE --plain` for the wiring questions.

### Before running a belt drive

The OSH Cut drive shipped with the 0.3.10 desktop app. The other four examples below also used 15 lbf per run in their source files. Use these settings only for the matching designs. Change both the machine and your saved model. Updating Ink leaves old copies unchanged.

| Design | Revised tension per run | What to check |
|---|---|---|
| OSH Cut drive, OSH Cut linear stage and linear axis | 3 lbf (13.3 N) | The two runs pull in the same direction. Static shaft load falls from about 133.45 N to 26.69 N. |
| CoreXY, including its demo | 4 lbf (17.8 N) | The runs pull at right angles. Static shaft load falls from about 94.36 N to 25.16 N. The full reversal remains unchecked. |
| OSH Cut CoreXY | 3 lbf (13.3 N) in the revised model | **Confirm the shaft rating before running.** This design uses the LDO-42STH48-2004AC. Its 28 N comparison is an assumption. |

The first two rows use the LDO-42STH40-1684AC, rated for 28 N at 20 mm from the flange. An old motor file can lack that rating. Check pulley position, shaft loads during motion and the belt maker’s minimum tension before using a drive.

**Drives positioned by a polygon test.** Recheck the wheel positions, contact and clearance. In a rope drive, the wheel supported the rope at 0° but lost support at 180°. Ink 0.3.10 passed a strict proof when a point exactly on an edge selected between these angles. Ink now leaves the result open when the choice can affect the drive. This can happen even when the point is clearly on one side. In separate copies, set each possible angle or position explicitly and run `ink check FILE --stage proof --require-proven` through the full motion. Confirm which positions the real assembly permits.

### Recheck earlier proofs and simulations

- **Study loads.** Put each force, torque or pressure in its own load. Earlier builds could silently drop a force when a torque followed it in the same load. Recheck the resulting deflection and stress.
- **Variable spring stiffness.** A motor’s RMS effort at the middle of a stiffness range can miss a peak elsewhere. An unresolved range needs further analysis before you size the drive.
- **Wall thickness.** Repeat checks that used quoted text or several parameters together. Earlier builds could check the default wall thickness instead of the one you requested.

- **Division by zero.** Ink 0.3.10 could report a requirement as proven when the calculation divided by zero. One stress calculation passed with zero load-bearing area. A formula that selects between values could divide by zero for only part of a tolerance range. The corrected check leaves the result open if any allowed value selects zero. A zero in a branch that can never be selected is safe. Before relying on an earlier result, check that every divisor stays nonzero throughout the allowed range and rerun the proof with the correction. An incomplete result leaves the requirement open.
- **Missed collisions and missing material.** Ink 0.3.10 could erase real material when subtracting the intersection of two shapes from their union. Two overlapping parts could then appear clear. Reopen affected models with the correction and recheck volume, cross sections, clearance and exported geometry before fabrication.
- **Incorrect weight limits.** Ink 0.3.10 could prove a limit using a stale mass after resizing. A bar doubled in length passed a 6 g limit at 5 g while `ink mass` returned 10 g. A proof could even pass when the mass calculation rejected the input. Check each part at its actual dimensions and reconcile the total. Treat missing or conflicting results as unresolved.
- **Replacing a part.** Run `ink mass` and check for an unused assembly weight. For example, if the only part in a 10 g assembly is replaced with a 2 g part, Ink could prove the assembly weighed less than 8 g while ignoring the stated 10 g. Ink now leaves that limit open under `--require-proven`. Reconcile the finished weight with the parts and include anything missing from the model.
- **Stress at slots and inside corners.** Check small slots or tight inside corners away from the highest stress reported by Ink. Even a uniformly spaced grid can miss a higher peak there. On one plate, Ink 0.3.10 estimated 157 MPa at a hole and said yes to a 198 MPa limit. Finer cells around a separate slot raised the estimate above 211 MPa and left the result unresolved. Confirm that the result settles as you refine the grid across the part. An estimated pass alone cannot establish a safe load.
- **Spinning parts.** Recheck forces and motor loads for grooved or off-centre parts. Ink 0.3.10 could count material removed by a groove or understate the uncertainty in a part’s imbalance. For one grooved wheel spinning at 100 rad/s, Ink estimated 1.625 N of radial force and rejected a 1.4 N limit. The calculated force was 1.243 N. These errors did not affect the separate `ink mass` calculation.
- **Springs on rotating tables.** Ink 0.3.10 can underestimate a spring load as the moving part slides farther from the axis. In a model with a 1 kg slide turning at 150 rad/s, Ink estimated 900 N and accepted a 1,000 N limit. The calculated peak was 1,161 N. Recheck spring forces and travel at operating speed before relying on earlier results.
- **Large spring travel.** When springs let a part move far from its commanded position, the motion estimate can be wrong in either direction. This matters especially when one moving part changes the inertia seen by another. Check peak travel, speed and spring load independently before choosing a drive or stop.
- **Missed pushes.** Ink 0.3.10 can miss an ordinary push after a quiet stretch as well as a very brief force between samples. In one test a push about 27 ms wide sent a sliding part past its speed limit while Ink reported very little motion. Recheck speed, travel and spring loads during and after a push with an independent calculation before relying on the spring rating or motor limits.
- **Weight missing from motor loads.** With mass and spin inertia declared, Ink 0.3.10 could assume balance and omit gravity. A 0.5 kg lever needing 490.5 N·mm passed on a 100 N·mm motor. Check the centre of mass and torque at the worst angle before sizing the motor.

### Recheck loads based on published test results

- **3M VHB 4910, 4950 and 5952.** Ink 0.3.10 could approve a lasting load using a 10,000-minute test on stainless steel. The tape can slowly slip under sustained load. Check the bonded area, surfaces, temperature and duration with 3M before relying on a joint. Provide independent support where a falling part could hurt someone.
- **3M Dual Lock SJ3551 and SJ3551CF, and Scotchmate MP3526N-27N.** Recheck any sustained load that Ink 0.3.10 accepted. The published holding tests lasted 10,000 minutes. For these fasteners and the VHB tapes above, 3M suggests starting with about four square inches of engaged or bonded area per pound of static load. Test the actual joint under expected conditions. This guideline gives no guaranteed capacity.
- **Scotchmate MP3526N-27N temperature.** Ink 0.3.10 used 100 °F as the upper operating limit. That was a holding test temperature. The revised catalog rejects temperatures outside −20 to 120 °F. Inside that range, the working temperature stays open even at zero external load. Check the surfaces, load and duration at the temperature you expect.
- **3M Dual Lock SJ3560 temperature.** Earlier catalog data could let the joint pass between −20 and 220 °F with no external load. The revised catalog rejects temperatures outside that range. The working temperature stays open inside it. The maker’s representative figures and timed tests cannot establish an operating range for your joint. Verify the actual pairing, surfaces, temperature, load and duration.
- **Pins.** Ink 0.3.10 accepted loads up to the shear breaking strength of 56 quick-release pins, 7 clamping pins and 26 slotted spring pins. Use the manufacturer’s working load for the joint and its actual shear mode. Never use the breaking figure as a working load.
- **Screws, rivets, nuts and clevises.** Ink 0.3.10 could approve loads right up to a published breaking figure. This affects some ISO 10642 countersunk screws, ISO 7380 button screws, WCP rivets and aerospace hardware. Ink rejects a load above the breaking figure. At or below it, the safe working load remains unknown unless a separate working limit applies. Obtain a working load for your part and application before relying on an earlier pass.
- **SDS 4-inch brass flywheel.** SDS reports testing up to 9,000 RPM. That test does not establish a safe operating speed. Confirm the permitted speed for your assembly before running it.
- **Piab 0122898.** The listed 20 ± 3 °C describes the test room. Confirm the operating temperature range separately. The maximum feed pressure is 0.7 MPa.
- **Sapphire NITRO+ and PULSE RX 9070 and 9070 XT.** The published board power figures describe typical draw. Allow for peak demand and the rest of the system when choosing a power supply.

### T-Motor fixed propellers

For P15×5, P16×5.4, P18×6.1, P22×6.6, G26×8.5, G28×9.2, G30×10.5 and G32×11, Ink 0.3.10 treated the top of T-Motor’s optimum RPM range as a maximum speed. T-Motor gives a separate thrust limit. **A passing thrust and temperature check does not establish a safe speed.** Recheck earlier designs against the manufacturer’s guidance for the exact propeller and motor before running them.

### Before drilling chain mounts or cutting switch panels

- **Kabelschlepp MONO 0130.** All six KS-0130.15 and KS-0130.20 variants are affected. Do not drill from an old mounting template. Ink 0.3.10 spaced the holes 7 mm apart and measured from the tip of the strain relief. The MONO drawing on page 59 shows two 3.2 mm holes **8 mm apart**, with the nearer centre **7 mm from the rear edge of the 20 mm body**. Regenerate the entire pattern and check it against the actual connector. Earlier models also blocked the holes and showed overlapping links. Fit the socket end to the first link’s pins and the pin end to the last link’s sockets. Check the cable’s minimum moving bend radius separately.
- **E-Switch RR1, including RR11131100.** In 0.3.10 the panel notch was already on the correct edge. Ink drew the switch’s locating key on the opposite edge. Version 0.3.11 corrects the key, narrows the notch from 5 mm to 2.1 mm and adds both clip slots. If you turned the hole or switch to match the old picture, ON and OFF may be reversed. On RR11331100 the two ON positions can swap.
- **E-Switch RR8, including RR8123102R-134.** In 0.3.10 the panel notch was on the wrong edge. The switch could sit half a turn round. Version 0.3.11 moves the notch to the correct edge, narrows it from 5 mm to 2.1 mm and adds both clip slots.

For both series, cut from E-Switch’s drawing for your panel thickness. Check any existing cutout and panel labels against the actual switch. Go by any marks on the switch itself. Unplug the equipment and disconnect the switch. Use a meter to check ON and OFF, or both ON positions on the RR11331100.

### Hinge dimensions and placement in 0.3.10

- **Leaf and living hinges.** Recheck the flexible length between the pads on existing parts and regenerate old exports. Each pad extended into the web by half the web thickness, shortening the flexible span by one web thickness. In the leaf example the corrected part is 20 mm long instead of 20.6 mm, and the flexible span increases from 11.4 to 12 mm. Check the fit between mounts. For the polypropylene example bent through 90°, the drawn span was 1.2192 mm instead of 1.524 mm. Using the drawn dimensions in the uniform-curvature formula gives 19.6% strain instead of 15.7%. Check the material and intended cycle life separately.
- **Headset and camera placement.** The ANSUR II eye coordinates were ten times too far from the centre plane. The painted pupils were correctly placed. Recalculate any mounts or sight lines based on the returned eye coordinates.
- **Stickvise PCB holder.** The jaw groove was missing across most of its width. Recheck any board position chosen to avoid a reported clash at the jaw.
- **HTD 5M example.** Recheck the alignment of the 15-tooth pulley against the belt. The 30-tooth pulley needs no additional rotation. The example’s contact allowances describe the model only.

### Socket and button head screws

**Recheck thread engagement and screw strength before ordering.** Ink 0.3.10 grouped some fully threaded screws with models that have a plain shank. For example, McMaster-Carr 91290A172 and 90128A219 are both M4×30, but only the first is fully threaded. Check usable thread length at the joint, including runout near the head.

**Disregard the 13,800 N figure for McMaster-Carr 91239A224.** The M5×10 button head record cited class 12.9 data for a class 10.9 listing. Check the exact screw’s reduced head load capacity with the supplier.

### Ganter lifting eyes and load rings

**Do not use a passing load check as approval to lift.** For GN 581, GN 581.5 and GN 586.1, Ink does not check the strength of the mounting material or the length of fully engaged thread. Its stated load assumes steel with tensile strength above 340 N/mm² and at least 1.5 times the nominal thread diameter in full engagement. Check the exact manufacturer’s instructions for the material, engagement, tightening torque and load direction before lifting.

### Shimano front hubs

**Recheck spoke lengths and wheel dish before building.** Ink 0.3.10 swapped the left and right flange distances on HB-M7110, HB-M7110-B and HB-M5100. The error also affects the 406 mm two-cross and 622 mm radial wheels using HB-M7110. In the corrected models the left flange on the disc side is closer to the wheel centre. Measure the actual hub, confirm which side carries the disc and recalculate each side’s spoke length before ordering or cutting spokes.

### Bicycle brake mounts

**Crash hazard. Do not drill a frame or choose brake bolts from the old flat or post mount drawings.** Catalogs from 0.3.2 through 0.3.10 showed round holes where the rear flat mount needs slots and plain holes where the post mount needs threads. Both drawings are generic bolt-pattern references. The flat mount’s 34 mm spacing alone does not establish fit. The post drawing’s 8 mm plate with 6.5 mm clearance holes cannot serve as a threaded brake mount. Incorrect bolt engagement can let the brake detach. If you used either drawing, have the installation checked against the frame and brake manufacturers’ instructions before riding.

### Miki Pulley BXR holding brakes

**Do not machine a shaft or rely on holding torque from the old drawing.** Ink 0.3.10 showed a plain round bore on the BXR-06, BXR-10 and BXR-16 square-hub models. The real hub needs a key to transmit torque. Check the shaft, key, hub retention and clearances against Miki’s drawing for your exact brake. Springs hold the disc without power. Applying 24 V releases it. Secure the load independently before testing release. These brakes are for holding a stationary shaft.

### Universal Robots tool bolts

**Bolts that reach too far into the tool flange can short-circuit the robot.** Measure how far each bolt projects beyond the tool plate into the robot. Before mounting, check the latest manual that applies to your robot. The [Universal Robots mounting guide](https://www.universal-robots.com/articles/ur/application-installation/end-effector-mounting-on-tool-output-flange/) dated September 8, 2025 sets a maximum projection. The usable thread can be shorter.

- **UR20 and UR30** — the mounting guide limits M8 projection to 7 mm.
- **UR3e, UR5e, UR10e and UR16e** — limit M6 bolts to **6 mm** of projection. The drawings show only 6 mm of usable thread. The guide’s general 8 mm maximum exceeds even the drilled depth on all four.
- **UR7e, UR12e, UR15 and UR8 Long** — the guide limits M6 projection to 8 mm. Check the usable thread on your specific model before selecting bolts.

**UR20 manuals differ.** Some allow 17.25 mm of bolt projection. Ink releases from 0.3.2 through 0.3.10 showed 17.25 mm of thread and used the centre recess depth for the locating hole. Do not assume that allowance applies to every UR20. Ink uses the more conservative 7 mm limit when the robot revision is unknown. The locating hole is 8 mm deep. The 6.2 mm depth belongs to the centre recess.

### Franka Research 3 base

The FR3 model omits the M5 connection on the side of the base for functional earth. Leave room for the cable lug and follow Franka’s installation instructions in section 10.6.3 of manual R02210, version 1.5.2. Franka requires this connection to meet its stated electromagnetic compatibility levels. It cannot provide protective bonding for attached equipment.

### Before changing a wire length

If you tried the new `wiring` or `cable-chain` forms in a preview build, check your saved designs and cut lists again after updating.

**Regenerate the parts list before cutting or ordering wire.** A moving lead could fail its reach check and still appear in the cut list. One 130 mm lead needed at least 150 mm at full travel. Ink now leaves that lead out of cuts, reel totals and orders. For older lists without reach results, Ink holds the wire and any finished cables selected by run length. A length can still appear when the route is uncertain. Check the entire motion before cutting.

**Check wire clearance through the full motion.** An estimated yes can describe just one route. A tiny change at a part’s edge can move a port or obstacle far enough to block that route. Use `ink require FILE --require-proven` for the stated limits and `ink check FILE --stage proof --require-proven` for the assembly. Resolve any uncertainty before cutting or powering up.

**Recheck cuts after changing a cable tie.** An earlier calculation could supply a cut length after the tie became part of the wire hold, even when the tie hit a stop. Ink now checks the hold again and withholds that cut. Resolve the clash before using the list.

**Cable ties and chains.** If a point near an edge can change a clip’s position or turn a chain clamp, checking one position can miss a collision. Ink now leaves the affected clearance check open when it detects that uncertainty. Check the tie or link against the obstruction in each position, then run the proof on the whole assembly.

**Pre-crimped leads.** Disregard older parts lists that say to cut off a contact. Check the lead, wire, housing and replacement contact against the manufacturers’ sheets first. “Bought whole and never cut” describes how the order counts each lead. On the wired pan-tilt gimbal, the new list flags 14 ends for inspection on the 18 JST leads. Check fit and continuity at every end.

**Desktop CNC lamp returns.** Look for `lamps-0` in saved copies. It connects two wires to the amber lamp’s single-wire lead. Isolate all power before inspection. The revised model is not bundled. It removes that link, keeps panel core 4 on amber lead 1 and routes green lead 1 through spare core 6 to the second clamp on the third blue 0 V terminal (`term-0v-2/wires/2`). Stop if either is already in use. Keep green-yellow for protective earth. Update the cut list, check continuity to 0 V on both returns and verify conductor and contact ratings. A passing seat count alone cannot establish electrical safety.

**Moving wires in the desktop parts list.** A wire’s name and dimensions could still describe an early route after the viewer showed the final route. Wait for routing to finish and regenerate the list. Use the routed cut length and allow for termination and movement. The size of the space a wire occupies does not tell you how long to cut it.

**A failed routing attempt could be reported as proof that a wire was too short.** Recheck older refusals before cutting a longer wire. If the search cannot find a route, the suggested length applies to the attempted path. Check the full travel, bend radius and available slack on the actual assembly.

### Before wiring a supply or safety circuit

A terminal shown in Ink can have an estimated position. Check the exact part revision, the manufacturer’s drawing and the markings on the device with power disconnected. Confirm which side of the connector the drawing shows. On the Rittal SK3238.124 fan, use the + and − markings on the actual unit. Do not infer polarity from the modeled clamp positions.

**Recheck two-cell battery holders before inserting cells.** Ink 0.3.10 described both positive ends facing the same way on HOLDER-18650-2S and HOLDER-21700-2S. The 18650 holder has opposing cells and four separate contacts. Check polarity and the board connections. The generic 21700 drawing lacked a verified two-cell part. If you used it, lay out the board and cells again against the actual holder. Keystone 1123 uses through holes and 1124 uses surface mounts.

**Fire risk from reversed battery leads.** Ink 0.3.9 and 0.3.10 reversed the red and black wires in the drawings for Adafruit lithium cells 258, 1317, 1578 and 2750. With the plug’s mating end up and the single long raised rib facing you, the red positive wire belongs on the left for these cells. Before connecting a cell, recheck any mating lead, adapter or board designed from those models. Measure the pack’s polarity and check it against the board’s battery positive (VBAT) and ground (GND) connections. Board pad numbers can differ from plug circuit numbers. Other brands can use the same plug with opposite polarity. Reverse polarity can damage the board and cause a fire.

**Never use Neutrik speakON connectors for AC mains or power supplies.** The 250 V AC rating on NL4MP, NL4MPXX and NL2MPXX does not permit those uses. On NL4MP, an earlier ratings check could say yes after checking only temperature. Recheck existing designs before applying power.

**Aptiv Metri-Pack 150 housing 12052641.** Ink releases 0.3.2 through 0.3.10 swapped A and B in the cavity map. Look into the sockets with the latch up. A is on the left and B on the right. The drawing’s “Mating Connector Information” box shows the other half of the connection. With power disconnected, check the molded letters and continuity before reusing a harness.

**TE Deutsch DT04-2P and DT06-2S.** If you used the numbered cavity or wire-entry references in releases 0.3.2 through 0.3.10, recheck both wires with power disconnected. Those references swapped cavities 1 and 2. Hold the latch up. Looking into the mating face, cavity 1 is on the left for DT04-2P and on the right for DT06-2S. Looking at the rear wire seal, the sides reverse. Check the molded numbers and continuity before applying power. The housing models do not assign polarity.

**Anderson SB50-992.** The earlier model numbered the contacts 1 and 2 at both the mating face and the crimp end. The revised model labels those positions + and − respectively. Before reusing a harness, disconnect power and confirm the molded polarity marks and continuity at both ends. Never infer polarity from left and right alone.

**Automotive relays and sockets.** Disconnect power and check the stamped terminal numbers before reusing a harness or board layout from Ink 0.3.2 through 0.3.10. The Panasonic ACV12012, ACV32012 and Micro 280 socket drawings exchanged coil and load contacts. The Song Chuan 896-1AH-C-12V, 896-1CH-C-24V, 896P-1CH-C-12V and ISO Mini socket drawings exchanged coil numbers 85 and 86. Compare the relay underside with the manufacturer’s drawing. Looking into the socket from the relay side reverses left and right. Check the four-blade ACV32012 especially carefully because it can also fit half a turn away.

**Pololu encoder outputs.** On the 25D and 37D encoders and integrated Micro Metal Gearmotor encoders, A and B can rise to the encoder supply voltage. Ink can leave the signal voltage unchecked. Before connecting either output, check the controller’s input rating and use a compatible encoder supply or suitable level shifter. A 5 V signal can damage a 3.3 V input that cannot tolerate 5 V.

**goBILDA 2000-0025-0002 and 2000-0025-0502.** Use a 3–5 V control pulse. Check the lead functions on the actual servo. The supply voltage range does not specify the pulse voltage, and the model does not identify the signal pin.

**TowerPro SG90.** Check the supply, ground and signal on the actual servo before connecting power. The wiring check can leave reversed power or swapped signal and ground unresolved. Do not transfer pin numbers between the SG90 and MG996R drawings.

**TowerPro MG996R.** Earlier records disagreed about signal and ground. The distributor drawing shows orange for PWM, red for supply and brown for ground. Ink’s pin numbers are local to its drawing. Confirm the actual lead functions before connecting power. TowerPro lists 1.4 A at stall and the distributor lists 2.5 A at 6 V. Verify the current for your unit before sizing the supply and both leads. When a servo lists only peak current, earlier checks could miss an overload.

**ifm IN5225 sensor.** Do not wire the M12 plug by the old contact numbers or the order of the contacts in Ink. Ink versions 0.3.2 through 0.3.10 numbered geometry checks in a different order from the pins. The model omits the alignment key. Looking into the sensor plug with the key up, the upper row reads 2, 1 from left to right and the lower row reads 3, 4. Pin 1 is brown (L+) and pin 3 is blue (L−). Check the physical connector against page 2 of ifm’s IN5225 datasheet before applying power.

**Check Watterott SilentStepStick V2.0 orientation before applying power.** Ink versions 0.3.2 through 0.3.10 drew the TMC2208 and TMC2209 chips on top. Both chips sit underneath, on the side the header pins point toward. On the TMC2209, the adjustment screw is underneath beside the VM row. The old drawing showed it on top beside the EN row. Align VM and EN with the markings on the module and socket. Using the old drawing to orient the module could put motor voltage on EN.

**Check signal voltage separately from supply voltage.** Keep 5 V off the numbered pins of Teensy 4.0 and 4.1, IO0 and IO1 of the Adafruit TMF8801, and XSHUT and GPIO1 on Pololu VL53L0X and VL53L1X boards. Check built-in and external pull-ups on GPIO1 even when Ink reports no fault. Earlier builds can miss a 5 V pull-up. Both Pololu boards use 2.8 V logic on GPIO1. The 3.6 V limit is an absolute maximum.

**Adafruit 4554 ICM-20948.** Use only 1.8 V logic on FS (FSYNC), AD (AUX_SDA) and AC (AUX_SCL), or leave them disconnected. Applying 3.3 V or 5 V to these pins can damage the sensor. The board’s VIN rating does not apply to those signals.

**SLAMTEC RPLIDAR A1M8.** The catalogs from 0.3.2 through 0.3.10 and the hosted catalog checked on December 25 mirrored both underside plugs. Recheck wiring against SLAMTEC’s v3.0 datasheet, page 16, before applying power. Looking at the underside with the motor pulley toward you, read left to right. The three-pin plug is 5V_MOTO, CTRL_MOTO, GND_MOTO. The four-pin plug is GND, VCC_5V, RX, TX. Reversing the order can reverse the motor supply and put 5 V on RX. Also recheck the scanner window and sight lines. The drawing places the scan plane 21 mm above the mount, 5.5 mm higher than Ink 0.3.10 showed.

**mjbots pi3hat.** [mjbots warns against connecting the r4.4 CAN-FD port to any power_dist r3.x board](https://blog.mjbots.com/2021/02/10/pi3hat-r4-4/). Do not make that connection. The 8 Mbps rating describes speed only. For r4.4 and r4.4b, recheck enclosure and cable clearance around both XT30 power connectors. Ink 0.3.2 through 0.3.10 omitted both connectors, so a clearance check could pass through occupied space.

**ODrive USB-CAN adapter.** Check the screw labels on the board before applying power, including on the wired pan-tilt gimbal. An earlier private model exchanged the screw assignments for VBUS and GND and for CANH and CANL. The public catalogs checked through 0.3.10 had no electrical port for the adapter. With the board viewed from above and the USB socket toward you, the screw order from left to right is VBUS, CANH, CANL, GND.

**Finder timers.** Before energizing a circuit designed with Ink, disconnect power and check each wire against the terminal markings and Finder’s diagram for the exact model. The old screw numbers identified positions only. Catalogs from 0.3.2 through 0.3.10 showed these errors when facing the timer with the rail release down.

- The 80.82 omitted the outer bottom right screw. The 83.02, 83.52 and 83.91 showed an extra screw there.
- The 83.11, 83.21, 83.62 and 83.82 showed an extra outer top right screw.
- The 83.82 also showed three screws below the controls. All five real screws are above the controls.

**Mean Well LRS-150, LRS-200, LRS-350, LRS-450 and LRS-600.** With power disconnected, check the 115/230 V slide switch on the supply and set it for your local mains according to the manufacturer’s instructions. Applying 230 V with the switch set to 115 V can destroy the supply. Earlier checks could report “no fault found” without asking about the selector. Verify the physical switch even if the design specifies the correct setting.

**Mean Well RSP-1600.** The output enable contact alone does not establish the correct output voltage. If remote sensing is unused, check the local sense links on CN1 against the manufacturer’s diagram, pins 13–15 and 14–16. With remote sensing, follow the separate load connection diagram. Isolate power before touching wiring.

**Mean Well UHP-1000, UHP-1500 and UHP-2500.** An open remote on/off input disables the main output even when mains power is present. The auxiliary supply can still be live. Check the remote control and factory links against the instructions for your exact model. Isolate power before touching wiring.

**RobotDigg 800 W, 1,500 W and 2,200 W air-cooled spindles.** The four numbered plug positions in Ink are placeholders. Do not use their order or spacing to wire a spindle. Verify the connector, motor phases and protective earth on the actual unit before connecting it.

**E-Switch RB242D1021-116-ACC-F02-1.** The drawing labels the open position ON and the closed position OFF. Ink uses on for closed contacts. With power disconnected, check continuity across 2–1 and 5–4 in both positions before wiring.

**SparkFun HX711 load cell amplifier SEN-13879.** The catalogs from 0.3.2 through 0.3.10 placed the channel B negative pad and hole 5.08 mm from their actual location. Recheck mating boards and wiring against SparkFun’s JP2 drawing before fabrication. B+ is pad 1 and B− is pad 2.

**ifm MR0100 and MR0123 cylinder sensors.** Both need an external fast-acting miniature fuse to IEC 60127-2 sheet 1. For the MR0100, use at most 0.175 A. For the MR0123, use at most 0.75 A on DC or 0.6 A on AC. Neither sensor has built-in overload or short-circuit protection. Add a protective circuit across an inductive load such as a valve or contactor. A fuse rating does not tell you how much current the contact can switch.

**Limelight 3 and 3G.** Run two 18–20 AWG power wires to one power distribution slot and fit a 5 A breaker in that slot. For pre-2025 cameras with a white button, Limelight also strongly recommends a dedicated voltage regulator module to protect against voltage spikes from regenerative braking or battery disconnection. Check these requirements against your hardware before powering it. Search results and compact summaries can omit them.

**Adafruit 3317 distance sensor.** Check the board before wiring or drilling. The original board has seven header pins and two mounting holes. The STEMMA QT board has six header pins, two sockets and four mounting holes. Pins 2 and 3 changed from 2V8 and GND to GND and SCL. Do not reuse the old pin order or drilling template.

**Mean Well DDR-240B-24.** Before connecting supplies in parallel, check the P− and P+ markings on each unit. The current-sharing diagram and pin table disagree. Ink’s revised lower output row follows the diagram, with P− third and P+ fourth from the left when viewed from the front. If the markings are unclear, confirm with Mean Well before wiring.

**Somfy Sonesse 40 RTS 1001636.** Allow 3 m for routing and measure the supplied cord before installation. Somfy lists 3 m on the product page and 3.5 m in the data book. Do not count on the extra half metre. Ink infers 18 AWG from the published conductor area and assumes PVC insulation. Check the actual cable.

**Schneider Harmony emergency stops and XALK stations.** On the standard A600 screw clamps checked here, Schneider specifies at most two 1.5 mm² conductors with cable ends per clamp. Do not fit 2.5 mm² conductors with ferrules. The two-wire 2.5 mm² allowance for high-power blocks does not apply to standard blocks. The XALK sheets give a bare-wire minimum of 0.22 mm² and leave the maximum unspecified. Check the instructions for the installed block.

**Schneider XB4BT845GEX emergency stop. Do not choose the stop contact by its position in Ink.** Schneider specifies one normally closed and one normally open contact. The model assumes which block is on each side. With power isolated, verify the block markings and continuity in both released and pressed states before wiring. A check in Ink cannot confirm the physical assignment.

**XB4BT845GEX wire sizes.** Schneider specifies two 1.5 mm² wires with cable ends or one bare 2.5 mm² wire. Never use a two-wire count alone to justify fitting two 2.5 mm² wires. Check the markings on the actual blocks before wiring.

### Electrolytic capacitor polarity

Disconnect power before checking the board. In Ink 0.3.2 through 0.3.10, eight generic radial, snap-in and surface-mount aluminium capacitor models showed the minus stripe beside pad 1 without labeling the pad polarity. Some board layouts use pad 1 for positive. A reversed capacitor can vent or burst. Before applying power, check the actual capacitor’s negative marking against the manufacturer’s drawing and the circuit connections. Do not rely on the pad number alone.

### Before ordering a circuit board

**Thorlabs LD3000R and LD1255R laser drivers.** Before applying power, identify the exact driver and check the five-pin J2 header and jumper against its manual. Without the correct mode selected, the driver can permanently damage the laser. Ink 0.3.9 and 0.3.10 showed only four J2 pins on the LD3000R and misplaced both headers. The LD1255R had five J2 pins in the wrong position. Recheck any saved layout.

- LD3000R, manual Rev K, page 4. Leave pin 1 floating. Pins 2–3 enable COMMON-referenced external current control. Pins 4–5 disable it.
- LD1255R, manual Rev E, pages 5 and 7. Pins 1–2 enable COMMON-referenced external current control. Pins 2–3 disable it.

Ink does not verify the physical jumper or establish safe laser operation.

**Thorlabs LED680L and L520G1.** Recheck polarity and socket placement if you used Ink 0.3.9 or 0.3.10. In both rear views the leads face you.

- **LED680L.** The drawing put the tab beside the wrong pin. With the actual tab at upper right, pin 1 on the left is the anode. Pin 2 on the right, beside the tab, is the cathode.
- **L520G1.** With the single rectangular notch down, both leads sit 1 mm above centre. Ink put them 1 mm below. Pin 1 on the left is the laser cathode and pin 2 on the right is the anode. The manufacturer’s drawing gives 2.5 mm spacing and its STEP model uses 2.54 mm. Check the supplied socket before laying out a board.

**Kingbright AAAF5050-MC-K12 (LED-5050).** Do not order or power a board using the old footprint without checking all six connections. The catalogs from 0.3.2 through 0.3.10 mirrored the terminal and pad numbers. Turning the LED cannot correct this. Power can reach the data output and damage the LED. Use Kingbright’s drawing DSAP7044, page 1. Viewed from above with the cut corner at the lower right, the right side runs from ground at the bottom through an unconnected pad to data in at the top. The left side has supply at the top and middle and data out at the bottom. Recheck existing board files even after updating Ink.

**Recheck pasted resistor values.** Earlier electronics tools could read 4.7 kΩ as 4.7 Ω. Verify both resistance and calculated current before applying power.

**Check edited placements in saved boards.** A part lookup can still match after you rotate the part. The revised electronics tools flag placements without a matching build record. Regenerate the board and check each affected part against the assembly drawing and the factory preview. A 0° rotation can still be wrong.

**If you used the electronics examples, do not build, order or power these three boards from the original files.** The examples are separate from the Ink desktop app. A passing check can miss a mismatch between the pads, the connections and the parts on the bill of materials.

- **Four-layer MCU controller.** The original bill calls for a 48-pin STM32G071C8T6 on 32 pads. The original layout also uses the wrong pitch for the 32-pin part and puts 3.3 V on its ground pin. Substituting a 32-pin chip will not fix the board.
- **USB-C fan controller and the main board of the dual-board FFC sensor.** The pads for SW1 are too close together for the specified switch. Pins wired as opposite sides are connected inside the switch, which would hold the output on. The four-layer controller has the same switch error.

**Leave the USB-C fan controller’s GATE pin disconnected unless the interface tolerates USB voltage and prevents both sides driving the pin at once.** Check copies marked 3V3/GND/GATE at J2. Where SW1 connects USB to pin 3 through 100 Ω, the gate can rise to nearly 5 V even though pin 1 supplies 3.3 V. Never drive pin 3 low while SW1 can be pressed, even through a buffer.

In a 5 V simulation of the revised example, pressing SW1 put 4.95 V on the unloaded gate. Holding the button down with a 0.1 Ω test load to ground drew 49.9 mA through R4. That would put about 0.25 W into R4 for as long as the button stays down. [Yageo rates this resistor at 0.1 W at 70 °C](https://yageogroup.com/component-documentation/download/specsheet/RC0603FR-07100RL).

**Recheck other boards drawn from package names, too.** Older board tools can number pins from the wrong end on parts such as MSOP-8. They can also put pads too far apart or too close together, or leave too little metal under the leads. Check SSOP, TSSOP, SOIC and QFP layouts in particular. Even `lqfp32_p0.8` can miss the leads. A name like `lqfp64` can refer to several sizes.

Before ordering, compare the exported pads with the manufacturer’s drawing for the exact part number. Check pin 1, numbering around the package, spacing and how much of each lead rests on its pad. Verify power and ground against the schematic. Regenerate and recheck the fabrication files after any correction.

Ink Cloud and the locally installed electronics plugin update separately from the Ink desktop app. For a local installation, update the electronics source and reinstall the plugin before rebuilding. A desktop update cannot repair an existing layout.

### Recheck parts from releases 0.3.2 through 0.3.10

Check these six part families before reusing an older design.

#### E-Switch TAV16 toggles

The earlier models placed the face markings a quarter turn away from the lever’s travel on TAV16B23112, TAV16B23113 and TAV16B2311R41. They omitted the markings on TAV16B23SS1. In 0.3.10 the flat in the panel cutout was a quarter turn from the flat on the model’s bushing. Check the hole and the panel labels against the actual switch before cutting, engraving or wiring. On the TAV16B23113, O belongs on the side with the bushing flat and I on the opposite side.

**The O or OFF marking does not mean electrical isolation.** On the TAV16B23113, moving the lever toward the bushing flat connects common (1) to NC (3). Moving it away connects common to NO (2). The NO tab is nearest the flat. Check continuity in both positions with power disconnected before using the switch.

The three attachment points in these releases were numbered by location. In order, terminal-1, terminal-2 and terminal-3 correspond to the maker’s contacts 2, 1 and 3. Match the markings on the actual part to its drawing before reusing an older wiring plan.

#### Raspberry Pi Touch Display 2, 10-inch

The earlier models omitted the M2.5 thread designation on the four outer mounting clips. All eight rear mounting points take M2.5 screws. The 2.1 mm bores shown at the clips represent the drill diameter before tapping. Check usable thread depth on your display before choosing screw length.

#### Vishay diode terminals

The earlier models drew 0.70 mm of board contact on each SMA and SMB terminal. The Vishay drawings specify 0.76 to 1.52 mm. If you used those models to judge solder overlap, recheck both ends against the drawing for your exact diode and the actual board pads. The updated models use 1.14 mm as a nominal length. The bends and body standoff remain estimates.

#### goBILDA Viper M4 threads

Ink 0.3.10 reversed the M4 threads along the Y axis on the Quad Block Mount 1201-0043-0005 and Viper-Slide End-Stop Plate 2501-0001-0001. Regenerate affected exports and recheck screw clearance before relying on an earlier fit result.

#### Watercool radiator inlets

The earlier models drew a left-hand G 1/4 inlet thread on nine Watercool HEATKILLER RAD Black models. Both ports should have right-hand threads. Recheck mating fittings and regenerate any drawings or machining instructions based on the old inlet before cutting. The affected models are 120-S, 240-S, 280-S, 360-S, 420-S, 480-S, 120-L, 360-L and 480-L.

#### Ruland shaft couplings

The earlier models showed only one set screw at each end of eight Ruland MSCX couplings. Each end has **two set screws 90° apart**, four in total. Check that a tool can reach all four before machining the surrounding parts. This affects MSCX-6-6-F, MSCX-8-8-F, MSCX-10-10-F, MSCX-12-12-F, MSCX-14-14-F, MSCX-20-20-F, MSCX-25-25-F and MSCX-30-30-F.

### Recheck clearances from 0.3.10

If you moved a rail screw or power supply to avoid a reported collision, recheck the original layout. Ink 0.3.10 could show a correctly aligned screw hitting the underside of a HIWIN HGW15CC, HGW20CC, HGW20HC, HGW25CC or HGW25HC carriage. It also placed the adjustment screw on Mean Well LRS-200-24 and LRS-200-48 supplies about 104 mm below the case, causing false collisions with parts underneath.

### If you use the separate hardware plugin

Updating the Ink desktop app leaves an installed hardware plugin unchanged. Update the plugin separately when the corrections are available, rerun affected simulations and regenerate wiring sheets.

- **Braking motors.** The simulator could assume that a supply absorbs braking current even through a series diode. A passing run could hide an overvoltage. Check the supply’s ability to absorb current, the reverse path and the rail voltage limit. If the supply mode is unknown, do not rely on the simulated voltage once current reverses.
- **Supplies at the same voltage.** A sheet could charge a signal’s current to the wrong supply and show spare capacity on an isolated rail. Identify the actual supply for each signal and motor, then recheck both current budgets.
- **Missing current data.** A wiring sheet could report spare supply capacity while omitting a servo whose current was unknown. A pin could also appear to pass when the board had no pin limits on file. Verify the ratings and current draw of every load. Read the warnings even if the command succeeds.
- **Automated wiring checks.** A diagram can report success even when the board fails lint. In the diagram JSON, check `summary.lintOk`, the warning count and each rail’s status. A rail with no stated limit can be `unspecified` with zero warnings. Check the sheet for unchecked pins and incomplete current totals. A value marked ≥ is a lower bound.
- **Suspended loads.** Earlier simulations could show a load held by a power-off brake while the motor was still powered or missing from the board model. Equal drive in opposite directions can average to zero volts while the brake stays released. Check that the motor is connected in the model and verify how the brake engages on the actual machine before relying on it to hold a load.
- **Shared return wires.** Earlier sheets could show the fuse for just one branch as protecting the entire return. Check every path that can feed the shared wire and verify its current rating and protection under fault conditions.

### STEP export of belt drives

Recheck tooth alignment on any mirrored pulley, then export the drive again. Ink now follows the placed teeth and spindle rotation of each wheel. The matching STEP exporter can use that result even when a single wheel is mirrored. An older engine can still leave the exporter without the orientation it needs. Check the tooth profile where the belt runs and the alignment before machining.

### STEP files with repeated parts

Ink 0.3.10 could accept an older STEP file after one copy of a repeated part changed. If you edited one copy, export the current assembly again and check that specific copy against the design before manufacturing.

### STEP outlines with long arcs

Ink 0.3.10 could reject a closed outline as open when an arc swept more than 180 degrees. Retry the original outline with the updated exporter before changing the design. In the affected examples the old exporter stopped without writing a file. Other unsupported features can still prevent export.

### Electronics assembly sheets

A 5 V output could be printed as “5V IN”. Before connecting a supply, check the connector’s direction against the circuit and the actual board. Regenerate the sheet with the corrected electronics tools. A voltage alone leaves the direction unspecified.

### Before relying on earlier shop documents

- **Enclosure screws.** Disregard the instruction to tighten the S2 Mini lid screws until flush. With the reference profile for McMaster-Carr 91263A823, the heads sit 0.35 mm above the lid. Check the actual fit and thread engagement. On the OSH Cut enclosure, seat the heads in the connector flanges and check that the threads extend through the nylon in the locknuts. Leave the chassis holes plain. Never force a seated head flush.
- **S2 Mini base.** With the Prusa PETG profile, the slicer refuses to print the base without support. Check the layers under both board pins before printing, even if the manufacturing check reports no errors.
- **Drawings made with hidden edges off.** Regenerate the drawing from the saved design and compare hole sizes, depths and positions before drilling. On the OSH Cut enclosure chassis, check the top view at X = 60.4 and 118.4 mm, Y = 9.5 mm. Both holes go through. Tags may have changed. In a part view, `--no-hidden` now retains edges needed to show a feature called out on the sheet.
- **Input fuses.** Do not omit a fuse based only on a supply’s overload rating. That rating does not establish how much current can flow during a short circuit or how long it can flow. Disregard the wired pan-tilt gimbal example’s advice that its 12 V input needs no fuse. Its separate 0.5 A head fuse does not protect the input. Verify fault protection for the input jack and wiring before applying power.
- **Emergency stops.** The 0.3.10 guide incorrectly described a firmware simulation as proof of a one-tick emergency stop. A simulation can finish without a fault even if the firmware ignores the stop. Read the input and output trace. Disregard earlier wiring sheet promises of a one-tick cutoff or “open = 0 V = STOP”. A normally closed switch can leave the input at 3.3 V in both positions if the switch and pull-up both connect to the supply. Verify the pull resistor, input voltage in both switch states, which outputs shut off and the actual stopping response before use. If you use the separate hardware plugin, update it and regenerate the sheet.
- **Desktop CNC panel wiring.** With power disconnected, check which slot holds the emergency stop’s contact block. Route the cable to that slot, [correct the lamp returns](#before-changing-a-wire-length) and regenerate the cut list. Check wire clearance at the switch bodies, contact at each clamp and routing slack on the machine before cutting.
- **Wire cuts.** Recheck earlier cut lists against the full route. In older Markdown and CSV lists, an unnamed wire could hide a missing stretch on another wire and leave a partial length looking ready to cut. Do not cut a lead marked incomplete, even if its length appears in the spool total.
- **Standalone assembly booklets.** A verified cover could reflect an earlier design or insertion path. Update the optional booklet tool separately and regenerate saved steps before following old instructions. For the current assembly, omit `--steps-json` and use `--verify` for a fresh check. Earlier versions could reuse stale results when given both options.
- **Drawing title blocks.** Recheck weights and surface areas on older drawings before quoting or ordering. Ink 0.3.10 could print a stated 5 g mass as 4.981 g and overstate the surface area of a slotted beam. Regenerate the drawings and calculate any area needed for finishing separately. Rounded volume figures do not specify manufacturing tolerances.
- **Materials and prices.** Check the alloy, grade and temper on older SSG MFG estimates against the request. A different material could have been priced. Reconcile foreign-currency totals against the line items. An older order page could count a subtotal twice.
- **Blind tapped holes.** Declare the CNC process on the part with `(attr process "cnc")`, run `ink verify dfm FILE` and confirm the report includes the part. An unmarked part can be skipped. Review `not_checked`. Two holes drilled from opposite faces left 2 mm between the full threads. The assumed tap leads and drill points needed 4.44 mm. Confirm the pilot depths, tool reach, runout and remaining wall with the shop before machining.
- **Thin printed edges.** A flat lip on a tapered jaw measured 0.345 mm. An earlier wall check missed it. The manufacturing check now flags it for a 0.4 mm nozzle. Inspect the actual toolpath at narrow edges. Sampling can miss short flats and rounded tips.
- **Trapped resin.** Ink 0.3.10 can pass a hollow resin print even when liquid resin has no way out. Before printing, inspect each cavity and confirm that resin can drain and air can enter in the intended print and cleaning orientations. Recheck earlier hollow parts even if Ink reported only a bridge warning.
- **Print previews.** Regenerate earlier interactive previews before judging supports. Travel could appear as deposited material while the support interface was hidden.

### Known limits

- **“No fault found” does not mean safe.** Ink now looks for swapped live and neutral at a load, a switch or fuse opening neutral alone, disconnected cut-outs, returns outside a residual current device (RCD) and unintended neutral-to-earth connections. Coverage depends on the declared terminals and circuit paths. Have a qualified electrician check the actual wiring before switching on.
- **Fire safety. Disregard the UL 94 V-0 claim for these parts.** Hammond rates 1555AGY, 1555BGY, 1555EGY, 1555FGY, 1555HGY, 1555JGY, 1555VGY and 1555XGY as UL 94 HB. McMaster’s drawing gives no flame rating for latch 4096N19. Ink 0.3.10 also showed V-0 for Takachi WP8-10-4G, WP10-10-4G, WP11-15-4G and WP20-28-7G and Bud PN-1320, PN-1323, PN-1324, PN-1335 and PN-1344. Their makers rate them HB. If you need V-0, verify the exact part with the manufacturer before using it.
- **A reversed electrolytic capacitor can burst.** On a board designed with Ink Cloud or a separately installed electronics plugin, naming pin 1 negative with `pinLabels` and wiring it that way can put the printed + beside the negative pad and rotate the JLCPCB placement by 180°. Older tools can export this without warning. The revised plugin rejects conflicting labels and known reverse DC bias. The plugin and cloud service update separately. Updating the desktop app cannot repair a board file. Set `polarized` and connect `.pos` and `.neg`. On the ordinary chip footprint, pin 1 is positive. Rebuild older Circuit JSON from source because it may have lost the pin labels. If you have ordered the board, ask the factory to put it on hold. Disconnect all power before inspection. Check the actual footprint, printed +, schematic, expected waveform and factory orientation against the datasheet. Check every part in the placement preview and ask the factory to confirm pin 1 for parts on the back or with custom footprints.
- **Trace both battery leads.** Ink can flag an unfused battery even when the wire’s insulation rating is missing. A charger wired around the cut-out on both leads now fails. If just one lead bypasses the board, Ink asks which lead the board opens on a trip. Check the actual circuit before connecting it. Fit a correctly rated fuse close to the battery and protect the wire before it against shorts.
- **Check maximum heater current.** Ink can use a heater’s nominal draw alone. A 500 W pad draws about 4.17 A at 120 V. Check the full supply range and the maker’s tolerances before sizing the wires and fuse.
- **Omron G3NA-210B-UTU DC5-24.** A 400 W heater on 120 V draws about 3.33 A. Without a heat sink, the relay’s limit falls from 4 A at 40 °C to 3 A at 60 °C, so that load is too high at 60 °C. Give the actual `ambient-temperature` at the relay and the `load-current`. Use `heat-sink` set to 1 only for an installation that meets the full cooling requirements. Surface mounting the Y92B-N50 needs further derating. Stay within the maker’s −20 to 60 °C operating range.
- A relay’s current rating may cover only resistive loads, a connector’s voltage only AC, or a crimp’s current only one wire size. Check the maker’s conditions for your load, voltage and wire. Ink does not check ferrule depth. Confirm the terminal accepts ferrules and the pin is no longer than the maker’s stated strip length.
- **Upgrading a copy of the 0.3.10 desktop CNC.** The `panel-harness-at-switch` check now fails because the cable ends at the centre of the emergency stop and Ink places the contact block 10 mm off centre. Schneider doesn’t specify which of three slots holds the block. With power isolated, check your switch and route the cable to the slot it uses.
- Some servo models leave the power pins unidentified, so an undersized supply can go unflagged. Verify the pinout and compare the combined peak current with the supply rating.
- Check pull-ups, pull-downs and coil surge protection on the actual circuit. A floating-input check can flag an unplugged sensor even if the machine runs only with the plug connected. Specify the operating state.
- **Check the whole motion of a changing section.** Ink can now check a straight sweep whose cross-section changes with time. If a section jumps from one shape to another, the clearance check can return `incomplete`. Model the transition or check the two time spans separately. Separate checks leave the transition unverified.
- **Recheck fasteners in files with several assemblies.** An earlier proof could check the main assembly instead of the one you selected, missing an M3 screw with no thread engagement. In the command-line tool included with the desktop app, run `ink check FILE --stage proof --target NAME` to check the selected assembly’s screws. A whole-file proof checks fasteners in each top-level assembly. Check clearance separately wherever the proof leaves it open.
- **Check wiring in the main assembly.** A selection outside the main assembly can leave terminal capacity, wire size and clearance unchecked. Ink now reports that gap. Repeat the proof with the wired assembly as the main one.
- **Recheck the grade and temper around tapped holes.** Ink could give soft 6061-O the strength of 6061-T6. In one M4 joint that meant about 8,065 N before the thread stripped. The same number now applies only to the specified T6 stock in that example. Ink flags plain 6061 as an estimate and leaves 6061-O, 5052-O and 7075-O unrated.
- **A screw can fit an unrated housing.** For some purchased housings with an unknown grade, Ink names a reference material to help compare screw lengths. That comparison gives no load rating for the housing. Check the maker’s limit before relying on the joint.
- **Allow for spring travel beyond the clearance check.** Ink can now withhold fastener and bearing fit if deflection could change engagement or seating. Generated travel and speed limits stay open when the command alone cannot establish the loaded motion. The reported dimensions can still be for the commanded pose. Check attachments, retention, tool access, assembly order, wire lengths, bends, routes, bounds and point queries at the actual extremes under gravity and load. A sampled following error alone cannot guarantee clearance.
- **Check carriage travel.** Run the proof again for both ends of the stroke. An earlier check could accept a block that projected 0.4 mm past the rail. If Ink finds a catalog carriage seated on one matching rail, it now checks the running block. A grease fitting may project past the rail. If only the seals or end caps overhang, the answer stays open. To keep the whole carriage on the rail, including the fitting, use `(relate CARRIAGE RAIL (rail-guide))`. Check side loads, lateral withdrawal and roll separately.
- **Check the nut at both ends of the screw.** With `(relate SCREW NUT (lead-screw lead))`, Ink checks axial travel between `screw-start` and `screw-end` using `nut-start` and `nut-end`. Missing end markers leave travel open. The nut must run parallel to the screw. A screw that advances 4 mm per turn now fails a drive set to 8 mm when the catalog gives that lead. Check lateral alignment and thread fit separately.
- **Joined rails.** When a carriage can run on several sections of track, even a strict proof can pass with the rails listed under `not_checked`. Check support through each joint and at both travel limits, including gaps and overhangs.
- **Gears with separate rows of teeth.** A 2 mm wheel between two rows 4 mm apart could pass strict proof without touching either row. Ink now measures the widest single overlap at the pitch line. Even a sliver can pass the geometry check. Make sure the material there is a tooth, check the tooth counts and pressure angle, and verify contact through the full motion.
- **Gear torque at partial engagement.** A pair of KHK SS1-40B gears at 100 rpm passed the catalog torque checks at 1.44 N·m with only 0.2 mm of each 10 mm face engaged. Ink now leaves those checks open. For a declared gear mesh, Ink checks each gear’s own face width before accepting its catalog bending or surface torque limit. A hub in the way, a missing width or uncertainty about the exact ends can also leave the rating open. Overloads still fail. A rating checked on a gear alone says nothing about engagement. Ask the maker for a rating at the actual width and operating conditions. Don’t scale torque in proportion to overlap.
- **KHK DS1-40.** A gear mesh using this part directly can stop before checking the load because the relation cannot read its lubrication rules. If that happens, check the pair with the maker. Keep the temperature and lubrication requirements in the design.
- **Measure coupling bores and shaft insertion.** A passing motion check can leave a shaft too narrow or too short to engage. Compare each bore with the shaft at that end and check how far the shaft enters the coupling. Include the weight and pull of moving wires when checking loads.
- **Weigh the complete product.** The ifm O6P300 model weighs about 65.3 g. The sensor with its 2 m lead is listed at 81.5 g. An earlier calculation passed a 75 g limit using the housing alone. Check the modeled weight and omissions with `ink mass`. A density integral can still give an estimated yes. Run `ink check FILE --stage proof --require-proven` and use the installed weight, including any cable the support carries.
- **Recheck weight limits after resizing a part.** A copied weight once let a 10 g part pass a 6 g limit at its old 5 g weight. Ink now leaves that claim open. Check the part with `ink mass` and use its density in the requirement, for example `(require limit (integral root/a (attr density) < 6g))`. If a longer shape represents the same rod extending, mark the parameter as a change of pose with `(attr mass-params (data out "pose"))`. Otherwise Ink can scale the weight with volume. A rigid translation preserves weight. Verify the actual weight before relying on a load calculation for a different size.
- **Moving belts in older designs.** If the numeric body argument `shift` only advances the teeth on a fixed-length belt, add `(attr mass-params (data shift "pose"))` beside the mass. Use this only when the same belt stays on the machine. If the imported part named `belt` is the exact product to buy, identify it with `(attr spec belt.spec)`. Verify the tooth count, pitch and width and recheck the motor load.
- **Recheck exact limits.** Earlier calculations could round a strict comparison the wrong way. For a width ranging from 3.7 to 4.9, the square of half the width equals 3.4225 at the lower end. Ink now rejects the claim that it always exceeds 3.4225. More complex formulas can still require a search. Check the worst case independently before relying on a pass with no margin.
- **Recheck belt tension and pulley position.** [Five earlier designs used 15 lbf per run](#before-running-a-belt-drive). Check both runs together against the permitted shaft load at the pulley. Check fasteners separately.
- **Check continuous torque and heating separately.** A motor can pass individual checks while its speed, torque or shaft load remains open. A sudden speed change can leave peak torque and average heating unknown. Ink now carries an estimated load into the motor check. Check the maker’s curve at your operating speed, current and supply voltage. A stall torque alone cannot tell you what a motor can deliver continuously.
- **Weigh the load before choosing a motor.** Earlier versions of `ink effort` could report verified motion and proven force bounds for a load with estimated geometry. In 0.3.11, a recognized shape estimate leaves the affected drive’s force bounds open. Enter the load’s measured mass and check again. Account separately for the weight and pull of moving wires.
- **Retain bearings in both directions.** A 608ZZ on a 7.992 mm shaft in a 22.020 mm through bore was counted as held with no end stops. The fit check now reports that the bearing can slide out. Check the actual fit at both races and verify that any shoulder, cover or retaining ring can take the axial load. A nominal fit or a sampled stop alone cannot establish retention.
- **Check pull-out strength independently.** Read the estimate in `ink verify fastener-fit` and use `ink check FILE --stage proof --require-proven` to leave estimates open. For heat-set inserts, confirm the pilot diameter, depth and wall against the maker’s instructions. A nominal diameter alone gives no tolerance.
- **Confirm every load-bearing screw’s property class.** Without a class, Ink assumes class 8.8 for plain steel, alloy steel, carbon steel or no material. A material listed only in a supplier offer is ignored by the strength check. Specifying a different material on a catalog screw can override its class. Unsupported classes such as A4-70 leave the strength check open. PA66 and PEEK screws can pass on typical strengths. Check the screw itself separately from the thread fit.
- **Check thread direction on hand-drawn fasteners.** Older checks could accept a left-hand screw in a declared right-hand thread. Draw the thread on the bolt and draw or specify the mating thread. Ink assumes right-hand threads for catalog screws and bolts drawn without a thread. A tapping hole alone leaves the choice of hand to the shop.
- **Check the full part near a symmetry plane.** A sharp V on the mirror plane passed a 150 MPa limit by estimate at 94.9 MPa on 1 mm cells. Refinement gave over 250 MPa. A second V just 0.05 mm off the plane passed a 170 MPa limit by estimate at 81.4 MPa. Ink now leaves both limits open. With 0.03125 mm cells at the second notch, the solver reported 234 MPa at the sharp corner and 62 MPa elsewhere. The main peak excludes that corner. Neither reading establishes a safe load. Model the whole part, use the actual root radius, refine there and check the cell size the solver used. A cut narrower than a cell can still escape detection.
- **Stress at small features can exceed the reported peak.** At 50 N a shallow groove in a bar gave 95.56 MPa on the original grid and 125.75 MPa with finer cells at the cut. The 110 MPa limit now stays open. Neither calculation establishes the true peak. Check every loaded step, slot, groove and inside corner. If the stress keeps rising or the result stays undecided, change the design or obtain a more detailed analysis before using the part.
- **A small contact can hide a stress peak.** On a plate with a 3.5 N load over a spot about 0.15 mm across, a coarse calculation gave 120 MPa and passed a 149 MPa limit. Finer cells at the contact gave over 151 MPa. Ink now leaves the coarse result and safety factor open. Check narrow strips and groups of contacts individually. The check can miss a peak within a larger loaded area. Check the edges of pressure patches as well, especially where the applied pressure changes abruptly.
- **Check each hollow in an SLS or MJF print.** A 6 mm vent on one side of a pulley could hide a 2 mm exit on the other. Ink now checks the chambers it finds separately against [Protolabs’ 5 mm guidance](https://www.protolabs.com/media/viknghfd/pl_3dp_design_rules_en.pdf). Sampling can miss a pocket. Confirm with the shop that powder can flow out of each one.
- Printed strength estimates ignore layer direction. Test in the intended orientation.
- The sheet-metal check can miss a narrow neck between two V-shaped cuts or pass a part with bends unchecked. Check the narrowest strip and each bend radius against the shop’s limits.
- **Check purchase quantities.** Recreate older parts lists that counted an APEM Q-series panel LED’s nut as a second LED. Compare pack counts and prices with the seller’s listing before ordering.
- **Keep STEP verification on.** It samples the part, so a “verified” file can still be missing a small enclosed cavity. Belt teeth can shift by 0.03 mm within the default 0.05 mm tolerance. Check critical sections and belt alignment before machining.
- Ink can reject overhangs that powder supports in SLS or MJF printing. It can also reject small or deep drilled holes, laser cuts and bends a shop offers. Check the shop’s limits for your process, material and thickness.
- Check the play and retention of pivots, captive washers, locked stop screws and glued bearings. Ink may ask whether a gap is intentional. For a bonded joint, verify the adhesive’s gap and strength limits.
- **Check starting surges.** If Ink asks how long a surge lasts, compare the pulse with the fuse’s time-current curve and check wire heating before changing the protection.
- **Check battery voltage at full charge and near empty.** Ink uses the specified operating range. A nominal 22.2 V alone leaves the range open. A 6-cell LiPo pack can reach 25.2 V when full, above a 24 V input limit. Check the cut-off voltage and wire loss against the minimum voltage at each load.
- **Check the charger against the pack and its protection board.** Ink compares charging voltages where specified. For a custom battery without a separate charging voltage, Ink treats the high end of its stated operating range as full charge. Check chemistry, cell count, voltage tolerance, temperature, charge termination and balancing. Current through batteries in series and the effects of charging while powering other loads can remain open.
- **Recheck heater current at the highest supply voltage.** A 12 V, 2 A heater marked `(load resistive)` draws 2.2 A at 13.2 V assuming constant resistance. That exceeds a 2.1 A contact rating. Check cold starting current and resistance tolerances separately.
- For positive-earth supplies, shared positives, earth bonds and current-sense resistors, check the actual return paths and voltage drops before changing the wiring.
- For series lamps and indicators across switches, check the voltage at each load in every switch position. A rated operating point alone cannot establish how the voltage divides. Verify the transformer’s centre tap against its winding diagram.
- Check shared resistors, parallel outputs and unused open-drain pins against the chip maker’s wiring instructions.
- **An unreadable rating leaves that check open.** The rest of the proof can now run. Look in `not_checked` for missing sources or malformed ratings and correct them on the named part.
- STEP export can refuse designs that open in Ink. Place swapped parts directly, update old mounting point names and install the catalog locally if a downloaded part is missing. If a knurled DIN 464 or DIN 653 thumb screw stops export, try `--freeform --threads nominal` only if a smooth cylinder can stand in for the thread.

#### Before you drill or order mating parts

**Recheck old drawings before machining.** A clearance can depend on estimated catalog dimensions. Regenerate earlier drawings and check the critical features against the maker’s drawing or the part itself.

| Part | What to check |
| --- | --- |
| goBILDA servo plates and frames | Recheck holes on 1800-0040-0001 and 1801-0040-0001 and the length of 1800-0040-0001. On 1800-0040-0002, 1801-0048-0002 and 1802-0043-0002, use goBILDA’s 67.7 × 16 mm servo screw spacing. The 1802-0043-0002 frame is 74.4 mm long. Check all eight face holes and twelve threaded edge holes on 1802-0043-0001. |
| goBILDA Yellow Jacket motors 5202 and 5203 | The two outer screw holes have moved a quarter turn relative to the encoder plug. They sit in a slot 4 mm below the face. Check screw length or use the four holes on the 16 mm square. |
| Adafruit 4991 rotary encoder board | Earlier drawings mirrored the seven encoder holes and rotated four components half a turn. Check copied holes and space above the board against Adafruit’s board file. |
| Euclid Probe V4 | The board has no 4 mm screw holes at the bottom corners. Remove mounts that rely on them. |
| Neutrik NE8FDP and NE8FDP-B Ethernet jacks | Ink 0.3.10 underestimated the space needed behind the panel by the panel thickness. In 0.3.11, enter the thickness in millimetres, for example `(panel 2)`, and recheck. Leave at least 34.55 mm behind the panel, plus room for the plug and cable. |
| WCP-2143, WCP-2436 and WCP-1424 | The two hex shafts are sold 6 in long. Recheck models that assumed 4 in. On the WCP-1424 wheel hub, the three screws are drawn back to front. |
| VEX 276-2169-001, 276-7572 and 276-3878 | Allow 9.5 mm across the hubs on 276-2169-001. Gear 276-7572 has none of the six round holes shown in earlier drawings. Ink still shows sprocket 276-3878 as a flat 6.35 mm disc without its hub. Measure its full width before choosing spacers. |
| mjbots pi3hat r4.4 and r4.4b, power_dist r4.5b | Recheck clearance above both pi3hat XT30 connectors and all six power_dist outlets. Earlier models could leave 2.4 mm too little room over the outlets. |
| Orange Pi 5 Plus and LattePanda Delta 432 | Allow for the Orange Pi connector that rises 9.9 mm above the board and both LattePanda GPIO strips. Check the lid clearance. |
| Hammond 1591MBK, 1591DBK and 1591EBK | Recheck the lid screw and post positions. Earlier drawings also omitted two posts on the 1591EBK. |
| Hammond 1590E, 1590DD, 1590BX and 1590X | A close-fitting board can hit the walls near the floor. |
| Takachi WP5-7-2C, WP8-10-4G, WP10-10-4G, WP11-15-4G and WP20-28-7G | Earlier drawings put the corner screws 5 to 11 mm too far out along each axis and omitted board posts. Check the two additional lid screws on WP20-28-7G. |
| Thorlabs DET36A2 detector and PDXZ1 stage | Facing the detector, the side post hole is on the left, on the BNC side. Recheck the stage’s three bottom and four top dowel holes against Thorlabs’ drawing. |
| Thorlabs C1511 and PD1T, AndyMark am-3922b | Earlier C1511 drawings omitted 12 of the 49 holes, including all eight for cap screws. On the PD1T the centre hole goes through, with 2.5 mm of thread. For a close fit, check the 26 AndyMark holes shown as 0.375 in against the drawing’s 0.378 to 0.382 in. |

### Before you drill a mount or size a motor

These warnings apply to new designs and to parts already made from Ink 0.3.10 drawings. Recheck existing hardware even if you update the catalog.

The MyActuator RMD warnings below apply to releases 0.3.2 through 0.3.10, which used the same joint geometry. Check the locating holes, shaft clearance and fixed and moving faces against the maker’s drawing and your actual joint before cutting a plate.

- **Load from wiring.** Even when `ink effort` reports verified motion, the force and power calculations can omit the weight of wires in the model. A joint can pass its effort limit with too little torque to hold the load. Include the weight of wiring the joint carries. Check how the load and cable pull change over the full travel.
- **CubeMars AKE40-6, AKE50-8, AKE60-8, AKE80-8 and AKE90-8.** **Keep clear of the outer shell and the spoked back.** Treat both as rotating at motor speed. Attach the frame to the stationary middle flange. The inner output turns more slowly. Keep wires, fingers and brackets away from the back. This motion is inferred from manufacturer models and photos. Verify it on the actual motor before installation. Recheck both bolt patterns against the maker’s drawing. On the AKE60-8 the mounting face sits 0.5 mm behind the output face, 0.25 mm closer than the old model showed.

  Check cable clearance on the actual motor before drilling. On the AKE80-8, the black V lead lines up with an M3 mounting thread. The 3.1 mm through holes sit 30° away. On the AKE90-8, the drawing suggests about 23.5° counterclockwise from V to the next M4 thread when facing the output. The maker gives no exact angle, so measure yours.

- **MyActuator RMD-X6-P20-60-E and RMD-X6-P20-50-E-L.** Never bolt one plate to both front rings. Only the inner disc turns. The fixed outer ring sits 3 mm behind it. Ink 0.3.10 drew the faces level and spaced the outer holes every 30°. The actual spacing varies. On the 60-E, Ink also placed the mount on the back of the housing. Check which side your plate attaches to.
- **MyActuator RMD-X8-P20-150-E.** Ink 0.3.10 drew ten M4 holes every 36° on the fixed front ring. The fixed ring has ten M3 mounting holes spaced unevenly around an 88 mm circle. The output has two 4 mm locating holes on the 55 mm circle.
- **All three MyActuator joints above.** Each fixed ring has ten M3 mounting holes and two hollow 5 mm locating pins that project 2 mm. The gaps between adjacent mounting holes are 22.5°, 45° or 67.5°. Each 67.5° gap contains a locating pin. Do not use the pins as screw holes. Allow for both pins or the mounting plate will not sit flat. Check hole positions and usable thread depth before drilling or choosing screws.
- **MyActuator RMD-X8-P9-25-C-N.** Do not drill or reuse a plate based on the six M5 holes in Ink 0.3.10. The output face has one M5 hole on a 28 mm bolt circle and three M4 holes on a 31 mm circle. The M5 hole moved in the model. Check every position against the X8pro-P9 V2 drawing. Allow clearance for two 4 mm locating pins that project 2.5 mm from the output face, or the plate will not sit flat.
- **MyActuator RMD-X6-P8-8-C-N and RMD-X6-P8-8-R-N.** Check the alignment of your plate against the actual joint. Ink 0.3.10 omitted the 3 mm locating hole, slot and 56 mm shoulder on the C-N. On the R-N it showed a 5.5 mm slot where the actual slot is 3.5 mm long.
- **MyActuator RMD-X10-P7-40-C-N, RMD-X10-P7-40-R-N, RMD-X10-P35-100-C-N and RMD-X10-P35-100-R-N.** Recheck the 48 mm output, 76 mm shoulder, locating hole and slot before cutting a plate. For the M4 holes on the 106 mm bolt circle, the drawing specifies 4.5 mm of thread at the front. At the rear it specifies 4 mm on the P7-40 and 3 mm on the P35-100. Check usable thread on the actual joint before choosing screws. The drilled hole can extend beyond the threads.
- **MyActuator RMD-L joints.** Do not route a cable or shaft through the centre. The opening on the output side ends inside the joint. Ink 0.3.10 showed a passage through the back on both C and R versions of the 4010, 4015, 5005, 5010, 5015, 7015, 7025, 9015 and 9025. Reroute any design that uses this passage and recheck clearance. On the 9015 and 9025, Ink also showed two screw heads above the flat output face. Check your plate against the maker’s drawing.
- **MyActuator RMD-X4-P12-10-E, RMD-X4-P12-10-E-L, RMD-X4-P36-36-E and RMD-X4-P36-36-E-L.** Recheck the plain locating holes separately from the M3 screw holes. Ink 0.3.10 placed some on top of each other or omitted them. On the P12-10-E, check the threads below the front recesses and measure the output locating holes before choosing pins. The drawing shows 3 mm depth and the maker’s CAD model shows about 2.1 mm. On the P36-36-E-L, Ink 0.3.10 omitted the plain entry to each of the four rear M2.5 holes. The drawing shows an 11 mm long, 2.7 mm wide entry before the thread. Allow for it when choosing screw length.
- **MyActuator RMD-X8-P9-32-R.** Use the six M4 mounting holes on the 38 mm output circle. Ink 0.3.10 also showed M4 threads in three plain 9 mm recesses on the 34 mm circle. Do not fasten a plate there. The maker’s CAD shows three separate 3.3 mm bores on a 35 mm circle, starting 1 mm below the face. The drawing specifies no mounting threads there. The drawing and CAD model disagree on the recess depth and the front M3 hole depth. Measure both on the joint.
- **MyActuator RMD-X8-P20-120-E.** The fixed ring has ten M3 mounting holes and two hollow 5 mm locating pins. Allow for 2.5 mm of pin projection on this model. The maker specifies 8 mm of M4 thread on the 55 mm output circle. Ink 0.3.10 showed 10.1 mm for eight holes. Do not rely on that extra depth when choosing screws.
- **MyActuator RMD-X10-P20-200-E.** The fixed front ring is 9.5 mm behind the output. Ink 0.3.10 drew it 0.3 mm too far forward. The rear has four pairs of M4 holes on a 115.6 mm circle. Ink 0.3.10 showed only four threaded holes. Check screw engagement below the recesses. Measure the output locating holes before choosing pins. The drawing shows 5 mm depth and the maker’s CAD model shows 3.5 mm.
- **MyActuator RMD-X4-P6-3-C-N and RMD-X4-P6-3-R-N.** Ink 0.3.10 omitted the recesses above the three front M3 threads. Each recess is 3.5 mm across and 2.5 mm deep. Account for that depth when checking screw engagement.
- **MyActuator RMD-X6-P36-40-C-N and RMD-X6-P36-40-R-N.** The front rim sits 0.5 mm behind the output face, 1 mm closer than Ink 0.3.10 showed. Ink also filled in the stepped recess at the centre. The maker’s CAD shows an 18 mm opening that narrows to an 8 mm step and a 3 mm blind hole. Do not route a shaft through it. Check the actual recess and clearance around the turning disc before machining.
- **MyActuator RMD-X12-P20-320-E.** Measure the fixed ring from the output face. The 109 mm shoulder sits 3 mm behind the output, then the ring sits another 12.5 mm back. Ink 0.3.10 placed the ring 12.5 mm behind the output instead of 15.5 mm. Recheck plate clearance and screw length.

### Shaft clearance

Ink 0.3.10 put these shafts on the wrong side. Check the mount opening, propeller clearance and any attached coupling against the actual motor before cutting or applying power.

- **T-Motor TMOTOR-U15-II.** The shaft turns with the propeller hub. Ink showed it stationary at the mount. The propeller seats on the hub, 12.5 mm farther out than Ink showed. The hub and shaft together project 22.5 mm from the motor bell.
- **T-Motor MN501-S, MN505-S and MN601-S.** The short shaft projects from the propeller side. Ink showed it sticking out of the mount.
- **T-Motor AT2814 LONG and Scorpion SII.** The long end projects from the wired mounting side. Ink exchanged the long and short ends.

**Updating a design that uses `shaft`**

- **AT2814 LONG and Scorpion SII.** Choose the end your hardware uses. Replace `shaft` with `mount-shaft` for the long end through the mount, or `bell-shaft` for the short end on the turning bell. The error message gives both lengths. Leave a hole in the mount for the long end.
- **AT2814 LONG root assemblies.** If your instance is named `placed`, change `(frame-of placed shaft)` to `(frame-of placed mount-shaft)` or `(frame-of placed bell-shaft)`. Use your own instance name in place of `placed`.
- **MN501-S, MN505-S, MN601-S and U15-II.** Keep `shaft`. Ink moves attached parts to the corrected tip and reports the shift when you check the design. Recheck clearance before machining. The U15-II tip moves 105.5 mm from its former position.

<details>
<summary>Affected MN, AT and Scorpion shaft variants</summary>

- AT2814-LONG-900KV, AT2814-LONG-1050KV, AT2814-LONG-1200KV
- MN501-S-240KV, MN501-S-300KV, MN501-S-360KV
- MN505-S-320KV, MN505-S-380KV
- MN601-S-170KV, MN601-S-320KV
- SCORPION-SII-2205-1490KV, SCORPION-SII-2205-1585KV, SCORPION-SII-2205-1900KV
- SCORPION-SII-2208-1100KV, SCORPION-SII-2208-1280KV
- SCORPION-SII-2212-885KV, SCORPION-SII-2212-960KV, SCORPION-SII-2212-1400KV, SCORPION-SII-2212-1850KV
- SCORPION-SII-2215-900KV, SCORPION-SII-2215-1127KV, SCORPION-SII-2215-1400KV, SCORPION-SII-2215-1810KV
- SCORPION-SII-3008-1090KV
- SCORPION-SII-3014-1040KV
- SCORPION-SII-3020-780KV, SCORPION-SII-3020-890KV, SCORPION-SII-3020-1110KV
- SCORPION-SII-3026-710KV, SCORPION-SII-3026-890KV, SCORPION-SII-3026-1190KV
- SCORPION-SII-3032-690KV, SCORPION-SII-3032-880KV

</details>

### Other catalog checks before assembly

- **Hydraulic hoses that double back.** Ink 0.3.10 can cut off part of a hose that runs back past either end. A clearance check can miss a collision, and a verified STEP file can still have a gap. Before fabrication, trace the entire route against your design, check that the hose reaches both fittings and recheck clearance along the return.
- **Hobby servo cable slots.** Ink 0.3.10 drew the cable at the end farthest from the output shaft. Ink 0.3.11 draws it at the end nearest the shaft. Before cutting a slot, check which end the cable leaves on your servo, measure the exit height and check the cable route. For the OSH Cut gimbal, both servo windows are now 41.6 × 20.6 mm, each 0.2 mm longer. Keep the tab screw rows 51.2 mm apart.

  Affected models include TowerPro SG90, SG92R, MG90S and MG996R, DSSERVO DS3218, DS3225 and DS5160, Futaba S3003, EMAX ES08MA (ES08MA II), Spektrum SPMS614 and goBILDA 2000-0025-0002, 2000-0025-0003 and 2000-0025-0004.

- **T-Motor propeller hubs.** Before drilling, compare the complete hole pattern with the actual motor. Ink 0.3.10 showed the wrong angle between bolt circles on U8 II Lite, U10 II, U11 II, U12 II, U13 II, U15 II, MN805-S and MN6007 II. Check all three circles on the MN6007 II. Each has four holes.
- **MN805-S threads.** The maker’s drawing shows eight small holes on the 20 mm circle but labels only four as M3. Check which holes are threaded on your motor before choosing fasteners. Do not rely on all eight taking screws.
- **ISO7380-1-M5x10 button screw.** Ink 0.3.10 lists class 12.9 for the screw and class 10.9 for the McMaster 91239A224 offer. Do not use the 13,800 N figure for that offer. Check the supplier’s rating for the exact screw.
- **Adafruit 997 valve (ADAFRUIT-997-VALVE).** Ink 0.3.10 drew the spade terminals across the pipe. They project along it near the end of the coil. Check the mounting holes and allow room for the connectors and leads on the actual valve.

### Commands and compatibility

- **Read what the proof left out.** In `not_checked`, `ink check --stage proof` now groups joints with no stated drive or holding force, missing travel or speed limits, and parts whose ratings no requirement checks. It also flags an unasked tipping check when the design names feet, a floor or a bench. These notices alone leave the verdict unchanged. A drive through a belt, gear or screw counts as a motor drive.
- **A gear on a rack is proven clear over one tooth, and so is a ring gear with lugs.** Each was searched over its whole travel. `ink interfere` on a two-jaw rack gripper passes in 30 s, where it had no answer in 170, and on a planetary actuator whose ring has four lugs in 31 s.
- **Help names every action.** `ink help bom`, `ink help buy` and `ink help verify` left out or misdescribed some of what those tools do, `ink help print` spoke only of MCP, and `verify.check` and `verify.poses`, which are gone, were still offered over MCP.
- **Catalog estimates are easier to spot.** Ink can route a cable past a part with estimated features and load designs that use measurements of that part. Check the assumptions in the part notes and proof report before relying on a close fit.
- **Imported motions can span a longer interval.** Ink now bounds shapes and belts over both files’ time spans. A model with `(t-span 0 4s)` can import one with `(t-span -1s 4s)` without stopping the clearance check at −1 s.
- **A hex bolt's head stays in its pocket.** In a `(bolt-pattern ...)` with a nut, a bolt whose head has corners keeps the orientation of its frame and the nut turns to the thread, as in 0.3.10, so a head held in a printed hexagon pocket no longer cuts into it. A round-headed screw turns, and a nut in a slot stays. `(held nut)` keeps a nut in its pocket under a hex head. Where a bolt or nut of a pattern cuts into another part, `ink check --stage proof` says which to write.
- **A ring gear is proven clear of its planets.** Internal gears, bevel and worm gears and chain sprockets of the catalog drew their teeth by a rounded pitch, so none was an exact copy of the next and a mesh was searched over the whole motion. They are counted exactly now. `ink interfere` on the planetary gearhead passes in 26 s, where its ring was never settled. To draw teeth so yourself, take the angle by `(from-copy n (atan2 y x))`, not `(mod (atan2 y x) (/ (* 2 pi) n))`.
- **Exporting to STL or 3MF again is faster.** Every export measured how far each mesh lies from its shape, though the mesh was made before and kept. That is now kept with the mesh. After one part of a large assembly is changed, only that part is made and measured. Files and answers are the same, and a first export takes as long as before.
- **A moving assembly need not be called `root`.** A file whose one moving assembly is not called `root` can now pass, where it stayed `incomplete` with nothing named.
- **A pass on estimates has its own verdict.** `ink check --stage proof` and `ink require` report `passed_on_estimates` when a pass relies on an identified estimate. In scripts, read `verdict` and `estimated_yes` in JSON. The staged check’s `coverage_line` describes the scope. `ink require --plain` flags estimated passes.
- **Recheck motor speed and torque.** A proof can now fail a motor that exceeds its rated torque or runs beyond the last speed on its curve, even when the design contains no explicit motor requirement. A drive that reached 1,125 rpm on a curve ending at 660 rpm used to pass. Look under `motors` in `blockers` for the limiting motor. Check `not_checked` for missing curves, uncertain loads and joints without an identified drive. State gravity and the motion, and use `(require NAME (within-ratings PATH))` to ask for the motor’s ratings explicitly.
- **Check loads on the shaft.** Ink combines the pulls from belts, chains and cables with other loads on the shaft. If both the force and the bending moment exceed the maker’s rating, look for `shaft_load` in `blockers`. If only one exceeds the rating, the maker’s single reference point may be insufficient to decide. Missing tension or a missing rating can also leave the check open.
- **Read the proof summary.** The `headline` field flags unchecked motors and shaft loads alongside the verdict. Review `not_checked` even after a pass. Check the motor’s heating over the full duty cycle.
- **Motor speed and timing.** `ink effort` now fails a motor driven past its published speed range and reports when the limit was exceeded. Earlier versions could report the duration of a time step in place of that instant.
- **Scripts that read motor effort.** When Ink cannot resolve a load or a transmission loss, `effort` can be null. A partial result appears in `effort_incomplete` or, over a span, `peak_incomplete`. On a sprung drive, `rigid` gives the calculation with no spring motion. Do not size the motor from a partial result.
- **A load you wrote down and nothing checked is no pass.** `ink check --stage proof` said "passed" for 30000 N on a bearing whose ratings nobody asked, or 5 MPa on a printed tank. A `(fact ...)` that nothing reads now leaves the proof incomplete, and the answer names it and says what would read it. Loaded parts with no rating, gears and belts among them, are named in `not_checked`.
- **Refine evenly for a strength claim.** An open `max-stress` or `min-safety-factor` claim no longer advises splitting the cells about its peak alone. That could settle the claim on one peak and pass over a higher one elsewhere, on cells too coarse for it: a wrong yes. Where you added such a `(refine ...)` to a part with more than one tight curve, ask again with a finer `(res ...)`.
- **Gears in mesh are proven clear sooner.** A flat in a pinion's bore, or a few holes in a wheel, had every tooth of the mesh searched in turn. One tooth of each now stands for all. Two printed actuators went from 42 s to 9 s and from 88 s to 40 s in `ink interfere`, with the same answers.
- **A bolt head in a pocket of its own shape is no longer called stuck.** With a hexagon head held in a hexagon pocket and a nut turned on the other end, `ink check` said the bolt "cannot be got in or out", as if the head had to turn on its way in. Where the bolt is proven to slide in as it stands, that is now enough. With no nut, or with something over the pocket, it is still an error.
- **A drawing keeps a bore whole past its ring groove.** A Ø28 bearing seat 12 mm deep, with a retaining ring's groove near its mouth, was called "Ø28 THRU" and "Ø28 ↧8". It is now "Ø28 ↧12", and the groove has its own line: "GROOVE Ø29.4 × 1.3 WIDE, 2.7 FROM FACE". Drawings of such parts made before should be drawn again.
- **How deep a clash is said to be is "at least".** The deepest point found, at the deepest moment looked at, may not be the deepest there is. The words say "overlap by at least 1.25 mm", and `depth_is` beside each `depth` says so in the JSON. Bounds said in words are rounded so that they still hold: "at least" and "proven clear until" down, and the move that parts two solids up.
- **A picture says what is not in it.** `ink render` puts a strip under the picture: "Not shown: b5, b6 (no answer at t = 1 s)", or "Only a guess: lead does not fit". The picture is that much taller than `--size`. `--no-note` leaves it off. A GLB (`scene.extras.ink.not_shown`), a 3MF's description, an STL's header and a DXF's comment say the same, and so do the viewer's `--snapshot` and `--video`, along the foot.
- **Proof exit codes.** A pass returns 0, a failure or incomplete result returns 3, and an error returns 1. This applies to `ink check` with `--stage proof`, `--cable-clearance`, `--brake-profile` or `--die-opening`, and to `ink require`, `ink interfere`, `ink print-check` and `ink verify`. A plain `ink check`, `--load` or `--stage edit` still returns 0 when it can answer. Even with `--require-proven`, a proof with `nothing_to_check` returns 0. Require `passed` in the JSON verdict and confirm the intended checks ran.
- **`*` in a name.** `--name`, `--target`, `--targets` and the part lists of `ink verify` take `*` for any run of characters: `ink require m.ink --name 'wiring:*/laid/*'` asks of every wire laid. A name that matches nothing is an error, exit 1, that says nothing was checked and names the nearest. `ink inspect` exited 0 where none of its targets was there; it is an error now, and exits 3 where some are missing.

### Ordering and fabrication

- **Order by manufacturer’s part number.** A line with a maker and part number can be ready to buy without a named shop. Check the seller’s pack size before ordering. A price per pack now needs a confirmed pack size. Otherwise the line stays on hold and contributes no cost to the subtotal.
- **Sourcing and cost are separate.** `ink buy plan` shows how to obtain each line and what’s missing. A missing source, unavailable stock, pending review or failed check keeps `ready_to_order` false. `ready_to_procure` also requires prices. A partial total says how many lines it covers. A stated fabrication process identifies a part to make. Solder joints marked `(attr process "solder")` are counted without adding a purchase. Run the proof separately for strength, wiring and motion.
- **Check the grade, temper and pack size.** Unresolved instructions such as “T4 only” or “left-hand version” hold the line for review. So do ambiguous grades, missing tempers, conflicting pack sizes or a mix of cuts and packs.
- **Recheck cut and print files made with text settings.** In 0.3.10 an order for an 80 mm plate could include a 60 mm cut file after a text override. `ink buy` now refuses to export fabrication files when the list’s settings differ from the saved design, including text parameters. Put the intended value in the file as its default, regenerate the list and check the exported dimensions. Check files you have already sent to a shop.
- **Offers that conflict with the design are excluded.** An offer for a 121 °C Buna-N O-ring could replace a 225 °C FKM one. `ink bom` and `ink buy` now explain why an offer with a different material or a weaker stated rating was excluded. Check any limits the seller leaves unspecified.
- **Confirm the maker even when bearing numbers match.** The catalog’s Koyo 608-2RS has a basic dynamic load rating of 4,100 N. An AMPEC 608-2RS listing gives 3,296 N. Older search results and saved lists can show both. Confirm the maker and rerun the load and life checks for any substitution.
- **The cut list includes supplied leads.** `ink bom` lists leads marked `(supplied)` with the part they come with in `supplied_with`. Their lengths add nothing to the spool order.
- **Print the part in the orientation you checked.** A body’s stated print pose, for example `(attr orient "rot-x 180")`, now applies to the print check, single-part STL and 3MF exports and slicing. A conflicting `--build-dir` is an error. If the part requires supports, verify the sliced toolpaths separately.
- **Check holes near edges and narrow cuts.** The machining and printing checks now look for bores that break through a side wall. Small laser-cut holes and slots without an applicable shop rule stay open for confirmation. Very small features can still escape sampling.
- **STEP now supports expanded polygon extrusions** such as `(- (extrude-z (polygon ...) a b) r)`. These and offset arc polygons require verification. Both `--no-verify` and `--allow-unverified` refuse them. If rounding makes the corner shape ambiguous, the exporter asks for explicit dimensions.
- **STEP export detects source edits.** If a file changes between reads or before the final check, the export stops with `source_changed`, names the file and preserves the previous export. Save the design and retry. `ink inspect --construction` lists the files and contents under `files`.
- **Check old STEP files against the latest design.** An earlier check passed a file missing a 0.7 mm cavity next to a bore. `ink step verify` now checks more locations around small features and on separate shells. It still samples the surfaces. Regenerate the file after edits and inspect critical features before machining.
- **Verify STEP volumes again.** A thin sleeve changed by 0.52% could pass a 0.5% volume check. Ink now compares the STEP file with the full calculated range for each part. Opposite changes to two copies can cancel in the assembly total. If Ink cannot resolve the comparison, verification fails with `volume.status` set to `inconclusive` and `volume.passed` set to null. Thin features and moving wires can take longer. Inspect critical sections even after a pass.

### Fasteners

- **Hand-drawn nuts.** A smooth hole as wide as the screw leaves thread engagement unknown. Draw the thread, model the tapping hole or specify the thread at its mouth. For example, put a frame called `bore` on the hole axis at the face of the nut and add `(attr threads "bore=M5x0.8")` for an M5 × 0.8 through thread. A tapping hole still needs to be threaded in the shop. For a purchased nut, use its catalog part.
- **Left-hand bolts.** Ink reads the thread direction from a bolt’s modeled helix. For a matching M4 × 0.7 thread, model the left-hand thread in the nut or add `(attr threads "bore=M4x0.7-LH")` to a nut with a frame named `bore` at the hole. Check clearance separately.
- **Heat-set inserts need a hole they can grip.** Name the part that holds the insert with `(relate insert host (heat-set insert.spec))`. Ink checks the drawn hole against the maker’s dimensions, even if you typed in a different diameter. If Ink can’t tell whether the plastic will soften under heat, it asks you to check the material.
- **Nuts need a seat as screw heads do.** Ink now checks the face a nut clamps against and reports a nut that hangs clear of the part, or bears on one side only with less than 40% of its face. If too little of a nut or washer is seen to bear, Ink asks you to check the seat. A stop screw locked by two nuts, or a shoulder screw that leaves a lever room to turn, used to fail for the gap under its head. Ink now asks whether that gap is intended.
- **A glued bearing seat is checked against its adhesive.** Name the product on that pair, `(relation glue (data adhesive "LOCTITE 638"))`, and Ink holds the gap to Henkel’s limit, 0.25 mm on the diameter. That is the one adhesive it knows so far. With any other, or none named, the limit stays open. Ink doesn’t check how strong the bond is, so the check stays incomplete even within the limit.
- **More plastics and rubbers are known by name.** Ink read “PBT / stainless steel” as metal alone, so a thread in such a part could pass. The check now stays incomplete until you give the body the material the thread is cut in. New names include polyamide, PBT, PPA, phenolic, polyacetal, EPDM, polyurethane and neoprene.
- **Axial pull on a screw.** With `(fact axial ...)` and `(within-ratings ...)`, Ink checks the receiving thread, nut or heat-set insert as well as the screw. A partially engaged nut gets no more than its stated maximum. With unknown screw strength, the receiving thread alone can rule out a load but cannot establish that the joint will hold.

### Simulation

- **Large spring deflections can leave a limit unsettled.** Ink now accounts for more of the error in its force estimate. When the approximation breaks down, Ink can stop and name the part and its deflection. Close limits can still pass incorrectly, especially when springs carry one another. In a test of 1,266 simulated peaks, 11 still passed a limit 2% below the peak. Check critical travel and loads independently.
- **Gravity and applied loads follow the deflected part.** A 1 kg upright arm on a soft hinge leaned 0.562° where the old estimate was 0.287°. Recheck limits that relied on the smaller angle. If a spring cannot hold up a part, Ink reports limits crossed as it falls and leaves other limits on that motion open.
- **Each spring is followed at the precision its motion needs.** A large swing no longer reduces precision for an independent part. If one part falls or starts unsupported, Ink can still answer for parts that share no load, belt or mount with it. In `ink effort`, `simulated.left` names joints unsupported at the start.
- **Simulated motion can be checked for collisions.** With `(simulate ...)`, `ink interfere` and the full proof could stop with “the design … has changed since the pairs were planned” even when nothing changed. They now keep the simulation inputs across time steps. The resulting clearance is an estimate.
- **A gap that a spring could close stays open.** In 0.3.10 a 0.24 mm gap passed despite 0.49 mm of sag. With `(springs)`, clearance checks and written gap requirements can still clear two fixed parts or two parts known to move rigidly together on one joint. Other pairs can leave the proof `incomplete`. A clash along the commanded motion still counts. Use `(following-error PATH)` to estimate deflection.
- **A part that states its spin inertia keeps its weight.** Ink took any part with `(attr spin-inertia J)` turning about its own z to be balanced there, whatever its shape. A 0.5 kg lever 200 mm long, held at its end, asked nothing of its motor and passed a 100 N mm limit; it needs 490.5. The pull on its bearing as it turned was lost too. The stated value now replaces that one moment, and the weight stays where the shape has it. One smaller than the part can have (a CAD program's, about the part's own centre) is refused, and Ink says what to state. A yes on such a part may turn into a no: ask again.
- **What sticks out past a groove is weighed as it is.** A spinning part is weighed as its round core and the rest. Where a groove turned all round it also crossed a lug, a tooth or a cable gland, the metal the groove takes from those was still counted, so its imbalance, and the forces that makes, were wrong with no warning. 43 catalog parts were weighed so, a NEO's housing 10% too far off centre.
- **A crank's imbalance says how well it is known.** Where the round piece a spinning part was weighed about sits off its shaft, or the part has a mass you gave, its imbalance was said to be known more closely than it was: 22.46 g mm to within 0.07, where the true one is 21.56. What the measure may be off by is now counted there too, and a round piece on the shaft is taken before one beside it, which reads that part right.
- **A simulation no longer steps over a short push.** A push written as a smooth formula and far shorter than the simulation's steps could be passed over whole: 6000 N for 30 µs on a sprung 2 kg cart read as no force on its drive, where it gives 71 N, and a 40 N limit was a yes. So could a push of some milliseconds after a quiet stretch. So could two opposite pushes, or a table that tips or turns and comes back. Each step now looks at the loads, the commands and the written motions over all of it. A simulation takes up to about twice as long. A yes on such a design may turn into a no: ask again.
- **A sprung part on a fast table is thrown as far out as it gives.** In a file that says `(springs)`, what a turning base throws a part with was taken where the part was commanded, not where its spring had let it to. A 1 kg slide 20 mm out on a 100 N/mm spring, on a table turning at 100 rad/s, read 400 N; it pulls 444, and at 200 rad/s 2667 N where 1600 was said. A limit or a following error just under the true one passed. Slow tables, the most of them, read as before.
- **A push that builds from nothing gets an answer.** Its first touch moves a simulated part by less than the smallest number Ink reads, and a claim on that part's drive, position or following error was left open for it. It is read as zero there.
- **Holding a load at rest.** Friction can help a screw, belt or gear hold still. Ink can now leave the answer open and report the effort needed to start moving each way. Loads beyond what friction and the drive can hold still fail.
- **Shared loads.** Ink can now fail a group of motors when even their combined output with no losses would be insufficient. Which motor bears how much of the load can still be unknown.
- **A belt loses of all the power that enters it.** Where two parts drove one belt (a motor and the counterweight that helps it), or an arm carried some of its wheels, a motor's torque could read low with no warning: 206.5 N mm for a counterweighted lift that needs 255.1. Its loss is now taken on everything that enters, at the wheel where it is lost. A yes on such a motor may turn into a no: ask again. Tensions and bearing loads are given where the next stage drives a belt back. A lossy CoreXY, and a belt with wheels on two arms, are refused, with the way to an answer.

### Wiring

- **One question per missing figure.** `ink require --plain` puts faults and conditional warnings first. When several checks need the same answer, it groups the question and tells you whether to look in the design or ask the maker. Use `--all` to see each affected path.
- **An open switch can still leave a load powered.** Ink follows current through a pilot lamp wired across the switch and through loads in series. For resistive heaters it works out how the voltage divides across the supply range. Two equal heaters on a 24–30 V supply can each see 12–15 V.
- **Check the relay for the load it switches.** Ink checks switching separately from continuous current and insulation. It looks for a rating that covers the load type, AC or DC, and the supply voltage. A typical current helps size the circuit but cannot by itself prove an overload.
- **Micro-Fit current limits depend on wire size and how many pins carry current together.** Ink used to apply the 24 AWG figure to a 20 AWG wire in an 18-way housing. Above Molex’s guideline it now asks you to check the temperature rise.
- **Check the voltage at the load.** Ink accounts for shared returns, warm copper and one load at its stated peak. If only that estimate falls short, Ink asks how hot the wires run. A proven shortfall even with cold wires at running current remains a fault.
- **Wires heat each other in a loom.** If the answer depends on whether wires run together for more than 600 mm or which ones carry current together, Ink names the affected conductors. For a wire with no current rating, Ink uses its size and current to estimate heat loss at 20 °C. It shows the estimate when it reaches 5 W per metre. The rating stays open.
- **Choose a fuse for the whole battery string.** Ink checks both wires at a fuse between batteries against the full string voltage. A DC breaking rating alone leaves the AC question open. For a brief surge above the fuse’s hold current, Ink asks how long it lasts if that could change the answer.
- **Check both sides of a battery cut-out.** Ink flags a charger wired around the cut-out and checks whether a load can still draw from the cells after it trips.
- **Neutral and protective earth serve different purposes.** Ink flags a frame earthed through neutral and checks for return paths that bypass a residual-current device. It asks about a possible extra bond when a separate earth path remains.
- **Check signal voltage at the receiving pin.** If the pull-up and the receiver have separate returns, Ink asks what voltage the pin sees. It distinguishes the voltage needed to read a high signal from the most the pin can withstand.
- **Moving wires get individual bend checks.** Ink checks each wire in a moving group against its own bend limit.
- **Missing wires are listed before the totals.** `ink interfere`, `ink check --stage edit`, `ink verify` and the parts list identify each wire Ink could only partly route or could not route at all. The CSV includes a row for each.
- **Check the termination if a wire hits its own connector.** Ink suggests checking for a missing plug, solder sleeve or lug at the obstructed end. Specify it with `(end from|to PART)`.
- **Moving multicore cables can touch their own cores** where they leave the jacket. Further along, the cores still count as obstacles.
- **A refused moving wire reports the obstruction, location and time.** For a short wire, Ink reports the requested length, the shortest route it found and where the wire pulls taut. If it found no route, it lists the lengths it tried.
- **Crimps follow wire size.** List compatible contacts on the housing port with `(crimp A B ...)`. Ink selects the first that accepts each wire size and uses it in the parts list. A contact supplied on a ready-made lead is counted once.
- **Wires on simulated parts no longer cause a stack overflow.** A wire on a sprung part can coexist with a following-error requirement. A wire attached to a part driven by `(simulate ...)` is refused with an explanation.
- **Temperature affects fuses, breakers, contacts and power supplies.** State `(ambient 40degC)` or a range such as `(ambient 5degC 40degC)`. Ink checks the load at the warm end and the current a fuse can let through at the cold end. For example, a nominal 30 A fuse may hold only 23 A at 65 °C. Supply mounting can matter too. Give the orientation with `(state psu horizontal)` when applicable. Missing data and uncertain points between or beyond published ratings can leave a check open. Recheck earlier passes near a limit.
- **A fuse in neutral leaves the load live.** Ink flags a fuse or switch that opens neutral alone, asks which lead is live when the source is unmarked, and names disconnected fuses and normally closed contacts. A fuse further along a wire can stop an overload but cannot clear a short before it. Say `(guarded)` on the wire only if nothing conductive can reach it along its whole length, for example in its own insulating duct. Ink records this as the design’s word. A possible wiring fault now holds the requirements stage of a proof open.
- **Inspect pins before wiring.** `ink inspect --ports` now includes each pin’s role, paired pin, limits, signals and connections in `says` where available. Use `ink require` to check what still needs wiring.
- **A charger’s current is checked separately.** A charger specified as `(gives (+ -) 2A)` across one battery can now be checked against its permitted charge current. Ink asks for missing figures. A drive feeding its own battery still raises a fault. Verify the charging voltage yourself.
- **Power inputs and protective earth.** Ink no longer suggests `(unused ...)` for a required power input or a mains earth. It also checks for switched inputs left floating and for a path across a switched coil to suppress voltage spikes.
- **A wire that Ink could not lay is not proven impossible.** `wiring:.../laid/WIRE` was a proven `no` for every such wire. It is a `no` now only where the length you gave does not reach, or not within the wire's bend. Every other is not settled, and still says what is in its way and what to change. So a design whose only fault is such a wire is `incomplete`, no longer `failed`.
- **Wires are laid once.** An assembly with arguments and a wiring had its wires laid at its defaults, where nobody places it, and again where it is placed. So had what an import has beside what is taken from it. Now only those of the design are laid. One that is asked for by name (`--target`, `ink inspect --targets`, `ink bom --target`) has them laid then, and until then `ink check` and `ink require` say `wires_not_laid`. The claims on a pattern at its defaults are gone with them.
- **A design with wires loads sooner the next time.** Which way each assembly stands, and so which way its wires hang, is kept on disk until a file, a param or ink itself changes. The Voron with all its wires went from 31 s to 11 s.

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
