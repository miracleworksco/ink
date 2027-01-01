# BOM

A buyable bill of materials for an Ink assembly, with **no guessed SKUs or prices**:
catalog parts grouped by vendor with real SKUs/MPNs, consolidated and pack-aware
quantities, observed prices and purchase links; custom 3D-printed parts with estimated solid
volume, filament mass and print time; CNC / laser / sheet-metal parts with raw stock;
linked `ink pcb` (electronics plugin) PCBs with fab specs and their component BOM; and every part it
could not classify, reported as such. Context/reference bodies tagged `(attr role "reference")`
(or `(attr bom "false")`) stay visible in 3D and clearance checks while being excluded from
buy/make lists.

Run it as `ink bom ACTION FILE ...`, or through the default MCP tools (`ink_run` for
read-only `bom.inspect`, `ink_write` for `bom.export`) with
`{"operation": "bom.<action>", "input": {...}}`. Under `--tools=full` or `--tools=minimal`,
the legacy `ink` / `ink_write` `{"command": "bom", ...}` alias also works. Over MCP,
`report` is accepted only on `bom.export`.

| Step | CLI (`ink bom ...`) | Default MCP |
|---|---|---|
| Read the BOM | `ink bom inspect arm.ink --json` | `ink_run`: `{"operation": "bom.inspect", "input": {"file": "arm.ink"}}` |
| Fast read (no volumes) | `ink bom inspect arm.ink --skip-volume --json` | `ink_run`: `{"operation": "bom.inspect", "input": {"file": "arm.ink", "skip-volume": true}}` |
| With the PCB | `ink bom inspect shades.ink --auto-pcb --json` | `ink_run`: `{"operation": "bom.inspect", "input": {"file": "shades.ink", "auto-pcb": true}}` |
| Write files and carts | `ink bom export arm.ink --format all --out bom --vendor-csv bom/carts --json` | `ink_write`: `{"operation": "bom.export", "input": {"file": "arm.ink", "format": "all", "out": "bom", "vendor-csv": "bom/carts"}}` |

Without an action, `ink-bom FILE.ink [OPTIONS]` works as it always has (writing what
`--out` / `--vendor-csv` name); `inspect` refuses those two, and `export` needs one of them.

## Options

Every valued option is taken as `--flag value` or `--flag=value`.

| Option | Meaning |
|---|---|
| `--target NAME` | assembly or body to list (default: root) |
| `--units N` | scale build for `N` units (default `1`): shares fastener packs, applies price-break tiers, nests cut-to-length stock bars across units, scales wire spool reels, and computes 1-unit vs N-unit savings in `summary.batch_scaling` |
| `--param NAME=VALUE` | a model param's value in place of its file's default (repeatable, or `--param th=2,r=3`; one value each, ranges are for `require`). The list keeps it as `made_with`, for the export commands `ink buy` prints |
| `--at-time S` | evaluation time in seconds |
| `--pcb FILE` | repeatable: a PCB source (`.circuit.json`, `-bom.csv`, `.tsx`) |
| `--auto-pcb` | find sibling PCB files (e.g. `../pcb/`) |
| `--format json\|csv\|md\|html\|all` | report format (default `md`; `html` is one self-contained page: parts by vendor or as a spreadsheet, a detail drawer per part, light/dark and print styles; `all` writes `bom.json`, `bom.csv`, `bom.md`, `bom.html` into `--out DIR`) |
| `--report md\|html` | emit a complete, self-contained, XSS-safe Build Procurement Packet (executive summary with `N`-unit scaling & critical-path lead time, per-vendor COTS breakdown with currency isolation, wire/ribbon harness cut-list & reel totals, and offline custom-fabrication schedule tagged `estimated: true`); when `--format` is not `all`, `--report` takes the place of the `--out` report (`--out` file path, or `<stem>-build-packet.<ext>` in a directory); with `--format all`, also writes `build-packet.<ext>` in `--out DIR` |
| `--json` | answer with one JSON document on stdout (`--format json` unless `--format` names the `--out` files' format) |
| `--out PATH` | the report file (one format) or directory (`all`) |
| `--vendor-csv DIR` | vendor cart CSVs: `cart-mcmaster-carr.csv`, `cart-digikey.csv`, `cart-lcsc.csv`, `cart-mouser.csv`, `cart-<vendor>.csv` |
| `--skip-volume` | skip volume integration. Stated masses remain available. |
| `--accuracy F` | relative volume accuracy target (default 0.05, limited to 0.0001–0.5) |
| `--bench PROFILE` | cross-check against this Shop Profile (`.md` path or id; default the active `~/.ink/profiles` one; no-op when it lists nothing on hand) |
| `--no-bench` | opt out of cross-checking the user's Shop Profile |
| `-q`, `--quiet` | no timing line on stderr |
| `-V`, `--version` / `-h`, `--help` | version / usage |

## What gets written

`inspect`: nothing. `export` (and the bare form): the report at `--out` — a single file
(or `<stem>.<fmt>` inside an existing/trailing-`/` directory), `bom.json`/`bom.csv`/
`bom.md`/`bom.html` in a directory for `--format all`, and with `--report md|html` either
`<stem>-build-packet.<ext>` / the `--out` file (taking the place of the single-format
report) or `build-packet.<ext>` alongside `--format all` — plus vendor carts in
`--vendor-csv DIR`. With `--json`, `files` names each one: `json`, `csv`, `md`, `html`,
`report_md` / `report_html`, and `cart-<vendor>` per cart.

Reuse a `--vendor-csv` folder only if the export will replace every `cart-*.csv` in it. Otherwise Ink stops before writing any files. Choose a fresh folder.

For discontinued parts, Ink uses stock from the Shop Profile first. If every matching offer is marked discontinued,
Ink keeps the remaining quantity out of vendor carts and names the source in `purchase_hold`. A temporary stockout alone does not block an order.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | BOM extracted |
| 1 | the model could not be read into a BOM, or a file could not be written |
| 2 | usage or input error (unknown option, bad value, no such file, `inspect` asked to write) |

## JSON answer (`--json`)

The full report, with `command`, `passed` and (for an action) `action` beside its keys,
and `files` when anything was written:

```json
{"command": "bom", "passed": true, "action": "export",
 "schema_version": "1.0.0", "assembly_name": "arm", "source_file": "...",
 "total_placed_instances": 20, "total_line_items": 11,
 "buy_by_vendor": [{"vendor": "RobotShop", "matched_vendor": true, "items": [...]}],
 "print_3d": [...], "cnc_laser": [...], "pcb_fab": [...], "unclassified": [...],
 "summary": {"cots_line_items": 1, "cots_total_qty": 6, "print_3d_line_items": 10, "unclassified_line_items": 0, ...},
 "files": {"json": "bom/bom.json", "csv": "bom/bom.csv", "md": "bom/bom.md", "html": "bom/bom.html",
           "cart-robotshop": "bom/carts/cart-robotshop.csv"}}
```

On an error, `{"command": "bom", "passed": false, "error": "...", "exit_code": 1|2}`.
Read `summary` for honest totals: unmatched vendors, unpriced lines and unclassified parts
are counted, never filled in, and a mass or print-time total is `null` whenever any line's
value is unknown. Prices are the catalog's observed ones (`ink bom` stays offline); for optional live supplier
pricing, stock and carts (which require an explicit action and a signed-in Ink account or
`INK_CLOUD_API_KEY`, with no per-vendor API keys), hand the BOM to `ink buy plan --bom bom.json --live`.

### Reading mass estimates

When Ink calculates finished mass from geometry and density, read `mass_estimate` alongside
`unit_mass_g` and `total_mass_g`. Its `unit_range_g` and `total_range_g` include integration
uncertainty for the modeled shape at the assumed density. Physical tolerances and density
variation can add further error. Totals use unrounded measurements before display.
A mixed set of stock cuts has only a total range. A complete machining total that includes
estimates has a corresponding `summary.total_machined_mass_range_g`.

`volume_accuracy_target` is the requested precision after limits. With `sampled: true`,
successive grids may agree while the integration range remains wider. `unsettled: true`
means the integrator stopped short. For a closer look, try `--accuracy 0.01` or
`ink mass model.ink --target bracket`. Published and explicitly stated masses do not
get a geometry range. Filament consumption uses its own print assumptions.
The BOM estimates the number of 0.2 mm layers from the part’s bounding box in its
declared print orientation. Without an `orient` attribute it assumes the shortest axis
is vertical. Print time is for a Prusa MINI. `estimation_assumptions` also gives the
time on a Bambu X1 or Prusa MK4S. The estimates exclude heating and supports even
when the design calls for supports. Use `ink print slice` to check the actual layer
count and toolpath for your printer.

## Tag your own parts

Catalog parts (`std` and catalog imports) carry their own vendor, SKU and price. A body you
write yourself needs attributes, or it lands under `unclassified` (whose `fixes` name exactly
what to add). Copy this into `model.ink`:

```ink
(import "std")
(body bracket (shape (box 40 20 6)) (attr process "cnc-mill") (attr material "aluminum-6061"))
(body cover (shape (box 60 40 2)) (attr process "fdm") (attr material "petg"))
(body motor (shape (box 42 42 40))
  (attr supplier "<vendor>") (attr sku "<vendor part number>")
  (attr mpn "<manufacturer part number>") (attr manufacturer "<maker>"))
(assembly root (instance b bracket) (instance c cover (at (move 0 0 20))) (instance m motor (at (move 80 0 0))))
```

`ink bom inspect model.ink --json` then lists `bracket` under `cnc_laser` (raw stock and
finished mass), `cover` under `print_3d` (filament and print time), and `motor` under
`buy_by_vendor`. `process` is `fdm`, `sla`, `sls`, `mjf` (FDM filament/time estimates apply
only to `fdm`), `cnc-mill`, `cnc-turn`, `laser-cut` or `sheet-metal`;
`material` is a stock name such as `pla`, `petg`, `aluminum-6061` or `steel`.
For machined and cut parts, `material_class` gives the stock family when Ink recognizes it.
A family such as `metal` can guide pricing and shop selection without specifying a grade
or establishing its strength. Tag `(attr role "reference")` on context bodies you do not order.

For a routed part such as an open belt, give the length of **one piece** with
`(attr cut-length-mm 812.125)` and the full specification with
`(attr material-note "neoprene, glass-fibre cords (GT2 6 mm open belt)")`.
A solder joint drawn as a body is `(attr process "solder")`: it is counted in `solder_joints`, and is no line.
Without a source or explicit process, the part stays under `unclassified` with
`quantity`, `cut_length_mm` and `material_note`. The envelope describes its installed
shape. No allowance is added to the cut.

A wound coil, a body with `(attr magnetic (current-coil ...))` or named `winding` or `coil`, is
`unclassified` too: its solid is only the wire pack's envelope, so no stock or cost is estimated.
Say what it is bought as, or state its `process`.

A board's test points and fiducials that are only copper pads or holes are not parts. One with an
MPN or a supplier number, or a footprint of a turret, loop or header, is.

Confirm the process before ordering. A bought wheel tagged only `aluminum-6061` can appear
as a CNC billet. Even `cnc` alone leaves milling as an assumption. For each such line,
`process_inferred` is true and `fixes` shows how to specify the process or mark the item
as bought. The summary counts these lines in `cnc_laser_assumed_process_line_items`.
Markdown, CSV and HTML mark the assumption.

A part you make that is placed through a mirror (`(instance right bracket (at (mirror-x) ...))`,
or anywhere inside a mirrored assembly) is the other hand of its body: no turning of one makes
the other. It is listed on its own line, `bracket (mirror image)`, with `"id": "mirror:bracket"`
and `"mirror_image_of": "custom:bracket"`, never counted with `bracket`. The model has no body
of that shape, so order it from a mirrored drawing (`ink drawing model.ink --target root/right`
draws it as placed). A part with a mirror plane of its own (a plate, a spacer, a bracket whose
holes are mirrored across its middle) is the same part either hand: it stays on its own line, and
the line says how many are placed through a mirror. The BOM proves the plane from the part's
field, never by sampling it. It tries axis-aligned planes and oblique planes suggested by
pairs of linear terms. If the bounded search finds no proof, the two hands keep separate lines.

A bought product placed through a mirror stays on its vendor line only when it is proven its
own mirror image the same way (a washer, a bearing). Otherwise the mirrored copies are held on a
line of their own, `latch (mirror image)`, with no vendor and a `purchase_hold` that says why: a
handed product's other hand is another part number, or is not made. Find that part, or place the
product turned instead of mirrored.

## Routed harnesses

Wires laid by `(wiring ...)`, `wire-bundle`, `ribbon-cable` or `settle-wires` are on `harness_cut_list` with their exact
lengths, and never `unclassified`. Name the cable with a `(def ...)`, by itself or in a list: a length is read
from there, and a cable drawn inline is reported as one that has none. Loose wires bring their own names, and
their gauge and jacket from the make (`(fep-wire 24)`), one line and one reel per stock and colour. A `(wiring ...)` says
what to order: the wire as `(made-by (fep-wire 24 "red") MAKER NUMBER)`, its ties as `(ties MAKER NUMBER)`. Where it does
not, the reel and the ties, one line each, say `no maker given`. The leads a part comes with, `(supplied)`, are on the list
too, with the part in `supplied_with`: they are cut, and no spool or reel counts them. For other
cables say the gauge on the body, `(attr gauge "24 AWG")`. A wire drawn as a body of its own is of that body's colour. What `ink bom` lists is the run, pin to pin: add
stripping and service slack when you cut. It counts what is drawn as wire. A stretch a model has only as
numbers, such as the length inside a drag chain, is not in it unless the wire says so.
A wire with no length to cut is in `wires_not_cut`, with why, and in no cut list, reel or order: one that could not be laid, or one
`ink require` proves too short for its motion (`motion/reach`). A route that is only not settled keeps its length, so check it too. A
list saved before that field was in it cannot show its lengths reach, and `ink buy` holds all its wire: make the list again.
A body with a `harness-cut-list`, from the old `ink pcb harness`, is refused: draw its wires in a `(wiring ...)`.

A wire that runs on through a drag chain is drawn in stretches, on the parts either side. Say on each stretch which
wire it is of and which of how many, `(stretch-of "head-1" 1 2)`, and on one of them what lies in the chain, `(also 412 "through the x chain")`.
The bill then has one wire, from its one terminal to its other, as long as all of it. Where one of them is not placed, or
their gauge, thickness or colour differ, each stays on the bill as it is with what is wrong, in `incomplete`. A body drawn some other way says
the same with `(attr stretch-of (vec "head-1" 1 2))`, `(attr also "412 mm through the x chain")` and a `cut-length-mm` that has
it.

What a bought part needs beside it is on the bill though nothing draws it: a record's `needs`.
`{"what": "crimp contact", "per": "wire", "parts": [...]}` is one for
each way of a housing that a `(wiring ...)` ends a wire in, less those that have one: a contact (its record
`serves` "crimp contact") placed on the frame of that way, `(frame-of plug terminal-1)`, which `at` gives its
pin, `{"terminal-1": "wires/1"}`; one the wiring puts on the wire, named or picked by its size (`(crimp ...)` in
the housing's port), which is drawn and bought as drawn; or one that came on a finished lead, by its record's
`own-contact`, which is bought with the lead, drawn or not. Where the wire picked another that goes in the same housing, the lead's own stays on it. It is the first of `parts` whose `takes-wire` the wire is sure to be in, and none is ordered where that is
not so or not said. `{"what": "5 x 20 mm fuse", "count": 1}` is so many a holder, less those drawn, whose
record `serves` that. Where no maker's number is known the line says so, with how many. A housing no wire is
drawn to has a note. What stands near what is never read: a wire at a pin its assembly draws beside a housing, or a
contact placed by numbers, is said to be not known, and nothing is ordered for it. Pass the housing's own port on,
`(port wires (frame-of housing wires))`, or place the contact on its frame, to settle it.

A generic part (a Dupont housing, a ferrule, a wiring's tie) stays generic. Its record's
`"or-equal": {"manufacturer": ..., "mpn": ...}` is one that fits it, and `source-fields` the maker's sheet that
shows so: by size, pitch, contact and wire. The bill offers that as `Harwin M20-1060300 or equal` (`or_equal`),
and any other as good will do; take a housing and its contacts of one maker. `cannot_be_ordered` in the summary
lists what has no number at all. Wire that names no maker is offered by its insulation, gauge, thickness and colour from
the catalog's hook-up wire tables; where they have none such, it is in that list.

A cable bought finished, ends fitted (an FFC, a pre-crimped jumper), is a part, not wire. Name its
catalog record on the routed body (`(attr sku "STEM")`). A record saying
`"ordering": {"cable-assembly": true}` lists the lengths it is sold in (each supplier row's
`length-mm`, or one record `length-mm`). Each routed run, or stated `cut-length-mm`, buys one
piece of the shortest length that covers it, priced by the piece or pack. It stays off
`harness_cut_list` and the reel totals. A run longer than every listed length is held: a
terminated cable is never spliced. A routed body whose run the BOM cannot measure (a route drawn
inline, with no binding to read its length from) is held too, even on a record of one length;
state the run, `(attr cut-length-mm (nth (cut-lengths CABLE) 0))`, to buy it.

One cable is one piece however it is drawn. A routed `wire-bundle` drawn one body per conductor,
each naming the record, buys one cable that covers the longest conductor; the bundle placed twice
buys two. Single leads bought one per conductor say so on the body, `(attr conductors 1)`, and
buy one each; a record that is one wire (a `lead`, such as a pre-crimped GH lead) says so itself,
and a record's `cable.pins` caps a piece the same way. One body drawing more conductors than its
piece carries is held: draw a body per conductor. A cable product of several bodies (a flex and its stiffener) covers the longest run any
of them states.
A cable a `(wiring ...)` lays names its record by `(made-by MAKE MAKER NUMBER)`: the maker as the record has it, and the name of the
record's file, with or without the maker before it. It is one piece whatever its cores, and covers all the stretches it is drawn in
together. Where the catalog has that number as another maker's cable, the line is held. A cable inside a product bought whole comes with it.

A cable is never cut to length either. A catalog cable whose `length` parameter is set to a
length with no listed SKU is held, where a pin or shaft would say to cut down the next longer
one. The line's note gives the slack left at the longest run.

`bought whole and never cut` is how the cable is bought, not how to prepare it. Where the record of a pre-crimped
lead names its `own-contact`, the note also lists each wired end where the model does not say that contact is used:
another contact, a screw, a pad, or a pin it ties to no housing. It does not say that such an end may be cut off, only that it is to be
checked. A lead whose own contacts are used at both ends, and a cable sealed at both ends, have no such list.

The listed length is nominal. `length-tolerance-mm` says how far it varies, `4` for ± 4 mm or
`[-2, 5]` for its lower and upper deviation: on a supplier row for its own length, or once on the
record, beside its `length-mm` (top level, `cable` or `lead`). Only numbers are read. The BOM then
buys the shortest length that reaches even when it arrives short, and holds the line when none does.
Runs bought as one line get an offer that reaches the longest of them.

A route drawn at the length of its cable, `(length 152)`, is longer than its ports need. There the BOM
loads the design again with that one number made the shortest the cable can arrive, and everything else
as written: arguments, obstacles, params, target and any `t-span`. The cable is bought if the router
still lays it out and held if not. For that, `(length MM)` must be a plain number in the
`wire-bundle` or `ribbon-cable` call, written in the body or in a `def` of the same file. A route it
cannot check this way is held; draw it at the shortest length, `(length 148)`, to show that it reaches.
A param is checked at the value given, not over its limits.

With no tolerance stated, the note says to confirm the maker's under 1 mm of slack.

## Cut-to-order profiles

A profile whose length is chosen when ordering (`ordering.cut-length-mm` with `min`, `max` and
`increment`) is ordered by the number for that cut. `ordering.part-number` states it, with
`{length-mm}` for the cut (`"ACME-{length-mm}-AL"`); a configurable MISUMI series without one
uses MISUMI's own grammar (`HFS5-2020` cut to 393 mm is `HFS5-2020-393`) when its single
MISUMI supplier row has no fixed `length-mm` and its `configuration` contains
`"cut length selected when ordering"`. A cut off the
supplier's step or outside its range is never rounded: it stays a quote and says why.

## Stock priced by the length

A supplier row that prices by the length says so in `price-note`: `"USD 0.49 per 100 mm on
2026-12-22; sold in 100 mm steps and supplied as one piece"`. The line's `quantity` is then the
number of whole steps to order and its unit price is one step: a 1050 mm belt is 11 × 100 mm,
$5.39. Cuts share a piece when that takes no more steps, with a blade's width between them;
otherwise each is ordered as its own piece. With no step stated, the length the price is for is
the least sold. A note with no currency, an unknown unit or a clause the BOM does not know
(a minimum, a cutting fee) leaves the line unpriced. So do two different steps, and a comma that may
be a decimal one (`0,49`, `1,000`): write `0.49` and `1000`.

So does a cut of unknown length. The length is the catalog part's own `length`, or
`(attr cut-length-mm N)` on the body, taken exactly: 100.001 mm is two 100 mm steps. A belt, hose,
rope or other stock that bends is never measured by its envelope or its `end-a` / `end-b` frames,
which read a route short; only a round piece whose envelope is its own diameter is straight enough to
measure. Until the length is stated the line has no price and no cut instruction, and stock on hand
does not cover it. An offcut's length in the Shop Profile is one plain number or fraction
(`500 mm`, `1/2 m`); anything else is not subtracted, with a warning.

When a local body borrows catalog geometry and names a different manufacturer
part number, the list keeps the stated number and holds the line for review.
For example, a custom rail can reuse the profile of a shorter rail. Check the
cut length, hole pattern and maker's order code together. Import the matching
product or provide its verified record with `attr spec` before ordering.

## Linked PCBs

The board row uses the contract's `thermal.copperWeightOz` first, then `pcb_board.copper_weight_oz`
or its older spelling `copper_oz`. A board with inner layers also states its inner copper when the
design does (`thermal.innerCopperWeightOz`, then `pcb_board.inner_copper_weight_oz`). This matches
the electrical checks used for export.

The board row is the bare board, and each component is its own line to buy, counted once. Every
component's `notes` names its board. If the board's fab supplies and fits the components, leave
those lines out of the order.

## Machine a part supplied in a kit

When milling the lid that ships with a box, give the modified body the imported
catalog record with `(attr spec enc.spec)`. Keep the operation in `process` and
replace the original lid with the modified one.

```ink
(import "std")
(import "parts/enclosure/1590X.ink" as enc)
(body panel (shape (subtract (shape-of enc.lid) (cylinder-z 10 140)))
  (attr spec enc.spec) (attr material "aluminum-adc12")
  (attr process "CNC mill a 20 mm hole"))
(assembly root (instance base enc.base) (instance lid panel)
  (instance s1 enc.screw-1) (instance s2 enc.screw-2)
  (instance s3 enc.screw-3) (instance s4 enc.screw-4))
```

This orders one 1590X, lists the milling under `shop_prep` on its buy line and
adds no billet. Placing another lid requires a second box. A published mass
covers the product as supplied, before machining. Without a published mass,
the BOM can weigh the modeled bodies when their densities are known.

Use `shape-of` to distinguish kit members with identical geometry. If you
select an alternate supplier for a member, that offer applies to the whole kit.
Conflicting vendor or SKU choices on the same kit stop the BOM and identify
both instances. A spare can have its own offer.

For a replacement made from raw stock, omit the spec and keep the CNC process.
Describing a lid as “supplied” in the process text alone still requests
fabrication. Using `(attr bom "false")` hides the part and its operation entirely.

## Minimal example

```sh
ink bom inspect arm.ink --skip-volume --json
# -> every placed part in vendor, print_3d, cnc_laser, pcb_fab or unclassified lines;
#    with --skip-volume, mass and print-time totals are null (unknown), not 0
```

## Install

`ink bom` is built into Ink. Run `ink bom inspect assembly.ink --json` from the project directory.
