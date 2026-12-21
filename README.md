<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://inkbuild.com/brand/header.svg?theme=dark">
  <img alt="ink" src="https://inkbuild.com/brand/header.svg?theme=light" width="240" height="160">
</picture>

**Ink is an open-source implicit CAD kernel and engineering design toolkit for agents.**

## Machines in motion

<img src="kernel/docs/media/limestone-robot.webp" alt="Citrus Circuits Team 1678 competition robot deploying its intake and climber" width="49%"> <img src="kernel/docs/media/corexy-gantry.webp" alt="Two belts moving a CoreXY toolhead" width="49%">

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

Electronics tools run on [inkbuild.com](https://inkbuild.com/) separately from the MIT-licensed kernel.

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

## Build from source

Requires Rust 1.95 or newer, [Bun](https://bun.sh/) (for the WebGPU player in `viewport/web/`), and a Vulkan or Metal GPU (for `sim/gpu-test.sh` and the 3D viewer).

| Workspace | Includes |
|---|---|
| [kernel/](kernel/) | CAD kernel, `.ink` language, standard library, CLI and MCP server |
| [sim/](sim/) | Everything in the kernel plus [simulation](sim/README.md) |
| [viewport/](viewport/) | The 3D viewer: a wgpu renderer of `.ink` models and its [WebGPU player](viewport/web/) |
| [engine/](engine/) | Everything in sim plus `ink engine`, the live engine that serves the viewer |

```sh
(cd kernel && cargo build --release && cargo test)
(cd sim && cargo build --release && ./cpu-test.sh)
(cd sim && ./gpu-test.sh)  # Vulkan or Metal
(cd viewport && cargo build --release && cargo run --release -- ../kernel/examples/phone-stand.ink)
(cd viewport/web && bun install && bun run build)
(cd engine && cargo build --release && cargo test)  # the full ink: target/release/ink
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

The [MIT License](LICENSE) applies to the source code only. It grants no rights to
the Ink, Ink Build, or Miracle Works names, trademarks, logos, icons, or
[brand artwork](kernel/TRADEMARKS.md).
