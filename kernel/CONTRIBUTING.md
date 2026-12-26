# Contributing to ink

Each release updates `main` with a fresh export. Use a version tag to
reproduce a particular release.

## Run CI locally

From the repository root on Ubuntu with rustup and Python 3.11 or newer,
run the Linux checks with the oldest supported Rust version. CI also tests
the kernel on stable Rust and macOS.

```sh
(
  set -e
  rustup toolchain install 1.95 --profile minimal --component rustfmt,clippy
  export RUSTUP_TOOLCHAIN=1.95
  cd kernel
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo build --release
  cargo test
  benchmarks/run.sh
  cd ../sim
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  sudo apt-get update
  sudo apt-get install -y --no-install-recommends mesa-vulkan-drivers
  ./cpu-test.sh --quick
)
```

Run the commands below from `kernel/`.

## Build

```sh
cargo build --release              # target/release/ink
cargo build --profile fast         # target/fast/ink: release speed, quick to rebuild
```

## Layout

Each layer is its own crate, none depending on a layer above it
(docs/CORE.md):

- **ink-core**: what a shape is: the expression graph, interval
  arithmetic, values and derivatives.
- **ink-route**: where wires go: cables, ribbons and loose wires laid
  clear of what is in their way. Kept wires are keyed by its code and
  ink-core's alone, so it calls nothing else.
- **ink-kernel**: what can be known about it: one branch-and-bound search
  over space, params and time, plus meshing, measurement and queries.
- **ink-io**: STL, 3MF and GLB export, STL import as a field, PNG renders.
- **ink-lang** and **std/**: the `.ink` language and its standard
  library, written in ink.
- **ink-mma**: a gradient optimizer, for packages (sim's topology).
- **ink-claims**, **ink-formula** and **ink-ratings**: the facts, ratings
  and requirements core (docs/CLAIMS.md).
- **ink-wiring**: faults in a machine's wiring as a circuit, from its solved
  wiring alone: no geometry. It never says that a wiring is safe.
- **ink** bundles them as a library, with one package of its own (the
  printing and machining checks: thinnest wall, enclosed voids); **ink-cli** is the `ink` command and
  its MCP server.

The simulation packages are in `../sim/`, a workspace of their own built on
the kernel as a third party's would be: studies (**ink-sim**, **ink-study**, on
**ink-fem**), flow (**ink-flow**, on **ink-lbm** and **ink-gpu-readback**),
**ink-topology**, **ink-dynamics** (with **ink-carried** and **ink-effort**),
and **ink-ext**, an `ink` with them. `../sim/cpu-test.sh` runs their tests.

Also here: `examples/` (small focused models), `benchmarks/` (engineering
tasks with hand calculations) and `conformance/` (an independent reference
implementation of the field rules).

## Test

```sh
cargo test                         # the everyday suite
cargo test -p CRATE NAME           # one crate's tests whose names contain NAME, while you work
cargo fmt                          # the format (rustfmt.toml)
```

`scripts/test.sh` runs the everyday suite with the test binaries in
parallel. The public repository's CI also checks formatting, runs clippy
and builds the release binary on Linux and macOS.

A crate's tests are in that crate: unit tests beside the code, the
library's (source to answer) in crates/ink/tests, and the command line's
in crates/ink-cli/tests/cli, which run the `ink` binary cargo builds.
Their `models` test checks every model in examples/, demos/, benchmarks/
and tests/fixtures except the slow ones and any needing a package the build
lacks. A model passes when `ink check` gives no warnings and its claims
hold. Other expectations go in its file, a line each:

- a claim meant to fail: `; expect-status: NAME fails` (`fails estimate`
  where its answer has no accuracy);
- a warning: `; expect-warning: TEXT`.

A model's inputs (an STL it imports) are committed beside it.

Answers are cached in ~/.cache/ink, keyed by the question and the code of
the crates that computed it, so the first run after a change to those
crates recomputes them.

Run `benchmarks/run.sh` before a release and for changes named by a slow
test. It enables the `slow` feature to run ordinary and slow integration
tests together (including benchmarks and the guide's answers), then checks
the heavy models (`SLOW` in models.rs). Mark a slow test with
`#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for CHANGE")]`.

A test that reproduces a known wrong answer keeps a plain `#[ignore = "..."]`
with its reason, so both runs report it as ignored. To run one by name,
use its full test name from the output.

```sh
cargo test -p ink-cli --test cli -- --ignored --exact MODULE::TEST_NAME
```

## A good change

- Something that failed now works, with a test that would catch it
  breaking again.
- docs/IR.md (`ink spec`) says what to write and what an answer means,
  and changes with what it describes. A change's history goes in its
  commit message, validation numbers in benchmarks/, method in the code,
  an open problem in an issue.
- It deletes code where it can, and keeps what agents need.
- Its commit message says what now works.
