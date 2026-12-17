# Ink simulation

Solve for stress and deflection under load, or follow water through a manifold. Both solvers work directly from the design’s implicit geometry.

<img src="../kernel/docs/media/bracket-stress.webp" alt="The bracket bends under the pin load and springs back as stress subsides beneath the gusset tip" width="49%"> <img src="../kernel/docs/media/manifold-flow.webp" alt="Moving traces follow the flow from a tapered inlet bore into four branches" width="49%">

At 1,500 N the model predicts 0.27 mm of peak deflection. The animation magnifies the computed displacement 30×. Colour shows von Mises stress. In the cutaway, white traces follow the water through all four outlets. Colour shows speed in metres per second.

## Packages

Build this workspace for a single `ink` binary with the kernel and all simulation commands. The kernel can also be built independently.

| Crate | What it adds | Reference |
|---|---|---|
| ink-sim, on ink-fem | `(study ...)`: strength, stiffness, buckling, vibration and heat by the finite cell method on the field, no mesh; `ink solve`; study claims | [SIM.md](docs/SIM.md) |
| ink-topology | `(topology ...)`: a stiff layout within a volume budget; `ink topology` | [TOPOLOGY.md](docs/TOPOLOGY.md) |
| ink-flow, on ink-lbm | `(flow ...)`: incompressible flow and conjugate heat by lattice Boltzmann on the GPU (or CPU via lavapipe); `ink flow` | [FLOW.md](docs/FLOW.md) |
| ink-dynamics, with ink-carried | Gravity, actuator effort along a motion, reactions, modes, forward simulation; `ink effort` | [DYNAMICS.md](docs/DYNAMICS.md), [validation](docs/DYNAMICS-VALIDATION.md) |
| ink-effort | Dynamics as a tool for `(require ...)`: each actuator's peak torque or force, and its torque and speed across sampled moments of the motion so speed-dependent ratings are checked along it | [its crate docs](ink-effort/src/lib.rs) |
| ink-study | Studies as a tool for `(require ...)`: a part's peak stress and deflection under its loads, each with the band three grids give | [its crate docs](ink-study/src/lib.rs) |
| ink-ext | `ink`: the kernel's command line and MCP server with all of the above. No parts catalog: `ink parts` belongs to a distribution that ships one. | `ink spec` |

`ink require` answers a file's `(require ...)`s cheapest source first:
what the design states, then its parts' tables and formulas, then
ink-effort and ink-study, each started only for a fact nothing cheaper
settled. Each claim says how much of what it reads it covered (JSON, or
words with `--plain`).

## Build

<!-- not run: it builds the binary the tests run -->
```sh
cargo build --release          # target/release/ink
```

`target/release/ink spec` is the language reference, each package's after
the kernel's, and `ink mcp` serves it to an agent as the kernel's does.

## Try

Start with a bar on two supports, pressed at its middle
([examples/beam.ink](examples/beam.ink)). Is it stiff enough, and strong
enough? Its comments work both out by hand. It takes seconds on a laptop:

<!-- run -->
```sh
target/release/ink require examples/beam.ink
```

```json
{"requirements": [{"name": "stiff-enough", "verdict": "yes", "value": 2.94},
             {"name": "strong-enough", "verdict": "no", "value": 0.79}]}
```

The bar bends 2.94 mm, under the 4 allowed (by hand, 2.93), and its
safety factor is 0.79, under the 1.5 asked (by hand, 0.80). A claim holds
or fails only where three grids, each twice as coarse as the last, agree on
it; where they don't, it is `unknown`, with a `hint` saying what would
decide it. `ink solve examples/beam.ink` gives the whole solve: stress,
displacement, reactions and buckling factor.

[examples/](examples/) has a model for each package, among them:

- **Topology:** a bracket's layout ([layout.ink](examples/layout.ink),
  [topology.ink](examples/topology.ink)).
- **Dynamics:** an arm's motor torque ([arm.ink](examples/arm.ink)), a
  servo arm's efforts ([servo-arm-effort.ink](examples/servo-arm-effort.ink)),
  a forward simulation ([simulated-arm.ink](examples/simulated-arm.ink)).
- **Flow:** a bore's pressure drop ([pipe.ink](examples/pipe.ink)), a
  three-branch water manifold ([manifold.ink](examples/manifold.ink)).
- **Heat:** a heat sink under a fan, its film coefficient given
  ([heatsink.ink](examples/heatsink.ink)); heat over time
  ([transient.ink](examples/transient.ink)).
- **A hard case:** a lattice shelf ([shelf.ink](examples/shelf.ink)). On a
  part this intricate its claims are `unknown`, and say why.

[benchmarks/](benchmarks/) checks each package against hand calculations.

<!-- not run: an example -->
```sh
target/release/ink require examples/slider-loads.ink          # a carriage's loads and its motor's effort: all hold
target/release/ink solve examples/shelf.ink --study books-5kg  # a lattice shelf: minutes, warning what its cells miss
```

## Test

<!-- not run: minutes -->
```sh
./cpu-test.sh                  # every everyday CPU test
./cpu-test.sh --contract       # every target compiled, and the fast tests that pin what the kernel's measures give
./cpu-test.sh --slow           # plus the tests too slow for every change
./gpu-test.sh                  # full GPU flow test suite (ink-lbm, ink-flow, ink-ext flow)
```

## How far to trust it

Every answer says how it was found: a study's claim holds only where three
grids agree, and an estimate says it is one. Each reference says what its
package doesn't model and where its answers stop holding. Read it before
trusting a number for something that matters.
