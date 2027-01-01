# Breadboard Topper Library (`breadboard-topper.ink`)

Pure-Ink SDF library (`bbt-` prefix) for parametric 3D-printed breadboard toppers, parametric breadboards, color-coded 3D solid-core jumper wires, and passive/connector envelopes. Composes cleanly beside `"std"` and catalog parts.

Import it directly in any `.ink` file:

```lisp
(import "std")
(import "path/to/electronics/lib/breadboard-topper.ink")
```

For declarative spec checking (nets, rail holes, crossings, kit lengths, `ink bench` integration, and color-coded assembly sheets), run `ink pcb topper SPEC.json` (or `ink-electronics topper SPEC.json`). See `ink spec --section "Electronics/Breadboard toppers"`.

## Physical rules captured from real hardware builds

1. **Poka-yoke (mistake-proof) openings:** Leave every unused breadboard hole solid. Only open the exact tie-points used by wires, modules, passives, and connectors so wires physically cannot be plugged into the wrong column.
2. **Continuous flex-corner skirt + keyed alignment:** A continuous outer skirt (`3.0 mm` tall, `0.10 mm` per-side clearance) with 4 corner flex cuts (`2.2 mm`) gives a snug slip-on fit. Add an underside center-trench rib (`1.6 × 1.2 mm`, auto-cleared under center-straddling module windows) and optional asymmetric snap-tab notches (`bbt-snap-notch`) so the topper seats only one way around.
3. **Never assume power rails lie on the 0.1" main grid:** Real 400-pt boards vary by ~2 mm in rail-to-grid gap (e.g. `7.0 mm` vs `5.08 mm`), have ~1 mm sideways offset, skip every 6th column (no rail holes at cols 6, 12, 18, 24 on 5-hole groups), and differ in which rail row is marked `+` vs `−`. Parameterize every board and widen rail holes sideways (`rail_x_slop_mm`).
4. **Print top-face-down with zero supports and zero blind overhangs:**
   - Round-bottomed channels (`bbt-channel-cut`, width `wire_dia + 0.2 mm`) print upside-down as self-supporting arches with a bridged floor (`~0.7 mm`).
   - Where a channel runs inside or within `min_wall_mm` (`0.8 mm`) of an opening/window, set `floorless = 1` so the wire rests on the breadboard instead of leaving a 1-sided blind overhang.
   - Smoothly fillet every corner (`R >= 2.5 mm`) — never sharp 90° corners that fight solid-core wire.
   - Add `0.5 mm` 45° top-face chamfers on every window, Dupont slot, capacitor pocket, and entry hole: upside-down on the bed they eliminate first-layer elephant's foot and guide pins straight in.
   - Add small tweezer pry reliefs (`3.0 × 2.5 mm`, cut only to `floor-t`) on long straight runs so wires lift out cleanly without weakening bridges.
5. **Preserve wire leg depth:** Keep `plate_t` thin (`~2.0–2.4 mm`) so `6 mm` solid-core legs still penetrate `>= 3.5 mm` into breadboard spring clips. Open full module windows where bent inner pins or plastic header spacers need room.

## Exported `bbt-` functions

| Function | Signature | Purpose |
|---|---|---|
| `bbt-col-x` | `(col cols pitch)` | 1-based column index → X (mm), centered on `x = 0` |
| `bbt-row-y` | `(row-idx pitch)` | Row `0..9` (`a..j`) → Y (mm), `±3.81..±13.97` |
| `bbt-rail-y` | `(side outer rail-gap rail-pitch pitch)` | Power rail Y (mm) with real board rail gap |
| `bbt-seg-2d` | `(ax ay bx by)` | Exact 1-Lipschitz 2D segment distance |
| `bbt-arc-2d` | `(cx cy r a0 sweep)` | Exact 1-Lipschitz 2D circular arc distance (no branch cuts) |
| `bbt-path-2d` | `(pieces)` | Exact 2D distance to a vector of line `(0 ax ay bx by)` & arc `(1 cx cy r a0 sweep)` pieces |
| `bbt-breadboard-components` | `(L W H cols pitch rail-groups rail-gap rail-pitch rail-x-off trench-w trench-d top-pos-outer bot-pos-outer)` | Parametric painted breadboard component list (`bbt-paint-shape`, `bbt-paint`) |
| `bbt-topper-blank` | `(board-L board-W plate-t skirt-h wall-t fit-clear corner-r flex-gap rib-w rib-d rib-len)` | Topper plate + flex-corner skirt + center trench rib |
| `bbt-snap-notch` | `(board-L board-W wall-t fit-clear skirt-h side pos-mm width-mm)` | Keyed snap-tab notch in one skirt wall (`0=+x, 1=-x, 2=+y, 3=-y`) |
| `bbt-chamfered-cut` | `(d2 plate-t c z-bot)` | Through-cut of any 2D field with 45° top-face chamfer |
| `bbt-rect-opening` | `(cx cy sx sy r plate-t c z-bot)` | Chamfered module window or Dupont slot |
| `bbt-circle-opening` | `(cx cy rad plate-t c z-bot)` | Chamfered capacitor pocket or upright resistor hole |
| `bbt-channel-cut` | `(d2 hw floor-t plate-t chamfer floorless)` | Round-bottomed U-channel (or floorless cut beside openings) |
| `bbt-leg-hole` | `(hx hy hole-w hole-h plate-t chamfer)` | Chamfered wire endpoint through-hole (supports stretched rail slop) |
| `bbt-tweezer-relief` | `(cx cy rw rl floor-t plate-t chamfer)` | Floored tweezer pry pocket along a straight wire run |
| `bbt-flip-for-print` | `(topper plate-t)` | Flips topper 180° around X so top face sits flat at `z = 0` |
| `bbt-jumper-wire-components` | `(pieces x0 y0 x1 y1 zc ins-r cond-r leg-len rgb)` | 3D curved color-coded insulated jumper wire + tinned legs |
| `bbt-electrolytic-cap` | `(x-pos y-pos x-neg y-neg seat-z dia height leg-depth)` | Polarized electrolytic capacitor with silver `−` stripe & leads |
| `bbt-upright-resistor` | `(bx by lx ly seat-z leg-depth b1 b2 b3 b4)` | Upright 1/4W 4-band color-coded resistor with bent drop lead |
| `bbt-dupont-plug` | `(cx cy n pitch along-y seat-z pin-depth wire-colors)` | Vertical 1×N Dupont housing with colored pigtails |
