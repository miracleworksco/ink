<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://ink.build/brand/header.svg?theme=dark">
  <img alt="ink" src="https://ink.build/brand/header.svg?theme=light" width="240" height="160">
</picture>

**Ink is an open-source implicit CAD kernel for AI agents.**

Describe a machine in words. Your agent can model it, check the full range of motion, estimate loads and export the parts to make.

[Ink 0.3.0](kernel/CHANGELOG.md#030) is the first release with GPU fluid flow, chain and belt drives, and the full simulation stack.

## Machines in motion

The 1,157-part competition robot from Citrus Circuits, FRC Team 1678, rolls forward, unfolds its intake, tilts the shooter hood and raises the climber. On the OSH Cut CoreXY gantry, two motors drive one toolhead. Run them together to move along an axis, or turn just one to move diagonally.

<img src="kernel/docs/media/limestone-robot.webp" alt="The robot rolls forward as the intake and hopper extend, raises the shooter hood and climber, then stows them and rolls back" width="49%"> <img src="kernel/docs/media/corexy-gantry.webp" alt="Two timing belts move a blue toolhead in a triangle across the folded aluminium gantry" width="49%">

## Drives

A 48-link roller chain connects a 16-tooth sprocket to a 32-tooth sprocket, halving the output speed. In the wrist, a capstan winds in one steel tendon as it pays out the other. Ink checks that both cables keep their length through the full 100° swing.

<img src="kernel/docs/media/chain-reducer.webp" alt="Cutaway of a 2:1 chain reducer with a stepper motor and a bearing-supported output shaft" width="49%"> <img src="kernel/docs/media/cable-wrist.webp" alt="Two wire ropes turn over sheaves to pitch a wrist carrying a steel weight" width="49%">

## Simulation

How far does a bracket bend under 1,500 N? How does water split between four outlets? Meshless FEA and GPU fluid flow use the same implicit geometry as the design.

<img src="kernel/docs/media/bracket-stress.webp" alt="The bracket bends under the pin load and springs back as stress subsides beneath the gusset tip" width="49%"> <img src="kernel/docs/media/manifold-flow.webp" alt="Moving traces follow the flow from a tapered inlet bore into four branches" width="49%">

At 1,500 N the model predicts 0.27 mm of peak deflection. The animation magnifies the computed displacement 30×. Colour shows von Mises stress. In the cutaway, the white traces follow the water as it splits between outlets. Colour shows speed in metres per second.

Explore [buckling and vibration](sim/docs/SIM.md), [conjugate heat transfer](sim/docs/FLOW.md), [topology optimization](sim/docs/TOPOLOGY.md) and [inverse dynamics](sim/docs/DYNAMICS.md).

## Electronics

Will a USB-C plug clear the enclosure? A 3D board model puts the connector, buttons and mounting holes in the same design as the case. Electronics and PCB design tools run on [ink.build](https://ink.build/) and are separate from the MIT-licensed kernel.

<img src="kernel/docs/media/electronics-pcb.webp" alt="A purple microcontroller board turns to show its USB-C port, push buttons, gold pads and antenna trace" width="100%">

## Lattices and blends

Separate two streams with a single twisting wall, or vary thousands of holes to draw a pattern in metal.

<img src="kernel/docs/media/heat-exchanger.webp" alt="A gyroid heat exchanger cut open: two channels locked in one twisted wall" width="49%"> <img src="kernel/docs/media/speaker-grille.webp" alt="A speaker grille whose holes write ink" width="49%">

## Gears and linkages

Drive a planetary gearbox or trace the path of a walking linkage. Joints carry the motion from one part to the next.

<img src="kernel/docs/media/planetary-clear.webp" alt="A planetary gearbox turning in a clear housing" width="49%"> <img src="kernel/docs/media/strandbeest.webp" alt="A Strandbeest linkage walking" width="49%">

## Proven checks

Raise the guard and the gripper clips it. Ink can prove clearance over a continuous motion or show where and when a collision occurs. If the search runs out of time, the claim stays open.

<img src="kernel/docs/media/pick-and-place.webp" alt="A pick-and-place arm moving bearings over a guard" width="49%"> <img src="kernel/docs/media/check-fail.webp" alt="The same arm with a taller guard: the check finds where the gripper passes through it" width="49%">

## Export

Export STL, 3MF and GLB meshes or DXF outlines for cutting. Run `ink print-check` to flag steep overhangs, floating islands and unbridged holes before printing.

## Built for agents

- `ink mcp` serves a compact default set of MCP tools (or every command as a typed tool with `--tools=full`, or just two with `--tools=minimal`), and runs slow checks as cancellable tasks.
- `ink shop` keeps what an agent learns about your shop (machines, stock, vendors, what you make and what you buy) as plain Markdown it reads back next time.
- `ink doctor` checks an install in under a second, with a fix for each problem it finds.
- `ink plugins` manages `*.ink-plugin.json` manifests in `~/.ink/plugins/` to put their commands in `ink help`, `ink spec` and `ink mcp`.

## Try it

[ink.build](https://ink.build) runs ink and has over 36,000 real parts to build with.

#### <img src="https://cdn.simpleicons.org/claude/D97757" width="18" height="18" align="absmiddle" alt=""> Claude Code

```sh
claude mcp add --transport http ink https://ink.build/mcp
```

#### <picture><source media="(prefers-color-scheme: dark)" srcset="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.6.0/dark/openai.png"><img src="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.6.0/light/openai.png" width="18" height="18" align="absmiddle" alt=""></picture> Codex

```sh
codex mcp add ink --url https://ink.build/mcp
```

#### Any other MCP client

For clients that support remote sign-in, use this server URL.

```text
https://ink.build/mcp
```

Then ask your agent for a part. The [guide](kernel/docs/GUIDE.md) shows how to direct it.

## Build from source

Requires Rust 1.95 or newer. Choose one of two Cargo workspaces.

| Folder | What's inside |
|---|---|
| [kernel/](kernel/) | The implicit CAD engine, the `.ink` language and standard library, and `ink` (CLI and MCP server). |
| [sim/](sim/) | Simulation packages built on the kernel (FEA studies, flow, topology optimization and dynamics) in one combined `ink` binary. [Sim README](sim/README.md). |

The hosted parts catalog and share links are separate from this release. For simulation, build the combined binary, put `sim/target/release` on your `PATH` and add `ink mcp` as a local MCP server.

```sh
(cd sim && cargo build --release)
```

Or build the kernel alone (`kernel/target/release/ink`):

```sh
(cd kernel && cargo build --release)
```

Run the kernel and simulation tests without a GPU:

```sh
(cd kernel && cargo test)
(cd sim && ./cpu-test.sh)
```

On a machine with a Vulkan or Metal GPU, also run `(cd sim && ./gpu-test.sh)`.

## More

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
