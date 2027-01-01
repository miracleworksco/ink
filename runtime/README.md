# Ink Runtime

The unified `ink` binary combining the geometry kernel, simulation packages,
live 3D engine (`ink engine`), and built-in engineering tools (`verify`, `bom`,
`shop`, `buy`, `drawing`, `print`, and `step` when built with `--features step`).

## Build

From this directory:

```sh
cargo build --locked --profile fast --features step --bin ink
```

Then check the binary and its built-in tools:

```sh
./target/fast/ink --version
./target/fast/ink capabilities --json
```

## Local engineering and optional cloud services

- Geometry checks, verification, drawings, slicing, STEP interop, local/cached
  parts, BOM extraction, and offline purchase planning run locally with no
  account sign-in required.
- Live pricing, stock checks and quotes require your approval and an Ink
  account. For the CLI and MCP, set `INK_CLOUD_API_KEY` to an
  [Ink API key](https://inkbuild.com/account#keys).
  Use `ink buy plan assembly.ink --live-vendor oshcut` to request a quote
  from one shop. See the [buying guide](../plugins/buy/GUIDE.md) for what each
  live option sends. Vendor credentials stay on the server.
- The Ink Parts catalog is separately licensed and is not part of this source
  tree. Search [Ink Parts](https://ink.parts) with `ink parts`. Ink fetches
  missing `parts/...` imports and caches them. Set `INK_OFFLINE=1` to use
  local and cached parts only. To use a local catalog, point `INK_PATH` at its directory (or place
  `catalog/` beside the installed `ink` binary).

## Optional local plugins

The `ink pcb` (electronics) and `ink hw` (hardware-software contract) tools are
optional [Bun](https://bun.sh/) plugins rather than compiled-in Rust crates.
From this directory:

```sh
./target/fast/ink plugins install ../electronics
./target/fast/ink plugins install ../plugins/hw
```

Run `./target/fast/ink plugins list` to inspect built-in tools and installed external plugins.
