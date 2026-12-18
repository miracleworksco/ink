# ink-viewport

ink's 3D viewport: a `.ink` model drawn by ray tracing a tree of boxes over
its surfaces, with real shadows, layered glass, and 16 jittered pictures
summed once the eye rests. Moving pictures are sized for 60 a second, or
the display's rate.

## How it draws

- **Still bodies** are fitted when they open: each box holds a small tree
  of planes and quadrics, solved along the ray, made in Rust from the
  kernel's formula.
- **Bodies that change with time, or read a grid of samples,** are marched
  against their own formula by one interpreter shader shared by every
  model. Their own compiled shader is made off the caller's thread and
  swapped in when ready. A formula too large for the interpreter's fast
  registers runs in a slower, wider set; the rest of the model stays fast.
- **A repeated shape** (std's `repeat-linear`, `repeat-polar`: n copies
  by a floor of the point's place) is taken a box at a time as the copy
  or two it is there (src/repeat.rs): fitted exactly, as its copies
  written out are, and marched across its seams by its copies' slope.
- **Looks** a field gives are run where the ray lands, for either kind.

## Fast to open, faster to save

A model shows at once, drawn from its formulas; its still bodies are fitted
off the caller's thread and swapped in when done. Shaders are made once per
process, not per model, and each body's boxes are kept between opens, so a
save that changes one body of an assembly refits that body alone.

Measured on a Radeon 8060S desktop (1600 × 1000, release build),
2026-11-27:

| | a robot arm (16 bodies) | a CoreXY gantry (42 bodies) |
|---|---|---|
| cold open: first picture | 1.1 s | 1.7 s |
| cold open: shown fitted | 2.4 s | 7.9 s |
| a save that changes one body: shown | 0.18 s | 0.31 s |
| the same save: shown fitted | 0.48 s | 0.55 s |
| shaders made by a save | 0 | 0 |
| picture at rest, fitted | 3.3 ms | 5.8 ms |
| picture at rest, from formulas | 9.8 ms | 18.7 ms |

### Kept between runs

What a body is fitted to, and its paint's cells and formula windows, are
kept on disk by what they are made from alone (`fitted-v4` names the
fitter; a test pins its output, so a fitter that changes must change it),
never by the build, the machine or the folder. So a new build, a moved
project or another assembly placing the same part finds them. An open
reads, in order:

1. what this process kept;
2. the project's own, `.ink/cache/fits` in the nearest folder up from the
   file that has an `.ink/cache` (made by hand: `mkdir -p .ink/cache`),
   given all the open uses, so a project carries its custom parts' fits to
   another machine;
3. the user's, in `~/.cache/ink-viewport/fit-v2` (`INK_FIT_CACHE=0`: no
   disk at all);
4. a pack baked for a catalog, read only: `.fit-cache` beside the catalog's
   `parts`, or any folder in `INK_CATALOG_FIT_CACHE`.

```sh
cargo run --release --example prebake_fits -- PACK FILE.ink|DIR...            # bake
cargo run --release --example prebake_fits -- PACK FILE.ink|DIR... --verify   # what it holds of each
```

A part is baked at the scale most assemblies fit it at, each body its file
defines on its own too. Baked from the 80 catalog parts it imports,
a competition robot's pack (148 MB) holds 92 of its 318 fitted bodies: every catalog
part it places as it is; not the 8 made by a catalog function at its own
numbers (nut strips at a length, chain links), nor its 218 custom parts.

## Embedding

The library owns no window and no event loop. A host app (GPUI, egui,
winit, its own shell) gives it a wgpu device and a texture to draw into.
The crate's documentation (`cargo doc`, from src/lib.rs) is the API, with a
host loop that compiles as a test. To embed without winit:

```toml
ink-viewport = { path = "../viewport", default-features = false }
```

## Standalone

```sh
cargo run --release -- FILE.ink [--size WxH] [--scale S] [--no-vsync] [--fps N] [--plain] [--draft] [--draft-always]
cargo run --release -- FILE.ink --snapshot OUT.png [--time S] [--focus PART] [--view iso|front|...|bottom] [--eye X,Y,Z] [--target X,Y,Z] [--fov DEG]
```

A snapshot is aimed in order: `--time`, then `--focus` frames a part path (matching
that part and its descendants), `--view` turns to a preset, then `--eye` / `--target`
(alias `--look-at`, mm, z up) and `--fov` (vertical degrees, 0.001 to 179) override the
landed camera. A target alone slides the view; an eye alone looks at the current target.
The printed line ends with the camera (and `--time`, when animated) as flags, so a shot
can be repeated or nudged.

| Input | Does |
|---|---|
| Drag | Orbit about the point under the cursor |
| Shift-drag, middle or right drag | Pan |
| Wheel, pinch | Zoom at the cursor |
| Click / Esc | Select a part / let it go (Esc with nothing selected quits, as Q does) |
| F / H | Fit / return home |
| L | Toggle plain and real |
| M | Cycle real → draft while moving → draft always |
| Space | Play the motion |
| G | Switch between sampled and proved formulas |

A 3D mouse (SpaceMouse) moves the camera too.

`--solve [NAME]` runs a study or flow of the file and draws its field on the
model ([SIM_OVERLAY.md](SIM_OVERLAY.md)); [showcase/](showcase/README.md) has
two to try, native and in the browser.

## Measuring

```sh
INK_OPEN_TIMING=1 cargo run --release --example reload_times -- FILE.ink [EDITED.ink FIND REPLACE]
cargo run --release --example open_times -- FILE.ink [FIND REPLACE] [--no-fit] [--fit-now] [--fit-grid N]
cargo run --release --example frames -- FILE.ink [--size WxH] [--look real|draft|draft-moving|plain] [--fps N]
cargo run --release --example fit_times -- FILE.ink [GRID] [ROUNDS]
```

- `reload_times`: the CPU side of an open (open, scene, bundle) with the
  disk cache, then again, then with one edit; `INK_OPEN_TIMING` adds each
  phase's seconds and the process's CPU seconds.
- `open_times`: a cold open, a save that replaces FIND with REPLACE, and
  the picture at rest (the table above).
- `frames`: a first open and a second (the shaders each made), then a
  drag's pictures and those at rest.
- `fit_times`: fitting alone, repeated: time, CPU, boxes, memory and a
  digest of what it made.
