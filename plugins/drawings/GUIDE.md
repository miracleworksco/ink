# Drawings

Dimensioned engineering drawings of an Ink part or assembly, traced from the model's exact
field (no mesh): front, top and right views in first or third angle, an isometric, section A-A,
detail B, overall dimensions, hole callouts read from the geometry, hole positions from each
view's edges, tolerance frames and datums where asked, a title block, and for an assembly a
parts list with balloons. Every
edge is located to a hundred-millionth of the model's size, so a hole is a true circle with
its true centre and diameter. Out come a PDF to send, the same sheet as
SVG, a DXF to open in CAD, and where asked a PNG at the resolution you name.

Run it as `ink drawing ...`, or through the `ink_write` MCP tool with
`{"operation": "drawing", "input": {...}}` (it always writes files, so it is never on
`ink_run`; MCP requires an output path via `out`, `package`, `all-parts`, or `dxf`).
Under `--tools=full` or `--tools=minimal`, the legacy `ink_write` `{"command": "drawing", ...}`
alias also works.

`ink drawing` is built into `ink` and runs standalone from the CLI or over
local MCP (`ink mcp`). Check `ink capabilities --json` to confirm `drawing`
is available on the executable you point your MCP client at.

| Step | CLI (`ink drawing ...`) | Default MCP (`ink_write`) |
|---|---|---|
| Draw a part | `ink drawing bracket.ink --out drawings` | `{"operation": "drawing", "input": {"file": "bracket.ink", "out": "drawings"}}` |
| Pick sheet and scale | `ink drawing arm.ink --sheet a2 --scale 1:5` | `{"operation": "drawing", "input": {"file": "arm.ink", "out": "drawings", "sheet": "a2", "scale": "1:5"}}` |
| Get a picture of it | `ink drawing bracket.ink --out drawings --dpi 300` | `{"operation": "drawing", "input": {"file": "bracket.ink", "out": "drawings", "dpi": 300}}` |
| Draw it in first angle | `ink drawing bracket.ink --out drawings --projection first` | `{"operation": "drawing", "input": {"file": "bracket.ink", "out": "drawings", "projection": "first"}}` |
| Add a revision | `ink drawing bracket.ink --out drawings --revision "A 2026-12-28 First review"` | `{"operation":"drawing","input":{"file":"bracket.ink","out":"drawings","revision":["A 2026-12-28 First review"]}}` |
| Simplify threads | `ink drawing pair.ink --out drawings --simplify-threads` | `{"operation":"drawing","input":{"file":"pair.ink","out":"drawings","simplify-threads":true}}` |
| Name a thread | `ink drawing plate.ink --thread 10,0,5=M3x0.5-6H` | `{"operation": "drawing", "input": {"file": "plate.ink", "out": "drawings", "thread": ["10,0,5=M3x0.5-6H"]}}` |
| Name modelled threads | `ink drawing mount.ink --thread 'bk-*=M6x1-6H'` | `{"operation": "drawing", "input": {"file": "mount.ink", "out": "drawings", "thread": ["bk-*=M6x1-6H"]}}` |
| Add GD&T | `ink drawing bracket.ink --datum front:-30,0:A --gdt front:30,0:flatness:0.05` | `{"operation": "drawing", "input": {"file": "bracket.ink", "out": "drawings", "datum": "front:-30,0:A", "gdt": ["front:30,0:flatness:0.05"]}}` |

The [Ink runtime](../../runtime/README.md) includes `ink drawing`.
Use `ink drawing --help` for the installed options.

## Full-size cut profiles

`ink drawing panel.ink --target part --profile-z 1 --dxf panel.dxf --json`
writes only the closed contours of one XY section at Z = 1 mm. The R12 DXF keeps
model coordinates in millimetres at 1:1, with no sheet, annotations or bend marks.
Choose a plane inside the stock. The profile must also match samples near both stock faces.

The plugin fits lines, arcs and circles to sampled crossings. The receipt gives
the sample pitch and fit tolerance in mm. This sampled check can miss changes between planes and features smaller
than the pitch. Reduce `--pitch` to check them. On the section's plane, wherever the field's bounds
leave surface possible with no contour within three pitches, the cut reads eight times finer,
and a crossing found there refuses it (a 0.05 mm slit the grid's corners passed either side of).
Open, unresolved or unsupported
contours stop the export, and the error says which (a plane that cuts nothing, grid corners
left undecided and where the first is, or where an open contour starts and ends). Use
`ink slice` for polylines. Where it is the grid that is refused, the cut is tried once more on
a grid started off every round coordinate and every straight edge of rational slope: corners
landing on the surface that leave a contour unresolved (a part drawn in whole millimetres, a 45°
chamfer), or the section's own contour fitted off its plane by where the samples fell (about an
arc's tangent point). One refused for what is found off the plane (a contour leaving a stock
face at a blind pocket or a taper, a feature finer than the pitch seen at one face) is not tried
again, and the stock faces are sliced on the first grid even where its section is fitted again
on the second, so what they find there is kept. A cut (alone or in a package) refused for its grid or pitch is tried at finer pitches (0.12, 0.06, 0.03 mm; the answer's `pitch` says which cut it), but
never past one refused for what was found: a finer grid missing what a coarser one saw is no
evidence it is not there. In a package a refused cut profile fails only its sheet: every sheet
and the manifest are written, the sheet's record has `cut_profile_error` and no
`cut_profile_dxf`, the answer is `passed: false` with the `error`, and the exit code is 1.
Written into a folder that holds a package already, the files its manifest lists that this run
does not write (that sheet's earlier cut DXF, a sheet of a part since removed) are removed;
nothing else in the folder is.

## Options

Every valued option is taken as `--flag value` or `--flag=value` (how `ink mcp` passes
them). A repeatable option is a list of strings in MCP `input`.

| Option | Meaning |
|---|---|
| `--target NAME` | the body or assembly to draw (the root where none) |
| `--param NAME=VALUE` | a model param's value in place of its file's default (repeatable, or `--param th=2,r=3`; one value each, ranges are for `require`) |
| `--out DIR` | where `MODEL.pdf`, `MODEL.svg` and `MODEL.dxf` go (`MODEL-TARGET.svg` and `MODEL-TARGET.dxf` with `--target`; the current directory where none); `--out NAME.pdf` (or `.svg`, `.dxf`, `.png`) names them all `NAME`, and is refused with `--package` / `--all-parts`, which write a directory |
| `--package DIR` | export a numbered multi-sheet shop-floor package into `DIR`: sheet 1 of N is the assembly (`01-assembly.svg` / `.dxf`), `drawings.pdf` holds them all, sheets 2..N are every fabricated part (and paired sheet-metal flat patterns) with `SHEET k OF N` in every title block, plus 1:1 cut-profile DXFs under `dxf/` and a `manifest.json` index |
| `--all-parts` | export the multi-sheet package into `--out DIR` (or `MODEL-package`) |
| `--hole-table` | ASME Y14.5-style hole coordinate table (`TAG \| X \| Y \| SIZE`, plus cut spans where needed) on the primary hole view, marking the lower-left `(0, 0)` datum origin and anchoring `A1, A2, B1...` tags without ordinate clutter |
| `--svg FILE`, `--dxf FILE` | name either output yourself |
| `--dpi N` | write the sheet as a PNG too, at N dots per inch of paper (72 to 1200; 300 where a PNG is asked for with none). An A3 sheet at 300 is 4961 × 3508 pixels. A package gets one for each sheet |
| `--png FILE` | name the PNG yourself (`--out NAME.png` does too) |
| `--projection first\|third` | which side of the front view the others go (third where none): in third angle the view from above is above it and the view from the right is right of it; in first angle they are below it and left of it |
| `--note TEXT` | a line of the sheet's notes after its own, numbered and wrapped; repeatable: a fit (`28 H7 (+0.021 / 0)`), a finish, a deburr |
| `--fit SIZE=TEXT` | Give each matching diameter (`d28=H7`) or linear size (`54=±0.05`, `8=+0.05/0`) a fit. A linear fit applies to lengths, widths and depths, excluding centre coordinates. Repeat for other sizes. Give the actual nominal in mm, up to six decimal places where the model's tracing precision permits. Conflicting, missing and unresolved assignments are refused. |
| `--tolerance TEXT` | the title block's general tolerance (`ISO 2768-m`), in place of the model's `(attr tolerance ...)` |
| `--revision "ID DATE CHANGE"` | Add a revision row, oldest first. ID and date each take one word. IDs must be unique. The last revision supplies the issue date unless you give `--date`. |
| `--sheet SIZE` | `a4 a3 a2 a1 ansi-b ansi-c ansi-d` (a3 for a part, a2 for an assembly) |
| `--scale S` | `1:2`, `2:1`, `0.5` (the largest ISO 5455 scale that fits where none) |
| `--section WHERE` | `auto`, `none`, `x=NUMBER`, `y=NUMBER` or `z=NUMBER`. Automatic placement follows the widest bore on a part and seeks a cut through material on a separated assembly. |
| `--simplify-threads` | Show supported axis-aligned `thread-iso` geometry with thin root lines and three-quarter end arcs. Keep the isometric and detail views as modelled. |
| `--no-detail` | no magnified detail view |
| `--hidden`, `--no-hidden` | draw hidden edges or not (a part's are drawn, an assembly's not). A part's hidden holes are called out either way, and drawn where they are |
| `--title`, `--date`, `--drawn-by`, `--owner`, `--approved-by`, `--number TEXT` | title block fields. One nobody states is lettered `NOT STATED` and listed in the answer's `title_block_not_stated`; the number is then the file's name and the author `INK-DRAW` |
| `--decimal comma\|point` | how figures are written on the sheet (point where none; ISO 129-1 has a comma). Names, materials, part numbers, notes, scales and the JSON keep their points |
| `--thread X,Y,Z=SPEC` | repeatable: a thread's designation for the hole at a model point on its axis, within its bore (the mouth counts); never guessed. An ISO metric or Unified one is held to its bore: from its screw's root to its major diameter (`M8x1.25` on a Ø2.5 hole or `M6x1` on a Ø6.6 clearance hole is refused, naming the hole and the bore it needs); a pipe thread's is lettered as named. Each must name a hole: one that names none is an input error (exit 2) naming it, the nearest hole with a point that names that hole, and the frame at the hole it is in where no circle was traced round that one; nothing is drawn |
| `--thread FRAMES=SPEC` | repeatable: the same for the holes at frames' mouths (`bk-*=M6x1-6H`, `*` any run of a frame's name). A thread modelled as a helix (`thread-iso`) is no circle, so no point names it: the frame at its mouth, on its axis with z out of it, does. Frames the part has none of, or one at no hole (the part solid under it, or nothing walling it in across), are an input error (exit 2). Give the thread reach in SPEC even when the pilot bore runs through (`"M6x1-6H ↧9"`) |
| `--gdt VIEW:X,Y:CHARACTERISTIC:TOLERANCE[:DATUM...]` | repeatable: a feature control frame on the edge nearest a view point for `flatness`, `roundness` (or `circularity`), `perpendicularity`, `parallelism` and `position`. The first two take no datum. Perpendicularity and parallelism require one. For `coaxiality`, see below. Name each datum by its letter, `A:B` for two, `A-B` for a common one, `A(M)` modified (`M`, `L` or `P`). Each must be on the sheet (`--datum`), once, or the drawing is refused (exit 2). A mark in the way of a cutting plane's letters slides along its edge, no further than the next corner; in an assembly it is refused instead |
| `--datum VIEW:X,Y:LETTER` | repeatable: a datum feature on the edge nearest a view point, or on a diameter for coaxiality |
| `--pitch MM` | ray spacing on paper, 0.02 to 1 (default 0.12; finer finds closer edges, slower) |
| `--json` | answer with one JSON document on stdout |
| `-V`, `--version` / `-h`, `--help` | version / usage |

## Which feature to inspect

Use `--gdt` and `--datum` on one sheet. A multi-sheet package refuses both because the
same coordinates can mark different parts, or a different wall on a flat pattern.

For `coaxiality`, pick two different cylindrical walls with the same nominal axis.
Give a point **on each full visible rim** in the same end view (front, top or right).
The frame points to the diameter of the feature whose median line is controlled.
The triangle marks the diameter that establishes the datum axis. Parenthesized sizes
identify the two diameters for reference. On an assembly each also names its parts-list item.
Give one unmodified datum and the positive zone diameter in mm, with or without Ø. Ink supplies no tolerance value.

For example, on the test bracket at 2:1 on A2, `--datum top:-5,0:A` identifies the
Ø10 bore and `--gdt top:8,0:coaxiality:Ø0.05:A` marks the Ø16 counterbore. The 0.05
is a test input. Use the design's specified value. Increase the scale and sheet size
if the size arrows and marks cannot fit.

Ink refuses flats, picks off the rim, centres shared by several circles and
multiple walls behind one rim. A thread's pilot or nominal placeholder
cannot identify a plain cylinder. A hole callout can specify one thread on one
step. Conflicting point requests are refused. On an assembly, a declared tap on that axis
rules out that item's bore because the tapped step is not resolved.

Ink compares material on both sides of the rim at 16 stations through all parts.
This can miss interruptions between probes.
It does not measure an as-built part. `concentricity` needs a centre point, which
this input cannot specify separately from the median line. It is refused.

## What gets written

`MODEL.svg` (millimetres, one group per layer) and `MODEL.dxf` (ASCII R12; layers
`VISIBLE TANGENT BEND HIDDEN CENTER DIMENSION SECTION HATCH TEXT BORDER FRAME`; true `LINE`, `CIRCLE`, `ARC`
entities in model millimetres; its text is ASCII, so an accented letter there has no accent) in `--out`, named after the model file (or `MODEL-TARGET.svg`
and `MODEL-TARGET.dxf` when `--target` is set). A model that cannot
be drawn writes nothing.

`MODEL.pdf` is the sheet at true size: print it at 100% (no "fit to page") and it measures at
its stated scale. A PNG is the same strokes on pixels, greyscale, and carries its resolution, so it
too opens and prints at the sheet's size. Lines keep their width down to one pixel, the least
they are drawn. At 100 dpi the smallest lettering is about 7 pixels tall; use 200 or more to read
from, and send a shop the PDF.

## Standards

Use `--tolerance "ISO 2768-mK" --note "Break sharp edges 0.2 mm"`
only when those instructions belong on the part. Neither is added by
default. The revision table records changes supplied by the author.
Issuing or approving a drawing remains a separate decision.

Section A-A repeats a bore or counterbore diameter in parentheses when
the cut passes through its axis and both walls are visible. The original
hole callout controls. A cut away from the axis shows a chord.

`--simplify-threads` uses the ISO 6410-1 convention for exposed metric
threads in the principal views and axial sections. It keeps interruptions
such as slots and omits the end chamfer circle where it would obscure the
root arc. It leaves the measured volume, mass, section area and cutting
geometry alone. Check `simplified_threads` in the JSON for the affected
parts. Unrecognized threads retain their geometry. Use `--thread` to state
a tapped hole's designation and fit.

Sheets follow the published ISO rules below where Ink could check them against ISO's own free
previews. That is not a claim that a drawing complies with ISO: the previews leave clauses out,
and no program can say a drawing has every dimension and tolerance its part needs.

| Standard | Followed | Not followed, or not checked |
|---|---|---|
| ISO 128-2:2022, lines | wide lines 0.5 and narrow 0.25; hidden edges type 02, centre lines 04, cutting planes 10 | tangent edges are thin grey lines, and bend lines a dash of Ink's own; its annex of uses is not in the preview |
| ISO 128-3:2022, views and cuts | a cut's line, arrows and letters, `A-A` immediately above it. §4.12 source circle, narrow free curve at the enlarged break and adjacent scale, e.g. `B (2:1)` | how cut faces are hatched is not in the preview |
| ISO 129-1:2018 with Amd 1:2020, dimensions | one figure height per sheet (2.5 or 1.8 mm), `--decimal comma` | the 30° arrowheads are measured off a figure; the decimal is a point unless asked; its rules for extension lines are not in the preview |
| ISO 1101:2017, ISO 5459:2024, ISO 7083:2021, tolerances | ISO 1101 §4.3 and §5 Table 2 distinguish a median line from a centre point and specify which characteristics need datums. ISO 5459 §4 Table 1 shows datum symbols | limited to six characteristics. Diameter attachment is a drawing convention here. The previews omit ISO 1101 §§6 and 17.14 and ISO 5459 §7. Other edge marks get no check of feature type |
| ISO 3098-1:2015, lettering | heights from the standard's series, a stroke a tenth of the height | title and parts list fields wrap at a minimum of 1.8 mm, but glyph shapes and spacing have not been checked in full |
| ISO 5455:1979, scales | every scale Ink picks | one you ask for with `--scale` is taken as it is |
| ISO 5456-2:1996, projection | both angles' layouts and symbols | the symbol's exact proportions, measured off a figure |
| ISO 5457:1999 with Amd 1:2010, sheets | borders, frame, centring and trimming marks, grid, size | ANSI sheets have Ink's own border |
| ISO 7200:2004, title block | a place for each mandatory field | whether what you state is true; a field you leave out says so |
| ISO 7573:2008, parts lists | headed at the title block, read upward | no continuation sheets for an oversized list |

Hole callouts (`THRU`, `FAR SIDE`, `EQ SP ON Ø60 BC`) and the hole table are in the words of ASME
Y14.5, which shops everywhere read.

## Sheet metal

In an assembly package, a fabricated folded body can supply its own flat pattern.
A companion body named `NAME-flat` or `NAME_flat` takes precedence. It is made of what `NAME`
is, each of material, density and tolerance it does not state itself (its title block, mass and
manifest record say so, drawn in a package or alone). Its own density or mass is its weight,
under `NAME`'s material; its own material, where `NAME`'s is another, weighs as that, never as
`NAME`'s density. Otherwise,
for a direct `(sheet-folded S)` with a named sheet and fixed bends, the package
appends a `NAME-flat` sheet and a 1:1 cut DXF from the same blank. The generated
name identifies the package sheet only. This does not derive a blank for a
distinct mirrored hand or add an extra sheet for stock without bends.

For an XY flat pattern, put `(mark bend (sheet-bend-lines S))` on the body whose shape is
`(sheet-flat S)`. Draw that body alone to show dashed bend centres in the top view on the
BEND layer. A label such as `BEND 27.5` locates a straight horizontal bend centre 27.5 mm
from the bottom edge of the blank. Vertical bends are measured from the left edge. These
dimensions share the hole datums. When neither side fits the usual 2.5 mm lettering, the
drawing tries 1.8 mm figures across the sheet and shortens `BEND` to `BL`. Position dimensions take priority
over the magnified detail.

Use the same named sheet directly in both clauses to get a forming table, including
diagonal bends. Read each row in the top view. Start and end are in millimetres from
the lower left of the blank's bounding box, clipped to the outline. Looking along the
line from start to end, bend the material on its left. UP moves toward the viewer and
DOWN moves away. The angle is the rotation from flat. R is the inside radius in
millimetres. Rows follow the sheet definition. Where ink's press brake check finds a
plan, STEP gives each bend's place in the forming sequence and TOOL its tooling, and a
key line gives the V-die opening. L or R identifies the side with neck clearance
looking from start to end. SEGMENTED calls for a punch spanning just that
row’s bend line so previously folded walls can pass its ends. The die stays
continuous. The nominal sweep uses the shop whose stock the sheet states, else generic
air bending. `--brake-profile` names one, as in `ink check`.
Use `--die-opening MM` to override the nominal opening of eight thicknesses.
Confirm the machine setup, springback and extraction with the shop. A plan with
issues says NOT READY TO FORM.

The JSON `bends` array gives `start_mm`, `end_mm`, `angle_deg` (positive for UP),
`inside_radius_mm`, `step` and `tool`. `brake` gives `clear`, `opening_mm`, `order` (the
1-based bends in forming order) and `issues`. Freehand or mixed bend marks, indirect expressions for the flat or
the marks, and flats tilted out of XY have no forming table. A dashed line alone
cannot tell you which way to fold.

The drawing includes dimensions and several views. For a 1:1 cutting file, use
`ink slice part.ink --target flat --axis z --cut-only --out flat.dxf` with the thickness axis
and body name of your flat pattern. Omit `--cut-only` to keep named marks on separate layers.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | drawn |
| 1 | the model cannot be drawn (it does not load, is unbounded, does not fit the sheet at the scale asked, a multi-sheet package has marks, a frame or datum cannot be placed, its own `(attr threads ...)` is malformed, names no frame, or names a frame at no hole, or a thread it or its catalog record names is on a bore that thread cannot be cut in) |
| 2 | usage or input error (unknown option, bad value, unsupported coaxiality feature or datum, no such file, a `--thread` that names no hole or no frame, or names a bore its thread cannot be cut in) |

## JSON answer (`--json`)

```json
{"command": "drawing", "passed": true,
 "files": {"pdf": "out/flanged-bracket.pdf", "svg": "out/flanged-bracket.svg", "dxf": "out/flanged-bracket.dxf", "png": "out/flanged-bracket.png"},
 "png": {"dpi": 300, "pixels": [4961, 3508]},
 "title": "FLANGED-BRACKET", "parts": 1, "sheet": "A3", "projection": "third", "scale": "1:1",
 "title_block_not_stated": ["owner", "approved-by", "drawn-by", "date", "number"],
 "date_of_issue": null, "revisions": [],
 "size_mm": [90.0, 60.0, 30.0], "size_slack_mm": [0.0, 0.0, 0.0], "volume_mm3": 61241.8, "mass_g": 165.35,
 "views": [{"name": "front", "scale": "1:1", "lines": 30, "arcs": 2, "circles": 0, "free_curves": 0, "hidden": 20}, ...],
 "holes": [{"view": "top", "callout": "4× Ø5.5 THRU"}, ...],
 "uncalled_holes": [], "undimensioned": [], "uncalled_cutouts": [], "interrupted_bores": [],
 "section": {"axis": "x", "at": 0.0, "at_x": 0.0, "cut_area_mm2": 773.79},
 "detail": {"of": "top", "centre": [0.0, -22.0], "radius": 7.2, "scale": "2:1",
            "reference": "(Ø4.5 THRU) / (⌵ Ø9 × 90°)"},
 "bom": [{"item": 1, "name": "bracket", "qty": 1, "material": "aluminum-6061", "unit_mass_g": 165.35}],
 "elapsed_ms": 3099.3}
```

`files.png` and `png` are there only where a PNG was asked for. `size_mm` gives the unrounded enclosing dimensions. Each entry in `size_slack_mm` says
how much smaller the part could be along that axis. If the uncertainty exceeds half
the last displayed digit, the drawing marks that dimension `MAX` and the text summary
says `at most`. Each rounds the bound up at its own precision. The summary includes
the rounding difference in its stated uncertainty.

(`examples/flanged-bracket.ink`, abridged and rounded; numbers come unrounded.)

For a single sheet, `sources` is the kernel fingerprint of the model as loaded.
`record_sources` covers optional part records and files checked by additional
loads, including another size used to calculate a part's weight. Each path maps
to the SHA-256 of the bytes read, or `null` where no file could be read.
Relative paths start in the drawing command's working directory.

On an error, `{"command": "drawing", "passed": false, "error": "...", "exit_code": 1|2}`. A
`--thread` that names no hole adds which, and the hole whose axis passes nearest, with a point
that names it:

```json
{"command": "drawing", "passed": false, "exit_code": 2, "error": "1 --thread designation named no hole (0/1 matched), ...",
 "threads": {"requested": 1, "matched": 0},
 "unmatched_threads": [{"at": [100.0, 100.0, 2.5], "thread": "M3×0.5-6H",
   "nearest_hole": {"view": "top", "dia": 2.5, "off_mm": 141.421, "at": [0.0, 0.0, 0.0]}}]}
```

`uncalled_holes` are the holes the sheet calls out none of, at the part's frames or at a thread
modelled as a helix that no frame marks: no circle was traced round them (a helix is none) and
no thread is named. Each is
`{"frame": "bk-0", "view": "top", "at": [x, y, z], "width_mm": 5.55, "through": false}`, told on
stderr and in the sheet's notes too; name its thread with `--thread bk-0=SPEC` (or in the
model, below) and it is called out. One no frame marks has `"frame": null`, and is named at
its mouth: `--thread x,y,z=SPEC`. One with `"broken": true` is a hole that breaks into another
(a tap drilled too near a clearance hole): its rim, seen down it, sweeps more than half round,
but no one circle bounds the opening. It is in no callout and no hole table; move the holes
apart, or make the opening one slot or pocket. A drawing with any is not yet a shop's: it is drawn (exit 0),
and `passed` is false (a package's too, whose sheet counts them in its own `uncalled_holes`).

An opening cut in from an edge (a connector's notch in a wall's rim, a slot open at a plate's side) is
placed by its nearer wall and called out as width × depth from that edge: `8.4 × 7 NOTCH THRU`, or `↧5`
where it is blind. Its width is in brackets where the outline gives it already. A boss no side view shows,
as a tray's standoffs behind its walls, or one of several as wide but of different heights, is called out
where it is seen end on: `4× Ø8.4 BOSS 7.5 HIGH`, from the flat floor round its foot to its flat end.

`undimensioned` lists the openings, bosses and notched pockets the sheet still does not size and place
whole: `{"feature": "opening", "view": "front", "at": [x, y, z], "size_mm": 8.4, "count": 1, "missing":
["position"], "why": "..."}` (`size_mm` is an opening's or a pocket's width, a boss's diameter). Each is told
on stderr and counted by a `HOLD` over the sheet's notes, and `passed` is false (a package's too, whose
sheet counts them). Try another sheet, section or scale, or send the shop what is missing: a `--note`
does not clear it. Bought parts are not looked at.

`interrupted_bores` lists circular walls with an opening below the rim, such as a
cross-drilled oil port. Each entry gives the view, a point on the bore axis at the
sampled mouth depth (`at`), diameter (`dia`) and one point in the opening on the
nominal wall (`opening`), in model mm.
The sheet notes the count and keeps the dimensions. An intentional intersection can
pass. Opposite probes must agree on the depth of each open end, even on a
chamfer or a round shaft. The wall must be intact in at least one sampled
direction, so narrow openings and walls broken all the way around can go unreported.

`uncalled_cutouts` are bores whose rims a keyway, a keyhole's slot, the part's edge or flats
break, that are not called out as the keyed, D or double-D cutouts in `pockets` (`Ø16.2 KEYED
CUTOUT THRU / KEY 4.2 × 18.3`): their walls were not certified as one (a keyway with a round
end, flats at two distances). Each is `{"view": "top", "at": [x, y, z], "width_mm": 12.0,
"through": true, "broken_by": "notch"}` (`"flats"` for flats), told on stderr and in the
sheet's notes too; the bore is drawn, its size not lettered. It does not fail the sheet
(`passed` stays true; a package's sheet counts them in `uncalled_cutouts`): dimension it
yourself.

An edge or slot can break a countersink or counterbore and leave a complete pilot
circle. Its pilot keeps its callout. Look for `"step": true` in `uncalled_cutouts`
for the wider rim. Its position and width describe the missing step, and
`through` is false even if the pilot goes through. The sheet may still letter the
rim as a radius (`R4.5`, `R4.5 ↧2`). Detection requires a traced arc over half a
circle, a matching pilot depth and air across a sampled gap for the full depth of
the step.
A clean report does not establish edge clearance.

`half_bores` are a split housing's halves of a bore, each
`{"view": "right", "centre": [u, v], "radius_mm": 11.004, "length_mm": 7.04, "seat": true}` by
the view that looks along it; `seat` is one between two shoulders, whose width the section
dimensions. A hole's `bolt_circle.clock_deg` is the angle to its first hole where none is on a
centre line of the view (four at 45°), `null` where one is.

`section`, `detail` and `mass_g` are `null` where there is none. The drawing counts placed
bodies in `parts` and measures the whole model, including reference geometry. Bodies marked
`(attr role "reference")` or `(attr bom "false")` keep their balloons and show `REF` in the
quantity column. JSON lists them in `references` separately from `bom`, with the same item
numbers as on the sheet. The numbers in `bom` can therefore have gaps. The package
manifest counts only the non-reference rows in `bom_items`. Use `ink bom inspect` for
purchase quantities and kits.

A single reference drawn alone says `REFERENCE ONLY`. Its package sheet has
`kind: "reference"` and no 1:1 cut profile. A physical blank remains cuttable when
its folded shape is a reference. Conversely, a reference-tagged `NAME-flat` or
`NAME_flat` can supply the cut for a physical `NAME` when Ink recognizes its fold,
the blank has bend data, or `NAME` specifies `sheet-metal`. Placing that reference
blank in an assembly adds no second order.

A part placed through a mirror (`(at (mirror-x) ...)`, or inside
a mirrored assembly) is its body's other hand, which no turning of the body makes: a row of
its own, `bracket (mirror image)`, never counted with `bracket`. `section.at` is where the plane cuts along `section.axis`;
`at_x` is given too for a plane square to x.

Sheet figures are rounded to the precision the calculation supports. JSON gives the bounds in `volume_bounds_mm3`, `mass_bounds_g` and `unit_mass_bounds_g`.

## What is dimensioned and hatched

- **Sizes**: the model's overall width, depth and height, left of and below the views.
- **Hole positions** (a single part): each view's hole centres from its left and bottom edges,
  x above the view and y right of it. One or two are stacked baseline dimensions; more are
  ordinate dimensions (a `0` at the edge, each centre's distance on its own extension line,
  jogged apart where two would crowd). A set with no clear room is left off, never overlapped.
- **Hole callouts**: diameter, THRU or depth, counterbore, countersink, like holes counted.
  For aligned holes, slots and rectangular cutouts, `5× 6 × 40 SLOT THRU 2 WALLS`
  means five positions on each of two walls, ten slots in the flat blank. Each wall
  is checked separately. Blind cuts from opposite faces keep their own depths.
  A blind bore's depth is to its floor, sharp or rounded into the wall.
  `BORE DEPTH BELOW CONE` measures from the bottom of the countersink. Where the wall
  runs out through a round that lands on no floor (a lip's blend, a ball end), the depth
  is the full diameter's and names the round: `Ø897.64 ↧20.83 TO R6.35 BLEND`. A blend of
  no one radius (an elliptical one) is followed alike, and named with none: `Ø40 ↧15 TO BLEND`.
  Holes equally spaced round a circle and square to the view (three, five or more; four on the
  centre lines or about a bore or boss) are a bolt circle: `EQ SP ON Ø60 BC` under the callout,
  the pitch circle drawn as a centre line, and its centre dimensioned in place of each hole's.
  Every hole must be within 0.005 mm of where that callout (and any clocking angle, printed as
  finely as it needs) puts it; holes that only lie near a circle are placed one by one.
  Four at a rectangle's corners are dimensioned one by one.
  If a hole, slot or pocket callout cannot clear the lettering, the drawing stops and names
  the blocked callout. Try a larger sheet or omit the detail view with `--no-detail`.
- **Which wall to cut.** Read `0-1 + 7-8 FROM FRONT` as two separate millimetre
  intervals along the line of sight. Start at the part's nearest outside plane in FRONT.
  Leave the gap and any unlisted material alone. A table's `FROM TOP` column uses the
  same convention from above. For example, on the OSH Cut chassis C1 and C3 read
  `42.4-44`. They pierce only the floor. Do not drill through the return above them.
  Use the lower-left corner of the named view for X and Y, including coordinates in
  parentheses on overlapping projections. Switching projection moves the views on
  the sheet without reversing these directions. `THRU` applies to the indicated wall.
  On a tilted bore marked `ALONG AXIS FROM TOP SIDE`, start at the first flat
  surface around the rim on the TOP side and measure parallel to the bore.
  The X and Y coordinates locate the projected mouth of the cut in that view.
  JSON carries the intervals in `cut_from_view_mm` and, for an inclined axis,
  identifies this local origin in `cut_datum`. This gives no tool approach or travel.
  `HOLD` means the wall limits could not be established. Resolve them with a
  dimensioned section before cutting. The check uses the axis, rim and occupied
  samples across the opening on a single part. Features between samples can
  escape it. Check slots, pockets and any missing dimensions separately.
- **Perforations** use one callout or table row per grille. The table locates the centre
  of the hole-centre bounds (CTR). Count rows from the bottom and columns from the left,
  starting at one. On a hex grid, `EVEN ROWS +4 X` shifts every second row 4 mm to the
  right. The rows are spaced at the pitch times sin(60°). For vertical columns the shift
  is up the Y axis. `4 OMITTED AS SHOWN` means leave four lattice sites empty where shown
  in the view. The printed hole quantity already excludes them.
- **Detail B** repeats the specification of the enlarged hole in parentheses for
  reference. Read the size in part millimetres regardless of the magnification.
  The parent callout controls the cut and gives the quantity and any bolt circle.
  The reference points to a visible circular mouth, including a counterbore or
  countersink. It keeps any named thread. For tilted holes, aligned holes in more
  than one wall, an obscured rim or no clear leader route, `detail.reference` is
  `null` and the detail remains graphical.
- **Threads**: named, never read from a diameter. By the caller (`--thread`), by a catalog
  part's record for its `tap` frames, or by the model itself: a body says
  `(attr threads "bk-*=M6x1-6H")` (a `(vec "..." "...")` of such for more than one thread),
  the frames at its tapped holes' mouths and their thread, and is drawn so with nothing asked.
  Family members use the record for the selected size. NEMA stepper mounting holes
  use the named metric thread when the catalog gives a positive pitch. A clearance
  hole stays plain. Give blind thread depth explicitly when required.
  What `--thread` names a frame is what it is called. Put a frame at each tapped hole's
  mouth, z out of it (std's convention: `(at-frames tap frames)` cuts them, and the body
  declares the same frames). Include `THRU` or a depth in the frame designation when
  needed. A through pilot bore can have a partial thread. `BORE THRU` describes
  the bore only. Where thread reach is unstated, the sheet says so and the JSON
  includes `thread_note`. Read the fully qualified `shop_callout` when present
  and `detail.shop_reference` for the enlarged view. The original `callout` and
  `detail.reference` can contain a bore depth or `THRU` beside a bare thread.
  A measured pilot and a specified thread can stop at different depths. Obtain
  any missing thread reach before tapping.
  Mirroring reverses the thread,
  so a reflected part needs explicit `--thread` designations with `LH` or `RH` for its inherited taps.
- **Section depths** measure each visible cut from its own opening to its floor.
  Two equal holes on different steps can share one callout and still have separate
  depth dimensions. A section can show a plain blind bore or counterbore on either
  face, a pocket or a groove where its floor is visible and the dimension fits.
  Use the primary callout for threaded holes and countersinks.
- **Section walls** (a part): how thick the cut's flat walls are and how wide the gaps
  between them, each size once with how many (`7× 1.6`), three at most along each way of the
  section, walls before gaps. What the sizes, steps, holes and pockets dimensioned already
  give is left out, and so is a wall that a bore or a turned face bounds.
- **Section hatching** (an assembly): adjacent cut parts found by the section scan
  use distinct directions or pitches, even beyond the first six parts. Contact
  between scan lines can be missed. This follows the practice in the historical
  ISO 128-50:2001 §5. The current ISO 128-3:2022 §7 was outside the preview.
  Standard fasteners, pins, keys and shafts are cut but
  left unhatched (ASME Y14.2): by their catalog record's kind (`screw`, `set screw`,
  `flange nut`, `dowel pin`, ...; never a washer), the catalog's fastener, pin and rivet
  folders, or a body named so (`pin`, `motor-shaft`, `rotor`). A part says otherwise with
  `(attr section-hatch "true")` or `"false"` (or 1 / 0). A single part is always hatched.
  A bearing's balls and rollers (tagged `balls` / `rollers` in it, or a body so named in a
  bearing's file) are cut but not hatched (ISO 128-50), in an assembly or alone, unless the
  bearing says `section-hatch`.

## Minimal example

```sh
ink drawing bracket.ink --out out --json
# -> out/bracket.pdf, .svg and .dxf: A3 at 1:1, holes 4× Ø5.5 THRU, Ø10 THRU ⌴ Ø16 ↧6, ...
ink drawing bracket.ink --section z=3 --out out
# -> section A-A square to z, 3 mm up the base, seen from above; its plane lettered on the front view
ink drawing plate.ink --thread 0,0,2.5=M3x0.5-6H --out out
# -> the bore on the axis through (0, 0) holding z = 2.5 called M3×0.5-6H THRU; a point in no
#    bore exits 2 with the nearest hole and a point that names it, and draws nothing
ink drawing mount.ink --thread 'bk-*=M6x1-6H' --thread 'motor-*=M4x0.7-6H' --out out
# -> the taps modelled as threads at frames bk-0..3 and motor-0..3 called 4× M6×1-6H and
#    4× M4×0.7-6H; left unnamed they are told in "uncalled_holes", on stderr and on the sheet
ink drawing parts/gear-metric/SS1-20.ink --out out
# -> a catalog family's member, drawn by its path (its folder's families.json makes it)
```

## Install

`ink drawing` is built into Ink. Run `ink drawing part.ink --out sheets --json` from the project directory.
