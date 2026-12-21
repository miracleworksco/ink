# Research

Public alpha and beta experiments built on ink. Each folder here works and is
tested, and is published so you can run it, read it and build on it.

Nothing in `research/` is part of ink's stable surface:

- **Not hosted on Ink Cloud:** experiments are not available on Ink Cloud or
  the hosted Ink MCP server.
- **Not bundled in the default `ink` binary:** load an experiment explicitly
  from its folder (for example via `INK_PLUGINS`).
- **Experimental surface:** commands, file formats and results may change or
  be removed between releases, and nothing in `kernel/`, `sim/`, `viewport/`
  or `engine/` depends on them.

| Experiment | Stage | What it does |
| --- | --- | --- |
| [silicon/](silicon/README.md) | Public alpha | SKY130A analog and mixed-signal blocks, verified from schematic to extracted layout, with a Tiny Tapeout 2x2 tile that passes the upstream precheck |
