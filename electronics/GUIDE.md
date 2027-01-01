# Electronics (powered by tscircuit)

Custom PCBs for Ink designs, **powered by tscircuit**. Boards are written in
real **tscircuit** TSX (React-style elements for parts and traces) and built
headlessly by the vendored tscircuit (MIT) under Bun. A build compiles, places,
autoroutes, runs tscircuit's DRC, checks the board against the enclosure's
`board-contract.json`, and writes a self-contained `.ink` body so a mechanical
design can hold it, clear it and check it.

Read this guide first with `ink spec --section Electronics` or call `ink_run`
with `{"operation": "spec", "input": {"section": "Electronics"}}`. On the default
MCP server, check a board with `ink_run` and
`{"operation": "pcb.check", "input": {"file": "board.tsx"}}`. Build it with
`ink_write` and `{"operation": "pcb.build", "input": {"file": "board.tsx"}}`.
Ask `ink_help` for the input schema of each operation.

Each action is an operation, `pcb.<action>`. Use `ink_run` for ordinary
`pcb.check`, `pcb.erc`, `pcb.simulate` and searches of public libraries
such as `{"operation":"pcb.search","input":{"args":"USB-C","sources":"tscircuit,kicad"}}`.

**Ask before contacting suppliers.** Tell the user which suppliers will
receive the search, part numbers or values. After approval, use `ink_write`
for `pcb.search` with any supplier (the default includes JLCPCB) and for
`pcb.check` with `parts-engine` set to true. These operations keep their
names. They need an Ink account even though they write no files.

Use `ink_write` for all file outputs, including `pcb.build`, `pcb.import`,
`pcb.inspect`, `pcb.export`, `pcb.contract`, `pcb.topper` and `pcb.catalog-board`.
Get the same approval for JLCPCB/LCSC imports and for `parts-engine` on
build or export. An operation
takes its action's flags (Flags by action, below) by name without the dashes,
a repeated flag as one comma-separated string, the board or spec as `file`,
and search's or import's words as `args`:
`{"operation": "pcb.simulate", "input": {"file": "board.tsx", "supply": "J1.pin1:J1.pin2:5:500", "switch": "SW1"}}`.

The table pairs CLI commands with the legacy calls for `ink mcp --tools=full`.

| Step | CLI (`ink pcb ...`) | MCP (`ink` / `ink_write`) |
|---|---|---|
| Search public libraries | `ink pcb search USB-C --sources=tscircuit,kicad` | `ink`: `{"command":"pcb","query":"search USB-C","options":{"sources":"tscircuit,kicad"}}` |
| Search JLCPCB and tscircuit after approval | `ink pcb search USB-C` | `ink_write`: `{"command": "pcb", "query": "search USB-C"}` |
| Import part | `ink pcb import C165948` | `ink_write`: `{"command": "pcb", "query": "import C165948"}` |
| Fast check (no outputs) | `ink pcb check board.tsx` | `ink`: `{"command": "pcb", "query": "check", "file": "board.tsx"}` |
| Build `.ink` + `.glb` | `ink pcb build board.tsx` | `ink_write`: `{"command": "pcb", "query": "build", "file": "board.tsx"}` |
| Render PCB + 3D images | `ink pcb inspect board.tsx --views=pcb,3d` | `ink_write`: `{"command": "pcb", "query": "inspect", "file": "board.tsx", "options": {"views": "pcb,3d"}}` |
| Export fab files | `ink pcb export board.tsx` | `ink_write`: `{"command": "pcb", "query": "export", "file": "board.tsx"}` |
| Validate contract | `ink pcb contract board-contract.json` | `ink_write`: `{"command": "pcb", "query": "contract", "file": "board-contract.json"}` |

Workflow: `search` → `import` → write `board.tsx` → `check` (fast loop, writes
no outputs) → `build` (writes `board.ink`) → `inspect` (images) → `export`
(Gerbers, BOM, CPL; only for a board that passes). Check, build and export
ask JLCPCB about each part only with `--parts-engine` (`parts_engine`).
With approval, run it on the final `export`. A supplier check such as an
LED's polarity against the part found can first fail there.

### Live supplier data and your Ink account

| Needs an Ink account | Needs none |
|---|---|
| `search` of `jlcpcb`, `digikey`, `mouser`, `ti` | `search` of `tscircuit`, `kicad`, `datasheets` |
| `import C165948`, `import jlcpcb:...` | `import registry:...` |
| `--parts-engine`, on `check`, `build`, `export` | `check`, `build`, `export` without it, including parts already in `imports/`, KiCad files and 3D models |

Ink's server asks the suppliers, so your computer never does. Set
`INK_CLOUD_API_KEY` to an API key made at <https://inkbuild.com/account#keys>.
`INK_CLOUD_API_URL` names another Ink server (default
`https://inkbuild.com/api/v1`), and `off` turns it off, as a managed private
workspace does by itself. The server gets the search words, part numbers and
values, never the board. A board's code is never given the key.
`INK_OFFLINE=1` turns off every live source, open libraries, network
footprints and remote 3D models included: a part whose model is remote then
has an estimated height, which says so.

Standalone, `bin/ink-electronics` in this plugin's folder also works directly
(e.g. `ink-electronics build board.tsx` or `ink-electronics mcp`). On this
standalone MCP server, give `electronics_search_parts` a nonempty list of
public sources. Use `electronics_search_suppliers` for the default search
or a search including any supplier, after approval.

## What gets written

`<name>` is the board file's name without `.tsx` (`board.tsx` → `board`;
a trailing `.board` or `.circuit` is dropped too).

| Tool | Files |
|---|---|
| build | `<name>.ink`, `<name>.circuit.json`, `<name>.glb`, `<name>.board-summary.json` (every component's position, envelope, height and its source), and `board-contract.gen.tsx` beside the contract |
| check | nothing (the answer is the result) |
| inspect | `<name>.pcb.svg`, `<name>.pcb.png`, `<name>.schematic.svg`, `<name>.3d.png` |
| export | `<name>-gerbers.zip`, `<name>-bom.csv`, `<name>-cpl.csv` (default); `<name>-kicad.zip`, `<name>.step`, `<name>.glb` on request (`formats` / `--formats gerbers,bom,cpl,kicad,step,glb`); always `<name>-fab-manifest.json`; and build's files, when it had to build |
| import | `imports/<Name>.tsx` under `--dir DIR` (default: the current folder), or `<Name>.tsx` in `--out DIR` |
| contract | `board-contract.gen.tsx` beside the contract |
| topper | `<name>.ink`, `<name>-assembly.html`, `<name>-assembly.svg`, `<name>-assembly.md`, `<name>-report.json`, and `<name>.routed.spec.json` when it routed (in `--out DIR`, default: beside the spec); nothing with `--check` |
| catalog-board | `NAME.ink`, `NAME.json` (in `--out DIR`, default: beside the board or spec) |
| search, erc, simulate | nothing (the answer is the result) |

A build never overwrites a `<name>.ink` it did not write (its first line says
`generated by ink-electronics`): it stops and says so. A build that fails
(`ok: false`: DRC errors, a failed placement or a failing contract) still
writes its Circuit JSON and summary, but its `.ink` starts with
`(def build-failed (error "FAILED BUILD: ..."))`, so neither it nor a machine
that imports it loads (`ink check` names the errors) until the board builds
clean; `erc` on that Circuit JSON is the error `ERC_BOARD_NOT_BUILT`. A board
built with routing off (`--no-routing`) is unrouted on request, not failed: its
`.ink` loads for fitting the board, though `erc` and export still refuse it.

For a `.tsx`, export looks for the checked build in the output folder,
then beside the board. When it can reuse the build, the Gerbers are
the copper the board's `.ink`, clearances and ERC were checked on.
Moving a local project requires a new build. Export checks the contents
and paths of the project files, including footprints, imports, configuration,
lockfiles and contract. Version control, installed dependencies and the
board's own outputs are excluded from that folder digest. Above 4,096
entries or 64 MiB, or with a link or network footprint, it builds afresh.
The options, compiler, installed package versions and the four build
outputs must match too. The summary lists the sources in `built.sources`.
The local cache keeps a digest of the summary so editing the summary
and the circuit together cannot pass as an unchanged build. The cache
periodically removes records unused for 30 days. Build again before
export if your board depends on time, network data or other inputs
outside the project.

With a match, export uses the build's measured parts and ports and runs
the checks again. It rebuilds when the inputs cannot be established
(for example, a computed import, a separate model file, a project's own
package install or a `.env` beside the board), the summary predates these
checks or its digest is missing from the cache. Once the board passes it
saves the new build with the fab files, unless that would overwrite a
`<name>.ink` somebody else wrote.
It checks the board first and writes nothing if DRC, the contract or ERC fails
(`allow_failing` / `--allow-failing` writes them anyway, marked DO NOT ORDER).
An export is one revision throughout: the board is read or compiled once,
every check and every converter runs on a private copy of that text, and the
manifest's digests (`design.circuitSha256`, `design.sources`, the contract,
each file written) are of what the export held, never read back afterwards.
If the saved build, a source or the contract changes while it runs, it
writes nothing and says which file changed: export again. A source that
changes while a board compiles stops that build the same way.
A board built again from the same sources is the same Circuit JSON, with one
design digest: only a live answer that changed (a supplier's part list) makes
another. Exported again, it is the same bytes in every file, so the same
manifest: the Gerber and drill files' creation date and the KiCad project's
dates are 1980-01-01 (the date every archive entry carries), never the time
of the export, and the KiCad files' ids follow from the design digest.
Given a `.circuit.json`, check and export use the contract its build recorded
in `<name>.board-summary.json` beside it (so a board built with `--out`
elsewhere is still checked); if that contract is gone they stop and say so:
give `--contract FILE`, or `--no-contract` (`no_contract`) to check none.
`checksPassed` says DRC, the contract, routing and ERC passed. `open` lists what
is not settled, once each, with what settles it: pads not compared with the
part's, a way round nobody confirmed, a printed mark that cannot be read, a
limit resting on an estimate. Open does not mean wrong. Tell the person what is
open, and settle each before they order. The list is shortest with the parts
lookup on (`--parts-engine`), a part to order named for each,
`supplierPartNumbers={{ jlcpcb: ["C12624"] }}`, and the fab named on the board,
`fabricatorPreset="jlcpcb_standard"`. `notChecked` lists what no export looks at,
such as whether the circuit works. Pass both on in plain words, and call no
board verified: an empty `open` says only that Ink's own checks have no more to ask.
The placement file (`<name>-cpl.csv`, and in the Gerber archive) lays JLCPCB's
own drawing of each part on the pads drawn for it, so a part goes where its
pads are whatever its angle, side or numbering. JLCPCB does not publish how it
reads the angle of a part on the back ([PLACEMENT.md](PLACEMENT.md)), so the
export's `warnings` name each part there whose turn matters, any whose pads
match JLCPCB's drawing by neither number nor name, any whose drawing could not
be had, and any an earlier Ink put wrongly in this board's file. Tell the
person, and settle each as its line says before they order.
Before SMT assembly, read the export's `cplRotationWarnings`: pick-and-place
rotations that could not be compared with the assembler's part data (the
manifest's `assembly.cplRotationUnverified` names their parts and those to
confirm, and `ink buy` names them again before it packages the CPL),
and `supplierPartsNotFound` (also in build and check): parts the parts
engine found no JLCPCB part for, saying why (its search down, or no match),
which the BOM carries no LCSC number for. With the parts engine off, as it is
unless asked (`--parts-engine`, `parts_engine`), nothing compares an LED's or
diode's pin 1 with its supplier part's: `polarityUnverified` names each one. Saved Circuit JSON skips this comparison even with
`--parts-engine`, unless its summary shows it is, unchanged, what a build with
the parts engine wrote: that build compared it. Export lists unchecked
polarity under `open`.
Check, build and export from TSX with the parts engine refuse a mismatch
(`source_component_misconfigured_error`). It varies by part: the 0603
LEDs C2986059, C12624, C72043 and C3030991 have pin 1 as the cathode (give
them `pinLabels={{ pin1: "cathode", pin2: "anode" }}`); C2286 and C2986030
have it as the anode, tscircuit's default.

The lookup never guesses. A `manufacturerPartNumber` gets the JLCPCB number of
the part of exactly that name, sold in the package you draw; brackets and
suffixes count, since EL817(B)-F and EL817(C)-F are different parts. An
unnamed resistor or ceramic capacitor gets one of its value and size that
meets what you state of it (`tolerance`, `powerRating`, `maxVoltageRating`,
`dielectric`). A capacitor gets one only where its nets say what DC volts it
is across, rated at least twice them; that is room in its rating, not a
promise of the capacitance it keeps at that voltage or temperature. A resistor
between two rails gets one that stands their volts and the power they put
through it. On AC or mains, and on a board with AC wherever nothing says what
a part is across, none is chosen. A header gets one of its pins, pitch, gender
and direction, and `partsPicked` says which. For anything else, or where
several parts share the name, it chooses none: `supplierPartsNotFound` says
why and lists what JLCPCB has, and the parts list carries no number until you
write `supplierPartNumbers={{ jlcpcb: ["C12624"] }}`. `polarityUnverified`
names each LED or diode whose pin 1 was not compared: no part, a supplier's
record that does not say which end it is, or pins whose names contradict each
other. The choice is made as the board compiles: a saved Circuit JSON keeps
the numbers it was built with, so after changing a rail or the contract build
again from the .tsx.

Export can write files successfully (`ok`) with lines in `open`. Review
`warnings` for build and routing diagnostics, supplier selections that
changed or lack a recorded lookup, and Gerber legends that lose characters,
cross mask openings or leave the board. Unsupported artwork is flagged.
For Gerbers, export also checks the layer set, file framing and drawing
coordinates against the board outline. It checks for the design’s surface-mount
pad centres or region edges and trace segments on each copper layer at the
export precision. It compares plated and non-plated
drill hits and slots with the design by layer span, position and diameter.
Each of these warnings is in `open` too; the archive is still there to
look at. These checks use the pinned exporter's millimetre formats. Run DFM as
well for copper widths, swept clearances and cutouts.
`lints` lists what does not matter to making the board, and is never in
`open`: names and descriptions missing from the source, a pin left
open (a supply pin left open is an error), how the schematic or a trace looks,
what is out of stock today, a plug's outline past the edge on the assembly
drawing, and a number written on the board that nobody
recorded a lookup of (the part that comes is the one of that number; check
that it is the one you mean). ERC's advice on how well the circuit works, such
as decoupling and pull-ups, stays in `erc.warnings` and does not either.
`import` records its LCSC lookup in the part file it writes
(`data-ink-supplier-lookup`), so an imported part counts as looked up; change
its supplier number, part number, pin mapping, pads or drills and export calls
it stale. Reimport parts stamped before pin and pad checks to refresh the lookup.
A recorded lookup checks consistency with the requested part, not the
vendor datasheet. Check ratings and pick-and-place rotations separately.

To order, export beside the build's `<name>.circuit.json` (the default: no
`--out`) and hand an assembly that imports `<name>.ink` to the buy tools:
`ink bom inspect case.ink --json` lists the board under `pcb_fab` and its
parts by LCSC number, `ink buy plan case.ink --json` checks it against
JLCPCB's standard limits, and `ink buy export case.ink --out DIR` writes
the Gerber upload and an LCSC BOM. Nothing is submitted.

Inspect's 3D `camera` presets: `top-down`, `top-down-ortho`,
`top-left-corner`, `top-left`, `top-right-corner`, `top-right`,
`left-sideview`, `right-sideview`, `front`, `top-center-angled`.

`--root DIR` (or `INK_ELECTRONICS_ROOT` / `INK_PLUGIN_ROOT`, which the desktop
app sets automatically when launching `ink mcp`) refuses any path outside DIR,
symlinks resolved: given paths, the implicit `board-contract.json` or a
summary's recorded contract, a board's 3D model files, and import's
destination. When an environment root is active, `--root` may only narrow it,
never widen it.

## Flags by action

Every flag each action takes. One it does not take is refused, never ignored.
Every action also takes `--root DIR`.

| Action | Flags |
|---|---|
| `build BOARD` | `--out DIR` (default: beside the board); `--contract FILE` or `--no-contract` (default: `board-contract.json` beside the board); `--parts-engine` runs the supplier lookup through your Ink account, off by default (`--no-parts-engine` spells that out); `--no-routing` places without routing, to fit the board early (`--routing` is the default); `--omit-placeholders`; `--external-model NAME,...` |
| `check BOARD` | `--contract FILE`, `--no-contract`; `--parts-engine` and `--no-parts-engine` as for build; `--omit-placeholders`; `--external-model NAME,...` |
| `inspect BOARD` | `--out DIR`; `--views pcb,schematic,3d` (default: all three); `--camera PRESET` |
| `export BOARD` | `--out DIR`; `--formats gerbers,bom,cpl,kicad,step,glb` (default: `gerbers,bom,cpl`); `--contract FILE`, `--no-contract`; `--parts-engine` and `--no-parts-engine` as for build; `--external-model NAME,...`; `--allow-failing` |
| `simulate BOARD` | `--supply POS:[NEG:]VOLTS[:MAXMA]`; `--switch SW1` or `--switch SW2=pin3`; `--load POS:NEG:OHMS[:NAME]`; `--rating Q1=5A`, `Q1=1.4W` or `C1=25V`; `--led-vf LED1=3.1`; `--engine dc-mna\|ngspice`. Repeat or comma-separate `--supply`, `--switch`, `--load`, `--rating` and `--led-vf` |
| `search QUERY...` | `--sources jlcpcb,tscircuit,kicad,digikey,mouser,ti,datasheets` (default: `jlcpcb,tscircuit`); `--limit N` (default 10, at most 50); `--verbose` adds each source's raw record |
| `import PART` | `--dir DIR` writes `DIR/imports/<Name>.tsx` (default: the current folder); `--out DIR` writes `DIR/<Name>.tsx`; `--tscircuit` takes PART as a tscircuit registry package |
| `contract FILE` | none |
| `erc [BOARD]` | `--board NAME=FILE` for each of several boards; `--contract FILE`, `--no-contract` (with one board); `--max-pair-skew MM` |
| `topper [route] SPEC.json` | `--out DIR`; `--check` verifies and writes nothing; `--route` is `topper route`; `--max-layers 1\|2` (default: the spec's `max_layers`, else 2); `--kit PRESET\|bench\|FILE`; `--breadboard PRESET\|bench\|FILE`; `--bench FILE` |
| `catalog-board BOARD\|SPEC.json` | `--out DIR`; `--probes`; `--lit` with simulate's `--supply`, `--switch`, `--load`, `--rating`, `--led-vf` and `--engine` |

`guide` prints this guide; standalone `ink-electronics mcp` and `tsci` take
no flags of their own. The fab service for `erc` is an environment variable,
not a flag (Checking a board before fabrication).

## Starter board

Save as `board.tsx` and build it. Units are mm; `pcbX`/`pcbY` place a part's
footprint origin, with the board centre at (0, 0) and +y up in the PCB view.

```tsx
export default () => (
  <board width="40mm" height="25mm" borderRadius={2}>
    <hole name="H1" diameter="3.2mm" pcbX={-16} pcbY={-8.5} />
    <hole name="H2" diameter="3.2mm" pcbX={16} pcbY={8.5} />
    <pinheader name="J1" pinCount={2} pitch="2.54mm" gender="male" pcbX={-12} pcbY={4} />
    <resistor name="R1" resistance="330" footprint="0603" pcbX={0} pcbY={0} />
    <led name="LED1" color="red" footprint="0603" pinLabels={{ pin1: "cathode", pin2: "anode" }} pcbX={8} pcbY={0} />
    <trace from=".J1 > .pin1" to=".R1 > .pin1" />
    <trace from=".R1 > .pin2" to=".LED1 > .anode" />
    <trace from=".LED1 > .cathode" to=".J1 > .pin2" />
  </board>
)
```

Parts: `resistor`, `capacitor`, `inductor`, `led` (its `color` is drawn in
the .ink), `diode`, `pushbutton`, `switch`, `pinheader`, `connector`, `chip`
(any IC: `pinLabels` and a `footprint`), `crystal`, `transistor`, `mosfet`.
A footprint is a footprinter string (`0402`, `0603`, `sot23`, `lqfp48`,
`pinrow4`, `pushbutton`, `usbcmidmount`, ...), `kicad:<lib>/<name>`,
or a `<footprint>` of `<smtpad>` / `<platedhole>`. `layer="bottom"` puts a
part underneath, `pcbRotation={90}` turns it. Traces join ports
`.NAME > .pin1` (or a pin label: `.U1 > .VCC`); `<net name="GND" />` and
`to="net.GND"` make nets. Board features: `<hole>` (`shape="oval"` or
`"pill"` with width and height), `<cutout shape="rect|circle|polygon">`,
`<keepout shape="rect|circle">`.

A chip package name is drawn only where it means one package and its pads were
checked against that package's leads: `sot23` and its kin, `lqfp48`,
`lqfp64_p0.5mm`, `vssop10`, `dip4` to `dip20`. Any other is refused, because
tscircuit draws the wrong pads for it (`soic8`, `msop8`, every SSOP) or picks
one of the sizes it is sold in without saying (`lqfp64`, `vssop8`), and the
chip bought for the board would not fit. The refusal lists the sizes that
exist, each as a string to copy: `soic8_w6.9mm_p1.27mm_pl1.95mm_pw0.6mm` is
the 3.9 mm wide SOIC-8 (in a SOIC's string `w` is from outer pad edge to outer
pad edge). A QFN or DFN needs its land pattern from the datasheet, with a
`_thermalpad` where the part has a metal pad under it. Or import the part, or
name a `kicad:` footprint.

USB-C on `usbcmidmount`: pins 1 to 4 are the slots of the metal shell, not
contacts (ground them, never VBUS). The contacts are 5 GND, 6 VBUS, 7 SBU2,
8 CC1, 9 D-, 10 D+, 11 D-, 12 D+, 13 SBU1, 14 CC2, 15 VBUS and 16 GND. A pad
labelled or wired as another fails with `pcb_pinout_mismatch_error`.

Values read as SI (`4.7k`, `100nF`, `500mV`), scientific (`1e3`) or RKM
codes, where the multiplier letter is the decimal point: `4k7` is 4.7 kΩ,
`2R2` 2.2 Ω, `R47` 0.47 Ω, `4u7` 4.7 µF, `3V3` 3.3 V, `32k768` 32.768 kHz.
What is no value (`4k7J`, `1meg`, `10uF X7R`) fails the part rather than
keeping its leading digits, as tscircuit alone would (`1meg` → 1 Ω). A fuse's
and an inductor's ratings are read the same way.

Authoring tips (seen with tscircuit 0.0.3296):

- **Over 50 connections.** Set `<board routeRemaining={true} ...>` to
  let the autorouter finish when more than 50 traces remain. Otherwise
  the default preflight check stops routing. For a slow or difficult
  layout, split the connections into `<autoroutingphase>` steps.
- **Trace width.** Traces are 0.15 mm unless given `thickness="0.5mm"` on
  the `<trace>`; give power and ground real width.
- **Layers.** `<board layers={4}>` gives the autorouter two inner layers;
  the first thing to try when routing fails on a dense board.
- **Decoupling capacitors.** tscircuit caps a decoupling capacitor's traces
  at 1 mm (`pcb_autorouting_error: ... the 1mm maximum length ... cannot be
  satisfied`, and then every connection reports itself unrouted). Put the
  capacitor beside its pin, or set `maxLength="3mm"` on that `<trace>`.
- **Polarized capacitors.** Set `polarized` and wire `.pos` and `.neg`.
  With the ordinary chip footprint, pin 1 is positive. Changing `pinLabels`
  alone cannot move that mark. Build, check, ERC and export refuse labels
  that disagree with the compiled pins, and reverse bias across known DC
  rails. Declare unknown rails in `electrical.netVoltages`. Check the full
  waveform, the printed + and the factory placement against the datasheet.
  Older Circuit JSON may have lost pin labels. Rebuild it from source.
- **LED and diode polarity.** `<led>` and `<diode>` put the anode on pin 1
  unless `pinLabels` says otherwise; some JLCPCB LEDs number the cathode 1.
  `build` then fails with `source_component_misconfigured_error: ... maps
  pin 1 to the anode, but supplier part jlcpcb:C... maps pin 1 to the
  cathode`: set `pinLabels={{ pin1: "cathode", pin2: "anode" }}` (traces
  naming `.anode` and `.cathode` follow), or name the part you mean with
  `supplierPartNumbers={{ jlcpcb: ["C..."] }}`.
- **Manual routes.** `pcbPath={[{x, y}, ...]}` on a `<trace>` routes it by
  hand; the points are relative to the `from` part's `pcbX`/`pcbY`.
- **Edge connectors.** tscircuit fails a part whose footprint crosses the
  board edge (`pcb_component_outside_board_error: ... Try moving it 0.6mm
  right`). Either keep a USB-C's mating face at the edge, not past it (the
  build's `port-<NAME>` line gives its distance from the edge: 0.275 mm for
  the `usbcmidmount` at 5.5 mm from the edge in the tests; C165948 turned
  270° needs its origin at least 5.6 mm in), or let the receptacle overhang
  the edge so a full USB-IF plug overmold seats without hitting the PCB:
  `allowOffBoard` on the part (`<connector ... allowOffBoard />`), or
  `"allowOffBoard": true` on its `pinnedComponents` entry, which
  `{...pins.USB1}` then carries. The case wall opens around
  `comp-<NAME>-box` at `port-<NAME>`. `port-<NAME>` is centred on the
  mouth of the part's 3D model, not on its pins: to index to pin pitch, use
  `comp-<NAME>` (the footprint origin).

## Real parts

`ink pcb search` finds JLCPCB stock (LCSC numbers, price, basic or extended;
through [your Ink account](#live-supplier-data-and-your-ink-account)) and tscircuit registry
packages, one compact row each, exact part numbers first; a source that fails
is named in `sourceErrors`. Then `ink pcb import C165948` (`ink_write`, or
standalone `ink-electronics import C165948`) writes
`imports/<Name>.tsx` in the current folder (`--dir DIR`: under DIR; `--out
DIR`: straight into DIR): a component with its part numbers, a matched footprint
and the maker's 3D model, repaired where tscircuit's output would not
compile, and smoke-checked (built alone, its height measured). Import takes
an LCSC number (`C165948`), `jlcpcb:<query>` or `registry:<package>`; a bare
number is refused (Phoenix Contact's 1715721 is not LCSC C1715721). Use it
as the result says: `import { TYPE_C_31_M_12 } from "./imports/TYPE_C_31_M_12"`
and `<TYPE_C_31_M_12 name="USB1" pcbX={..} pcbY={..} />`.

For a part number like `TYPE-C-31-M-12`, search ranks up to 50 JLCPCB
candidates per spelling before applying your result limit. If the index
still misses the exact part, try its LCSC number (`C165948` for this
connector). Transient server errors get up to two retries.

### Xilinx and Efinix FPGAs

    ink pcb search "AMD/Xilinx XC7S25" --sources jlcpcb,tscircuit,kicad,digikey,mouser,datasheets
    ink pcb import C1521710
    ink pcb search "Efinix T20F256" --sources digikey,jlcpcb

A vendor prefix is stripped for lookup (`searchedAs`). Keep the speed grade,
package and temperature suffix when selecting an order code. DigiKey and Mouser
rows include the distributor code in `id` and the chip number in `mpn`. A kit
or a fuzzy KiCad footprint hit does not identify a matching chip. Only JLCPCB
and the tscircuit registry support component import.

ERC knows supply and ground balls for XC7A35T FTG256 (C1521698),
XC7S25 CSGA225 (C1521710), XC7Z010 CLG400 (C2843417), Trion T8F81
and T20F256, and Titanium Ti60F225. Matching results link the manufacturer's
`pinout`. Import also returns `supplies` by physical ball. In a live check the
three Efinix parts were listed by DigiKey but missing from JLCPCB. A failed
lookup such as `ink pcb import jlcpcb:T20F256` gives the same reference data
without writing a component. For a custom footprint, set
`manufacturerPartNumber` and include each physical ball in `pinLabels`.
Use the package drawing to verify pitch, land size, ball coordinates and A1
orientation. The supply map excludes battery, reserved and configuration
straps. Verify those and the I/O functions separately.

Parts checked by hand (2026-12-05):

| LCSC | Part | Package | Note |
|---|---|---|---|
| C165948 | TYPE-C-31-M-12, USB-C 16-pin receptacle | SMD + 4 through-hole tabs | maker's model; its tabs end inside the board (flagged, see heights) |
| C111292 | CH552G, USB 8051 MCU | SOP-16 | |
| C2837531 | KH-6X6X5H-STM, 6×6 mm tact switch, 5 mm | SMD-4P | import repairs its pin groups; wire both sides yourself |
| C2909890 | SHT40-AD1B-R2, temperature and humidity sensor | DFN-4 1.5×1.5 | (C2848306 is the -R3) |
| C2909059 | SK9822-EC20, addressable RGB LED | 2×2 mm | not the SHT40 |
| C5446 | XC6206P332MR-G, 3.3 V 200 mA LDO | SOT-23-3 | JLCPCB basic part |

**Pinouts are checked against the datasheet.** A `<transistor>` or `<mosfet>`
without `pinLabels` takes tscircuit's symbol order (mosfet pin1=drain,
pin2=source, pin3=gate; transistor pin1=collector, pin2=base, pin3=emitter),
which no standard SOT-23 part uses. Every build, check and export compares
each part that names a known part number (or LCSC number: AO3400A, AO3401A,
2N7002, BSS138, MMBT3904, MMBT3906, BC847, AMS1117, AP2112K, ME6211,
XC6206P, ...) with its datasheet pinout for its package, pad by pad, and
fails with `pcb_pinout_mismatch_error` (or `pcb_pinout_polarity_error` for an
N-channel part on `channelType="p"`), giving the `pinLabels` to paste. SOT-23
MOSFETs: `pinLabels={{ pin1: "gate", pin2: "source", pin3: "drain" }}`;
SOT-23 BJTs: `pinLabels={{ pin1: "base", pin2: "emitter", pin3: "collector" }}`.
An unknown part number on a transistor or MOSFET is a
`pcb_pinout_unverified_warning`: check its datasheet yourself.

## board-contract.json: the enclosure drives the board

Put the mechanical constraints beside the board as `board-contract.json`
(mm, PCB coordinates):

```json
{
  "width": 50, "height": 30, "borderRadius": 2, "thickness": 1.6,
  "mountingHoles": [{ "name": "NW", "x": -21, "y": 11, "diameter": 3.2 }],
  "cutouts": [{ "name": "light-pipe", "shape": "circle", "x": 18, "y": 0, "radius": 1.5 }],
  "keepouts": [{ "name": "boss", "shape": "rect", "x": 0, "y": 11, "width": 8, "height": 4, "layers": ["top"] }],
  "pinnedComponents": [
    { "name": "USB1", "x": -19.5, "y": 0, "rotation": 270, "side": "top", "role": "usb-c", "maxHeight": 4, "footprint": "usbcmidmount" },
    { "name": "SW1", "x": 10, "y": -6, "minHeight": 4.5, "mpn": "C2837531" }
  ],
  "maxComponentHeightTop": 9,
  "maxComponentHeightBottom": 3
}
```

**Antenna keepouts.** A keepout defaults to the top layer. On a four-layer
board use `"layers": ["top", "inner1", "inner2", "bottom"]` to cover every
copper layer. Add `"excludeRefs": ["U1"]` to let the module itself occupy
its antenna keepout. Other components and pours still have to stay clear.
Check the final fill in the build report or with `ink pcb erc`. It warns
about pours in keepouts and automatically checks the antenna end of the
stock ESP32-C3-MINI-1 footprint on every layer. For other modules or
different footprint origins, declare the zone from the module drawing.

`outline: [{x, y}, ...]` replaces width/height for a shaped board; cutouts
also take `"rect"` (x, y, width, height, rotation) and `"polygon"`
(points); `tolerance` (default 0.01 mm) is the drift allowed. Non-rectangular
outline notches and board cutouts automatically generate routing `<keepout>`
regions inside `<MechanicalFeatures />` (covering `"layers": 4` inner layers
when set, or pass `<MechanicalFeatures keepoutLayers={[...]} />`; opt out with
`"routingKeepout": false` on a cutout or `"autoNotchKeepouts": false` on the
contract), and DRC (`pcb_trace_outside_outline_error`, `pcb_trace_cutout_error`,
`pcb_via_outside_outline_error`, `pcb_via_cutout_error`) fails any trace or
via whose copper enters a notch or cutout. A pinned part
may also name its `footprint` (a footprinter string; `pinrow3` matches
`pinrow3_p2.54...`), a part number `mpn` (maker's or supplier's), a
`minHeight`, `"allowOffBoard": true` (an edge-mounted connector that
overhangs the board edge; passed on in `pins.<NAME>`), `"externalModel": true`
(a socketed or soldered module whose real 3D body is attached in Ink at
`comp-<NAME>`, so no 5 mm orange placeholder box is emitted), and `leadProtrusion`
(mm its through-hole leads stand past the far face; see heights below). A `role` of `usb-c`, `usb`, `connector`, `terminal` or `header`
gives it a `port-<NAME>` frame in the .ink. Set `"portDirection": "-y"`
to declare which way the plug comes **out** in the component's own axes
(`+x`, `-x`, `+y`, `-y`, `+z`, `-z`, before rotation and mounting on either
side). A declaration overrides model inference. A conflict with the
footprint's insertion direction fails the contract.

Every build first writes `board-contract.gen.tsx` from it. Build the board
from that module so the PCB follows the contract:

```tsx
import { board, pins, MechanicalFeatures } from "./board-contract.gen"
export default () => (
  <board {...board}>
    <MechanicalFeatures />
    <connector name="USB1" footprint="usbcmidmount" {...pins.USB1} />
    ...
  </board>
)
```

The build then checks the compiled board against the contract and reports
each drift in mm (`component USB1: expected (-19.5, 0), at (-18.5, 0): dx 1
...`). Shapes are compared whole, at every boundary point, not only vertices:
the board outline (a notch fails it; a width/height board must have the
contract's `borderRadius`, 0 if none), each cutout's outline (its rotation
and size, not only its centre), and each keepout. Board holes, cutouts and
keepouts match by authored name. Duplicate names cannot settle a match.
Unnamed features and older exports match one to one by whole shape (position,
size, layers): as many pairs within tolerance as can be, so two contract
entries never pass on one feature and two concentric cutouts pair by size
in any order. Verdict: `pass`, `fail`, or `pass-with-estimates` when a
port direction is guessed, a height limit rests on an estimated height
or on through-hole leads no model reaches (`leadsUnmodeled`, below), or a
keepout looks clear of a part whose 3D model could not be read, or lies
near the footprint of one that has none (within 1.2 mm, or 5.5 mm for a
through-hole part: the most our models reach past theirs). The
`unverified` list names the parts.

The contract's hash (sha256 of it as canonical JSON) is in the build result
(`contractHash`), in `board-contract.gen.tsx` and in the .ink as
`(def contract-hash "...")`. `ink pcb contract board-contract.json`
names every generated .ink beside it built from another version of it:
rebuild those before trusting them.

## The generated .ink

`<name>.ink` is self-contained (it imports only std). Its frame: x, y are
tscircuit's PCB coordinates (origin at the board centre for a width/height
board), the PCB bottom face is z = 0 and the top face z = thickness.

- `board`: one body; `(shape-of root/board pcb)` is the bare PCB (outline
  minus mounting holes, plated holes, vias and cutouts), painted with its
  layers: gold (ENIG) pads, plated rings and barrels, copper under the
  solder mask (traces, pours, tented vias), bare laminate in a pad's mask
  margin, silkscreen (tscircuit's own stroke font), and the FR4 core at its
  edges and hole walls. The layers are paint, not solids: the PCB is still
  exactly the plate from z = 0 to thickness. Their 2D fields are defs:
  `copper-top`, `exposed-top` (copper the mask leaves bare), `silk-top`,
  the same for `-bottom`, and `plated`.
- `(shape-of root/board comp-USB1)` is the part as its 3D model is built,
  piece by piece: each lead, pin, terminal, body and shell of the model
  tscircuit draws (gull-wing leads bent, moulded bodies bevelled with a
  pin-1 dimple, pins chamfered, a USB-C's shell hollow with its opening
  open, a round can round). A part of a known family, told by its
  footprint, part number or model, is drawn as such parts are made: a
  JST or IDC housing hollow round its pins, an XT60's D-shaped mouth, an
  RJ45's opening and LED windows, a barrel jack bored with its centre pin,
  HDMI and micro-USB shells their trapezoids, an electrolytic's vent and
  polarity stripe, an inductor's winding, a heatsink's fins, a display's
  glass, a DIP switch's toggles, a buzzer's port. Every piece lies inside
  the model piece it is drawn from, so never outside its envelope. Its envelope (the bounding box of its
  model and footprint over the model's whole height, the part inside the
  board's thickness and leads through it included) is `comp-USB1-box`, a
  field as `(box-field comp-USB1-box)`, and what `component-keepout`
  grows: claim clearance against the envelope. A part whose height is
  estimated or declared is drawn as its envelope (estimated: orange). For
  carrier boards carrying socketed/external catalog modules, set
  `"externalModel": true` in `board-contract.json` (or `--external-model NAME`
  on `build`/`check`/`export`, or `do_not_place` in TSX for unpopulated pads) so
  no placeholder box is emitted while `comp-<NAME>` remains available; the
  generated `.ink` also exports `board-measured-parts` (and `--omit-placeholders`
  visually hides orange placeholder boxes from `board-parts` while keeping
  height estimates and keepouts honest).
- Frames: `center`, `top` (z up), `bottom` (z down), `mount-NW` (top face,
  z up) and `mount-NW-bottom` (bottom face, z down) for each mounting hole
  (authored or contract names, then H1, H2, ... for unnamed holes),
  `comp-USB1` for each component (its origin on the face it sits on,
  z out of the board, x along its footprint's own +x: pin 1 to pin 2 of a
  two-pin part), and `port-USB1` for each contract connector: its mouth, z
  the way a plug comes out of it (sideways: y up). Without a contract direction,
  the frame follows the footprint (up for an upright header), then the model's
  opening (a USB-C shell's mouth, a shroud's open top, pins standing up),
  turned with the part, so a connector set back from the edge, at a corner,
  turned 30 degrees or under the board faces the right way. With neither
  (no model, or a solid one) it is a guess: the envelope's face toward a
  board edge within 2 mm, else its top face. The contract flags this as
  unverified and the generated file names the guessed frames. The build's
  `ports` line says which (`source` in the summary).
- Ports (`ink spec --section Ports`): every connector and header fitted on
  the board, by its name in lower case (`j-can`), its pins by their labels
  (`can-h`, `pul-`, or the pin's number), each where a wire goes on; the tabs
  that hold a socket down are left out. The nets say which pins are one
  copper, what a fuse or a resistor joins, what is pulled up, and which
  lines are CAN, RS-485 or I2C. The rest is what the `.tsx` declares:
  - `pinAttributes={{ pin1: { providesPower: true, providesVoltage: 24 } }}`
    on a connector's pin: power comes onto the board there, and the board
    `takes` it. On a pin of a part, such as a regulator's output: the board
    `gives` it. The return is the one ground a chip on that rail stands on; where
    that does not settle it, say `requiresGround` on the connector's pin.
  - `isOutput` on a connector's pin, or `isInput` on the pin of the part it
    goes to: a signal coming in. The other way round, one going out.
  - `<mosfet data-ink-runs="off" ...>`: whether a transistor is `on` or `off`
    as the machine runs. It is then a contact between its two nets.

  Amps come from the contract's `thermal.pinCurrentsA`, for the pins power comes
  in by. What nobody says, or what can be read two ways, is not guessed: the
  file's `UNSAID` line and the build's `pinsUnsaid` name those pins.
- Wires: said in the assembly that places the board, `(wiring loom (wire vbus board/j1/fan-pos fan/in/+
  (pvc-wire 22 "red")))` (`ink spec --section Wiring`). Ink lays them clear of the parts, checks bends, reach
  and room, and looks for electrical faults.
- Numbers: `thickness`, `outline` (2D), `contract-hash`,
  `mounting-holes` (`(vec x y diameter)` each, in `mounting-hole-names`
  order), `component-boxes` (`(vec x0 x1 y0 y1 z0 z1)` each, in
  `component-names` order) and `comp-USB1-box` for each component: exact
  numbers, so a case never guesses a slab from `bounds`. For each contract
  pinned part, `pin-USB1`: `(vec x y z rotation)`, its origin on the face it
  sits on and its rotation in degrees (also `pins` in `pin-names` order).
- `(component-keepout allowance)`: every component envelope grown by
  `allowance` mm; `measured-keepout` only those whose height was read off a
  3D model, `estimated-keepout` the rest. These are in the board's own frame:
  `place` them where the board is.

An enclosure that reads the contract the board was built from, seats the
board on a boss, and claims the clearances:

```lisp
(import "std")
(import "board.ink" as pcb)
; The numbers the board was built to, read from the same file it was built from.
(def contract (read-json "board-contract.json"))
(def holes (get contract "mountingHoles"))
(def boss-h 4)
(param lid-z 15) ; the lid's underside, above the tray floor
(fn boss (h) (move (cylinder-z 3 boss-h) (get h "x") (get h "y") (/ boss-h 2)))
(body tray
  (shape (min (move (box 56 36 2) 0 0 -1) (reduce min (map boss holes))))
  (frame boss-NW (at (move (get (nth holes 0) "x") (get (nth holes 0) "y") boss-h))))
(body lid (shape (move (box 56 36 2) 0 0 (+ lid-z 1))))
(assembly root
  (instance tray tray)
  (instance board pcb.board (frame-of tray boss-NW) mount-NW-bottom)
  (instance lid lid))
; A 2.5 mm screw down every contract hole: clear of the PCB, and into a boss.
(def screws (reduce min (map (lambda (h) (move (cylinder-z 1.25 30) (get h "x") (get h "y") 0)) holes)))
(require screws-clear (disjoint (place screws (frame-of root/board)) (shape-of root/board pcb)))
(require seated (touches (shape-of root/tray) (shape-of root/board pcb)))
(require lid-clear (clearance (shape-of root/lid) (place (pcb.component-keepout 0) (frame-of root/board)) 0.5))
(require same-thickness (value (abs (- pcb.thickness (get contract "thickness"))) < 0.001))
(require usb-at-wall (value (nth pcb.comp-USB1-box 0) < -24.5))
```

**Heights are honest.** tscircuit's Circuit JSON has no component heights;
they are measured from the 3D models tscircuit draws (its GLB export), and
each says whose model (`heightSource`): `imported-model` (a model fetched
by URL: an imported LCSC part's maker model, a `kicad:` footprint's model), `local-model` (a `cadModel` file beside
the board; a relative path is resolved from the .tsx's folder, wherever the
build writes), or `generic-footprinter` (tscircuit's generic model for a
footprinter string). If the model is missing, empty or misplaced, give the
part its mounted height from the datasheet. A reusable component can also
declare how far its leads extend beyond the opposite face, without pinning
its position. For example, for a header with a 12.4 mm body and 1.2 mm
of lead past this board, use numeric millimetres on the part itself.

```tsx
<chip name="J1" footprint="pinrow4" cadModel={null}
  data-ink-height-mm={12.4} data-ink-lead-protrusion-mm={1.2} />
```

Circuit JSON keeps these on `source_component` as `ink_height_mm` and
`ink_lead_protrusion_mm`. Both are declarations. A usable model supplies
the body height first. A pinned contract can override the part's lead
length (e.g. 0 for trimmed flush), but never reduce the model's reach.
Declaring only the body leaves through-hole lead clearance unverified.

For a bare probe contact use `<testpoint name="TP1" footprintVariant="pad" />`.
The pad declares only the outer copper thickness (normally 0.035 mm for
1 oz). The board's stackup or specified copper weight sets this height.
Declare any extra height for solder or a fitted contact. Omitting
`footprintVariant` creates a through-hole test point.

A 3D model that could not be made or read does not fail the board: build
and check say which parts it left unmeasured in `drc.modelsUnread`, and
export in `warnings` and `open`.

Without a model or declared body height, the part is `estimated` at its
standard package's maximum height when its footprint is one (a 0603 resistor
0.6 mm, `soic8` 1.75 mm, `to220` 20.2 mm; its
`heightNote` names the standard; a `cap1206_polarized` or `cap1210_polarized` is a
molded tantalum, 1.8 or 2.1 mm, which tscircuit draws as a lower ceramic), else an assumed 5 mm. Either way it is
listed in `estimatedHeightComponents` (build result and summary), in the
.ink's header and `electronics` attribute, in `estimated-keepout`, drawn
orange, and a height limit it touches is `pass-with-estimates`, never
`pass`. Never treat an estimate as a measurement: give the part a real
model (import it, or a `cadModel`) and rebuild. `leadsUnmodeled` names
through-hole parts whose model stops inside the board (seen: USB-C shell
tabs): what pokes out below is not known (IPC-A-610H Table 7-3 limits
ordinary soldered leads to 2.5 mm for Class 2 but exempts connector leads
when electrical clearance is met), so check the datasheet or assembly
drawing — a contract height limit on that far side stays `pass-with-estimates`
until declared. Once the datasheet (or the assembly: leads trimmed flush) says, declare it on the
pinned part, `"leadProtrusion": 0.8` (mm past the far face): its envelope
reaches it (never less than its model), the limit settles on it, named as
declared, and the build lists it under `leadsDeclared`.
The build's `heights.budget` gives `tallestTop` / `tallestBottom` (mm above
the top face and below the bottom face) beside the contract's `limitTop` /
`limitBottom`.

## Debugging routing and DRC

`ok` is false on any tscircuit error (`*_error` in the Circuit JSON); each is
listed with its message, which usually says the fix:

- `pcb_component_outside_board_error`: a part overhangs the edge ("Try
  moving it 2.47mm right"); move it or grow the board.
- `pcb_placement_error`: copper too close to the edge, or a courtyard on a
  keepout. Placement errors make tscircuit skip autorouting; the build then
  shows them first and folds the unrouted connections that follow into one
  count (`autoroutingSkipped`, `suppressedRoutingErrors`): fix them first.
- `pcb_footprint_overlap_error`: parts overlap; move them apart.
- `pcb_part_does_not_fit_error`: the part ordered does not sit on its pads:
  too few of them, leads that miss them, pads numbered unlike its pins, or a
  button whose joined legs are wired to both sides. Read where the part
  number says the package (STM32 order codes; the common four-legged
  buttons). No such error is not a proof of fit for other parts: check the
  datasheet's land pattern.
- `exposedPads` (`pcb_exposed_pad_warning`): a chip with a metal pad under it
  has no pad drawn for it, or has it on no ground net.
- `fitUnverified`: the parts whose pads were compared with no part, or are not
  where the supplier draws them for the part ordered, or are drilled smaller.
  A supplier's pad is a lead's foot and some room round it, so a part listed
  here may still fit: compare it with its datasheet's land pattern.
  "is VIN here and GND on the part" means the two name one pin differently and
  one is wrong. "Reaches 2.5 mm over R1" is by the box round what the supplier
  draws, its marks included.
- **Over 50 traces remain.** Add `routeRemaining={true}` to `<board>`,
  or choose which connections to route in each `<autoroutingphase>`.
- `pcb_autorouting_error`, `pcb_trace_missing_error`,
  `pcb_port_not_connected_error`: a trace could not be routed. Give room
  (spread parts, move them off the board edge, away from holes), add
  `layers={4}` to the board, or route a run by hand with `pcbPath`.
- `source_*` / `pcb_missing_footprint_error`: a part lacks a footprint or a
  property; the message names it. A trace to a part or pin the board does
  not have (`source_trace_not_connected_error`) comes with a hint listing
  the names it does have.
- `source_net_short_error`: traces join two nets with different names
  without saying so (a pin traced, labelled or given `connections` to both,
  or pin-to-pin traces from a pin of one to a pin of the other: 12 V into
  GND at a connector); the message names the traces. Nets meant to be one
  (AGND and GND at a star point) are tied by a trace that names both,
  `<trace from="net.AGND" to="net.GND" />`; a `<solderjumper>`, a `<jumper>`,
  a 0 ohm resistor or `internallyConnectedPins` between two nets keeps them
  two and is no short either.

Warnings (missing MPNs, unnamed traces, no schematic sheet) are counted,
not failures; `unconnectedPins` lists each part's pins no trace reaches
(`R1: pin2`), which pass DRC: read it before trusting `ok`. `ink pcb
inspect` shows the PCB, schematic and 3D view to see what happened. Standalone `ink-electronics tsci ...` (outside a project
root boundary) runs the vendored tscircuit CLI itself (`tsci check placement
board.tsx`, `tsci check routing-difficulty board.tsx`).

## Does it work? simulate

A functional check at DC, on the board as written: power it, press its
switches, hang a load on an output, and read what happens. It writes nothing.

    ink pcb simulate board.tsx --supply J1.pin1:J1.pin2:5:500 --switch SW1 --load M1.pin1:M1.pin2:12 --rating SW1=1A

Over MCP it is the read operation `pcb.simulate` on `ink_run`, with the same
flags by name: `{"operation": "pcb.simulate", "input": {"file": "board.tsx",
"supply": "J1.pin1:J1.pin2:5:500", "switch": "SW1", "load": "M1.pin1:M1.pin2:12", "rating": "SW1=1A"}}`.
The standalone server (`ink-electronics mcp`) calls it `electronics_simulate`,
with `supplies`, `switches`, `loads`, `ratings` and `led_forward_voltage` as objects.

- `leds`: each LED's current, `brightness` (0..1) and `status`: `lit`,
  `dim` (under 0.5 mA), `off` (with the switch that lights it), `reverse-biased`
  (wired backwards?), `over-current` (over 25 mA, with the resistor value that
  gives 5 mA) or `open-circuit` (a pin that reaches no supply). `ledVisuals()`
  and `litBoardInk()` map each lit LED to Ink's `(attr glow k)` viewport finish.
- `outputs`: every load and every two-pin header without a supply: `voltageV`,
  `currentMa`, `powered`, `polarity` (1 or -1: which way a motor turns).
- `switches`, `resistors` (power against the 0603/0805/... rating),
  `transistors`, `diodes`, `supplies` (draw against `maxCurrentMa`), the
  voltage at every pin, and `spice`: the circuit solved, as an ngspice netlist.

`ok` is true when the circuit was solved, nothing is past what it is good for,
and nothing was left unjudged. Otherwise (exit 1) one of these says why:

- `failures`: a limit is broken. A supply is shorted (its current runs from + to
  - through switches, wires and conducting parts with no load in the way; the
  parts are named), or a supply, transistor, diode, fuse, LED, resistor,
  capacitor, trace or via is past its limit in current, volts or heat. The
  currents and voltages are still reported: they are what would flow if
  everything could hold them.
- `notChecked`: something carries current, bears volts or makes heat and nobody
  said how much it is good for, a chip is not simulated, or nothing drives a
  MOSFET's gate or a base wired to a chip or a plug. Each line says what to pass: a supply's limit (`:MAXMA`),
  a part's (`--rating SW1=1A`, `--rating Q1=1.4W`, `--rating C1=25V`), a gate's
  or a base's (`--rating Q1.gate=12V`), what may be pushed back into a supply
  (`--rating supply2.in=500mA`), or what a chip draws, as a load on its own
  supply pins (`--load U1.VCC:U1.GND:50:U1`). A chip on a rail that a regulator
  makes needs that rail as a supply too: no regulator is simulated.
- `errors`: the circuit could not be solved.

Limits come from the datasheet of a MOSFET, BJT or diode whose part number
Ink knows, from the board (`current_rating_amps`, `max_current_rating`,
`max_voltage_rating`), from a chip resistor's size, and from `--rating`, which
wins and is refused on a part it would hold to nothing. Small values are not
asked after: 1 mA from a supply, 50 mA in a part, 50 mW in a resistor, 200 mW
in a transistor; 6.3 V on a capacitor, 12 V across a MOSFET and 8 V on its gate,
25 V across a BJT and 5 V backwards on its base, 20 V backwards on a diode. An inductor counts as a wire: for a coil, give
what its winding measures (`--load L1.pin1:L1.pin2:60:L1`). A zener's or TVS's
breakdown is not simulated: `--rating D1=12V` is where it starts to conduct.

`copper` says whether the traces were checked, which `ok` does not wait for. On
a routed board the current in each trace and via is solved (ways side by side
share it, a stub carries none) and held to ERC's ampacity limits. A `.tsx` is
compiled without routing, so simulate its `.circuit.json` for that, and name the
pins power comes in and goes out by (`J1.pin1`), not nets.

Export does not run this. It checks routing, DRC, any supplied contract and
ERC on the routed copper, and refuses a board with an ERC error; what the
circuit does when powered is checked here, with rated supplies.

Supplies go across any two pins or nets (`USB1.VBUS`, `VIN`, `net.GND`;
negative defaults to GND); a `<voltagesource>` or `<battery>` on the board
counts too. Switches rest open unless pressed (`true`); an SPDT takes the
throw pin its common goes to (`"pin3"`). Models: LEDs by colour (Vf at 20 mA:
red 2.0 V, green 2.2 V, blue/white 3.0 V; give `--led-vf LED1=3.1` for
your part), 1N4148 diodes, AO3400A/AO3401A MOSFETs, MMBT3904/3906 BJTs,
0.1 Ω switch contacts. A chip whose part number or LCSC number is a known
MOSFET or BJT (what `import C20917` writes for an AO3400A) is simulated as
one, its terminals on the pads its datasheet gives; other chips are not
simulated (named in `warnings`). `--engine dc-mna` (the default) is the
built-in solver, which needs no network; `--engine ngspice` solves the same
netlist in ngspice, which it downloads at first use.

## Checking differential pairs and connector clearance

```sh
ink pcb erc board.circuit.json --max-pair-skew 1
```

Use routed Circuit JSON to check PCB lengths. ERC skips routing a TSX board
unless the contract or ERC options specify continuous net currents, exposed
pad budgets, or a fabrication service.
It checks the two members of a declared `source_bus`
differential pair or a named CAN_H/L, RS485_A/B, USB_D+/− or ETH_TX+/− or
ETH_RX+/− pair. USB connectors need a connected ground contact. CAN and
RS485 retain the differential termination check. Isolated Ethernet pairs
do not require a signal ground at the connector.

Skew is the absolute difference in routed lengths, in mm. ERC uses each
trace's reported length or sums its planar wire segments plus each via
barrel between the layers it joins, spacing layers evenly through the
board's `thickness` (1.4 mm when unset). Missing or incomplete geometry
skips the length comparison. A bus's `max_length_skew`
takes precedence over `--max-pair-skew`. The screening defaults are
1.27 mm for USB, Ethernet and declared pairs and 2.54 mm for detected CAN
and RS485. Set the limit to your design budget. This check does not model
propagation delays or impedance.

On routed outer-layer USB and declared differential traces, ERC looks for
ground pours on the adjacent copper layer. Where that geometry exists,
both centrelines must lie over copper on one ground net. Crossing a void
or changing ground domains triggers a return-path warning. The clearance
around the pair's own via or pin is part of its layer change. Overlapping
pours on the same net can provide coverage together. Review inner-layer
routing, unmodelled planes, stitching at layer changes, and connections
between separate islands manually. Automatically named CAN, RS485 and
Ethernet pairs are outside this screen.

For a side-entry connector within one footprint depth of the board edge,
ERC checks the same-side path from its front face to the edge. Supply
`insertion_direction` or an offset `cable_insertion_center` in Circuit JSON.
The path defaults to the footprint width. For a larger plug or strain relief,
pass `connectorKeepouts: { J1: { widthMm: 12, depthMm: 8 } }` in the TypeScript
ERC options. Depth is measured outward from the mating face. Check vertical
and enclosure clearances on the assembled 3D model.

## Checking a board before fabrication

For a design that must stay off the fabrication line, put the reason on the
board, for example `<board data-ink-do-not-build="Stop input can backfeed the supply." ...>`.
The build and check summaries include `drc.doNotBuild`. The generated model
remains available for inspection. The saved Circuit JSON retains the reason,
so ERC reports `ERC_DO_NOT_BUILD` and normal fabrication export refuses the
board even when the source is absent. Remove the mark only after resolving
the hazard and rebuild the circuit.

Run `INK_ELECTRONICS_FABRICATOR=jlcpcb ink pcb erc board.circuit.json`
on routed copper, or supply a TSX file with the same setting to route it first.
The service (`jlcpcb`, `oshpark` or `pcbway`) is chosen by that environment
variable alone: there is no flag, and over MCP it is the server's environment.
The TypeScript equivalent is `{ fabricator: "jlcpcb" }`. With neither, a board
that records a recognized preset (`<board fabricatorPreset="jlcpcb_standard">`) is
checked for that service. An explicit choice overrides it. For the economy
tier use `fabricatorPreset="jlcpcb_economy"` on the board.

ERC fails a supply or ground pin of a chip, connector or header that nothing
is wired to (`ERC_FLOATING_POWER_PIN`). A pin left open on purpose (a DevKit
socket's second 3V3 pin, an unused 5 V input) says so on its part:
`<chip name="U1" noConnect={["VCC_3V3_B", "VIN_5V"]} ... />`. ERC then passes
it and names it in `notConnected` (`erc.notConnected` in an export), so it is
reviewed, never hidden. A pin with no mark still fails, and a marked pin that
is wired is checked like any other.

ERC reports `ERC_SWITCHING_PIN_ON_SUPPLY` when a chip has a feedback pin
(`FB`, `VSENSE`, `VOS`) and its switching pin (`SW`, `LX`, `PH`, `L`) connects
directly to a supply rail, supply input or its own separate `VOUT` pin.
In a buck converter the inductor separates the switching pin from the
output rail. A name like `SW_5V` alone does not identify a rail. An explicit
net voltage does.

`ERC_SWITCHING_PIN_UNKNOWN` asks you to check an ambiguous pin against the
datasheet. A gate driver may have a boost pin and switch a load directly.
A pin called `OUTPUT` could belong to a linear regulator or a buck converter.
Use `pin2: ["OUTPUT", "SW"]` for a switch or `pin2: ["OUTPUT", "DC_OUT"]`
for a confirmed DC output. Export and the fabrication manifest list unresolved
switching pins under `open`.

The check depends on pin labels. It skips headers and chips without
recognizable feedback, boost or LX labels. It does not verify the presence
or ratings of the inductor or diode.

ERC warns once per IC supply rail with no bypass capacitor to the IC's ground.
A known capacitance must be between 1 nF and 10 µF inclusive. A missing or
unreadable value leaves the capacitor eligible.
Analog and I/O supply pins (VDDA, VCCIO, VCCA/VCCB, IOVDD, VCCINT) count as
supplies, and an X-designated chip is checked as an oscillator, not a connector.
It also warns for each supply pin whose nearest matching capacitor pad
is over 20 mm away. This straight-line distance is a lower bound on routing
length. Missing pad positions leave proximity unchecked. Place the bypass
close to its pin and check the return path and value against the datasheet.

FPGA supplies include `VCCINT`, `VCCBRAM`, `VCCAUX`, `VCCO_0`, `VCCO_14`,
`VCCO_34`, `VCCO_DDR_502`, `VCCA`, `VCCIO_2` and `VCCIO1B_1C`. Bank numbers
give no voltage. Set e.g. `"electrical": {"netVoltages": {"VCCO_14": 1.8,
"VCCO_34": 3.3}}` in the contract to catch incompatible joined rails.
For the packages above, ERC checks known voltages against the recommended
operating ranges at the balls. It also compares separate nets feeding the
same group, including internally shared Efinix banks. For example, an
XC7A35T-1FTG256C needs 0.95–1.05 V on VCCINT and VCCBRAM and 1.71–1.89 V
on VCCAUX. Include the speed grade for low-voltage parts. Check the selected
I/O standards, configuration straps and sequencing separately. See table 2
in AMD DS181, DS189 and DS187 and the recommended operating conditions in
[Efinix DST8, DST20 and DSTi60](https://www.efinixinc.com/support/docs.php).

ERC warns about missing ball labels and supplies with no identifiable feed,
including unnamed connections. It looks for a connector, a positive source
terminal or a regulator output such as VOUT, including across inductors,
ferrites, fuses and links of at most 0.1 Ω. A pull-up, another load or
a bypass capacitor cannot establish a feed. Confirm that the source can
actually supply the rail. A connector may be an output, and a regulator
with unfamiliar pin labels may need manual review.

ERC measures the thinnest annular ring around each finished hole or slot,
drill spacing on shared layers, drill clearance to unrelated copper (all
copper for unplated holes), and clearance to the outline and cutouts.
JLCPCB's least holes are 0.15 mm plated and 0.5 mm bare (`ERC_DRILL_SIZE`).
It checks the width of every routed trace (`ERC_TRACE_WIDTH`, at its
narrowest wire), copper webs and thermal spokes against the service's track
limit below, or the board's own `min_trace_width` where that is stricter. A
through-pad route must enter and leave the same land on valid layers.
Measurements are in mm. Export records the smallest trace, gap between two
nets' copper (searched to 2 mm) and drill it measured on the routed board in
the fab manifest's `measured`, and `ink buy` holds those, not the board's
design rules, to the fab's minimums.

The bundled pour solver keeps polygon edges tangent to circular clearance
boundaries. Rebuild older boards from TSX to regenerate pours. A project
with its own tscircuit installation may still cut inside the requested
gap. For a 2.2 mm mounting hole and a 0.20 mm minimum, try
`cutoutMargin="0.21mm"` on the pour and recheck the finished copper.

| Service | Via ring | Plated component ring | Track, web and spoke width |
| --- | ---: | ---: | ---: |
| Board defaults | 0.05 | 0.10 | 0.10 |
| [jlcpcb](https://jlcpcb.com/capabilities/pcb-capabilities), 1 oz | 0.05 | 0.18 on two layers, 0.15 on more | 0.10 on two layers, 0.09 on more |
| [oshpark](https://docs.oshpark.com/services/two-layer/), two layers | 0.127 | 0.127 | 0.1524 |
| [oshpark, four layers](https://docs.oshpark.com/services/four-layer/) and [six layers](https://docs.oshpark.com/services/six-layer/) | 0.1016 | 0.1016 | 0.127 |
| [pcbway](https://www.pcbway.com/capabilities.html) | 0.15 | 0.15 | 0.10 |

Without board-specific rules, the general screen uses 0.10 between via
drills, 0.15 for other hole pairs, 0.20 to the board edge, 0.20 from
unplated holes to traces and 0.10 to other copper. Services raise selected
limits and retain stricter recorded board clearances. Confirm the order's
actual stackup, drill tolerances and process with the fabricator.

Every profile checks the gap left at the actual pitch, including tracks
between BGA lands. The minimum etched gap follows the service widths above
(0.10 mm by default), subject to stricter board rules. OSH Park requires
0.254 mm from plated drills to unrelated inner copper. Via drills need at
least 0.254 mm on two- and four-layer OSH Park boards, 0.2032 mm on six
layers and 0.15 mm at PCBWay. A via land overlapping a solder pad warns
even on the same net. Check the mask and move the via clear, or confirm
filled and plated-over vias with the fabricator.

JLCPCB has additional pad and finish requirements. On four
layers at 1 oz, 0.40 mm lands on 0.80 mm pitch leave 0.40 mm for a 0.10 mm
track and two 0.15 mm gaps. At 0.50 mm pitch with 0.30 mm lands, even a
0.09 mm track and two 0.09 mm gaps need more than the 0.20 mm available.
ERC checks different-net SMD lands (0.15 mm gap, including QFN and TQFP),
pad to trace (0.10 mm, 0.09 mm at multilayer BGA pads), and trace spacing
at the service's track minimum. It treats groups of round SMD lands on a
part as BGA candidates. Lands below 0.20 mm fail and 0.20–0.25 mm lands
prompt an ENIG check. The standard drill screen requires 0.15 mm vias.
JLCPCB prints a legend's lines from 0.15 mm wide and its text from 1 mm tall,
at least 0.15 mm from a pad; ERC fails finer or closer ones, and names
knockout text and graphics as unchecked (`ERC_LEGEND_UNCHECKED`). Text needs a
`fontSize` of 1.7 to meet both (1.8 for a lone `+`), and a character the font
lacks is left out (`ERC_LEGEND_LETTER`). The build redraws footprints' own outlines,
part names and pin labels to these limits and moves them off the pads. It
closes an LED's or diode's outline at its cathode, or draws a bar there, marks
a polarised capacitor at its plus, and puts a 1 by pin 1 of a through-hole
connector. A footprint that brings its own drawing keeps it: it is never
turned, and `marksNotChecked` names its mark. The pins' names say which end is
which: an LED or diode with neither pin named cathode or anode (or K or A)
gets no mark. A name or label with no room nearest its own part or pin is left
off. The build's `notPrinted` lists every mark, name and label left off.
Confirm special processes with the fab, including smaller drills and local
fanout exceptions.

ERC warns about sharp backtracking trace bends (inside angle up to 60°)
and standalone legend strokes on exposed pads. A service selection expands
the review to all acute bends, footprint artwork and connector tooling
wholly outside the board. Inspect the final Gerbers for mask clipping,
knockout lettering and curved or tapered pour necks. The web check measures
facing parallel straight edges with copper between them.

## Checking exposed pads

ERC checks the net assignment of an EP, EPAD, exposed pad, thermal pad or
heat slug, a QFN/DFN centre land, or a DPAK/D2PAK tab. Use the datasheet
net. A regulator tab may carry the output and a MOSFET tab the drain.
On routed boards ERC also looks for contact with same-net trace or pour
copper, directly or through a via in the pad. A positive
`power_dissipation_w` on a source component warns if its exposed pad has
no direct pour or via path to one.

To enforce a particular thermal layout, put the part's requirements in the
board contract or pass `exposedPads` directly to ERC. This example assumes
a design requiring two thermal vias and 80 mm² of copper at 2 W. Replace
those numbers with the values for your package, load and stackup.

```json
{
  "thermal": {
    "exposedPads": {
      "U1": { "pin": "17", "net": "GND", "powerW": 2, "minVias": 2, "minPourMm2": 80 }
    }
  }
}
```

Use a pin number or label and specify one or both minima. ERC counts
distinct same-net vias whose lands touch the pad and a pour on another
layer within the drill span. Area is the largest directly contacted
polygonal pour, excluding its voids. Separate pours are never added together.
This conservative check excludes remote via farms and copper joined by
traces. Verify junction temperature separately and confirm the fab process
for vias in solderable lands.

## Checking trace and via current

Run `ink pcb erc board.circuit.json` on routed copper. For a
3 A motor feed, include this field in the board's contract.

```json
{
  "thermal": {
    "netCurrentsA": { "V24": 3, "GND": 3 },
    "pinCurrentsA": { "R1": 0.001, "J3.pin3": 0.02 },
    "copperWeightOz": 1,
    "viaPlatingUm": 18,
    "warnTempRiseC": 10,
    "maxTempRiseC": 20
  }
}
```

The settings shown after the currents are defaults; `copperWeightOz` and
`viaPlatingUm` given here also override a recorded stackup, so leave them out
to use the board's own (below). `copperWeightOz` is the **outer** copper (top
and bottom), what a fab is told as "outer copper"; inner layers take
`innerCopperWeightOz` (or `inner_copper_weight_oz` on `pcb_board`), else the
stackup's inner foil, else 0.5 oz, the inner foil JLCPCB and OSH Park make
unless asked. Export records both (`stackup.innerCopperWeightOz` and its
source on a board with inner layers), and `ink buy` tells the fab both. The 18 µm assumption is
[JLCPCB’s average hole plating](https://jlcpcb.com/capabilities/pcb-capabilities).
Use the guaranteed finished wall thickness for your fabrication process.
ERC uses 35 µm per ounce of copper. It warns
above the first temperature rise and errors above the second. The suggested
width or total barrel area targets the lower rise.

The TypeScript ERC options accept the same fields directly. They override
the contract recorded with the build or found beside the board. Circuit
JSON can also supply `net_currents_a`, `copper_weight_oz`, `via_plating_um`,
`warn_temp_rise_c` and `max_temp_rise_c` on `pcb_board`, or
`continuous_current_a` on a `source_net`. The contract takes precedence over
Circuit JSON. Without a copper weight or plating given in any of these, a
`pcb_stackup` (tscircuit records one for a `fabricatorPreset`, with JLC's
15.2 µm inner foil on 4-layer boards) sets each layer's foil and the barrel
wall. Name each loaded net explicitly, including return paths, and as the
board names it: a budget whose name is no net of the board
(`"V42"` where the net is `V24`) is the error `ERC_NET_CURRENT_UNKNOWN`,
which lists the board's nets and the nearest name. Export then writes
nothing (an ERC error refuses it) and reports `erc.currentsChecked: false`
with `erc.netCurrents` (`matched` and `unmatched`).
`erc` finds a board's contract as build, check and export do: beside the
board, recorded by its build, or `--contract FILE` (`--no-contract` for
none), on the command line and over MCP (`pcb erc`'s `contract` and
`no-contract`) alike.
Voltage labels alone imply no load. When a saved board's contract cannot
be read (moved, invalid or outside `--root`), ERC still runs every other
check and warns `ERC_CONTRACT_UNREAD`: its budget is not checked.

Read `traceMetrics` in ERC (or `erc.traceMetrics` in export) to compare
routes or power budgets. Each entry names a board and joined nets.
`segments[narrowest]` locates the first minimum-width wire. Check every
segment's `status` too, since a different layer or load can run hotter.
Each row gives the trace ID, zero-based wire index, endpoints in mm, layer,
width, effective copper ounces, current and `loadBasis`. These currents are
upper bounds from the budget or declared branch loads. No current flow is
solved. `unratedRails` gives the narrowest wire of recognized power and
return nets without a budget, with no inferred current.

`currentDensityAperMm2` is amperes divided by minimum width times foil
thickness. `temperatureRiseC` inverts the [published fit to IPC-2152
Figure 5-2](https://www.smps.us/pcb-calculator.html) for a still-air reference
board (70 mil polyimide, 3 oz, no plane credit), using the actual conductor
cross-section. Beyond 2–100 °C the value is null and `riseRange` gives
`<2` or `>100`. A target below 2 °C has no fitted width. `requiredWidthMm`
rounds up to a micron for the warning target, taking the larger of the
IPC-2152 and IPC-2221 widths. Recheck clearances after widening.
For example, 3 A on 1 mm of 1 oz copper gives 85.71 A/mm² and needs
2.099 mm at 10 °C. On a routed board (`pcb_board` present), IPC-2152
raises a warning above the warning target and an error above the maximum,
even where IPC-2221 passes. An existing diagnostic of equal or greater
severity suffices. For example, 3 A on 1.37 mm of 1 oz copper gives
16.01 °C and an `ERC_TRACE_IPC2152` warning at the default limits. Loose
trace fragments receive the reference estimate and status only for this model.

ERC screens every routed segment at the full net current; a tapered
(teardrop) segment counts at its narrow end. It uses the largest declared budget among joined net names.
A layer's failure is one diagnostic, headed by its worst segment, and says
where the copper is: `segments` lists each segment over its rating as
`from` and `to` in board millimetres with its width and load, and the
message prints them as paths (`Too narrow from (0, 0) → (0, 10), in mm`).
Where the width it needs would not clear the other nets' pads on both sides
(a trace necked between header pins), `between` names the pads and the fix
asks for a copper pour, which fills round them
(`<copperpour connectsTo="net.GND" layer="top" />`), or a route clear of them.

A net's budget is the most that flows anywhere on it, so a return path's
budget would charge every stub on `GND` the motor's current. Keep the budget
and say what the light pins draw in `pinCurrentsA`: a pin as `R1.pin2`,
`R1.2` or by its label (`U2.GND2`), or a part's every pin as `R1`. A segment
or via that is a branch (taking it out parts the net's pins) is then rated at
the most the pins past it could draw: the sum over the pieces it parts, a pin
with no entry counting at the net's whole budget, leaving out the heaviest
piece that meets it in one place only (one stretch of a wire's length, one
layer of a via). A piece that reaches it in two places is joined another way
round, so this copper is one of its two ways and its pins count: a return
with a detour in parallel keeps the budget however light a stub taps its
middle, as does a via with a second way between its layers. The
diagnostic gives that load as `currentA`, the budget as `netCurrentA`, and
names the pins. A segment in a loop, lying in a pour, or on a net whose pins
routed copper does not all join stays at the whole budget, as do pour webs
and thermal-relief spokes. A failing branch whose far pins declare nothing
says which pins to declare. `ERC_PIN_CURRENT_UNKNOWN` warns of an entry that
names no part or pin of the board.
Parallel vias contribute their combined barrel cross section only where
copper connects them on both sides of the transition, and only when they
share it: on each face one piece of copper (a wire, a pour or a pad)
touches both lands, and the two faces' copper between them is no more
resistance than one barrel (a wire's length over its width and foil; a
pour's the larger of a plane's spreading resistance and its length over
its mean width). A via 100 mm along a trace from another carries almost none
of the current, so each is rated alone at the branch's load. Check actual
current sharing separately. ERC also screens measured pour webs
and the combined width of a thermal relief's spokes at full net current
when the net and layer are known.

On routed boards, `copperMetrics` gives the IPC-2152 estimates for pour
webs within the warning search width, spoke groups, via clusters and plated
holes. A plated component hole that touches routed wires or pours on two
or more layers is screened at full net current using the specified barrel
plating. Slots get credit for the inscribed circular bore only. No credit
is taken for a soldered lead. These cross-section estimates omit cooling
by the attached copper.

The existing ampacity screen uses the IPC-2221 fit from KiCad's track and via calculators,
`I = k × ΔT^0.44 × A^0.725`, with area in square mils. The coefficient is
0.048 for outer traces and vias and 0.024 for inner traces. Via area follows
the IPC-2152 cross-section approach, `π × plating × (finished bore + plating)`.
This screen omits plane cooling, airflow and local heat sources.
Use IPC-2152 charts for your construction and verify the final board under load.

## High voltage and isolation

Use routed Circuit JSON for copper spacing. Above 30 V peak difference,
ERC compares same-layer pad, via, trace and pour edges against IPC-2221B
Table 6-1. For example, uncoated external copper up to 3050 m needs 0.6 mm
between 48 V and ground, 1.25 mm at 120 V AC and 2.5 mm at 240 V AC.
The diagnostic identifies the tightest pair of features on each layer.

Use signed DC names such as `48V` or `-24V` and single-phase sinusoidal names
such as `AC_L_120VAC` and `AC_N_120VAC`. ERC treats either conductor as live
and uses RMS × √2 plus any DC offset. Mains names are `MAINS`, `AC_L`/`AC_N`
(and `AC_LINE`, `AC_NEUTRAL`, `AC_IN`, `ACL`, `ACN`, `VAC_IN`), `LIVE_*`,
`NEUTRAL_*`, a `<n>VAC` token, a voltage beside AC, L or N (`230V_L`,
`L_230V`, `AC_230V`: RMS, so 325 V peak), and the bare `L`, `N`, `LINE`,
`LIVE`, `NEUTRAL` and `HOT`. **Bare mains names default to 240 V RMS.** A
name like `HV_BUS` alone gives no numeric voltage. ERC warns
`ERC_HIGH_VOLTAGE_UNRATED` unless a direct connection establishes it.
Give boost and doubler outputs their working voltages. The source peak
used for screening can underestimate the output.

ERC treats unclassified copper (an unnamed trace, `SDA`, a loose pad) as
0 V against a hazardous rail. It follows the rail through fuses, switches,
thermistors, chokes, ferrites, jumpers, 0 Ω resistors and relay contacts
(`COM`, `NO`, `NC`). It screens both sides of a diode or LED and both outputs
of a bridge rectifier (`BR1`, `DB1`, or a chip with two AC pins, plus and
minus) at the source peak. Mark an isolated AC/DC module with those pin
labels in `isolationDevices`. ERC carries only AC through capacitors and
series parts with more than three distinct electrical nodes, except for
bridges, which also pass DC. An explicit voltage, isolation device or
opposite isolation domain ends the walk.

An unrated node after a nonzero resistor can float to the source peak.
ERC requires full clearance to accessible metal and across the isolation
barrier. Within the primary circuit it warns if that peak would fail,
including beside unnamed copper. Give divider outputs and the far side of
shunts their actual working voltages. With both domains identified, ERC
also holds copper reachable only from the primary side off the secondary
at the largest primary hazard.
Circuit simulation and IEC 62368-1 certification are separate from this screen.

A board-level unplated drill counts as accessible metal at 0 V through
every layer. A component's locating peg does not. To check the actual
reach of a screw head and standoff, draw a circular keepout on each
affected face with the metal's radius. List their names in the contract,
for example `"accessibleMetal": ["head", "boss"]` inside `electrical`.
You can also list a plated hole ID, a cutout name or ID for a metal insert,
or `"outline"` for metal at the board perimeter. A missing or unsupported
feature fails the high-voltage check. Ordinary slots and keepouts imply
no conductor. Routed traces still have to meet the board's stated edge
clearance at the perimeter and supported cutouts, including continuous
round-ended slots.

Declare working voltages and installation conditions in the board
contract's `electrical` block, which build, `erc` and export all read, so
export can never write fab files the clearance screen did not see:

```json
{
  "electrical": {
    "netVoltages": { "HV_BUS": 400 },
    "mainsRmsV": 120, "netAcRmsV": { "SWITCHED_LINE": 120 },
    "altitudeM": 2000, "externalCoating": "uncoated",
    "isolationDomains": { "SWITCHED_LINE": "PRIMARY", "GND": "SELV" },
    "isolationDevices": ["K1"]
  }
}
```

The TypeScript ERC options take the same fields:

```ts
checkAssemblyErc({ board, options: {
  netVoltages: { HV_BUS: 400 },
  mainsRmsV: 120, netAcRmsV: { SWITCHED_LINE: 120 },
  altitudeM: 2000, externalCoating: "uncoated",
  isolationDomains: { SWITCHED_LINE: "PRIMARY", GND: "SELV" },
  isolationDevices: ["K1"],
} })
```

Internal copper uses B1. External copper defaults to B2 or B3 by altitude.
Use `permanent-polymer` (B4) or `conformal` (A5) only when that protection
covers the external copper being checked. ERC assumes no protection from
ordinary solder mask.

Isolation checking needs both sides identified. Name nets with MAINS,
AC_L, AC_N, HV or PRIMARY on one side and LOGIC, SELV or SECONDARY on
the other, or set `isolationDomains` or each source net's `isolation_domain`.
Plain GND may be on either side. The check follows shared nodes, touching
copper and paths through populated components. It permits optocouplers,
relays, transformers and Y capacitors identified by type or descriptive
name such as RELAY1, and devices explicitly listed or marked with
`isolation_device: true`. Confirm the isolation rating and pin grouping
against the datasheet.

This screens functional conductor spacing and connectivity. It cannot
certify mains safety, creepage, transient withstand, interlayer dielectric
strength or assembled lead spacing. Verify the routed manufacturing data
and applicable product safety standard separately.

## Catalog boards: a pure-SDF board and its record

`ink pcb catalog-board BOARD|SPEC.json [--out DIR] [--probes]` (the write
operation `pcb.catalog-board` on `ink_write`: `{"operation": "pcb.catalog-board",
"input": {"file": "my-s3.json", "out": "parts", "probes": true}}`)
writes `NAME.ink` and `NAME.json` in the parts catalog's
board conventions: PCB underside z = 0, components +z, the USB end at x = 0, length
along +x, width centred on y. Everything is drawn from package dimensions (no
GLB, no meshes), so it loads and evaluates fast. BOARD is a tscircuit `.tsx`
or `.circuit.json`: each part is drawn by its kind round its own pads, and the
board is turned so its USB end is x = 0. `--lit` with simulate's flags
(`--supply`, which it needs, and `--switch`, `--load`, `--led-vf`,
`--engine`) draws the LEDs it lights glowing. SPEC.json
describes a board directly:

```json
{ "name": "my-s3", "length": 56, "width": 22.86, "cornerRadius": 2, "soldermask": "purple",
  "holes": [{ "x": 2.54, "y": 8.89, "diameter": 2.5, "land": 4 }],
  "traces": [{ "points": [[6.6, 0.5], [19.2, 0.5]], "width": 0.3 }],
  "antenna": { "x": 51, "y": 0, "length": 7, "width": 10 },
  "labels": [{ "text": "MY-S3", "x": 36, "y": 0, "size": 1.6 }],
  "components": [
    { "kind": "usb-c", "name": "usb-c", "x": 2.675, "y": 0 },
    { "kind": "qfn", "name": "mcu", "x": 22, "y": 1, "pins": 32 },
    { "kind": "header", "name": "gpio", "x": 28, "y": 10.16, "pins": 16 },
    { "kind": "led", "name": "status", "x": 12, "y": 5, "color": "blue", "glow": 2.2 } ] }
```

- **Kinds**: `usb-c`, `micro-usb`, `usb-a`, `usb-b`, `hdmi`, `micro-hdmi`,
  `rj45`, `barrel-jack` (hollow shells, tongues, gold contacts), `qfn`, `qfp`,
  `soic`, `dip`, `bga`, `sot23`, `rf-module`, `crystal`, `button`,
  `side-button`, `header` (`style`: `male`, `down`, `female`, `holes`),
  `passive` (`type`: `resistor`, `capacitor`, `inductor`, `diode`,
  `electrolytic`), `led`. `size` is [length, width, height]; each kind has a
  default. `rotation` turns a part counter-clockwise: a connector's mouth
  faces its own -x, so at 0 it opens out of the USB end. `layer: "bottom"`
  turns it over.
- **Board**: `outline` ([x, y] points; `cornerRadius` rounds them), `notches`,
  `soldermask` / `silkscreen` (a name, `matte` + name, `#rrggbb` or [r, g, b]),
  `thickness`; `title`, `manufacturer`, `mpn`, `family`, `firmware-profile` and
  `hw-contract` pass into the record. Unknown keys are refused.
- **The .ink**: `(body board ...)`, one solid with every face painted (mask,
  copper under it, gold pads, lands and barrels, silkscreen, and the FR4 core at
  the edge between the mask's 0.08 mm wraps); frames `base`, `top`,
  `mount-<i>` (each hole, top face) and `port-<name>` (each connector's mouth
  or header's pin tips, z out of it); `(component-keepout allowance)`; each
  glowing LED a body `led-<name>` of its own (`transmission` 0.85,
  `glow` k), with the board in `(assembly board-lit ...)` and `root`.
  `--probes` (or `"includeProbes": true`) adds requires of its length, width,
  thickness, holes and each port's mouth.
- **The record**: `name`, `manufacturer`, `mpn`, `family`,
  `frame-of-reference`, `units`, `mechanical` (size, outline, mounting holes,
  heights above and below the PCB, each part's box) and `connectors` (each
  port's frame, origin and outward direction).

It never writes outside `--root` and never overwrites a `NAME.ink` or
`NAME.json` it did not write.

## Breadboard toppers

A **3D-printed breadboard topper** turns a solderless breadboard into a
mistake-proof, repeatable circuit: every unused hole is covered solid, curved
round-bottomed channels route solid-core jumpers matched to the user's exact
wire kit, and chamfered windows seat modules, passives and Dupont plugs cleanly.
Propose a breadboard topper whenever a user is prototyping on a breadboard
(before spinning a custom PCB) and wants clean, reproducible, zero-spaghetti
wiring.

### Workflow (find the user's kit and breadboard first)

1. **Name the jumper kit and breadboard** the topper is routed for. Each is a preset name,
   a JSON file, or `bench` (what the user has saved):
   - **Jumper kit (`--kit`, or `"kit"` in the spec):** `metric-140` (pre-cut metric,
     2..125 mm), `imperial-140` (0.1" pre-cut), `spool-22awg` (cut-to-length hookup wire),
     or a JSON file of the user's own lengths, colours and insulation OD (calipers across
     the plastic) in the same shape as those presets (`lib/breadboard-kits.json`, `kits`).
   - **Breadboard (`--breadboard`, or `"breadboard"`):** `half-400-dfrobot`,
     `half-400-adafruit`, `full-830`, `mini-170`, or a JSON file in the shape of
     `lib/breadboard-kits.json`'s `breadboards`: outer `L × W`, distance from row `a`/`j`
     to the inner power rail (`~7.0 mm` on many boards, NOT `5.08 mm`!), rail `+`/`−`
     polarity on the top and bottom strips, and any protruding side snap tabs.
   - **A saved kit and board (`bench`):** `--kit bench --breadboard bench` (or
     `"kit": "bench"` in the spec) reads what the user keeps, in this order:
     - the **Shop Profile** `ink bench` writes, where it names a preset. Save one
       for every future topper with
       `ink bench remember "Breadboard jumper kit: metric-140"` and
       `ink bench remember "Breadboard: half-400-dfrobot"`. It is found as
       `ink bench` finds it: `--bench FILE.md`, else `INK_SHOP_PROFILE`,
       `INK_BENCH`, the project's `.ink/shop.md`, the active profile. A
       profile that names two kits asks which: `--kit bench:spool-22awg`, or
       the preset itself.
     - a **bench file**, for a kit or board no preset describes (`--bench
       FILE.json` or `INK_BENCH`, else a legacy `~/.ink/bench.json`):
       `{"items": [...]}`, each item an `id`, `name`, `category` (`wiring` or
       `breadboard`) and a `spec` in the preset's shape. `bench:<id>` picks one.

     A file given by flag or environment is the only one read. The result's
     `kit.source` and `breadboard.source` say what was used (`preset:`,
     `file:`, `shop-profile:` or `bench:`), and with nothing saved the error
     says where it looked.
   - When none of these is known, ask **once** for the kit and board above, and for
     **module quirks:** any bent or missing header rows (e.g. WEMOS LOLIN S2 Mini inner
     rows) or off-board high-current connectors (keep >1 A motor coils off worn clips or
     lower driver current).
2. **Author `SPEC.json` (netlist + placements only!) and run `ink pcb topper route`:**
   ```sh
   ink pcb topper route circuit.spec.json --out out/          # auto-routes + writes .routed.spec.json, .ink, assembly sheet
   ink pcb topper route circuit.spec.json --check             # dry-run auto-route + verify nets, crossings, rails & kit
   ink pcb topper route circuit.spec.json --kit metric-140 --breadboard half-400-dfrobot
   ink pcb topper route circuit.spec.json --kit bench --breadboard bench            # the Shop Profile's
   ink pcb topper route circuit.spec.json --kit bench --breadboard bench --bench my-bench.json
   ink pcb topper route circuit.spec.json --max-layers 1       # one wire layer only (default: up to 2)
   ink pcb topper circuit.spec.json --kit imperial-140   # verify/emit explicit wire paths or swap kits
   ```
   Omitting `wires` in `SPEC.json` triggers the zero-crossing, kit-aware auto-router
   automatically (`topper route` always routes fresh from the netlist). It keeps to one
   wire layer and spills a net onto a second only where one layer cannot route it
   (`--max-layers 1`, or `"max_layers": 1` in the spec, forbids that). It
   routes across power rails, safe under-module lanes, outer bypass tracks, and automatic
   hop columns, matching every jumper to an available length in the chosen kit (a preset,
   a kit file, or `bench`).
3. **Verify geometry, clearance, and support-free printability:**
   - `ink check <name>.ink && ink require <name>.ink` — verifies exact SDF + probes.
   - `ink distance <name>.ink root/topper root/wires --min-clearance 0` — verifies the topper is clear of the wires.
   - `ink slicer <name>.ink --target print --machine bambu --material pla --verify --json` —
     slices `topper-print` **top-face-down** (zero supports, zero blind overhangs, 0 floating islands).
   - `ink render <name>.ink --target root --view iso --clean --out hero.png` — visually
     inspect the color-coded 3D wires seated in the topper before printing.

### Physical design rules (learned from real prints)

- **Poka-yoke holes:** Cover all unused breadboard holes; open only used tie-points.
- **5-hole rail groups:** On 400-pt and 830-pt boards, power rails skip every 6th column
  (no holes at cols 6, 12, 18, 24 on 400-pt). `ink pcb topper` rejects missing rail holes
  automatically and stretches rail openings sideways (`rail_x_slop_mm`) for brand variance.
- **Snug flex-corner skirt & keying:** `3.0 mm` continuous skirt (`0.10 mm` per-side play)
  with `2.2 mm` corner flex slits + `1.6 × 1.2 mm` center trench rib (auto-split across
  center-straddling module windows). Set `"use_snap_notches": true` to notch protruding
  board tabs so the topper fits only one way around.
- **Smooth curved round-bottomed channels:** Fillet every corner (`R >= 2.5 mm`); size
  channel width to `wire_diameter_mm + 0.2 mm` so upside-down channels print as
  self-supporting arches. Pieces adjacent to an opening or inside a module window
  automatically drop their floor (`floorless = 1`) to eliminate 1-sided blind overhangs.
- **Top-face chamfers & tweezer reliefs:** `0.5 mm` 45° chamfers on windows, Dupont slots,
  capacitor pockets, and entry holes kill first-layer elephant's foot; floored tweezer
  reliefs (`3.0 × 2.5 mm`) along straight runs let wires lift out cleanly.

### What `ink pcb topper` writes

- `<name>.ink` — imports `lib/breadboard-topper.ink` (reusable pure-Ink `bbt-` library;
  see `lib/breadboard-topper.md`) and defines `breadboard`, `topper`, `topper-print`
  (bed-ready flipped), `wires` (3D color-coded solid-core wires + tinned legs), passives,
  connectors, `root` / `print` assemblies, and geometric `require` probes.
- `<name>.routed.spec.json` — written by `topper route` with the exact auto-routed wire
  endpoints, waypoints, and fillet radii so routes can be inspected or hand-tweaked.
- `<name>-assembly.html` (and the drawing alone as `<name>-assembly.svg`) — the wiring
  sheet: the real breadboard from above with every part and kit-colored jumper on it,
  each module drawn as its own circuit board (gold header pads, its spec pin names in
  silkscreen, its name on the board), rails named at their ends, red/blue dots on power pins, and the strip of jumpers to
  pick. Point at a jumper size to see only where it goes; hover a wire for what it is.
  It prints at exactly 1:1 (landscape Letter or A4, at 100% scale) so the page lies on
  the printed topper hole for hole.
- `<name>-assembly.md` — the text companion: kit pick-list, routing and bend table,
  and pre-power multimeter checklist.
- `<name>-report.json` — machine-readable netlist, crossing, kit-match, router, and relief report.

Built-in presets (`lib/breadboard-kits.json`): kits `metric-140`, `imperial-140`,
`spool-22awg`; breadboards `half-400-dfrobot`, `half-400-adafruit`, `full-830`, `mini-170`.
