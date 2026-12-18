# Showcase: a study on its model, in the viewer

Two parts whose simulation opens on them in the viewer: a stress study
(the simulation packages' finite cells, on the CPU) and a flow (its lattice Boltzmann, on
a GPU). Each file's claims say what the part is for; `ink require` decides
them, and the viewer draws one solved field. A picture alone cannot establish a claim.

| Model | Study | Answer |
|---|---|---|
| [gusset-bracket.ink](gusset-bracket.ink) | `hang`: 1500 N on the tip of a bolted 6061 bracket | bends 0.27 mm (claimed under 0.5); safety factor 2.2 (over 1.5), its peak 110 MPa under the gusset's nose: `ink require` estimates both, 7 s |
| [coolant-manifold.ink](coolant-manifold.ink) | `split`: 2000 mm³/s of water into four outlets | 496 to 505 mm³/s an outlet, 29 Pa at the supply; `ink flow`'s bands, 408 to 590 and 17.5 to 41.1, lie inside its claims (over 400, under 50 Pa); `ink require`, at half the cell size, leaves two of the five open |

The bracket study fixes the material around the four bolt holes and
distributes the load around the pin hole. The safety factor excludes the
3 mm support margin. Including it gives **1.055**, below the 1.5 target.
The ideal rigid fix introduces a stress singularity there, so the study
cannot establish safety at the mounting holes.
Bolt preload, fastener strength and pin contact are outside the model.

The manifold results are estimates. The solver warned about lattice
links crossing thin solid and links it could not classify at the walls
during the recorded run.
The flow band fits the targets. The five requirements solve at half the
cell size (0.2 mm), where the split is less even (492, 500, 519 and
488 mm³/s): `ink require` estimates that `share-1`, `share-2` and
`easy-to-pump` hold (23.5 Pa, 14.7 to 32.4), and leaves `share-3` (its
three grids move apart, so no grid error is read) and `share-4` (379 to
598 mm³/s, across the 400 bound) not settled.

Read 2026-12-16 on an RTX 3080: a flow solve 5.9 s (527 million cell
updates a second), `ink flow`'s band 63 s, the five claims 7 min 47 s,
the bracket's two 7 s. On the board's Radeon 610M the solve is 71 s and
the band 8 minutes; the claims were stopped there at 16 minutes.

## Native viewer

```sh
cargo run --release -- showcase/gusset-bracket.ink --solve hang --eye 250,-190,-95 --target 55,0,-15
cargo run --release -- showcase/coolant-manifold.ink --solve split --slice 0,0,0:0,0,-1    # speed on the cut through the bores
cargo run --release -- showcase/coolant-manifold.ink --solve split --ghost                  # streamlines through the block
cargo run --release -- showcase/coolant-manifold.ink --solve split --field pressure --slice 0,0,0:0,0,-1
```

`--snapshot OUT.png` writes the picture instead of opening a window, and
`--save-overlay OUT.inkv` keeps the solved field shown, to open again with
`--overlay OUT.inkv` (no solve) or in the browser.

## Browser (the WebGPU player)

The player's own page opens a scene with its overlays from the URL, as
an app embedding the player does through `setSimOverlays`:

```sh
cargo run --release --example export_scene -- showcase/gusset-bracket.ink web/public/bracket.inkb
cargo run --release -- showcase/gusset-bracket.ink --solve hang --save-overlay web/public/hang.inkv --snapshot /dev/null
(cd web && bun run dev)   # then /?scene=/bracket.inkb&overlay=/hang.inkv
```

`overlay` repeats (the last visible scalar is drawn); `slice=OX,OY,OZ:NX,NY,NZ`
and `ghost=1` are the native viewer's `--slice` and `--ghost`.
