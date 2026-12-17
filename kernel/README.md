<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://ink.build/brand/header.svg?theme=dark">
  <img alt="ink" src="https://ink.build/brand/header.svg?theme=light" width="240" height="160">
</picture>

**Ink is an open-source implicit CAD kernel for AI agents.**

Describe a machine in words. Your agent can model it, check the full range of motion, estimate loads and export the parts to make.

## Machines in motion

The 1,157-part competition robot from Citrus Circuits, FRC Team 1678, rolls forward, unfolds its intake, tilts the shooter hood and raises the climber. On the OSH Cut CoreXY gantry, two motors drive one toolhead. Run them together to move along an axis, or turn just one to move diagonally.

<img src="docs/media/limestone-robot.webp" alt="The robot rolls forward as the intake and hopper extend, raises the shooter hood and climber, then stows them and rolls back" width="49%"> <img src="docs/media/corexy-gantry.webp" alt="Two timing belts move a blue toolhead in a triangle across the folded aluminium gantry" width="49%">

## Drives

A 48-link roller chain connects a 16-tooth sprocket to a 32-tooth sprocket, halving the output speed. In the wrist, a capstan winds in one steel tendon as it pays out the other. Ink checks that both cables keep their length through the full 100° swing.

<img src="docs/media/chain-reducer.webp" alt="Cutaway of a 2:1 chain reducer with a stepper motor and a bearing-supported output shaft" width="49%"> <img src="docs/media/cable-wrist.webp" alt="Two wire ropes turn over sheaves to pitch a wrist carrying a steel weight" width="49%">

## Simulation

How far does a bracket bend under 1,500 N? How does water split between four outlets? Meshless FEA and GPU fluid flow use the same implicit geometry as the design.

<img src="docs/media/bracket-stress.webp" alt="The bracket bends under the pin load and springs back as stress subsides beneath the gusset tip" width="49%"> <img src="docs/media/manifold-flow.webp" alt="Moving traces follow the flow from a tapered inlet bore into four branches" width="49%">

At 1,500 N the model predicts 0.27 mm of peak deflection. The animation magnifies the computed displacement 30×. Colour shows von Mises stress. In the cutaway, the white traces follow the water as it splits between outlets. Colour shows speed in metres per second.

Explore [buckling and vibration](../sim/docs/SIM.md), [conjugate heat transfer](../sim/docs/FLOW.md), [topology optimization](../sim/docs/TOPOLOGY.md) and [inverse dynamics](../sim/docs/DYNAMICS.md).

## Lattices and blends

Separate two streams with a single twisting wall, or vary thousands of holes to draw a pattern in metal.

<img src="docs/media/heat-exchanger.webp" alt="A gyroid heat exchanger cut open: two channels locked in one twisted wall" width="49%"> <img src="docs/media/speaker-grille.webp" alt="A speaker grille whose holes write ink" width="49%">

## Gears and linkages

Drive a planetary gearbox or trace the path of a walking linkage. Joints carry the motion from one part to the next.

<img src="docs/media/planetary-clear.webp" alt="A planetary gearbox turning in a clear housing" width="49%"> <img src="docs/media/strandbeest.webp" alt="A Strandbeest linkage walking" width="49%">

## Proven checks

Raise the guard and the gripper clips it. Ink can prove clearance over a continuous motion or show where and when a collision occurs. If the search runs out of time, the claim stays open.

<img src="docs/media/pick-and-place.webp" alt="A pick-and-place arm moving bearings over a guard" width="49%"> <img src="docs/media/check-fail.webp" alt="The same arm with a taller guard: the check finds where the gripper passes through it" width="49%">

## Making it

STL, 3MF and GLB meshes, and DXF outlines to cut; more formats are coming.
[Manufacturing checks](docs/IR.md#manufacturing-checks) (walls, gaps,
undercuts, overhangs, bridges, voids) are claims like any other, and
`ink print-check` gives fast advice for an FDM printer. Add `--print-check`
to `ink mesh` to check the triangles in each STL or 3MF as you export.

## Built for agents

- `ink mcp` serves a compact default set of MCP tools (or every command as a
  typed tool with `--tools=full`, or just two with `--tools=minimal`), and
  runs slow checks as cancellable tasks.
- `ink shop` keeps what an agent learns about your shop (machines, stock,
  vendors, what you make and what you buy) as plain Markdown it reads
  back next time.
- `ink doctor` checks an install in under a second, with a fix for each
  problem it finds.
- `ink plugins` manages `*.ink-plugin.json` manifests
  in `~/.ink/plugins/` to put their commands in `ink help`, `ink spec` and
  `ink mcp`.

## What's in the box

- `ink`: the command line and MCP server
- [Simulation packages](../sim/): studies, flow, topology and dynamics,
  in an `ink` built with them
- The `.ink` language and its standard library: gears, threads, belts,
  lattices, sheet metal and more
- [Examples](examples/), [demos](demos/) and [benchmarks](benchmarks/)
- [What ink's answers promise](docs/CORE.md)
- [Facts, ratings and requirements](docs/IR.md#facts-and-requirements): how a design asks
  whether its parts are within their ratings
- [What changed in each release](CHANGELOG.md)
- [Contributing](CONTRIBUTING.md)

## Try it

[ink.build](https://ink.build) runs ink and has over 36,000 real parts to
build with.

#### <img src="https://cdn.simpleicons.org/claude/D97757" width="18" height="18" align="absmiddle" alt=""> Claude Code

<!-- not run: it changes your agent's settings -->
```sh
claude mcp add --transport http ink https://ink.build/mcp
```

#### <picture><source media="(prefers-color-scheme: dark)" srcset="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.6.0/dark/openai.png"><img src="https://cdn.jsdelivr.net/npm/@lobehub/icons-static-png@2.6.0/light/openai.png" width="18" height="18" align="absmiddle" alt=""></picture> Codex

<!-- not run: it changes your agent's settings -->
```sh
codex mcp add ink --url https://ink.build/mcp
```

#### Any other MCP client

For clients that support remote sign-in, use this server URL.

<!-- not run: an address -->
```text
https://ink.build/mcp
```

Then ask your agent for a part. The [guide](docs/GUIDE.md) shows how to
direct it.

To run ink yourself instead, build it (Rust 1.95 or newer) and add
`target/release/ink mcp` to your agent as a local MCP server:

<!-- not run: it builds the binary the tests run -->
```sh
cargo build --release
```

For the simulation packages too, build simulation's `ink` instead
(`../sim/target/release/ink`):

<!-- not run: it builds the binary the tests run -->
```sh
cargo build --release --manifest-path ../sim/Cargo.toml
```

## License

The [MIT License](LICENSE) applies to the source code only. It grants no rights to
the Ink, Ink Build, or Miracle Works names, trademarks, logos, icons, or
[brand artwork](TRADEMARKS.md).
