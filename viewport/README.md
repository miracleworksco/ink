# ink-viewport

ink's 3D viewport: a `.ink` model drawn by ray tracing a tree of boxes over
its surfaces, with real shadows, layered glass, and 16 jittered pictures
summed once the eye rests. Moving pictures are sized for 60 a second, or
the display's rate.

## How it draws

- **Still bodies** are fitted when they open: each box holds a small tree
  of planes and quadrics, solved along the ray, made in Rust from the
  kernel's formula. The formula is shortened box by box on the way down to
  half a millimetre (src/fit/cut.rs), by bounds that hold everywhere in the
  box and not at points of it (src/fit/model.rs).
- **Bodies that change with time, or read a grid of samples,** are marched
  against their own formula by one interpreter shader shared by every
  model. Their own compiled shader is made off the caller's thread and
  swapped in when ready. A formula too large for the interpreter's fast
  registers runs in a slower, wider set; the rest of the model stays fast.
- **A belt or a chain that moves** is drawn as what it is made of, as its
  drive says (std's `rigid-pieces`): teeth or links, and a belt's band as
  slabs on its runs and ring sectors on its wraps, each fitted once and
  placed (src/ink_open/pieces.rs). Only its path's own frames are kept over
  the motion; where each piece is on it is worked out for each picture
  (src/train.rs). It is one part still: picked and selected whole. A bundle
  tells its pieces and its path (src/bundle.rs `belts`), which the browser's
  player places alike (web/src/nav/belts.ts); a published one keeps it as
  one marched shape too, for older players.
- **A strand** (a wire that hangs, say) is drawn along arcs given as numbers for each pose
  (`OpenOptions::strands`, src/strands.rs; the wires a document's `(wiring ...)` hangs between parts that move
  are, by themselves, and follow a swept param too): always 64 short rods under one part, shorter where
  it bends more, shaded as the bend they stand for. It is lit, cut, picked and hidden as any part. Whoever
  gives the arcs works on threads of the strands' own. A frame waits up to 6 ms for the shape of its own pose, more seldom where that
  was in vain; else the last shape is carried between where its ends now are. While its pose changes what is drawn is
  what was had soon (4 ms); left alone, it is settled behind the frames and passes over to its rest in 0.15 s. Till then
  `strands_behind`, and the corner says settling. A
  snapshot and a video wait for it, or fail saying why. Its shape is an estimate, and the
  corner says so. The browser has no solver: a bundle
  has their centre lines along the timeline (`Hanging`), settled as it is opened, and web/src/nav/strands.ts places the rods between two of them.
- **A repeated shape** (std's `repeat-linear`, `repeat-polar`: n copies
  by a floor of the point's place) is taken a box at a time as the copy
  or two it is there (src/repeat.rs): fitted exactly, as its copies
  written out are, and marched across its seams by its copies' slope.
- **Looks** a field gives are run where the ray lands, for either kind.

## Fast to open, faster to save

A model shows at once, each still body by a stand-in: a coarse fit made in a
hundredth of the time, flat in the boxes it has no surface for
(`fit_pass::Fitting::stand_ins`). So a formula of any length is never marched
on the GPU for a picture that is replaced in seconds. The bodies are then
fitted in the background for as long as it takes, on threads that give way to
everything else: first those that put most of the picture right for their
work, from where the eye is. Each is kept as it is done, so nothing done is
lost however the model is closed, and shown a few at a time
(`Event::Refined`, the last with `fit_pending` 0), at least every two seconds.
Shaders are made once per process, not per model, and each body's boxes
are kept between opens, so a save that changes one body of an assembly refits
that body alone.

No shader is made while a picture waits for it. A scene's moving pictures have
passes of their own, made beside it as it is built (`Passes::make_moving`), and
are drawn by its resting ones till those are there. On a printer turned from
its first picture until it was fitted, on a machine new to its shaders (RTX
3080), the longest a picture took to come went from 1.3 s to 0.08 s
(`frames --refining`).

An open that waits for its fits (a snapshot, an export: `fit_in_background`
false) waits `fit_seconds` at most (600), and names what it then draws by
stand-ins (`ModelInfo::unfit`).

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
| picture at rest, from formulas (now with `fit: false` alone) | 9.8 ms | 18.7 ms |

A large model, on an RTX 3080 and 32 threads (1600 × 1000, release
build), 2026-12-23, before and after stand-ins, `sampled` fits, the
background fit without a limit and geometry in one buffer: a Voron printer, 238 bodies fitted, 1,250
placed, on a machine that has never drawn it.

| | before | after |
|---|---|---|
| first picture | 27.8 s | 5.0 s |
| most of its bodies fitted | 117 s: 107 | 6.6 s: 103; 20 s: 175 |
| shown fitted | 235 after 160 s, and no more | 24 s |
| its fits, all 32 threads: CPU | 3,040 s | 290 s |
| boxes left to their formulas | 1,286,000 | 76,000 |
| longest GPU submission of a first picture | 2.2 s | 0.2 s |
| playing at 60 Hz (`frames --play --submission pipelined`): pictures a second, share of the window each way | 28, 0.27 | 59, 0.38 |
| turned at 60 Hz (`frames --submission pipelined`): share of the window each way; at rest | | 1.00; 18 ms |

Opened again it is fitted in 2 s.

Its first picture since, on the same machine, from the process's start (2026-12-24):

| | a driver new to the shaders | shaders kept | opened again |
|---|---|---|---|
| the printer | 5.0 s, now 2.2 s | 3.8 s, now 1.9 s | 1.07 s, now 0.51 s |
| a CoreXY | 1.5 s, now 0.95 s | 0.66 s, now 0.57 s | 0.2 s |
| a five-part arm | 1.1 s, now 0.76 s | 0.16 s | 0.15 s |

(The first column is of a quiet machine, before a file was read ahead of its window, and the printer's second too; the
rest, of a busy one.) A small model saved is shown in 0.15 s, 0.68 s before: whoever reads a model wakes the window, and
a file is read 60 ms after it was last written.

To the picture given to a real window (Wayland, RTX 3080 at a load of 70 to 100 on 32 threads; medians of 3 to 5): the printer 6.2 s, 5.0 s
and 0.94 s, the CoreXY 2.0, 0.68 and 0.38 s, the arm 1.7, 0.42 and 0.42 s. `INK_OPEN_TIMING=1` has the viewer say when that was.

A first picture proves nothing and cuts its paints a tenth as finely, for the same colours, and its many bodies'
stand-ins are of 2,048 boxes, not 8,192: 0.65% of its pixels are off the fitted picture's by over 8 levels of 255 (0.3%
before). The shaders a model of still bodies wants are made while it is read (`lit::make_ahead`; a
painted one's only where they may be new to the driver, for the memory they hold), and it is read while
its window and GPU come (`Opening`). Opened again unchanged it is drawn from its bodies as they were packed for the GPU,
with no fit read (src/ink_open/kept.rs). Each build keeps its own; where it has
none yet, after an update, the last build's is shown and said to be, and nothing is answered from it. Every file it came
from read again and found the same, the engine takes it for the model: it is only loaded quietly behind, for edits to
come. The engine keeps
a model whose loose wires still settle too, as far as they are, and says so of it; at rest, they are not settled again. `open_times --first` times it, and `--pictures DIR` leaves both pictures to be compared.

### Kept between runs

What a body is fitted to, and its paint's cells and formula windows, are
kept on disk by what they are made from alone (`fitted-v12` names the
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
cargo run --release -- FILE.ink --snapshot OUT.png [--fit-seconds S] [--time S] [--focus PART] [--view iso|front|...|bottom] [--eye X,Y,Z] [--target X,Y,Z] [--fov DEG]
cargo run --release -- FILE.ink --video OUT.mp4 [AIM] [--to AIM]... [--orbit DEG] [--seconds S] [--sweep PARAM=FROM..TO] [--shot ...]... [--dissolve S] [--size WxH] [--fps N] [--samples N]
```

A snapshot is aimed in order: `--time`, then `--focus` frames a part path (matching
that part and its descendants), `--view` turns to a preset, then `--eye` / `--target`
(alias `--look-at`, mm, z up) and `--fov` (vertical degrees, 0.001 to 179) override the
landed camera. A target alone slides the view; an eye alone looks at the current target.
Along its foot a picture says what it does not show or only guesses ("Not shown: b5, b6"), and a
video's frames too; `--no-note` leaves that off, for a film.
The printed line ends with the camera (and `--time`, when animated) as flags, so a shot
can be repeated or nudged.

### Videos

`--video OUT.mp4` alone goes once round the model while its motion plays, framed to hold all
of it throughout: whole times through, for 12 s at least, so it plays in a loop. 1920 × 1080,
60 a second.

A film is shots, and a shot is a snapshot's aims (`--time`, `--focus`, `--view`, `--eye`, `--target`,
`--fov`): find each with `--snapshot`, and paste the flags it prints.

```sh
ink-viewport arm.ink --video arm.mp4 \
  --shot --orbit 60 \
  --shot --view front --time 2 --to --focus root/part --view iso --time 5 \
  --shot --sweep gripper=0..35..0 --seconds 4
```

| Flag | Of | |
|---|---|---|
| `--to` | a shot | the camera goes on to the aim after it, smoothly, through as many as there are; what an aim leaves out stays |
| `--orbit DEG` | a shot | the camera goes round its target, anticlockwise from above. Unset: 360 for a film of one shot, 40 for a shot among others, 0 where there is a `--to` |
| `--seconds S` | a shot | unset: as long as the motion takes between its first and last `--time`, else 6, or the whole motion for a film of one |
| `--sweep PARAM=A..B` | a shot | the param goes from A to B (or through more: `0..35..0`) in place of the motion, in its canonical unit |
| `--hide PART` | a shot | leaves out a part and all under it, a door say, again for each; a snapshot takes it too |
| `--shot` | the film | the next shot begins |
| `--dissolve S` | the film | from one shot to the next, 0.5; 0 cuts |
| `--size`, `--fps` | the film | |
| `--samples N` | the film | pictures summed for each frame, 1 to 16 (as a snapshot's); fewer is quicker and rougher |

The motion plays at its own speed, on the film's clock, so a dissolve is between two views of one
moment. An aim's `--time` is where it then is: between two aims' it goes evenly, and it stands
still between two that are the same.

Every frame is drawn as a snapshot is, at rest. The whole film is worked out first, so a part that is not
there, a sweep that is refused or a dissolve longer than its shot is an error before any frame is
drawn. The frames go to `ffmpeg` (H.264, bt709 colours on the sRGB curve, so a player shows them as the PNGs); where it is not installed, or the name has no extension, to a
folder of PNGs. The flags that dress a window (`--studio`, `--plain`, `--ghost`, `--slice`,
`--overlay`, `--solve`, `--select`) dress a snapshot and a video too.

| Input | Does |
|---|---|
| Drag | Orbit about the point under the cursor |
| Shift-drag, middle or right drag | Pan |
| Wheel, pinch | Zoom at the cursor |
| Shift-scroll (browser) | Pan |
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
cargo run --release --example open_times -- FILE.ink [FIND REPLACE] [--first] [--kept] [--pictures DIR] [--no-fit] [--fit-now] [--fit-grid N]
cargo run --release --example frames -- FILE.ink [--play] [--size WxH] [--look real|draft|draft-moving|plain] [--fps N] [--refining]
cargo run --release --example fit_times -- FILE.ink [GRID] [ROUNDS]
```

- `reload_times`: the CPU side of an open (open, scene, bundle) with the
  disk cache, then again, then with one edit; `INK_OPEN_TIMING` adds each
  phase's seconds and the process's CPU seconds.
- `open_times`: a cold open, a save that replaces FIND with REPLACE, and
  the picture at rest (the table above). `--first`: from the process's start to the first
  picture, and closing it then. `--kept`: with what the viewer keeps on disk.
- `frames`: a first open and a second (the shaders each made), then a
  drag's pictures (or its motion's, `--play`; `--submission pipelined` queues
  them as a window does) and those at rest, with the longest GPU submission.
  `--refining`: turned from the first picture until all is fitted, and how
  evenly the pictures came.
- `fit_times`: fitting alone, repeated: time, CPU, boxes, memory and a
  digest of what it made.
