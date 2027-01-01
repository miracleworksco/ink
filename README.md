<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://inkbuild.com/brand/header.svg?theme=dark">
  <img alt="ink" src="https://inkbuild.com/brand/header.svg?theme=light" width="240" height="160">
</picture>

**Ink is an open-source implicit CAD kernel and engineering design toolkit for agents.**

## CoreXY gantry

<img src="kernel/docs/media/corexy-gantry.webp" alt="Two belts moving a CoreXY toolhead" width="100%">

## Drives, gears and linkages

<img src="kernel/docs/media/chain-reducer.webp" alt="Cutaway of a 2:1 roller chain reducer" width="49%"> <img src="kernel/docs/media/cable-wrist.webp" alt="A cable-driven wrist lifting a steel weight" width="49%">

<img src="kernel/docs/media/planetary-clear.webp" alt="A 6:1 planetary gearhead turning under a clear cover" width="49%"> <img src="kernel/docs/media/strandbeest.webp" alt="Twelve legs driven by a single crankshaft" width="49%">

## Simulation

<img src="kernel/docs/media/bracket-stress.webp" alt="Von Mises stress under a 1,500 N pin load, deflection magnified 30×" width="49%"> <img src="kernel/docs/media/manifold-flow.webp" alt="Water speed through a four-outlet manifold" width="49%">

[FEA](sim/docs/SIM.md) · [fluid flow](sim/docs/FLOW.md) · [topology](sim/docs/TOPOLOGY.md) · [dynamics](sim/docs/DYNAMICS.md)

## Lattices and blends

<img src="kernel/docs/media/heat-exchanger.webp" alt="Two interlocking channels in a cutaway gyroid heat exchanger" width="49%"> <img src="kernel/docs/media/speaker-grille.webp" alt="Perforations spelling ink across a domed speaker grille" width="49%">

## Proven checks

<img src="kernel/docs/media/pick-and-place.webp" alt="The gripper carries a bearing over a 34 mm guard" width="49%"> <img src="kernel/docs/media/check-fail.webp" alt="A red ring marks the collision with the 52 mm guard at 4.5 seconds" width="49%">

## Electronics (powered by [tscircuit](https://github.com/tscircuit/tscircuit))

<img src="kernel/docs/media/electronics-pcb.webp" alt="LOLIN S2 Mini with USB-C and side buttons" width="49%"> <img src="kernel/docs/media/electronics-enclosure.webp" alt="The same board on standoffs in a cutaway enclosure" width="49%">

Build and check [circuit boards](electronics/README.md) locally with `ink pcb`.
Use [`ink hw`](plugins/hw/GUIDE.md) to generate firmware bindings and check pin
assignments against the design. Both are optional [Bun](https://bun.sh/) plugins.
With Bun 1.4.5 and `ink` on your path, run these commands from the repository root.

```sh
ink plugins install ./electronics
ink plugins install ./plugins/hw
```

The first installation downloads the pinned packages. With `INK_OFFLINE=1`, Bun
uses only its local cache. Board builds work without an Ink account. Live supplier lookups use an
[Ink API key](https://inkbuild.com/account#keys).

## Try it

#### <img src="https://cdn.simpleicons.org/claude/D97757" width="18" height="18" align="absmiddle" alt=""> Claude Code

```sh
claude mcp add --transport http ink https://ink.build/mcp
```

#### <picture><source media="(prefers-color-scheme: dark)" srcset="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.6.0/dark/openai.png"><img src="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.6.0/light/openai.png" width="18" height="18" align="absmiddle" alt=""></picture> Codex

```sh
codex mcp add ink --url https://ink.build/mcp
```

#### Any other MCP client

```text
https://ink.build/mcp
```

## Run locally

One `ink` executable carries the full open-source runtime: the CAD kernel,
simulation packages, viewer engine (`ink engine`), verification (`ink verify`),
bills of materials (`ink bom`), local purchasing (`ink buy`), dimensioned
drawings (`ink drawing`), 3D printing (`ink print`), STEP import/export
(`ink step`), parts client (`ink parts`), share packaging (`ink share`), and
the local stdio MCP server (`ink mcp`). All local engineering works offline
and signed out.

On Windows x64, get `ink-windows-x86_64.zip` and its `.sha256` file from the
same [release](https://github.com/miracleworksco/ink/releases). Compare
`Get-FileHash .\ink-windows-x86_64.zip` with the published checksum, then
extract the zip (unsigned executable plus `LICENSE` and `plugins/step/`
Apache-2.0 license and notices). Run `.\ink.exe --version` (expect
`ink-runtime X.Y.Z share N +step (kernel ink X.Y.Z)`) and
`.\ink.exe capabilities --json` to inspect the installed surface.

For measurements and file requirements, run `ink describe model.ink` (add
`--contacts` for pairwise clearances). For a picture use
`ink render model.ink --out model.png` or `ink_render` over MCP. For
dimensioned PDF/PNG sheets and STEP export:

```sh
ink drawing part.ink --out sheets --dpi 300 --projection first --json
ink step export part.ink --out part.step
```

Over local stdio MCP (`ink mcp`), call `ink_run` with
`{"operation":"describe","input":{"file":"model.ink"}}` and `ink_write` with
`{"operation":"drawing","input":{"file":"part.ink","out":"sheets","dpi":300,"projection":"first"}}`
or `{"operation":"step.export","input":{"file":"part.ink","args":"part.step"}}`.
Read the [guide](kernel/docs/GUIDE.md#2-look) for scope and uncertainty.

This open-source repository does not include the parts catalog dataset or direct
vendor integrations. Search [Ink Parts](https://ink.parts) with `ink parts`.
Ink downloads and caches missing `parts/...` imports. Catalog downloads carry
a separate `LICENSE.txt` notice and follow the
[Ink terms](https://inkbuild.com/terms). Set `INK_OFFLINE=1` to use only local
or cached parts and block network calls. Local purchasing (`ink buy plan`)
works offline without an account; explicit live supplier actions authenticate
to Ink Cloud with `INK_CLOUD_API_KEY`.

## Build from source

Requires Rust 1.95 or newer, [Bun](https://bun.sh/) (for the WebGPU player in
`viewport/web/`), and a Vulkan or Metal GPU (for `sim/gpu-test.sh` and the 3D
viewer).

Build the canonical full `ink` runtime (including STEP) from the repository root:

```sh
cargo build --manifest-path runtime/Cargo.toml --locked --release --features step --bin ink
```

This produces `runtime/target/release/ink` (`runtime\target\release\ink.exe` on
Windows).

| Folder | Includes |
|---|---|
| [runtime/](runtime/) | Canonical full `ink` binary (`ink-runtime`) with STEP, engine and capability tools |
| [kernel/](kernel/) | CAD kernel, `.ink` language, standard library, CLI and MCP server |
| [sim/](sim/) | Everything in the kernel plus [simulation](sim/README.md) |
| [viewport/](viewport/) | The 3D viewer: a wgpu renderer of `.ink` models and its [WebGPU player](viewport/web/) |
| [app/](app/) | Standalone `ink-engine` live engine workspace and schema |
| [plugins/](plugins/) | Built-in capability crates (`verify`, `bom`, `buy`, `drawings`, `slicer`, `step`) and command manifests |

```sh
cargo test --manifest-path runtime/Cargo.toml --locked --workspace --features step
(cd kernel && cargo build --release && cargo test)
(cd sim && cargo build --release && ./cpu-test.sh)
(cd sim && ./gpu-test.sh)  # Vulkan or Metal
(cd viewport && cargo build --release && cargo run --release -- ../kernel/examples/phone-stand.ink)
(cd viewport/web && bun install && bun run build)
(cd app && cargo test --locked)
```

## More

- [Guide](kernel/docs/GUIDE.md)
- [Kernel examples](kernel/examples/), [demos](kernel/demos/) and [benchmarks](kernel/benchmarks/)
- [Simulation examples](sim/examples/) and [benchmarks](sim/benchmarks/)
- [What ink's answers promise](kernel/docs/CORE.md)
- [Facts, ratings and requirements](kernel/docs/CLAIMS.md)
- [What changed in each release](kernel/CHANGELOG.md)
- [Contributing](kernel/CONTRIBUTING.md)

## License

Third-party names and logos belong to their respective owners. Their use in
Ink identifies products and suppliers and does not imply endorsement.

Except for `plugins/step/`, the source code in this repository is licensed under
the [MIT License](LICENSE). The STEP integration crate (`ink-step` under
`plugins/step/`) is licensed under the Apache License, Version 2.0, and uses
[SolidCore](https://github.com/tangency-labs/solidcore) (an Apache-2.0 Rust port
of the SMLib and SM_API components of NVIDIA USD BRep). The Apache-2.0 license
text and upstream notices for STEP travel in
[plugins/step/LICENSE](plugins/step/LICENSE),
[plugins/step/NOTICE](plugins/step/NOTICE), and
[plugins/step/ATTRIBUTION.md](plugins/step/ATTRIBUTION.md).

These licenses apply to the source code only. They grant no rights to
the Ink, Ink Build, or Miracle Works names, trademarks, logos, icons, or
[brand artwork](kernel/TRADEMARKS.md).
