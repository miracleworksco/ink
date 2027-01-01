# Shop

`ink shop` keeps the user's **Shop Profile**: plain Markdown memory of their shop — machines, stock on hand,
preferred vendors, make/buy habits. One file per profile in `~/.ink/profiles/<id>.md`;
`~/.ink/active-profile` names the active one; a project's `.ink/shop.md` overrides it.
Nothing set up means an empty profile: zero noise, nothing written until the user saves.

```markdown
---
name: Home Garage
altitude: adaptive
capabilities: [3d-printer, hand-tools]
---

## Machines & Capabilities
- Bambu X1C (256 × 256 × 256 mm, 0.4 mm nozzle, PLA/PETG/TPU)

## On-Hand Stock & Hardware
- M3 SHCS assortment (6–20 mm) with nuts, washers, and brass heat-set inserts
```

The three frontmatter keys are the only schema (`altitude`: how much to explain, `adaptive`,
`guided` or `direct`); the body is freeform. Capability tags:
`3d-printer`, `laser`, `cnc-router`, `cnc-mill`, `sheet-metal`, `lathe`, `welder`,
`pcb-assembly`, `hand-tools` (any lowercase kebab tag reads).

| Step | CLI | Default MCP |
|---|---|---|
| Read the active profile | `ink shop read [--json]` | `ink_run`: `{"operation": "shop.read", "input": {}}` |
| List profiles / presets | `ink shop list`, `ink shop presets` | `ink_run`: `{"operation": "shop.presets", "input": {}}` (`shop.list` to list) |
| Start from a preset | `ink shop init frc-team [--as team-254] [--name NAME] [--force]` | `ink_write`: `{"operation": "shop.init", "input": {"args": "frc-team"}}` |
| Switch profile | `ink shop use team-254` | `ink_write`: `{"operation": "shop.use", "input": {"args": "team-254"}}` |
| Remember a fact | `ink shop remember Has a drill press --section "Machines & Capabilities"` | `ink_write`: `{"operation": "shop.remember", "input": {"note": "Has a drill press", "section": "Machines & Capabilities"}}` |
| Update frontmatter | `ink shop remember --add-capability laser --altitude direct --name "Garage"` | `ink_write`: `{"operation": "shop.remember", "input": {"add-capability": "laser", "altitude": "direct", "name": "Garage"}}` |

Under `--tools=full`, `shop_profile_read` and `shop_profile_remember` are tools of their own.
`ink bench` and the `bench.*` operations are old names of the same command: they still answer,
in the envelope they always had.

Presets: `home-maker`, `makerspace`, `frc-team`, `machine-shop`.

Resolution: `--profile ID|PATH` (or `--bench ID|PATH`), then `INK_SHOP_PROFILE`, then legacy
`INK_BENCH`, then the nearest `.ink/shop.md` above the working directory, then the active
profile. A legacy `~/.ink/bench.json` migrates once into `profiles/default.md` when no profile
exists yet, and stays on disk as a backup.

## When agents should use it

- **Before choosing processes, parts or fasteners:** read the profile once. Empty means
  nothing known yet: carry on, don't nag.
- **When the user mentions a lasting shop fact** ("we stock #10-32", "I have a laser"):
  `remember` it in one call, under the section it belongs to. It applies from the next session.

## BOM subtraction

`ink bom` checks the active profile (`--bench PROFILE` to pick one, `--no-bench` to skip) and
reads stock under explicit inventory headings such as On-Hand, Stock, Inventory or
On-Hand Stock & Hardware. A counted entry before any heading also works. Write one count of usable units per line, for example
`- 1 unopened S350 pair` or `- 4× Feetech STS3215 servos`. Use the SKU, MPN or numbered catalog member (at least
four characters), a quoted part name or a short name. Keep variant codes together.
For example, write `6003-2RS/C3`. Ink treats the space in `6003-2RS C3` as the end of the
part number and counts it toward a plain `6003-2RS`. A supplier SKU still counts when
another supplier wins on price if the catalog confirms the two offers are interchangeable. For a purchased kit count complete
kits. Keep loose members on a separate line. Unquantified entries, loose parts and generic
fastener assortments prompt a stock check and stay in the order.

The BOM keeps gross quantities. For partial coverage `on_bench.remaining` carries the
order after stock, including recalculated price breaks, packs and minimums. Vendor carts
and Buy use this remainder. `bench.need_to_order_cost_usd` is null unless all remaining
lines have USD costs. Check `known_order_subtotal_usd`, `unpriced_lines` and `non_usd_lines`.

## Exit codes & JSON

`0` ok, `1` the call failed. `--json` answers carry `ok`, `action`, and `path` where a profile was
written; an error is `{"ok": false, "error": {"message": ...}}`.
