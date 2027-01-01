# Electronics

Custom PCBs for Ink designs, **powered by tscircuit** — native Ink plugin
(`bin/ink-electronics.ink-plugin.json`). A board is written in real
[tscircuit](https://tscircuit.com) TSX and built by a pinned, vendored
tscircuit (MIT) run headlessly by Bun; the build is checked against the
enclosure's `board-contract.json` and written back as a self-contained `.ink`
body, so the mechanical design can seat the board, clear its parts and check it.

## Install as a user plugin

```sh
ink plugins install ./electronics     # from the root of the checkout; needs Bun 1.4.5 (https://bun.sh)
ink plugins list
ink pcb help                          # check that Ink can launch the plugin
```

It is copied into `~/.ink/plugins/`, with its packages installed from
`bun.lock`, and every `ink` (CLI and MCP) finds it there. On Windows, run the
commands above in PowerShell. Ink starts Bun directly. On macOS and Linux,
`electronics/install.sh` can also install the plugin and Bun without `ink`
and accepts `--status` and `--uninstall`.
For a separate installation, pass `--dir DIR` to either installer and set
`INK_PLUGINS` to that directory when running Ink. Remove the plugin with
`ink plugins uninstall electronics`.

## Usage (`ink pcb` & MCP)

```sh
ink spec --section Electronics                  # full guide (GUIDE.md)
ink pcb search USB-C --sources=tscircuit,kicad  # public libraries, no account needed
ink pcb search USB-C                            # search JLCPCB (needs INK_CLOUD_API_KEY) + tscircuit registry
ink pcb import C165948                          # import real part into imports/<Name>.tsx (needs the key too)
ink pcb check board.tsx                         # fast DRC + contract check (no outputs)
ink pcb build board.tsx                         # compile, autoroute, DRC, contract; writes board.ink
ink pcb inspect board.tsx --views=pcb,3d        # render PCB + 3D views
ink pcb export board.tsx                        # Gerbers, BOM, CPL (only if checks pass)
```

On the default Ink MCP server, use `ink_run` for checks and public searches,
and `ink_write` for file outputs and approved supplier calls. Ask before
sending queries or part details through the user's Ink account. That includes
the default search, JLCPCB/LCSC imports and `parts-engine` on check, build or
export. Ask `ink_help` for the input schema of each operation.

- `ink_run` — `{"operation": "spec", "input": {"section": "Electronics"}}`
- `ink_run` — `{"operation": "pcb.check", "input": {"file": "board.tsx"}}`
- `ink_write` — `{"operation": "pcb.build", "input": {"file": "board.tsx"}}`

To run from a checkout without installing, set `INK_PLUGINS` to the full path
of `electronics/bin` and use `ink pcb`. On macOS and Linux, you can also run
the launcher directly. It installs its packages on first use.

```sh
electronics/bin/ink-electronics build board.tsx
electronics/bin/ink-electronics mcp [--root DIR]
```

How to use it (commands, starter board, contract, the `.ink`'s frames,
debugging DRC): [GUIDE.md](GUIDE.md) (`ink spec --section Electronics`).

## Pieces

- `src/runner.ts`: runs `node_modules/tscircuit` (`tsci build`, `export`,
  `snapshot`) as child processes; build, check, inspect, export.
- `src/bridge.ts`: Circuit JSON (and the GLB tscircuit exports) to `.ink`;
  component heights; DRC.
- `src/catalog-gen.ts`: a catalog board (the parts catalog's frame,
  frames and record) in pure SDF from a declarative spec or a tscircuit board,
  every part drawn from package dimensions, no GLB; `ink-electronics
  catalog-board` (GUIDE.md: Catalog boards).
- `src/contract.ts`: `board-contract.json`: validation, the generated
  `board-contract.gen.tsx`, and the drift check.
- `src/parts.ts`: part search (suppliers through Ink's server, open libraries
  through `tsci search`) and import through `tsci import`, repaired and smoke-checked.
- `src/supplier-cloud.ts`, `src/supplier-lookup.ts`, `src/supplier-guard.ts`:
  live supplier data. The client asks Ink's server with `INK_CLOUD_API_KEY`
  and that server asks the suppliers; it is not part of this source. The
  guard, preloaded in every tsci child, sends tscircuit's own supplier requests
  to a broker in the parent, or refuses them where no lookup was asked for.
- `src/mcp.ts`, `src/cli.ts`, `bin/ink-electronics`,
  `bin/ink-electronics.ink-plugin.json`: Ink plugin manifest (`ink pcb`),
  command line, and standalone MCP server (`ink-electronics`, nine
  `electronics_*` tools; `--root DIR`, `INK_ELECTRONICS_ROOT`, or
  `INK_PLUGIN_ROOT` keeps every path inside DIR, and environment roots act
  as outer boundaries that `--root` may only narrow, never widen). Note:
  root scoping is path hygiene, not a code-execution sandbox — Bun executes
  board `.tsx` code directly.

## Runtime and pins

Bun, because tscircuit's CLI loads `.tsx` with it (Node 26 refuses the
extension). `package.json` pins `tscircuit` 0.0.3296 (2026-11-26) and
`@modelcontextprotocol/server` 2.3.1; `bun.lock` pins
the rest. `zod` is pinned at 3.25.76 at the top of `node_modules` because
tscircuit's packages need zod 3 there; the MCP SDK keeps its own zod 4, so
the tools are declared with plain JSON Schemas (`fromJsonSchema`). The
launcher installs from `bun.lock` on first use.

A board builds through `src/runner/tsci-build.ts`, the CLI's own build path
without the CLI's 2 s load (the CLI itself builds a project with a
`tscircuit.config.*` or `.env`); inspect draws the PCB and schematic with the
same libraries `tsci snapshot` does. tscircuit's routes are kept in
`$XDG_CACHE_HOME/ink-electronics/routes` (else `~/.cache/…`) under its own
content key, so an unchanged board is not routed again; `INK_NO_CACHE=1`
keeps none.

## What tscircuit's output is like (seen 2026-12-05, 0.0.3296)

- `pcb_board` has `width`, `height`, `thickness`, `center`, `num_layers` and
  an `outline` polygon (a `borderRadius` comes out as about 33 points per
  corner); with an `outline` prop, `center` is its bounding-box centre and
  the points keep their own origin.
- `<hole>`, `<cutout>` and `<keepout>` lose their names: `pcb_hole` (no
  `pcb_component_id` for board holes), `pcb_cutout` (`rect`, `circle`,
  `polygon`, `path`), `pcb_keepout` (`layers` default `["top"]`).
- `pcb_component.center` is the footprint's bounding-box centre;
  `footprint_origin` is where `pcbX`/`pcbY` put it (a mid-mount USB-C:
  -21 vs -20.575). Width and height are already in board axes.
- tscircuit mirrors a bottom part: its footprint's +x lies at 180° +
  `rotation`.
- `cad_component` has the model source (`footprinter_string` or
  `model_*_url`) and a position at the board's mid-plane ± thickness/2,
  but no size unless one is declared.
- The GLB export (`tsci export -f glb`) names a node per component
  (`extras.tscircuit.pcb_component_id`) with rotation baked into the
  vertices, scene x = -PCB x, y up from the board's mid-plane, z = PCB y.
  A part without a model has no node; a model URL answering 404 leaves an
  empty mesh; a URL that refuses connection fails the whole export (the
  build drops that model and retries).
- DRC, placement and routing checks run inside `tsci build`: each failure
  is a `*_error` element with a `message` (`pcb_placement_error`,
  `pcb_footprint_overlap_error`, `pcb_component_outside_board_error`,
  `pcb_autorouting_error`, `pcb_trace_missing_error`, ...). Placement errors
  skip autorouting, which then adds the routing errors.
- Autorouting is skipped (one `pcb_autorouting_error`) on placement errors
  or a trace length limit it cannot meet, including the 1 mm it puts on a
  decoupling capacitor's traces by default; every connection then adds a
  `pcb_port_not_connected_error` and a `pcb_trace_missing_error`.
- `<cutout shape="path">` is refused (only rect, circle, polygon); oval
  holes come out as `hole_shape: "oval"` with width and height. A relative
  `cadModel` path stays relative in `cad_component` (the build makes it
  absolute). `pcbPath` points are relative to the `from` part.
- jlcsearch ranked `TYPE-C-31-M-12` twelfth, behind LEDs. For part numbers
  the search ranks a larger page locally before applying the result limit.
  The connector's LCSC number is `C165948`.
- The pinned copper pour solver inscribes a 32-sided polygon in a circular
  opening. That leaves only 0.193740 mm between a 2.2 mm hole and a pour
  set to 0.20 mm. The compiler preload expands the solver’s circular
  obstacles so each edge clears the opening before clipping. Remove that
  adjustment once the upstream solver uses tangent edges.
- `tsci export -f gerbers` is a zip of Gerbers and drills with `bom.csv`
  and `pick_and_place.csv` inside; `component-box-3mf` crashes (its
  `manifold.wasm` is missing from the package). A BOM row's Comment is the
  part number, else the value: empty for a pin header or an LED, which an
  assembler's upload refuses. Export names such a row's part in the zip's
  `bom.csv` and `<name>-bom.csv` (`2-pin header`, `red LED`).
- circuit-json-to-gltf leaves an empty `resvg-font-XXXXXX` folder in the
  temp folder for each face it textures (two a board): each conversion and
  the 3D snapshot run with a temp folder of their own, removed after.
- `tsci import` gives an LCSC SOT-23 part (C20917) the wide-land footprint
  `sot23w_...`, pads numbered as `sot23`'s: the pinout check reads it as
  SOT-23. It writes a MOSFET or BJT as a `<chip>` labelled G/S/D or B/E/C;
  `simulate` models a chip whose part number the pinout table knows as a
  MOSFET or BJT, each terminal on the pad its datasheet puts it on.
- Two named nets become one connectivity key (seen with boards built for
  each case) when one pin is traced, `<netlabel>`led or given `connections`
  to both, when pin-to-pin traces lead from a pin of one to a pin of the
  other, and when one `<trace>` names both (`from="net.A" to="net.B"`, or a
  `path` through both: a `source_trace` with two `connected_source_net_ids`);
  never through a `<solderjumper>` (bridged or not), a `<jumper>`, a 0 ohm
  resistor or `internallyConnectedPins`. tscircuit reports none of it
  unless a pin declares a voltage; the build adds `source_net_short_error`
  for every merge but the one a single trace declares.
