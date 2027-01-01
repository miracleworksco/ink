<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://inkbuild.com/brand/header.svg?theme=dark">
  <img alt="ink" src="https://inkbuild.com/brand/header.svg?theme=light" width="240" height="160">
</picture>

**Ink is an open-source implicit CAD kernel and engineering design toolkit for agents.**

## CoreXY gantry

<img src="docs/media/corexy-gantry.webp" alt="Two belts moving a CoreXY toolhead" width="100%">

## Drives, gears and linkages

<img src="docs/media/chain-reducer.webp" alt="Cutaway of a 2:1 roller chain reducer" width="49%"> <img src="docs/media/cable-wrist.webp" alt="A cable-driven wrist lifting a steel weight" width="49%">

<img src="docs/media/planetary-clear.webp" alt="A 6:1 planetary gearhead turning under a clear cover" width="49%"> <img src="docs/media/strandbeest.webp" alt="Twelve legs driven by a single crankshaft" width="49%">

## Simulation

<img src="docs/media/bracket-stress.webp" alt="Von Mises stress under a 1,500 N pin load, deflection magnified 30×" width="49%"> <img src="docs/media/manifold-flow.webp" alt="Water speed through a four-outlet manifold" width="49%">

[FEA](../sim/docs/SIM.md) · [fluid flow](../sim/docs/FLOW.md) · [topology](../sim/docs/TOPOLOGY.md) · [dynamics](../sim/docs/DYNAMICS.md)

## Lattices and blends

<img src="docs/media/heat-exchanger.webp" alt="Two interlocking channels in a cutaway gyroid heat exchanger" width="49%"> <img src="docs/media/speaker-grille.webp" alt="Perforations spelling ink across a domed speaker grille" width="49%">

## Proven checks

<img src="docs/media/pick-and-place.webp" alt="The gripper carries a bearing over a 34 mm guard" width="49%"> <img src="docs/media/check-fail.webp" alt="A red ring marks the collision with the 52 mm guard at 4.5 seconds" width="49%">

## Electronics (powered by [tscircuit](https://github.com/tscircuit/tscircuit))

<img src="docs/media/electronics-pcb.webp" alt="LOLIN S2 Mini with USB-C and side buttons" width="49%"> <img src="docs/media/electronics-enclosure.webp" alt="The same board on standoffs in a cutaway enclosure" width="49%">

Install the optional [PCB plugin](../electronics/README.md) to build and check boards locally. Live supplier lookups need an Ink account.

## Try it

#### <img src="https://cdn.simpleicons.org/claude/D97757" width="18" height="18" align="absmiddle" alt=""> Claude Code

<!-- not run: changes client settings or builds the binary under test -->
```sh
claude mcp add --transport http ink https://ink.build/mcp
```

#### <picture><source media="(prefers-color-scheme: dark)" srcset="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.6.0/dark/openai.png"><img src="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.6.0/light/openai.png" width="18" height="18" align="absmiddle" alt=""></picture> Codex

<!-- not run: changes client settings or builds the binary under test -->
```sh
codex mcp add ink --url https://ink.build/mcp
```

#### Any other MCP client

<!-- not run: an address -->
```text
https://ink.build/mcp
```

For a local Windows x64 binary or headless drawing and STEP export, see
[Run locally](https://github.com/miracleworksco/ink#run-locally).
The [guide](docs/GUIDE.md#2-look) covers model measurements with
`ink describe` and local MCP.

## Build from source

Requires Rust 1.95 or newer.

| Workspace | Includes |
|---|---|
| [runtime](../runtime/README.md) | Full Ink CLI and MCP server with simulation, drawings, verification, purchasing and STEP |
| [kernel](.) | CAD kernel, `.ink` language, standard library, CLI and MCP server |
| [sim/](../sim/) | Everything in the kernel plus [simulation](../sim/README.md) |

<!-- not run: changes client settings or builds the binary under test -->
```sh
cargo build --release
cargo test
(cd ../sim && cargo build --release && ./cpu-test.sh)
(cd ../sim && ./gpu-test.sh)  # Vulkan or Metal
```

## More

- [Guide](docs/GUIDE.md)
- [Kernel examples](examples/), [demos](demos/) and [benchmarks](benchmarks/)
- [Simulation examples](../sim/examples/) and [benchmarks](../sim/benchmarks/)
- [What ink's answers promise](docs/CORE.md)
- [Facts, ratings and requirements](docs/CLAIMS.md)
- [What changed in each release](CHANGELOG.md)
- [Contributing](CONTRIBUTING.md)

## License

The [MIT License](LICENSE) applies to the source code only. It grants no rights to
the Ink, Ink Build, or Miracle Works names, trademarks, logos, icons, or
[brand artwork](TRADEMARKS.md).
