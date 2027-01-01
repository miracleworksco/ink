# Verify

Exact answers about an assembly, straight from Ink's signed distance fields: are
any parts floating/unattached and in what build order can they be assembled, does
each screw hold, are walls thick enough, can a tool reach a fastener, what must come off to service a part, and
can it be manufactured. Checks use the exact SDF in FP64 and report the
bounds and witnesses they find.

Read this with `ink spec --section Verify`. Then call `ink verify ACTION ...`,
or through the default MCP tools (`ink_run` for read-only actions, `ink_write`
for `verify.report` and `verify.init-sequence`) with
`{"operation": "verify.<action>", "input": {...}}`. Under `--tools=full` or
`--tools=minimal`, the legacy `ink` / `ink_write`
`{"command": "verify", "query": ..., "file": ..., "options": {...}}` alias also
works.

Start with `ink check arm.ink --stage proof`: overlaps over the motion, loose
parts, screws and requirements, and the question each action below is left to
answer. For example, `ink verify fastener-fit arm.ink --json` is `ink_run` with
`{"operation": "verify.fastener-fit", "input": {"file": "arm.ink"}}`. Words after
the file go in `args`: `{"file": "arm.ink", "args": "build.json"}` for `sequence`.

The standalone binary takes the same words: `ink-verify fastener-fit arm.ink --json`.

Every action exits as `ink`'s other proofs do: 0 for passed or nothing to check,
3 for failed or incomplete, 1 for an error.

Whether parts clash, or stand too close, at rest and through the motion, is
`ink interfere arm.ink`, and nothing else says it (`ink help interfere`). It
passes, and exits 0, only where everything asked was proven. It asks of two parts
at a time. A carriage bolt can pass `fastener-fit` with zero head gap even
when the radius under its head clashes with the mouth of the square hole.
Conversely, a screw through two taps that are out of step with each other
can clear `ink interfere` and fail `fastener-fit`. Use
`ink check arm.ink --stage proof` to ask both. `ink verify check`
and `ink verify poses` once asked it in other words. They are gone, and say what
to type.

## Actions

| Action | Answers |
|---|---|
| `retention <file.ink>` | Does anything come off when it is lifted? Each part must be held by a fastener, a fit or the parts round it (`--lift MM`, default 1). A part that touches nothing is named under `floating`, and leaves the answer incomplete: there was nothing to lift it off. So is one without proven bounds, under `unbounded`: the others are lifted as if it were not there. So is what only a wire holds, under `held_by_wire`, where the design does not say that it hangs there: `(relate PART WIRE hanging)`. See *Retention*. |
| `attachments <file.ink>` | Mounting, thread engagement, capture and drive evidence at the loaded pose. Any unresolved joint leaves it incomplete. |
| `fastener-fit <file.ink>` | Exact-SDF fastener thread engagement (what the thread holds against what the screw is rated for, see *Tapped holes*; in a modelled tap only the threaded length counts; one the screw does not turn into, an M3x0.5 screw in an M3x0.35 or a #4-40 tap, is `fastener_thread_pitch_mismatch` and engages nothing, and `ink interfere` excuses its overlap under no zone, declared or automatic), blind-hole bottoming (`fastener_bottomed_out`, including a screw run past the end of a modelled tap into its plain pilot), head air-gap (default max `0.25` mm) & counterbore wall clearance (`fastener_unseated_head`), and catalog bearing-seat fit (`bearing_seat_interference` above 0.015 mm radial; `bearing_loose_seat` when a race can shift more than 0.05 mm on a machined seat or 0.15 mm on a printed, molded or cut-sheet one, every part of a split housing measured; a part facing less than a sixteenth of a race, as a belt's link does, is no housing, and where nothing goes round three quarters of a race within 1 mm it is a roller, loose only toward what it lies against, if at all; `bearing_unseated`; a press inside the allowance on one side only holds nothing; `bearing_axially_free` when both seats are slip fits and nothing lies within 1 mm past a face, no shoulder, cover, circlip, spacer or nut, so it walks out along its axis, a seat drawn at nominal size still taken for a possible locating fit, and a linear bearing not judged) with exact world witness coordinates and repair hints. Options: `--part A,B` (filter parts, repeatable), `--max-head-gap MM` (default `0.25`), `--no-tool-access`, `--no-washers`, `--no-bearings`. Engagement sums each threaded run (a relief between two threaded bands engages nothing), and a modelled thread too short to show a pitch of grooves engages only its own length. A screw's point or chamfer engages from where its thread is as wide as the hole, never from its tip. A thread cut under half its full height is `fastener_short_engagement` with `shallow_thread_frac`: the message gives the hole's size, or how far the screw is off its axis. What is no thread and no straight hole that stands for one is `fastener_engagement_unsettled` (warning): not known to hold. A screw stated to cut its own thread, `(relate SCREW PART (self-tapped D HOLE-D [ENGAGED]))`, is held to that hole and that length instead, never under one diameter nor over a hole of 0.88 D + 0.2 mm; the measured engagement is reported (`fastener_stated_thread`, warning). Its pull-out strength stays open because the ISO tapped-hole calculation does not apply. A heat-set insert in a hole as wide as its knurl or wider is `heat_set_loose`, which `check --require-retained` lets go of too; one whose record gives no knurl is `heat_set_unmeasured` (warning), neither held nor loose, and leaves a proof open. A tip standing on the floor of its hole is `fastener_tip_clearance` (warning; info where it stands off by less than the screw's length tolerance, ISO 4762's js15, 0.29 mm at 10 mm); `tip_clearance_mm` is what is left, up to 1 mm. Driver access (`fastener_tool_blocked`) fails for a part that stands in the driver's way to the head, or in the screw's own (as wide as its head, or a headless one's core, and as long as the screw, whatever turns it; a head that slides into a slot from the side needs none), and cannot go on after the screw, and says why: the screw holds it, it is trapped by what the screw holds, a screw would then be out of reach (a loose one can be put in first where a tool still passes; followed round a ring of parts, each over the next one's screw), or nothing touches it. Any other part over the head at every pose (a cover, a bed sheet, a carriage on the rail, a turret over its motor's bolts) is named as `fastener_tool_access_build_order` (info), since nothing proves that order, with what the model leaves open: that nothing shows how it is fixed, or that whether it comes off is not settled; when motion could uncover the screw, Ink samples 17 poses across the model's `t-span`. Only a pose clear of every obstruction in that approach gets `fastener_tool_access_at_pose` (info) with `driver_access_at_time_s`. Check the full tool and swing there with `tool-access --at-time`. If any part deforms or requires a fresh solve at each time, only the loaded pose is tested. A block that might clear at another time stays open as `fastener_tool_access_unsettled`. Conditional assembly orders also appear in `not_checked`. A joint the model does not drive with `t` is not searched, and a clear window narrower than a sixteenth of the travel can be missed, which errs toward a block. |
| `swept <file.ink> --part P --dir D --travel MM` | Continuous (no-tunneling) withdrawal proof (`--pitch MM --axis-origin X,Y,Z` for a screw, `--sliding` / `--ignore` for excluded parts) |
| `sequence <file.ink> <build.json>` | Checks the supplied paths and any requested tool work at each step. See installed_base and scope_notes for limits. |
| `wall <file.ink>` | Inward-normal wall thickness and flat lips on tapered walls (`--part NAME`, `--min-wall MM`, `--samples N` default 8192, `--max-opening-deg DEG` default 20 for ordinary wall rays) |
| `verify <manifest.json>` | A manifest of gates in one run: `interfere`, a build sequence and walls. See *Manifest* |
| `free-directions <file.ink> --part P` | Every exact straight exit for a part or rigid group (flags floating/unconstrained parts free in all directions) |
| `draft-sequence <file.ink>` | An order to build in, found by taking the assembly apart in straight moves: `PROVEN`, `FOUND` (some of it only seen clear at points), `INCOMPLETE` (a belt, chain or cable bends into place, not checked), `FORCED` (a step is pushed past a part, named and by how much, at most two thirds of the thinner one's thickness), or `STUCK` and what stops the rest. Only `PROVEN` passes. A `FOUND` order is complete as a list of steps but its verdict is incomplete. `not_checked` names the steps that bend or were only sampled. Check the actual insertion paths and any required `tool_checks` with `ink verify sequence`. A part that snaps into its panel is `FORCED` or `STUCK` too; where nothing but that panel is in its way, the answer names it and the panel its maker has it snap into (`"installation": {"panel": "snaps in", "panel-thickness-mm": [1.52, 1.78]}` in its record, and its `panel-cutout` frame). Ink tries neither the snap, nor whether the panel and its hole suit it. A bought unit goes on as one unless `--group` splits it. The nut and washer a panel part is drawn with (tagged `panel-nut` and `panel-washer` in its shape) come off it and go on after the panel, and so does a rear half that goes on from behind (`panel-rear`), which parts from the front only along the part's z; a catch between the two is not looked for. Stops after three minutes (`--timeout S`) with what it has, `STOPPED` |
| `tool-access <file.ink> --part P --tool T` | Tool approach and swing proof (`hex:4`, `hex-driver:4`, `phillips:1`, `pozidriv:1`, `torx:T25`, `wrench:10`, `auto`, ...; `--all-fasteners` or `--part A,B` batch-checks in parallel; `--straight` proves a straight axial insertion cylinder along each fastener's head axis; searches 24 clock angles unless `--drive-phase` or `--clock` pins orientation). See *Which driver a screw takes* |
| `service-access <file.ink> --part P` | Fewest removals to reach a part |
| `dfm [check] <file.ink> [--process K]` | `3d-print`, `cnc`, `sheet-metal` or `molded-plastic` rules (`--part A,B`, `--include-cots`, `--material NAME`, `--samples N`; for CNC, `cnc` judges each part as its own `(attr process ...)` says, turned or milled, and `cnc-turn` or `cnc-mill` picks those parts alone; `--setups SPEC` takes `top`, `2-side`, `6-face`, `±x`/`±y`/`±z`, or `x,y,z` comma-separated or repeatable; for sheet metal, `--sheet-spec DESIGN.json` loads an explicit sheet spec; for molding, `--pull-dir +z --min-draft 1` sets the pull axis and minimum angle in degrees). Applied settings appear per part. |
| `report <file.ink> --report FILE` | What `ink interfere` answers of the design, asked with its own options, drawn as a page. `report wall` and `report verify` write those checks' pages. |
| `init-sequence <file.ink> <build.json>` | `sequence --init-manifest`: a scaffold to edit, then prove |

Four questions once asked here are the kernel's: how far apart two parts are
(`ink distance FILE A B`), what parts there are (`ink inspect FILE --bounds`),
whether cables stay clear (`ink check FILE --cable-clearance MM`), and whether
the install is sound (`ink doctor`). The old names `pair`, `info`, `cables` and
`doctor` still run and answer as they did. `pair` answers by the same search as
`ink distance`: an overlap no deeper than its `--precision` passes, whatever its
volume, and `note` says so.

### Fasteners drawn in the design

`fastener-fit` and `tool-access --all-fasteners` know a catalog fastener by its
record. One drawn by hand has none, and is read from its shape, whether it is a
body of its own or one of twenty in one body written as a union: a bolt (a round
shank of a standard metric or UNC size with a hex, socket or flat head), a
hexagon nut, and a flat ring. Each is measured, and is named for its
body and its place in it (`root/bolts[3]`). `--part bolts` asks for all of them.
A spacer, a boss and a flanged shaft have those shapes too. So a nut or a washer
counts only in a body called hardware (`bolts`, `m8-nuts`, `(attr fastener true)`)
or in one that holds bolts and nuts, and a bolt there, or where a thread holds it.
Any other part shaped as a bolt is named in `not_checked`, and changes nothing else.
A shank drawn without its thread is taken for one of its size's coarse pitch, and
a nut's bore as wide as its screw for its thread. In any other part a hole as
wide as the screw may be tapped or not, so that is left open.

What is called a bolt, screw, nut or washer and is not drawn as one is
`fastener_not_measured`, which leaves the answer incomplete. Use a catalog part,
or give it a record.

### Which driver a screw takes

`tool-access` reads the drive in a part's record. For a screw drawn in the design, put its drive beside
its `mpn`. Place the `drive` frame on the floor of the recess with z pointing out of the head.

```lisp
(body screw (shape ...)
  (attr spec (data mpn "E-SCREW1-12NI" units "mm" drive (data kind "cross-pz" size 1 frame "drive")))
  (frame drive (at (move 0 0 -1))))
```

`kind` is `hex` or `hex-socket` (`size` across flats), `cross-ph` (Phillips), `cross-pz` (Pozidriv, 0 to 4) or `torx`.
A plain `cross` does not say which driver fits, so it stays skipped. Ink compares the tip and recess names.
For instance, PH1 in a PZ1 screw gives `WRONG TOOL` even with room to turn. For an unrecognized tip name
such as `Wiha 261`, Ink checks clearance only.

`pozidriv:1` is a Wera 355 PZ screwdriver (4.5 mm blade). `--straight` checks a 60 mm cylinder of the blade's
diameter and leaves the handle out. For any other tool, such as a bit in a holder, give its dimensions with
`--spec REQ.json` and name its tip.

```json
{"target_part": "root/screw", "engagement_point": [0, 0, 0], "axis": [0, 0, 1],
 "tool": {"kind": "screwdriver", "tip": "PZ1 bit in holder", "shaft_dia_mm": 4.5, "shaft_len_mm": 10,
          "handle_dia_mm": 10.5, "handle_len_mm": 100, "engagement_depth_mm": 0}}
```

`engagement_point` is the middle of the head's top and `axis` points out of it, both in world coordinates.
`engagement_depth_mm` is how far the full `shaft_dia_mm` goes below that point. Use 0 for a cross or Torx
driver. Ink checks the narrower tip for obstructions down to the `drive` frame, estimating the depth as
35% of blade diameter when the floor is unknown. It limits the tip radius to 90% of the head radius
sampled at each depth and to the blade radius. This checks for obstructions. It cannot prove that the tip seats.

### Retention

Touching is not fastening: an arm whose bolts are left out still touches its
frame. `retention` lifts parts in rigid groups. Two parts are bonded when they cannot leave each other: a catalog
screw and the part or nut its thread engages over at least a pitch, that screw
and every part with material under its head down to the thread (but not one the head
is drawn more than 0.5 mm off, where it is proven to slide out from under it), two parts that overlap at rest, a heat-set insert and its
host, the bodies of one bought unit (a motor's rotor and housing, a servo's
output and case: an instance whose parts are two or more different bodies of
one catalog record, which names a product: a number, maker, seller or series, or a
name and its sources; the dimensions a custom part keeps beside its file are no
purchase, nor is a part that states how it is made, and parts whose own records or
numbers differ are separate purchases), which its vendor holds together, also where its
file keeps a piece in an assembly of its own because it goes on first (an encoder's base,
then its cover), and a catalog bearing
and the bore that seats it. An overlap a declared `(contact ...)` zone excuses
bonds only where it captures, as a press fit does: a face modelled a hair into
its mate holds nothing, and the lift may leave that zone. Each connected group
is lifted as one body, everything outside it in place, along 52 directions (the
faces, edges and corners of a cube in the world frame and in the frame of the
group's largest part). Every group is lifted, the largest too, so which side of
a joint moves never decides it; groups holding a `role reference` part are not
lifted, so whatever sits on one is lifted off it. A group is free when the swept
prover shows it can lift `--lift` mm (default 1) clear of everything it touched,
or slide 5 mm with nothing stopping it. A fastener clamping the group across
its edge prevents sliding (a T-nut in its slot). A carriage can slide on its
rail by design. If the rail also touches a fixed base, Verify still tests
whether it slides off that base.

With empty bolt holes on a fixed mate, Verify also tries withdrawal along
the bolt axis and rotation about the bolt pattern or a moving shaft. Moving
0.1 mm off the holes is enough to fail, whatever stops the part further on: an
unscrewed board in a closed case rattles between its posts and the lid. It can
take along up to eight groups that obstruct the motion, listed in `hooked`.
The swept proof checks the entire moving group against everything left in
place, including the mate. A proven turn reports `spins` with the world pivot
and signed angle in degrees in `rotation`.

Engaged threads, declared fits and any other overlap block. A group with a
direction the prover leaves unresolved, and none proven free, is `unproven`: it
is judged by the same evidence as a free one, and without it is listed under
`unproven`, not failed. So is a group joined to another only by a screw not known
to hold: one with no thread round it, or standing in a hole tighter than a
clearance hole that no `self-tapped` relation says it cuts a thread in. Its head
stops the group, and nothing shows what stops the screw. A group proven free is a real way the assembly comes
apart, so a bracket whose base bolts are missing is caught with the sensor
screwed to it, and a housing with its bearings in it.

A free group fails as `unfastened` only with an empty hole through one of its
parts' contact faces that opens into a bore, tapped hole or slot in the part it
leaves, with nothing in it. That is what a missing bolt leaves, and each hole's
centre, diameter, the part it goes `through` and the part it opens `into` are
the witness; the group's other parts are listed in `moves_with`. Holes are
looked for from both sides of each contact, so a bolt hole over a slot is found
whichever side is lifted. A hole counts when its part (or a part fastened to
it, as a boss round a threaded insert) has a land of 0.3 hole diameters round it
on six of eight rays, as a head or nut needs to bear on, and the mate's hole has
as much of the mate round it; a tube's or sleeve's wall is thinner, and a catalog
bearing's bore takes a shaft. A catalog
connector's contact cavities take no screw where its record or frames place
each one (never from a pin count and pitch); its own mounting holes still
count. The mate's hole is looked for flush with the face
and then across a gap of up to 0.5 mm, so a part lifted off its column is caught
too. Of two groups that both come off each other, the one with less material is
named.

A shaft through a bearing, a pin guiding a moving link or a support carrying a
declared load can fail without an empty hole. Verify sweeps it clear of the
assembly with any fitted collars, retaining rings in grooves and other attached
parts. A single stop can leave with the shaft. A little play between stops is
fine. `loaded.findings` gives the direction and distance of a proven exit.
`ink check FILE --stage proof` reports each exit as a warning under
`checks.retention`. The sweep tries both ways along a shaft, or the world
and local directions above for a support, in the loaded pose. It does not
rule out turns, other angles, multi-step exits or escapes later in a motion.

A stationary support whose only clear moves oppose its load is seated. The
check assumes gravity acts downward unless a structural study on the part
declares a force. A sideways force does not cancel a force holding the part
down. The check names unknown loads such as surface pressure without
guessing their direction. A moving support or a shaft still needs a stop.
For a set screw the part under the tip must meet an opposing jaw on the
body taking the thread reaction, including through an insert or captive
nut. The check looks for that contact within one turn of the screw.

A shoulder seated on its receiver can leave room for a lever to turn,
including under a captive washer. Two nuts tight against opposite faces
can set a stop screw. With those stops and a holding thread, a gap under
the head leaves the intended play or setting open (`fastener_clamp_intent`).
A shoulder lifted off the seat or a nut backed away still fails.

Use `(attr load-bearing true)` to identify a support explicitly. Declare
a bond between two parts with
`(relate pad base (lambda (fa fb sa sb) (relation glue)))`. A `tape`,
`press-fit`, `snap-fit`, `weld`, `solder`, `epoxy`, `bond` or `magnet` relation
also holds them together. Verify takes a declared hold as given and leaves
its strength in `not_checked`. A contact allowance alone says nothing about
a hold. A flexible cable or a pad with adhesive backing needs no rigid lift.
Verify still names a disconnected wire and anything hanging by a wire alone.

For a glued bearing seat name the product on that pair, for example
`(relation glue (data adhesive "LOCTITE 638"))`. On a complete seat
`fastener-fit` compares opposite gaps with [Henkel’s diametrical limit](https://dm.henkel-dam.com/is/content/henkel/Catalogue_MRO-General-Catalogue_UAE_IMR#page=2)
of 0.25 mm. That leaves 0.125 mm per side on a concentric seat. An unknown
adhesive leaves the limit open. The check leaves bond strength open in
either case. Check the bonded area and strength after cure against the load.

Other free groups are listed as `resting` and leave retention incomplete. A group
that touches nothing within 0.5 mm, apart from a larger one, is listed as
`floating`, and fails on the same evidence: an empty hole opening across the gap
onto a hole in the part it faces (an arm left a millimetre above its column, its
bolts out). A link of a chain whose hinges are not modelled floats too.

### What bends in a build order

Where a belt, a chain or a cable has no straight way on, `draft-sequence` lays it in place as one thing and says that it
did not check how. It goes by what the file states: `(attr flexible-cable true)` on a cable's body, a routed wire, or a
`(drive ...)`. A chain on its sprockets is one line, after the parts it runs round:

```lisp fragment
(drive chain (chain ANSI-25) (sprocket driver 16) (sprocket driven 32) (links 48))
```

One that lifts something is clamped to it, with a `(clamp PATH POINT)` among its sprockets (`ink spec --section Drives`).
A cable chain (drag chain) is a drive too, `(drive NAME (cable-chain LINK COUNT) (clamp PATH FRAME) (clamp PATH FRAME))`:
its links go on as one, after its ends. Chains placed link by link by hand, or bought as one rigid catalog part, stop each
other and whatever they run round.

When a fitted wire covers a screw, `fastener-fit` also checks openings along the wire, including guides on
separate sockets. Lifting the plugs past the plate alone cannot settle this. A guide too tight for either end may
still go on with the wire. Until that is checked, `fastener_wire_unsettled` leaves the order open. When both
fittings can slide out along parallel socket axes, the result says what the rigid parts clear. The cable may
still need to flex. Check the actual routing and tool work before relying on that order.

### Physical attachment

Run `ink verify attachments arm.ink` before relying on the assembly. A part can
clear every neighbour and have no way to transmit torque. It exits 3 on any
`unknown`. Each finding names the part, its counterpart when known, and the
evidence found or missing.

The check uses the loaded pose, including `--at-time` and parameter overrides.
Placement frames identify a rotating output and its directly placed loads.
A placement, a motion law and a declared contact zone supply no holding force.
It reads the original solids even inside contact zones.

- Thread probes follow the thread's helix across the overlap at
  eighth-turn spacing, the screw turned into it and on its axis; a note
  says how far from that it is drawn. Each successful thread finding reports full turns,
  sampled axial span and spacing under `engagement`. Compare that span
  with the required depth. A smooth tap-drill bore leaves
  engagement unknown. Bearing probes trace a stack from head to anchor.
- Stack connections and enclosing solid walls link parts into groups.
  A housing needs a connection outside the drive. Symmetric tab patterns
  with recorded dimensions also get a check for empty mounting centres.
- A part that nothing fastens is held by its shape where one straight move
  does not take it out: a ring in its groove, a bearing between a shoulder and
  that ring, a shaft between two of them. Moved 1 mm each way tried, it runs
  into the other part or pushes others that do. A slider in an open slot, or
  two loose parts that hold only each other, stay unknown. A way out by a
  turn (a bayonet) or by two moves (a lid slid from under a lip, then lifted)
  is not looked for.
- Relative rotation needs opposing material stops at matching radii and
  heights, in both directions within 15 degrees. Axial retention is a
  separate question. An end screw alone cannot establish frictional torque.

`evidence` describes nominal geometry at one pose. Sampling can miss small
features and gaps. Check interference, required engagement length, backlash,
preload, strength and motion separately. Adhesive, friction and press fits
need material and tolerance evidence. Indirect drives, unlabelled shafts,
and floating pivots may need manual review. The check does not infer intended joints from names.

List sequence steps in build order. Each path starts at the seated pose and
moves **outward**. Insertion follows it backwards. Parts omitted from the
steps form the installed base. A pass covers the supplied travel. The exit
warning compares endpoint bounds with one box around installed parts, which
can flag clear space inside an open frame. Groups move as prebuilt units.

Add `tool_checks` to the step where you tighten a fastener. Each entry is a
`tool-access --spec` request with its own tool dimensions, clearance and
precision. Omit `installed_parts`. The check includes this step's seated
parts and all earlier parts. For example, check a 3 mm key before fitting
a cover in the next step.

```json
{"parts":["screw"], "path":{"kind":"linear","direction":[0,0,1],"travel_mm":50},
 "tool_checks":[{"target_part":"screw","engagement_point":[0,0,4],"axis":[0,0,1],
   "tool":{"kind":"hex_l_key","af_mm":3,"short_arm_mm":23,"long_arm_mm":66,
           "required_swing_deg":60,"engagement_depth_mm":2}}]}
```

The world-space point is the drive mouth. The axis points toward the tool.
Inspect `per_step` for separate insertion and tool results. Without a request,
tool access remains unverified. Recorded drives placed without checks appear
in `scope_notes` along with explicit exclusions and limited approaches.

Automatic rib checks look for flat sides at the wall junction. Check curved
ribs and structural bosses separately.

Automatic tool access reads the recorded drive first. Only parts without a drive
use name and thread inference. Each result names the tool source. A pass covers approach
and swing only. Socket engagement remains unverified. `--all-fasteners` lists
skipped candidates with reasons, and with any the answer is incomplete, exit 3.
Use `--part` and an explicit tool or spec for other drives.

- A matching straight key seats on the modeled socket floor along the screw axis.
  Metric presets use ISO 2936 short-series maximum arm lengths from 0.7 to 36 mm
  across flats. Inch sizes use the millimetre arm lengths in Bondhus p. 15,
  short series 12200–12221. Automatic inch keys require a seat. To override their
  insertion point or axis, give a spec with the depth. Metric overrides and ball
  ends keep their preset depth. Ball ends cover 1.5 to 10 mm.
- A matching open-end wrench rests at the base of the flats, even on domed nuts.
  A custom point, different axis or tool specification retains its own placement.
  The added metric and inch openings follow GEDORE 894 (Spanish catalogue p. 54)
  and 6 (4×5 and 18×21 on p. 55). These reserve the full published length behind
  the fastener axis and the widest head width along the handle. A real handle can
  clear a space that this envelope rejects. The jaw profile remains simplified.
  Tool dimensions and their source hashes are listed in the hand-tool family.

These checks cover access around a fastener. They do not establish recess fit,
torque capacity or hand clearance. Use `tool-fits` for nominal bit matching,
including numbered Phillips and Torx drives.

Shared options: `--json` and `-q`/`--quiet` apply to every action; `--target NAME`,
`--at-time S` (or `--t S`, units allowed: `0.5s`) and `--param KEY=VAL` (repeatable)
apply to scene-loading actions (rejected by `verify`); `--precision draft|standard|fine|press_fit|metrology`
applies to geometric proof actions only and is rejected by `attachments`,
`fastener-fit`, and `dfm`. `ink-verify ACTION --help`
lists an action's own options. Directions are `x,y,z` or `+x`, `-z`, ...; part lists
are `a,b` or a repeated option, and `*` in a name matches any run of characters
(`--part '*/m3-*'`): one that matches no part is an error. Every option takes `--name value` or
`--name=value`.

## Tapped holes and bearing seats

A screw's thread is judged all along it, in every part it passes, by one measurement
that every check reads:

- A modelled thread is the screw's if one pose of the screw, a turn and a hair of shift
  across, puts it in all of its grooves. One pose has to suit every part it is fixed
  in at once, whichever has the most thread, by the clearance they are drawn with, or
  what an ISO 965-1 6g screw clears its nut by where that is more (0.012 mm at M3x0.5).
  So it does not matter how the screw is turned in the drawing, but a lead that runs
  off by 0.02 mm a turn, a left-hand thread, and two threads that are out of line or
  beside each other are none of its own. A nut comes to the screw by itself.
- Thread is where the screw has both crest and root: a smooth shank or neck is none.
- A plain hole stands for a thread between the least minor diameter of a 6H nut
  (d - 1.0825 pitches) and half a thread's height (d - 0.65 pitches), all along a
  straight stretch. Its roof may be peaked, as in a hole printed lying down.
  Ink leaves a plain hole unresolved if the record specifies a self-tapping or
  thread-forming screw, or if the pitch exceeds a quarter of the screw diameter.
  That covers the coarse threads on sheet metal and plastic screws in the catalog.
  Draw a matching thread for a custom tap. For a screw that forms its own thread,
  use the maker's pilot diameter for the material and specify the hole with
  `(relate SCREW PART (self-tapped D HOLE-D))`. This describes the fit.
  The pull-out strength still needs evidence for that joint.
- A bearing's bore is no thread, and a stated contact says nothing of one.
- A hole or thread may be drawn beside the screw by what ISO 273's fine series lets a
  screw stand off by, 0.1 mm at M3. Further than that is not known to hold.

How much thread is enough is reckoned from strength: the area the engaged thread shears
across (IS 15660:2006, at the loosest an ISO 965-1 6g screw and 6H tap are made), at half
the tensile strength of what it is cut in, against the load a class 8.8 screw is rated for,
or this one where its class is weaker. An M3 needs 2.7 mm in steel and 4.1 mm in 6061-T6.
Name the grade and temper, for example `6061-T6` or `5052-H32`. Ink looks for the
whole designation. An unsupported condition such as `6061-O`, a reinforcement
absent from the table or a list of different materials leaves the thread open.
Short library names such as `aluminum-6061`, `steel` and `brass` use the named
reference stock as an estimate. The result shows the assumed grade and load.
A typical value, such as the strength of an ADC12 test casting, is also an
estimate. A proof with `--require-proven` needs a specified minimum.

A maker may give a tap size and name the housing material without specifying
the grade at the tap. For recognized ungraded families, Ink compares screw
lengths using the weakest entry for that family in its table. A thread may
be weaker, or it may be in a different material such as an insert. The result
names the assumption in `assumed_stock` and leaves `thread_holds_n` and the
axial rating open. Confirm the actual pull-out rating with the maker.

- Under one turn of thread holds nothing: `fastener_short_engagement`, an error.
- A thread weaker than its screw gets a `fastener_short_engagement` warning where it can
  be improved. Check the available thread before choosing a longer screw. Ink names an
  obstruction it finds on the axis near the tip. Check room around the tip and head too.
- Where nothing can, it is a note with the same figure, `fastener_thread_strength`: a bought
  part's thread in use to its end or too short for the next length sold, or all of a set
  screw's own thread.
- A set screw holds by pressing its tip against another part. ISO 898-5, clause 1, gives
  no tensile rating. Ink omits `screw_rated_n` and reports `required_mm` only when the nut
  or model sets a minimum engagement. The figure in `thread_holds_n` applies to the
  receiving thread alone. Ink can compare engagement to an ordinary screw of that size.
  Even a full thread passes on estimates at best. Check `fastener_set_screw` or the
  material note, then confirm tip contact, tightening torque and holding power.
- In plastic that note is `fastener_thread_in_plastic`, for any thread of two diameters or
  more (EJOT's length, past which no more is counted). It is weaker than its screw and nothing
  asks its load, so a proof passes on estimates and gives the figure.
- With no material, or one whose strength is not in the table, it says the strength it would
  take: `fastener_engagement_unsettled`, a warning, and the verdict is `incomplete` (exit 3,
  `passed: false`), however long the thread.

The figures are safe ones reckoned from strengths, not measured; `--json` has them for
each rated screw as `thread_holds_n` and `screw_rated_n`. A nut also needs a diameter
of thread, or 85% of what it has, and 0.4 diameters at the least. Only bought nuts
with their original metal hardware records rely on that engagement rule alone.
A drawn nut needs a material, even with a local spec.
Angular-contact ball bearings count once per unit. Both races are checked
against the shaft and housing, using the catalog bore, outside diameter
and overall width.

## Drill reach

For a straight bore open to setups at both ends, the drill can reach
halfway from each end. A smaller pilot hole does not count as access.
Below 1 mm or beyond ten diameters, check the named tool or ask the shop.
For a listed diameter, Ink names a drill that reaches or reports an error
if the depth exceeds the longest listed tool. Confirm the stock, pilot,
coolant, runout and alignment with the shop.

For an unlisted diameter of at least 1 mm, a cut up to 15 diameters deep
passes with a warning. A deeper cut fails only when both neighbouring
sizes are listed and neither reaches. Otherwise ask the shop. Unlisted
holes under 0.5 mm stay open. Unlisted holes from 0.5 mm up to 1 mm use
the ordinary CNC diameter and depth settings. By default they warn through
15 diameters and fail beyond that. The shop may have a longer drill.

A slot narrower than the smallest listed drill (0.36 mm) needs shop
confirmation. Its width alone cannot establish which tool will reach.

## Broken-out bores, and CNC threads

A bore opening through a side can leave a tapered edge that the parallel
wall check misses. `cnc_bore_breakout` (`fdm_bore_breakout` / `sla_bore_breakout`
on a printed part, along any axis) follows the widening opening and
measures the remaining wall one minimum wall length around the lip. A
thin edge fails. A deeper notch with a short taper gets a warning. A printed
bore's own mouth, the flat or curved face its rim lies on, is no breakout however
far the bore leans. A side or a bevel past a crease that cuts the rim short is one,
however steeply it is met.

Ink reports how far a tap or a named round seat projects through the
side, before tapping for a pilot. A stated thread depth takes precedence
over the length of the drill. If the adjacent part supplies the open
side of the thread, check that the two are tapped together. A bearing
or a press fit alone can intentionally sit proud. To identify a
round cutter directly, tag it `tap`, `bearing-seat`, `press-fit` or
`screw-clearance` (a prefix like `cover-` is fine). The tag has to
match the complete circle at that depth. A screw passing through air
cannot distinguish a clearance hole from an intentional open slot.

A drawn thread is a tap's or a threading tool's, so nothing is asked of its
flanks. It is known by its helix, read by the reader `fastener-fit` uses, with or
without an `(attr threads ...)`, and reported in `cnc_tap_thread_form` with its
size and depth. A depth stated in the declaration bounds it. A plain tap drill is
no thread, and rings that do not climb are not one either.

For blind threads, `cnc_tap_bottom` reports where the pilot could break into
another hole or face. It assumes the measured or stated depth is **full thread**,
a drill diameter of nominal diameter minus pitch, three pitches of tap lead
and a 118° drill point, as in the catalog cutting tools. A modeled thread
without a callout uses the nearest matching ISO coarse size when recognized.
The check compares the extra cuts against each other in 3D, including the
tap's tapered lead outside the drill. It probes the stock across each cut,
subdividing where a surface may cross it. This is a sampled check, so a
narrow opening can still escape detection.
A conflict leaves DFM incomplete until the shop process is resolved.

For flat-bottom pilots, give full thread depth and pilot depth separately
on the body. For example, these opposing pilots on a 20 mm plate leave
at least 1.90 mm between them along the drilling direction.

```ink
(attr threads (vec "rail=M3 ↧8" "switch=M4 ↧8"))
(attr flat-pilots (vec "rail=8.95..9.05" "switch=8.95..9.05"))
```

Use `FRAMES=DEPTH` or `FRAMES=MIN..MAX` in mm, measured from the same
mouth as the thread. The largest depth governs breakthrough. The smallest
leaves 0.95 mm here for tool runout. `cnc_flat_pilot_tool_unknown` keeps
reach, shank clearance and runout open for the shop. This describes the
DFM process only. Draw the actual pilot or the correct extent of the helix
in the solid as well.

## Setups for a milled part

Left to itself, the check takes the fewest of the part's own six faces that reach
everything: a face, its flip, and then a `cnc_extra_setup` warning for each one
more, saying what needs it. That costs money; it does not make a part impossible.
A groove behind a lip, as a retaining ring's in its bore, is cut sideways by a groove
cutter let in through the bore: `cnc_groove_cutter` names a stock one that reaches it.
`cnc_undercut` is an error: neither that nor a straight tool from any direction gets there. State
the shop's setups with `--setups`, and whatever they do not reach is an error.
A sharp corner that a cutter's flat end makes from another side counts as that
setup. A sharp corner closed on every side (a window, a pocket) is an error.
A metal wall warns under 1 mm and fails under 0.5; a plastic one, 1.5 and 1.
`cnc_grip` warns of a part with no two flats facing away from each other: no vice holds
it for its second side.

## Turned parts

`(attr process "cnc-turn")` asks a lathe's questions, not a mill's. A lathe tool works
in the plane through the spindle, so the part is cut there, and every space in that
section has to be touched by some tool that gets in without any of it standing in the
metal. The tools are ones you can buy, with their makers' widths, depths, smallest
bores and reaches; the table and its sources stand at the top of `dfm/turn.rs`.

| Code | Asks | Limit |
|---|---|---|
| `turn_not_round` | Is it round about one axis, or hexagon or square bar | error if neither; warning when over half its round blank is milled away |
| `turn_unreachable` | Space no tool gets to | error, naming the nearest tool and what stops it |
| `turn_bore_reach` | Space only a dampened boring bar gets to | warning: past 6 shanks in carbide |
| `turn_drill_point` | A flat floor in a drilled hole | a note: a drill leaves a cone there. Its point must stay in metal with the least wall behind it, or a flat drill or a bar must reach |
| `turn_thin_wall` | Wall | in metal, 0.5 mm all round the axis; otherwise as a milled wall |
| `turn_short` | Long enough to hold | warning under 1.27 mm: buy the washer or shim |
| `turn_grip` | A straight stretch to hold it by | warning under 3 mm |
| `turn_slender` | Length to diameter of its thinnest stretch | warning past 10, even on a centre |
| `turn_thread_relief` | Room down to an outside thread's root for the tool to run out | warning under 1.5 pitches; a plain shank of the thread's own size will do |
| `turn_broached` | Sharp-cornered socket on the axis | warning to 1.5 times its width deep and 28.8 mm across; error with under 0.4 of its depth past it for chips |
| `turn_knurled` | Sharp notches all round the outside | warning: say which knurl |
| `turn_second_operation` | Flats, cross holes, keyways, bolt circles | warning naming each; then milling's own questions |

Along the spindle the section is exact. Across it, it is read every 0.01 to 0.05 mm, by
the part's size: a tool up to that much too thick is let in. Space under 0.02 mm², or
under 0.2 mm both ways, is not told of. Shapes a shop would cut with a tool ground for it are refused.

Inside corners come out at the insert's nose radius, 0.2 to 0.8 mm, however sharp
they are drawn. `turn_setup` says so, with the axis and how the part is held.

## Print overhangs, bridges, islands, cavities and posts

Whole-assembly print DFM skips routed and marked flexible cables, references,
and purchased hardware. A part made by any process has to say so, by
`(attr process ...)`: one that does not is listed as "not asked: no process given",
and whether it can be made stays open. When `--process` is given, two are settled without it: the only part
there is to make, and, for printing, one of a plastic a filament comes in. Use `--include-cots` to include hardware, or `--part`
to check a specific body even if the default selection excludes it.

This is the one check of whether a part can be made. `ink check --stage edit
--dfm-process` asks it, and `ink print-check` and `ink mesh --print-check` give its verdict beside a mesh's
measurements. What will not print fails. What may print badly warns:

| Found | Says | Why |
|---|---|---|
| A wall under 0.4 mm, or one of `--nozzle` | fails | it is narrower than the line that would draw it |
| A wall under 0.8 mm, or two of `--nozzle` | warns | on edge it may print as one line of varying width, and is weak ([Prusa on Arachne](https://help.prusa3d.com/article/arachne-perimeter-generator_352769), its slicer's default since 2.5) |
| Either, lying flat | the same | at half the nozzle a layer they are two layers and four. The answer then speaks of layers, as an estimate: the slicer picks their height. Where nothing says which way up a part of an assembly prints, it gives both |
| A bridge past `--max-bridge`, 15 mm | warns | Past 5 mm "sagging or marks from support material can occur" ([Protolabs Network](https://www.hubs.com/knowledge-base/how-design-parts-fdm-3d-printing/)): it prints, worse |
| An overhang past 45 degrees | warns, and fails past 60 or held on one side | The same guide asks for support above 45 degrees; Prusa prints 45 to 60 cleanly |

Both `wall` and print DFM measure the width of a flat lip where two straight
sides converge, even if they open by more than 20°. For example, a 0.345 mm
flat at the edge of a V seat fails with a 0.4 mm nozzle. The wall report marks
these spots with `flat_lip` and gives both ends of the width in world coordinates.
This check samples the surface and needs straight sides and a flat that run
for at least the lip width. It can miss small features and does not measure
the tips of rounded or knife edges.

A body the assembly does not place is named with `--target BODY`.

With `(attr process "sls")` or `(attr process "mjf")`, surrounding powder
supports the part. Verify skips nozzle, overhang, bridge and bed contact
rules. [Protolabs’ design rules, page 1](https://www.protolabs.com/media/viknghfd/pl_3dp_design_rules_en.pdf)
give 0.7 mm walls, 1.5 mm holes and 5 mm powder escape holes. A sealed
cavity fails. Verify temporarily closes the round passages it finds under
5 mm and checks whether that traps powder. A bolt hole through solid
stock can be smaller. A narrow slot leading into a wider pocket needs the
shop’s judgement. If closing the holes traps air but the check cannot
show that the space is wider than a bore, it asks about intersecting
bores. A separate bolt hole or a vent in another chamber does not settle
the question. For a surrounded space, Verify looks for a clear path to a
round vent open to the outside. If a vent was found elsewhere, it takes
another set of samples before leaving the result incomplete. Inspect each
hollow, especially with curved passages or irregular exits. Sampling can
miss a chamber and does not establish that powder will flow.

For a flat or smoothly arched underside, `ink verify dfm part.ink --process 3d-print`
checks whether the layer reaches self-supporting walls (`<= --max-overhang`, default 45°)
on opposite sides across multiple interior samples, measuring the unsupported bridge span
against `--max-bridge` (default 15 mm) and catching unsupported cantilevered wings even
when part of the same ceiling bridges. It also checks for:

- **Floating islands / hanging starts** (`fdm_floating_island` / `sla_floating_island`):
  disconnected floating bodies and hanging downward tips (such as inverted cones or hooks)
  whose first layer has zero overlap with material below it.
- **Small holes** (`fdm_small_hole` / `sla_small_hole`): closed bores narrower than
  `--min-hole` (default 1.5 mm FDM, 0.6 mm SLA, or `3.75 x --nozzle`); holes narrower
  than the minimum wall fail as errors because they can fuse shut.
  For a shallow engraved stroke, FDM warns that fine detail may close up.
  This requires a flat floor, both lips on one face, and a noncircular
  recess wider than it is deep. Check the sliced layers for legibility.
- **Trapped resin** (`sla_trapped_cavity`). For each SLA part the kernel checks
  whether enclosed air connects to the exterior, including through bent drains.
  A sealed cavity fails the check. The measured count is a lower bound.
  If the kernel can neither confirm a cavity nor rule one out, the check is
  incomplete (`sla_cavity_unresolved`). An open path alone does not guarantee
  that resin will flow through it in the print orientation.
- **Metal** (`print_not_plastic`): these are the rules of plastic printing, so a
  part of steel is incomplete.
- **Trapped supports** (`fdm_trapped_cavity`). For filament parts a sampled
  search warns about sealed chambers that could trap internal supports.

A body can state its print pose beside its process, for example
`(attr process "fdm") (attr orient "rot-x 180") (attr supports true)`.
Use `as-placed` to keep the assembly pose, or `rot-x 180`, `rot-x 90`,
`rot-x -90`, `rot-y 90`, `rot-y -90` from the original body axes.
A stated pose fixes the direction in this check, single-part STL and 3MF
exports, and slicing. A different explicit `--build-dir` is an error.

`(attr supports true)` keeps unsupported starts visible. The answer stays
open until the support toolpaths are checked separately with
`ink print slice FILE --target PART --supports --verify --json`.
False or absent keeps the support-free check.

A part stands in its assembly as it works, seldom as it prints. Without a stated pose or
`--build-dir`, one with a fault as it is placed there is tried as its body is drawn, then on its other
sides, and `fdm_print_side` (info) says which way up was judged. A part drawn
alone is judged as it stands.

Use `--build-dir AXIS`, `--max-overhang DEG`, `--max-bridge MM`, `--min-hole MM`,
`--min-wall MM`, `--nozzle MM`, and `--tech fdm|sla|sls|mjf` to match your printer setup.

For a pin or post, the slenderness check uses the free length above its
mounting shoulder. A 2 mm round post rising 18 mm from a 6 mm plate has
a length-to-diameter ratio of 9. The check estimates the post axis from
two pairs of opposing side faces.

When an assembly places catalog brass heat-set inserts (`family: "heat-set"`,
e.g. `RX-M3x5.7` or `CNCK-M2x3`) inside a `3d-print` or `molded-plastic` part,
`dfm` verifies the surrounding plastic boss and pilot hole on the exact SDF
against the catalog's installation limits (`hole-diameter`, `blind-hole-depth-min`,
`through-hole-depth-min` or `material-thickness-min` for a plate, `wall-min`,
`boss-od-min`): missing, undersized, oversized, or shallow pilot
cavities and thin or truncated boss walls are reported with world witness
coordinates and repair hints.

`fastener-fit` checks the host material even when the part states no process.
Metal fails. If the material is missing, state the thermoplastic with
`(attr material "petg")` or the actual material used. A hole outside the
maker's published limits fails. If the maker gives only a nominal diameter,
that exact size passes with a note that no tolerance is stated. Any other
size below the knurl stays open unless a published limit rules it out.

## Sheet metal

Use `ink verify dfm part.ink --process sheet-metal` on the folded body.
A shape that is neither a flat plate nor a readable native sheet leaves the bend check incomplete. Make the shape `(sheet-folded S)` directly to supply the bends.
Add `--min-bend-radius MM` when the shop specifies its tooling radius.
Measure perpendicular to the bend from its start to the nearest cut edge.
At a tab end, count only the part of the hole alongside the bend.
Leave 2.5 sheet thicknesses of straight stock for holes. On a native sheet,
Ink checks 4 thicknesses for cuts longer along the bend than across it.
A notch open to the edge can serve as a relief.

On a native sheet, `sheet_flange_support` means the flat stock falls short
of a V-die shoulder. A hole can clear the bend zone and still remove stock
the die needs. Extend the flange or move the cut away from the bend.
`sheet_brake_unverified` lists checks the planner could not settle even
when it found a forming order.

A `sheet_bend_sequence` warning means the planner could not verify a
complete forming order with its modeled tooling. It says how far the
deepest attempt got and whether a measured punch collision or only
unmeasured tooling (the ram and clamp, the die's width) blocked it there.
The second is not a proven clash: confirm the order with the shop before
changing the part. Inspect `ink check` for every attempted stroke.

A sheet that states OSH Cut's 0.063 in 5052-H32 stock, radius and K-factor is
judged by that shop's tooling. Add `--brake-profile oshcut-5052` (as
`ink check` takes it) to require it: `sheet_shop_tooling` errors when a native sheet's stock, inside
radius or K-factor differs from what the shop forms, because the part
would not fold to the modeled size. Its 0.9906 mm tooling radius is then
the least radius allowed. Confirm gauging edges and actual tooling with
live preflight in the buy guide.

Pass `--thickness MM` if you know the gauge. Ink otherwise estimates it
from the median wall measurement. On flat blanks with perpendicular cut
walls, including round holes, Ink checks the spacing of opposite faces
across the shortest dimension. It uses the smaller of the two measurements
unless most of the shorter wall measurements cross narrow webs. Ink looks
for metal across a gap beyond each web, even when the slot opens to an edge.
Bends and ambiguous shapes can still give a misleading median.

For a SendCutSend laser order, put `(attr manufacturer "SendCutSend")`
and `(attr material "aluminum-5052-H32")` on the sheet. Ink compares round
holes, rim clearances and bridges between open cuts with the shop's table
for the gauge. Below the minimum is an error. Between the minimum and the
recommended hole diameter is a warning. A missing stock or bend row leaves
the check open. State the temper for bends.

Without a shop, ask about cuts and bridges narrower than one thickness
and rim clearances below two thicknesses. Ink warns with the measurement.
For cuts below the smallest listed laser hole diameter, Ink leaves slots
and holes without a matching shop rule open for confirmation. A round
hole limit cannot establish that a slot is impossible.
Ink measures rims and bridges in a
section halfway through the stock. Very small features can escape sampling.
A native bend that stops inside stock without relief, overlaps in the blank,
and parallel bends with too little flat stock for the V-die remain errors.

In an assembly, select the sheet with `--part` and leave the hardware in
place. Ink matches a rated fastener to a round hole by its installation
frame and catalog bore range. If the centre is closer to another cutout
or free edge than the catalog minimum, Ink reports an error. A missing
or out-of-size bore can prevent a match.

Section checks need a detected sheet face and a visible cut. Keep the body
shape directly `(sheet-folded S)` with a named sheet and its cuts in the
blank so Ink can also check native cut clearances and the forming order.

## What gets written

| Action | Files |
|---|---|
| `report` | `--report FILE`: an `.html`/`.htm` dashboard, an `.svg` drawing (parts at one moment, and walls), or a `.json` overlay |
| `init-sequence` | `<build.json>`: one step per part, each a straight path to edit |
| every other action | nothing (the answer is the result) |

Writes are atomic and refuse to overwrite an input.

## Exit codes and JSON

`0` passed: everything asked was proven, or nothing to check. `3` the check failed (clash,
blocked step, thin wall, ...) or is incomplete: nothing failed, and something is not settled,
was cut short, or was left out. `verdict` says which. `1` usage, input or file error.

A part whose place or shape reads a refused value (`estimate-when`) leaves every check
incomplete: `not_checked` names each such part and why. Nothing is judged without it,
since a missing screw or a missing support would then be blamed on the design.

A check that finds nothing to look at does not pass. It says `NOTHING TO CHECK`
(`verdict` is `nothing_to_check` and `passed` is `null`): a design with no
screws has none that can fail. What a check left out of its answer is under
`not checked:` and in `not_checked`: a part that touches nothing, one that does
not say how it is made, a nut on no screw. With `--json`, stdout is one JSON document, errors
included: `command`, `passed`, `verdict`, the action's own keys
(`problems`, `per_step`, ...), and, when a file is written,
`files` (`{"report": path}` or `{"manifest": path}`) beside the older
`report` / `manifest` keys. An error is `{"passed": false, "exit_code": 1, "error": ...}`.
`report` prints `ink interfere`'s answer as it is, and `verify` holds it under
`interfere`.

## Manifest

A manifest names the assembly and its gates:

```json
{"assembly": "arm.ink",
 "interfere": {"min-clearance": 0.2, "keepout-box": ["hand:0,0,0:20,20,5"]},
 "sequence": {"steps": [...]},
 "wall": [{"part": "shell", "min_wall_mm": 1.2}]}
```

`interfere` takes `ink interfere`'s own options by their own names: a value, a
list where one may be given more than once, `true` where it takes none. `{}` asks
that no parts clash. The manifest passes where every gate does.

## Minimal example

```sh
ink interfere arm.ink --min-clearance 0.2                # clear?
ink verify retention arm.ink                             # does anything lift off?
ink verify init-sequence arm.ink build.json --dir=-z     # scaffold an order
ink verify sequence arm.ink build.json                   # prove it
ink verify report verify gates.json --report gates.html  # every gate, one page
```
