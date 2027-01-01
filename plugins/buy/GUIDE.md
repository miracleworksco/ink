# Buy

Start with `ink buy plan assembly.ink`. It subtracts inventory from the bill of
materials and prepares a shopping list, manufacturing instructions and costs.
Use `ink buy export assembly.ink --out packet` to keep the files.
**Ink never places a paid order or submits payment.** You review and check out yourself.

## Local plans and live quotes

Planning, reading saved bills of materials, preparing manual uploads and exporting
order lists work without an account. Missing parts can download from Ink Parts
under the catalog’s own terms. Set `INK_OFFLINE=1` for cached or installed parts
only. This also rejects all live options before opening files.

Live checks require an Ink account. Sign in to the desktop app or set
`INK_CLOUD_API_KEY` to an [Ink API key](https://inkbuild.com/account#keys) for the CLI or MCP. Keep it out of design
files, prompts and command arguments. Ink runs supplier integrations on its
servers. An expired or missing login stops a live request with `unauthorized`.
A private installation can disable supplier access entirely.

Choose the narrowest approved action.

- `--live-catalog` checks stock, prices and carts using ordering numbers, maker,
  quantities, pack sizes, minimums and eligible alternatives. This does not send CAD.
- `plan --live-vendor NAME` enables just that shop. You can repeat it.
- `--live` enables every applicable shop for the chosen command. It may create
  unpaid drafts. Fabrication checks send process, material, dimensions, quantities
  and finishing requirements. OSH Cut, Fabworks and Slant 3D can receive selected
  DXF, STEP or STL exports. Review the files, including embedded metadata, first.

The service never needs your entire bill of materials, inventory or Ink source.
Keep returned cart and checkout links private. Use `ink buy vendors` to see
available formats. A listed shop can be unavailable on a particular server.
Craftcloud requires manual upload until a quote can be tied to your uploaded model.

Treat `observed_catalog` as a past price. `live_store_price` and `live_quote`
report current supplier results. Ink totals `budgetary_estimate` separately.
A `quote_required` line has no price yet.

## Actions

Run as `ink buy ACTION ...`, or through the default MCP tools (`ink_run` for read-only
`buy.plan`, `buy.preflight`, `buy.quote`, `buy.vendors`; `ink_write` for `buy.export`)
with `{"operation": "buy.<action>", "input": {...}}`. Under `--tools=full` or
`--tools=minimal`, the legacy `ink` / `ink_write` `{"command": "buy", ...}` alias also works
(and still refuses live vendor calls on read-only `ink`).

Over default MCP, `buy.plan`, `buy.preflight`, and `buy.quote` run **offline** (no `live`,
`live-catalog`, or `live-vendor` options). Live vendor network calls over default MCP are
supported only on `buy.export` via `ink_write` (`"live": true` or `"live-catalog": true`,
requiring explicit write approval). Use the CLI for `plan --live-vendor`, live `preflight`,
or live `quote` after approval.

| Step | CLI (`ink buy ...`) | Default MCP |
|---|---|---|
| Build Order Packet (offline) | `ink buy plan assembly.ink --skip-volume --json` | `ink_run`: `{"operation": "buy.plan", "input": {"file": "assembly.ink", "skip-volume": true}}` |
| Build Order Packet (live catalog stores) | `ink buy plan --bom bom.json --live-catalog --json` | CLI only (for MCP, use `buy.export` with `live-catalog: true`) |
| Quote only the parts routed to OSH Cut | `ink buy plan assembly.ink --live-vendor oshcut --json` | CLI only |
| Build Order Packet (live carts + specs) | `ink buy plan assembly.ink --live --json` | CLI only (for MCP, use `buy.export` with `live: true`) |
| Export Order Packet + vendor CSVs | `ink buy export assembly.ink --out ./order-packet --live --json` | `ink_write`: `{"operation": "buy.export", "input": {"file": "assembly.ink", "out": "./order-packet", "live": true}}` |
| SendCutSend live DFM preflight | `ink buy preflight --vendor sendcutsend --material "6061-T6 aluminum" --dims 120x80x3.175 --live --json` | CLI only (offline: `ink_run` `buy.preflight` without `live`) |
| OSH Cut read-only live DFM (no cart) | `ink buy preflight --vendor oshcut --file bracket.step --bends 2 --material 5052 --thickness-mm 1.6002 --live --json` | CLI only |
| OSH Cut live DFM + draft cart + quote | `ink buy quote --vendor oshcut --file plate.dxf --material "6061 T6" --thickness-mm 3.175 --qty 2 --live --json` | CLI only |
| OSH Cut: many parts in ONE draft cart + combined quote | `ink buy quote --vendor oshcut --dir ./panels --material "6061 T6" --thickness-mm 3.175 --qty 2 --live --json` | CLI only |
| Slant 3D live multi-qty FDM quote | `ink buy quote --vendor slant3d --file part.stl --material PLA --color black --qty 5 --live --json` | CLI only |
| SSG MFG budgetary estimate + DFM (no CAD) | `ink buy quote --vendor ssgmfg --material "6061-T6 aluminum" --dims 100x60x20 --qty 10 --live --json` | CLI only |
| Fabworks live quote + DFM | `ink buy quote --vendor fabworks --file plate.step --material "6061 aluminum" --qty 4 --live --json` | CLI only |
| DigiKey / Mouser live price + stock | `ink buy quote --vendor digikey --sku RC0603FR-0710KL --qty 25 --live --json` | CLI only |
| Quote a single storefront SKU | `ink buy quote --vendor wcp --sku WCP-0995 --qty 2 --live --json` | CLI only (offline: `ink_run` `{"operation": "buy.quote", "input": {"vendor": "wcp", "sku": "WCP-0995", "qty": 2}}`) |
| List all vendors (rungs, capabilities, auth) | `ink buy vendors [--json]` | `ink_run`: `{"operation": "buy.vendors", "input": {}}` |

When the bill of materials estimates a fabrication process, the order packet flags the affected part and keeps the estimate. Confirm the process in the model with an attribute such as `(attr process "cnc-mill")`. For a purchased part, set the supplier and SKU instead. Rebuild the bill of materials after editing the model.

Specify the sheet grade and thickness in millimetres. For example, 0.063 inches is 1.6002 mm. Ink checks the applicable positive or negative SendCutSend tolerance. Where no tolerance is published, Ink limits nominal rounding to the smaller of 3% of stock and 0.005 inches. A missing gauge or mismatched grade requires correction before a draft. For aluminum, specify the temper with the alloy, such as `5052-H32` or `6061-T6`. OSH Cut and SendCutSend require a matching temper when supplied. A material note can also specify the temper next to the alloy. Resolve conflicting grades or tempers before quoting the batch.

When you pass an Ink sheet to OSH Cut, `preflight` and `quote` read its native bend count before exporting. Select one body with `--target` in an assembly. An explicit `--bends` must agree with the design. For an external folded STEP, supply `--bends` and `--thickness-mm` (per part in a mixed manifest). Ink expects zero bends for external files without a design count. It only slices an Ink body after confirming it is flat.

### OSH Cut bends and cost

Start with a stocked, bendable gauge. For 0.063 in aluminum 5052-H32 use
1.6002 mm stock, 0.9906 mm inside radius and K = 0.4. Keep cuts in the
named sheet. Check the folded body before quoting the whole assembly.

```sh
ink check part.ink --brake-profile oshcut-5052
ink verify dfm part.ink --process sheet-metal --min-bend-radius 0.9906
ink buy preflight --vendor oshcut --file part.ink --material 5052 --thickness-mm 1.6002 --live --json
ink buy plan assembly.ink --live-vendor oshcut --json
```

- **Leave a straight edge parallel to each bend** for the backgauge, at least
  6.35 mm long and within 838.2 mm of the bend line. For equal corner radii,
  check `width - 2 × radius`. On 44 mm cheeks, 6.30 mm straight failed and
  6.35 mm passed. Leaving 8 mm gives margin. Local tooling checks do not
  establish gauging access.
- **Measure from the bend zone to the nearest cut edge** on the blank.
  Allow at least 2.5 thicknesses for holes and 4 for slots parallel to the bend.
  On this stock, 4 mm holes at gaps of 0.2, 2 and 4 mm drew reduced-support
  warnings. At the same gaps 4 × 32 mm vents along 104 mm bends failed.
  Both cleared live DFM at 6 mm. Keep the more conservative 6.4008 mm
  slot allowance for Ink. A quote alone cannot guarantee dimensional accuracy.
- **Check the second bend with the first wall in the way.** On a U with
  38 mm of flat web between bend zones, 38 mm straight legs passed and
  80 and 150 mm legs hit the brake. Try shortening the walls, widening
  the web or turning returns outward. Recheck the actual part and tooling.

Live Standard quotes on 2026-12-15, USD before shipping and tax, one of
each. Compare like lead times and re-quote after changes.

| Design decision | Observed order totals |
|---|---|
| Same vented hood blank, flat / one / two 90° bends | $18.04 / $34.47 / $38.46 |
| Two-bend hood plus four-bend motor mount with slotted feet | $83.18 separately, $70.91 together on the same stock |
| Change only the hood to 0.090 in 5052 with its bend geometry adjusted | $86.48 separately, $86.48 together |
| Deburr the two-bend 0.063 in hood | $40.24, up $1.78 |

Group compatible stock in one draft and compare the cart total. The first
bend cost more than the second here. Avoid extrapolating a per-bend rate.
Check Standby when timing permits ($54.50 for the same-stock pair).

### OSH Cut finishes and hole work

Check a powder-coated part without saving a draft.

```sh
ink buy preflight --vendor oshcut --file tray.step --bends 2 --material 5052 --thickness-mm 1.6002 --service powder --color "Ink Black" --live
```

Use these options with `preflight` or `quote`, or set `services` and `color` on individual manifest entries. Only a live quote creates a draft. Preflight checks the geometry and looks up stock and service availability. OSH Cut checks the configured part when it receives the draft.

- Pick one finish per part with `--service deburr`, `brushed`, `bead-blasting`, `tumbling`, `powder` or `none`. Ink blocks the batch if a finish conflicts with another or the selected sheet disallows it.
- For powder, supply an exact enabled color name or vendor code with `--color`. Omit the color on preflight to see the available choices in the error. Add `--service powder-clear-coat` or `--service powder-zinc-plated` as needed.
- For brushing, add `--service finish-grain:horizontal` or `finish-grain:vertical`. Set material grain separately with `--service grain:horizontal`, `grain:vertical` or `grain:none`.
- For tapping, countersinking and PEM insertion, use `--service "tap:M3 x 0.5"`, `--service countersink` or `--service pem:S-M3-1ZI`. Ink checks named taps against the thread catalog and named PEM parts against hardware listed for the sheet. A listing alone cannot establish that a particular hole fits. Open the private draft, select each hole, set its properties and recheck manufacturability there. Ink withholds pricing for the whole batch whenever a service still needs manual setup.

## PCB artwork

The JLCPCB handoff packages a board's `NAME-gerbers.zip` only when `NAME-fab-manifest.json`
(written by `ink pcb export`) ties it to that board: the compiled `NAME.circuit.json`, its contract,
its sources and every exported file must match the manifest's digests. Keep the build's
`NAME.board-summary.json` beside the circuit. Even with a saved BOM, missing or changed design
inputs, a failed export check or an outer or inner copper weight that disagrees with the export
block packaging. So does a manifest whose copper weight is there but is no positive number.
Rebuild and re-export older boards if their manifest lacks the contract file digest. A manifest
that lists no board source file first is refused the same way: without it nothing says where the
board's sources, or a contract beside them, are. `ink pcb export` is made from the saved build
itself, so a fresh `ink pcb build NAME.tsx && ink pcb export NAME.tsx` always matches.

The packet prints the copper weight used to screen trace and space (1 or 2 oz). It flags the
1 oz assumption when no weight was declared. If the export cannot confirm current limits,
check the routed board with `thermal.netCurrentsA` in its contract before ordering.

## Multi-part batches

`quote` and `preflight` take several parts at once and send them to the vendor as ONE request:

- `--file a.dxf --file b.dxf:3` — repeat `--file`; a trailing `:QTY` sets that file's quantity
  (a path that exists verbatim is never split). `--qty` is the default for the rest.
- `--dir ./panels` — every `.dxf`/`.step`/`.stp` (sheet, laser, CNC) or `.stl`/`.3mf` (3D print)
  directly inside the folder, sorted by name.
- `--manifest parts.json` — `[{"file": "lid.dxf", "qty": 2, "material": "6061 T6", "thickness_mm": 3.175}, ...]`
  or `{"parts": [...]}`; also `name`, `bends`, `services`, `color`, `process`, `dims`. Paths are
  relative to the manifest; unset fields use the flags.

OSH Cut and Fabworks (`batch-quote` in `ink buy vendors`) put every part in one draft cart / quote.
One order can include several stock selections and setup charges.
OSH Cut prices the cart as a whole, so items carry no fabricated per-part price; the note shows
the `Standard` headline and the cheapest lead time. Other vendors quote part by part and say so
(separate setup/minimum fees may apply); SendCutSend returns one upload bundle for all files.
`--sku`, `plan`, and `export` refuse part lists (exit 2).

`plan` and `export` accept either an `.ink` file (running `ink bom inspect` automatically and
subtracting items already on hand in the active Shop Profile), a saved `bom.json` file, or JSON on stdin (`--bom -`).
Reuse an export folder only if every previous cart will be replaced. If a cart would be left behind, Ink asks for a fresh folder and keeps the old files intact.
Buy requires a BOM `schema_version` string with three decimal components and major version 1
(for example, `1.0.0` or `1.2.3`). Regenerate older unversioned reports with `ink bom inspect --json`.
Older lists can give a part the order number of a different body with the same name. Buy holds
lines that used this lookup (`source_ref`) unless the list records that Ink read the body's own
definition (`source_ref_in_definition`). The saved number and full quantity stay visible for review.
Regenerate the list from the design with updated Ink before ordering those lines.
A part `ink bom` could not classify is in no handoff and no total, so a packet missing one says so
first: every view leads with `INCOMPLETE ORDER: N unclassified design line(s) (U units) excluded —
NOT in this order`, and the JSON `summary` carries `order_complete: false` with
`unclassified_parts` and `unclassified_units`. A successful export means the files were
written. An order says nothing of strength, wiring or motion, and says so: ask `ink check FILE --stage proof`.
Each line answers apart how it is had and what it costs. `source.how` is `order` (a shop and its number), `find` (a maker and
its number: any seller will do), `make` (a part whose process the design says) or `open` (held, or nothing says where it comes
from), with that in words in `source.say`; `order_cost` and `price_freshness` say what is known of the price.
`order_complete` describes design coverage only. `ready_to_order` is false for lines that are open, substitutions on hold,
unavailable stock, sheet parts to review and failed checks, whatever the prices. `ready_to_procure` also asks a firm price of every line.
While one has none, the sum is said to be of so many lines, and is not the machine's cost.
Solder joints, `(attr process "solder")`, are counted in `solder_joints`: you make them, and nothing is bought for them. Stock notes that could not be counted are advisory.
Review catalog snapshots, stock and final prices before checkout. Offline plan and export
accept repeatable `--param NAME=VALUE` when reading an Ink design.

Automatic routing sends sheet and laser-cut parts to OSH Cut only when the BOM says
`material_class` is `metal`. Other sheets go to SendCutSend. A missing class, including
in older BOMs, keeps that handoff offline. Regenerate the BOM to pick up the class.
For direct quotes and preflights without a BOM, give a metal designation such as
`5052-H32` or `6061-T6 aluminum`. Unrecognized stock gets an offline handoff.
An offline plan lists each part as needing a quote and makes no vendor calls.

Use `--vendor sendcutsend` to choose the shop explicitly. For a persistent choice, add
`- Fabrication vendor: SendCutSend` under Preferred Vendors & Shipping in your Shop Profile.
The last such line applies to the processes that shop handles. Other notes are free text.
An explicit `--vendor` takes priority, and `--no-bench` skips the profile. Craftcloud uses manual upload.

For a live quote from one shop, use `plan --live-vendor oshcut`. The full packet still
includes every vendor. Only the named shops go online, including for fallback checks.
Repeat the flag to include more shops or add `--live-catalog` for all catalog stores.
`--live` enables the entire order. Vendor selection leaves the routing above unchanged.

With `--live` or `plan --live-vendor oshcut` and the assembly's `.ink` source (the input, or a `bom.json`
whose `source_file` exists), `plan` / `export` slice only proven constant through-profiles to a
1:1 DXF (`ink slice --target <body> --axis <thin axis> --cut-only`), export other sheet parts with known gauge
and bend count to a verified STEP (`ink step export --target <body>`; its
receipt must say verified and name the file's SHA-256), and quote them all in ONE OSH Cut draft
cart: one order total with every lead time, each part its own line. OSH Cut's live DFM check runs
first on every part; any error, a bend count it did not detect as designed, or a 3D model it
unfolds differently refuses the whole cart (no draft is created, every part listed with its
finding). If Ink sees a native fold but cannot measure it, it skips the whole draft.
Give the sheet a named definition so Ink can read the bend count. Other non-metal
and CNC parts keep their existing routes. If any sheet export fails,
no draft is created. Unless you chose a shop explicitly, the whole batch falls back to
SendCutSend preflight with a warning, as it does when OSH Cut is down. The handoff marks missing exports and partial coverage.
Use `ink buy export assembly.ink --vendor sendcutsend --out packet --json` for a
persistent CAD bundle. The upload manifest lists each path and whether it exists.
Add `--in-house fdm` or repeat `--in-house` for other workshop processes to
exclude those lines before export. The summary lists their BOM IDs.
Saved reports must match the source, imports, target, parameters and evaluation
time used for export. Regenerate older reports before exporting CAD.

Read `workflow`, `credentials_required`, `readiness`, `holds` and `price_kind` on
each handoff. Only a vendor action can carry a draft or checkout URL. Shopify
carts omit unavailable and ambiguous variants. Review omitted SKUs before checkout.
West3D stays on catalog links because its public feed reuses SKUs across variants.
Slant 3D receives an STL only for an explicitly specified FDM process and material.
A quote ID alone gives no hosted checkout link.

With `--live` (or `--live-catalog`) and an available distributor, Rung 1 lines carrying a
manufacturer part number — `Unmatched Vendor` lines (Keystone `24383`, 3M `SJ5027`) and unpriced
lines a distributor also stocks (`alternate_suppliers`) — are priced live by exact MPN across all
configured distributors concurrently. The optimizer deterministically selects the lowest-cost
in-stock quote, surfaces cheaper higher price-break opportunities (when stock covers them) without
silently inflating requested quantities, normalizes currencies into USD and per-currency subtotals,
and reports runner-up quotes, catalog alternates, split-shipping vs vendor consolidation opportunities,
fabrication batch discounts, out-of-stock lines, and unquoted lines under `optimization` and
`summary`. A manufacturer number must match the distributor’s manufacturer-number field. If the BOM
also names the maker, that lookup requires an agreeing maker. A similar variant or a
same-numbered product from a different maker cannot supply the price or stock. Unresolved lines, and every line without an available distributor, keep their direct or search
links and stay unpriced; the Markdown items table shows `Unit`, `Order Cost` (`—` when unpriced),
and a `Buy` / `Search` / `Cart` link per line.

Buy ranks offers by parts cost for each line, excluding shipping. Consolidation suggestions
compare the added parts cost with a reference shipping charge for one avoided shipment.
They move whole vendor orders and can share a destination. Check actual shipping before checkout.

## Options

Every valued option takes `--flag value` or `--flag=value`:

| Option | Meaning |
|---|---|
| `--live` | Enable signed-in supplier checks, file uploads and draft carts |
| `--live-vendor NAME` | Enable live checks and CAD uploads for a specific vendor by name or adapter ID (plan only, repeatable) |
| `--live-catalog` | Enable live read-only catalog store calls (Shopify prices, stock, 1-click carts, product photos) without custom-fab uploads |
| `--bom FILE` | Read pre-computed `ink bom --json` from `FILE` or stdin (`-`) instead of re-evaluating `.ink` |
| `--units N` | Scale build for `N` units, forwarding to `ink bom` for `.ink` inputs or pack-accurately scaling a 1-unit saved `--bom` JSON without linearly multiplying packs. Omitted, a saved BOM keeps the count it was saved for (else `1`). An explicit `N`, even `1`, that differs from a saved BOM's count is refused, never ignored |
| `--refresh` | Request fresh results (live responses are never cached locally) |
| `--json` | Emit one JSON document on stdout (`command`, `passed`, `action`, payload, and `files` on export); `quote`/`preflight` add `auth_status` |
| `--report md\|html` | Emit a complete, self-contained, XSS-safe Build Procurement Packet (executive summary, per-vendor COTS breakdown with currency isolation, wire/ribbon harness cut-list & reel totals, and offline custom-fab schedule tagged `estimated: true`; prints to stdout on `plan` or writes `build-packet.<fmt>` on `export`) |
| `--out DIR` | Output directory for order-packet files (`export` requires `--out` and/or `--vendor-csv`; refused by read-only actions) |
| `--vendor-csv DIR` | Write per-vendor quick-order cart CSVs (`cart-mcmaster-carr.csv`, `cart-digikey.csv`, `cart-mouser.csv`, `cart-lcsc.csv`, `cart-<vendor>.csv`) into `DIR` (`export` only; refused by read-only actions) |
| `--in-house PROCESS` | Exclude a workshop process before CAD export (`plan`/`export`, repeatable: `fdm`, `sla`, `sls`, `mjf`, `cnc`, `sheet-metal`, `laser-cut`) |
| `--param NAME=VALUE` | Repeatable model parameter override for offline `plan`/`export` of an `.ink` file |
| `--bench PROFILE` / `--no-bench` | Choose a Shop Profile by `.md` path or ID, or skip it. A saved list keeps its stock deductions by default. Either flag replaces them for the whole batch. If the list lacks the cut lengths or purchase minimums needed to do this, run the command on the `.ink` design. |
| `--target NAME`, `--at-time S` | Select a target and evaluation time on an `.ink` design. For a saved BOM, each option you give must match a value recorded in the list. |
| `--pcb FILE`, `--auto-pcb` | Add or discover boards on an `.ink` design only (`--pcb` is repeatable for `.circuit.json`, `-bom.csv`, or `.tsx` sources). |
| `--skip-volume` | Skip volume integration in `ink bom`. A saved list keeps its existing measurements. |
| `--vendor NAME` | Override the shop for matching fabrication processes in plans and exports, or choose a vendor for `preflight` / `quote` (e.g. `oshcut`, `slant3d`, `ssgmfg`, `fabworks`, `digikey`, `mouser`, `sendcutsend`, `wcp`) |
| `--process KIND` | Custom process (`cnc`, `sheet-metal`, `laser-cut`, `tube-laser`, `fdm`, `sla`, `sls`, `mjf`, `multi-print`, `stamping`, `injection-molding`); defaults to the vendor's first |
| `--material MAT`, `--dims LxWxT`, `--thickness-mm T` | Geometry/material specs in mm for custom fabrication preflight & quoting |
| `--bends N`, `--min-hole-mm D`, `--min-edge-mm E`, `--min-bridge-mm B`, `--service S` | Feature & service checks for SendCutSend / OSH Cut |
| `--file PATH[:QTY]`, `--name NAME`, `--qty N`, `--color COLOR`, `--sku SKU` | CAD/STL/DXF/STEP (or `.ink`) file (repeatable), part name (single part), quantity, filament or OSH Cut powder color, or COTS SKU |
| `--dir DIR`, `--manifest FILE` | Quote a batch of parts from a folder or a JSON manifest (see Multi-part batches) |

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Success (all preflight checks passed or advisory-only) |
| `1` | Preflight failure (including a material the vendor does not make), signed out or supplier unavailable, BOM extraction failure, or network/write error |
| `2` | Usage or input error |
