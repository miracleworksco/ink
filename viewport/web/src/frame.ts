// How a frame is encoded and scheduled: its compute work in one compute pass (`FrameEncoder`), its
// rows in bands the GPU watchdogs time, and a resting frame's check that left no pixel unfinished
// (`checkBands`).

import type { Pass, Passes, VeilFill } from './shader_plan';
import type { GpuTimer } from './timer';
import { F_BIN_ARGS, F_GROUP_ARGS, F_LIVE_ARGS, F_MARCH_ARGS, F_NORM_ARGS, F_PAINT_ARGS, F_SETTLE_ARGS, F_SHEETS_ARGS, F_WALK_ARGS, FORMULA_CTL_BYTES, LEFT_BYTES, LEFT_PAINTED, LIVE_LAYERS, FORMULA_ROUNDS, MOST_FORMULA_ROUNDS } from './layout';

/**
 * The interpreter's first picture is left as it is this long for the compiled passes' to take its place, which most
 * models' do. Then it is sharpened as it is: a wired printer's compiled passes took 31 s of a new browser profile (2026-12).
 */
export const PREVIEW_HELD_MS = 1000;
/**
 * While a picture moves, a background shader that took longer than `READ_FREE_MS` to read is followed by three times the rest
 * of it without another: a browser reads one on the thread that sends its pictures, some 0.3 ms a thousand characters. A
 * wired printer's eight of 420,000, back to back, held its first second to 2 to 12 pictures of 4 ms each. Not where a
 * picture takes the GPU `READ_BESIDE_MS`: it waits for what they make. (Under it are a card's first, still at its idle clock.)
 * Nor where all are read in less: an M4 drew 47 in that second, and apart they only made the sharp picture later.
 */
export const READ_FREE_MS = 50;
export const READ_BESIDE_MS = 40;
/** How long nothing has moved when shaders are made that no picture waits for (`atRest`). */
export const AT_REST_MS = 1000;
/** A model turned by hand without a stop is shown its next version after this long all the same. */
export const LEFT_OLD_MS = 10_000;

/** Samples a resting picture accumulates. */
export const REST_SAMPLES = 16;
/** A resting picture whose samples each take longer than this is too heavy to refine: it is left at its second, with no native tiles. */
export const TOO_HEAVY_MS = 500;
/**
 * The instances a model needs for its resting samples to walk the picture before's hit and
 * blocker first (reproj_seed.wgsl): a 1,155-body robot's rest 5-13% sooner; under 400 (a CoreXY
 * gantry, a PC test bench) the guesses cost what they save.
 */
export const REST_SEED_INSTANCES = 1000;
/** A picture this soon after the last move is still a moving one. */
export const SETTLE_DELAY_MS = 110;
/**
 * Moving frames on the GPU at once. With one, each frame waited for the last to be reported done
 * before it was sent (the GPU idle meanwhile: a 1,155-body robot, RTX 3080, 8.6 ms of GPU work a frame
 * at 42 frames a second); with two, the GPU is fed while the browser reports, a frame later at most.
 */
export const MOVING_IN_FLIGHT = 2;
/**
 * Resting samples faster than this (ms) pipeline 2-in-flight like moving frames to hide Dawn/rAF
 * round-trip stalls; heavier frames stay at 1-in-flight so pointer drags never queue behind two.
 */
export const REST_PIPELINE_MAX_MS = 40;
/** Background pipelines compiled at once across loads (two dozen large ones at once spike driver memory). */
export const COMPILE_BATCH = 8;
/** Boxes marched by the interpreter, more than which are drawn in bands from the first. */
export const BANDED_BOXES = 80_000;
// Row bands: each band is a command buffer of its own, the unit the GPU watchdogs time
// (macOS and Windows reset a GPU at about 2 s). Bands are as tall as the last frame's
// slowest band's time per pixel predicts to take BAND_MS (at most what fcap holds; at
// least MIN_BAND_ROWS unless a band passed WATCHDOG_BAND_MS); a frame whose bands ran near
// that waits for each before the next, so the next band can shrink within the frame.
// (Halving rows on a 60 ms band once cut a 1,155-body robot into 75 bands of 16 rows: thousands of
// tiny dependent dispatches a frame, the GPU idle at 10-20% and clocked down to 210 MHz.)
export const BAND_MS = 350;
export const WATCHDOG_BAND_MS = 600;
const MIN_BAND_ROWS = 64;
const FIRST_BAND_ROWS = 128; // (a model's first frame, its cost unknown)
// Formula rounds a rest picture starts from; one that leaves pixels unfinished jumps to
// FORMULA_ROUNDS in a single retry (splitting bands where fbox overflowed), then to twice as
// many for as long as rays are on their way (`moreRounds`), while a settled frame adapts rounds
// to what the GPU actually used (fatom[F_USED]).
export const FIRST_FORMULA_ROUNDS = 3;
/** Bands whose unfinished/used stats a frame reads back (16 B/band). */
export const STAT_BANDS = 1024;
/** The most of `gbuf` read back at once to name the parts a view waits on (`findUndrawn`). */
export const UNDRAWN_READ_BYTES = 1 << 24;
/** Moving frames the eye may run FORMULA_ROUNDS after one left pixels unfinished (`movingOverflowHold`). */
export const MOVING_OVERFLOW_HOLD = 30;
/** 2.3M px cap per pass (<= 74 MiB gbuf; settled 5K tiles into native hiResTex). */
export const MAX_INTERNAL_PIXELS = 2_304_000;
/** A band split where fbox overflowed is halved down to this many rows, so each half gets the full box pool. */
const MIN_OVERFLOW_CHILD_ROWS = 8;

/** A band's rows, from the last frame's time a pixel (`pxMs`, 0: none yet) within `capRows` (`watchdog`: a band passed WATCHDOG_BAND_MS). */
export function bandRowsFor(pxMs: number, w: number, capRows: number, watchdog: boolean): number {
  const least = watchdog ? 16 : MIN_BAND_ROWS;
  return Math.min(capRows, pxMs > 0 ? Math.max(least, Math.floor(BAND_MS / (pxMs * w))) : FIRST_BAND_ROWS);
}

/** The rounds a band is drawn again with where rays were still on their way after `rounds`. */
export function moreRounds(rounds: number): number {
  return rounds < FORMULA_ROUNDS ? FORMULA_ROUNDS : Math.min(MOST_FORMULA_ROUNDS, 2 * rounds);
}

/**
 * The bands to draw again with `rounds`, twice those before at most, where the last took `rowMs` a row: each cut to take
 * about `BAND_MS`, as one submission too long resets a slow GPU. (A round walks past every box marched before it, so
 * twice the rounds are up to four times the work.)
 */
export function cutForRounds(bands: [number, number][], rowMs: number): [number, number][] {
  const most = Math.max(16, Math.floor(BAND_MS / Math.max(4 * rowMs, 1e-6)));
  return bands.flatMap(([y0, rows]) =>
    Array.from({ length: Math.ceil(rows / most) }, (_, k): [number, number] => [y0 + k * most, Math.min(most, rows - k * most)]),
  );
}

/**
 * What a resting frame's bands left (`left`: each band's [eyeUnfin, lampUnfin, eyeUsed, lampUsed],
 * the used words' top bit an fbox overflow, and one more than the rounds run where rays were still
 * on their way), drawn with `eyeRounds` and `lampRounds`: the bands finished's most rounds used; whether to run
 * more (`moreRounds`: each passes a box a ray at least, so they end; none helps a ray that was refused)
 * (`bumpEye`, `bumpLamp`); and the bands to draw again (`retry`): each unfinished one, halved where
 * fbox overflowed (`halves`), and without a bump only those halved, the rest `dropped`.
 */
export function checkBands(left: Uint32Array, bands: [number, number][], eyeRounds: number, lampRounds: number) {
  const eyeUnfin = (b: number) => left[4 * b] > 0;
  const lampUnfin = (b: number) => left[4 * b + 1] > left[4 * b];
  const overflowed = (b: number) => ((left[4 * b + 2] | left[4 * b + 3]) & 0x80000000) !== 0;
  const unfinished: number[] = [];
  let eyeUsed = 0;
  let lampUsed = 0;
  for (let b = 0; b < bands.length; b++) {
    if (eyeUnfin(b) || lampUnfin(b)) {
      unfinished.push(b);
    } else {
      eyeUsed = Math.max(eyeUsed, left[4 * b + 2] & 0xff);
      lampUsed = Math.max(lampUsed, left[4 * b + 3] & 0xff);
    }
  }
  const underWay = (word: number, rounds: number) => rounds < MOST_FORMULA_ROUNDS && (word & 0xff) > rounds;
  const bumpEye = bands.some((_, b) => eyeUnfin(b) && underWay(left[4 * b + 2], eyeRounds));
  const bumpLamp = bands.some((_, b) => lampUnfin(b) && underWay(left[4 * b + 3], lampRounds));
  const retry: [number, number][] = [];
  const halves: number[] = [];
  const dropped: [number, number][] = [];
  for (const b of unfinished) {
    const [y0, rows] = bands[b];
    if (overflowed(b) && rows >= MIN_OVERFLOW_CHILD_ROWS * 2) {
      const half = (rows + 1) >> 1;
      retry.push([y0, half], [y0 + half, rows - half]);
      halves.push(half);
    } else if (bumpEye || bumpLamp) {
      retry.push([y0, rows]);
    } else {
      dropped.push([y0, rows]);
    }
  }
  return { unfinished, eyeUsed, lampUsed, bumpEye, bumpLamp, retry, halves, dropped };
}

/**
 * A frame's compute work in one compute pass (`fuse`): Dawn pays a pass's begin and end, and Vulkan a
 * barrier over everything, for each of a frame's ten passes and three `clearBuffer`s; within a pass each
 * dispatch is a usage scope of its own, so what one writes the next reads (and `seedTex`, written by the
 * seed's and read by the eye's, may share one). Ended before anything that is no dispatch (a copy, a
 * render pass, an overlay's passes, `finish`) and begun again after. Unfused (a pick, profiling), each
 * dispatch's pass is its own, timed while profiling (`GpuTimer.passDesc`).
 */
export class FrameEncoder {
  private cp: GPUComputePassEncoder | null = null;
  private tsWrites: GPUComputePassTimestampWrites | undefined = undefined;
  private sheetsWrites: GPUComputePassTimestampWrites | undefined = undefined;
  /** The frame's timed span began with its compute pass (`timeFrom`). */
  timed = false;

  constructor(
    private timer: GpuTimer,
    private fargs: GPUBuffer,
    readonly fuse: boolean,
  ) {}

  /** The frame's next compute pass begins its timed span. */
  timeFrom(writes: GPUComputePassTimestampWrites): void {
    this.tsWrites = writes;
  }

  /** The next clear walls' passes (`sheets`) are a compute pass of their own, timed by `writes`. */
  timeSheets(writes: GPUComputePassTimestampWrites): void {
    this.sheetsWrites = writes;
  }

  /** The frame's compute pass, begun if need be; none unfused. */
  private cpOf(enc: GPUCommandEncoder): GPUComputePassEncoder | undefined {
    if (!this.fuse) return undefined;
    if (!this.cp) {
      if (this.tsWrites) {
        this.cp = enc.beginComputePass({ label: 'frame-compute', timestampWrites: this.tsWrites });
        this.tsWrites = undefined;
        this.timed = true;
      } else {
        this.cp = enc.beginComputePass({ label: 'frame-compute' });
      }
    }
    return this.cp;
  }

  /** The frame's compute pass ended (before a copy, a render pass, `finish`). */
  end(): void {
    this.cp?.end();
    this.cp = null;
  }

  finish(enc: GPUCommandEncoder): GPUCommandBuffer {
    this.end();
    return enc.finish();
  }

  /** One dispatch's pass: the frame's, else one of its own, ended by `done`. */
  begin(enc: GPUCommandEncoder, label: string): GPUComputePassEncoder {
    return this.cpOf(enc) ?? enc.beginComputePass(this.timer.passDesc(label));
  }

  done(cp: GPUComputePassEncoder): void {
    if (cp !== this.cp) cp.end();
  }

  /** `p` over `gx` x `gy` workgroups. */
  pass(enc: GPUCommandEncoder, p: Pass, gx: number, gy: number, label = 'pass'): void {
    const cp = this.begin(enc, label);
    cp.setPipeline(p.pipeline);
    cp.setBindGroup(0, p.group!);
    cp.dispatchWorkgroups(gx, gy, 1);
    this.done(cp);
  }

  /** A clear: a dispatch in the frame's pass, else `clearBuffer` (`left`'s and, with formulas, theirs; theirs; the painted pixels' count). */
  clear(enc: GPUCommandEncoder, passes: Passes, which: 'frame' | 'fatom' | 'painted', left: GPUBuffer, fatom: GPUBuffer | null): void {
    const clears = passes.clears;
    const pass = !clears ? null : which === 'frame' ? (passes.formula ? clears.frame : clears.left) : clears[which];
    if (this.fuse && pass) {
      const cp = this.cpOf(enc)!;
      cp.setPipeline(pass.pipeline);
      cp.setBindGroup(0, pass.group!);
      cp.dispatchWorkgroups(1, 1, 1);
      return;
    }
    this.end();
    if (which === 'frame') {
      enc.clearBuffer(left, 0, LEFT_BYTES);
      if (passes.formula) enc.clearBuffer(fatom!, 0, FORMULA_CTL_BYTES);
    } else if (which === 'fatom') {
      enc.clearBuffer(fatom!, 0, FORMULA_CTL_BYTES);
    } else {
      enc.clearBuffer(left, 4 * LEFT_PAINTED, 4);
    }
  }

  /** A pass that plans (`plan`, one workgroup) then runs `p`, each in turn, over what it planned (the indirect arguments at `at`). */
  private planned(enc: GPUCommandEncoder, label: string, plan: Pass, p: Pass | Pass[], at: number): void {
    const cp = this.begin(enc, label);
    cp.setPipeline(plan.pipeline);
    cp.setBindGroup(0, plan.group!);
    cp.dispatchWorkgroups(1, 1, 1);
    for (const x of Array.isArray(p) ? p : [p]) {
      cp.setPipeline(x.pipeline);
      cp.setBindGroup(0, x.group!);
      cp.dispatchWorkgroupsIndirect(this.fargs, at);
    }
    this.done(cp);
  }

  /**
   * The clear walls over the rows the eye's pass just drew: a group for each tile it listed, and no other. Then `left`, over
   * the pixels `p` left it. `blocks`: those are a pixel a block (`roundBlocks`), and the others are filled in from them.
   */
  sheets(enc: GPUCommandEncoder, plan: Pass | null, p: Pass, planLeft: Pass | null, left: Pass | null, blocks: VeilFill | null = null): void {
    if (!plan) return;
    const timed = this.fuse && this.sheetsWrites;
    if (timed) {
      this.end();
      this.cp = enc.beginComputePass({ label: 'frame-sheets', timestampWrites: timed });
      this.sheetsWrites = undefined;
    }
    this.planned(enc, 'sheets', blocks ? blocks.planCoarse : plan, p, F_SHEETS_ARGS);
    if (left && planLeft) this.planned(enc, 'sheets-left', planLeft, left, F_PAINT_ARGS);
    if (blocks) {
      this.planned(enc, 'veil-fill', blocks.planFill, [blocks.gather, blocks.fill], F_SHEETS_ARGS);
    }
    if (timed) this.end();
  }

  /** The painted pixels the shade left, with their paint (`plan_paint`: their groups). */
  shadePaint(enc: GPUCommandEncoder, planPaint: Pass, paint: Pass): void {
    this.planned(enc, 'shade-paint', planPaint, paint, F_PAINT_ARGS);
  }

  /** Which cells of the parts in windows hold any of them now: `ask` over the top layer's `tops` blocks, then over what each layer left, `next` between. */
  live(enc: GPUCommandEncoder, { ask, next }: { ask: Pass[]; next: Pass }, tops: number): void {
    for (const pass of ask) this.pass(enc, pass, tops, 1, 'live');
    for (let layer = 1; layer < LIVE_LAYERS; layer++) this.planned(enc, 'live', next, ask, F_LIVE_ARGS);
  }

  /**
   * The formulas' rounds after the eye's (or the lamp's) pass. `moving`: a moving picture drawn with its own eye
   * (`eyeFast`), whose later walks are in singles too (`eyeAgainFast`), as its lamp's parked quads' are (`lampAgainFast`).
   * `busy`: the rounds that lately had boxes to march; those past them are marched by one pass (`every`), not each group's: a browser
   * checks each indirect dispatch with a buffer and a dispatch of its own, empty or not (a printer's 83 a frame: 33 ms of an RTX 3080's, idle).
   */
  formulaRounds(enc: GPUCommandEncoder, passes: Passes, lamp: boolean, rounds: number, moving = false, busy = rounds): void {
    const fpass = passes.formula;
    if (!fpass) return;
    const cp = this.begin(enc, lamp ? 'lamp-formula' : 'eye-formula');
    const exec = (p: Pass, indirectOff: number | null) => {
      cp.setPipeline(p.pipeline);
      cp.setBindGroup(0, p.group!);
      if (indirectOff !== null) {
        cp.dispatchWorkgroupsIndirect(this.fargs, indirectOff);
      } else {
        cp.dispatchWorkgroups(1, 1, 1);
      }
    };
    const eyeAgain = moving && passes.eyeAgainFast ? passes.eyeAgainFast : fpass.eyeAgain;
    const lampAgain = moving && passes.lampAgainFast ? passes.lampAgainFast : fpass.lampAgain;
    // (Each group's normals only where it kept a box: `F_NORM_ARGS`, where the boxes are binned by group. The interpreter's
    // are every group's.)
    const { marches, normals } = moving && fpass.moving ? fpass.moving : fpass;
    const grouped = (fpass.directBin || fpass.bin !== null) && normals.length === marches.length;
    for (let rIdx = 0; rIdx < rounds; rIdx++) {
      const every = rIdx >= busy && marches.length > 1 ? fpass.every : undefined;
      if (every) {
        exec(fpass.planMarch, null);
        exec(every[0], F_MARCH_ARGS);
      } else if (fpass.directBin) {
        // (Each group's boxes alone, binned by the walk as it parked them: lit/formula_walk.wgsl `park`.)
        exec(fpass.planDirect, null);
        marches.forEach((mPass, g) => exec(mPass, F_GROUP_ARGS + 16 * g));
      } else if (fpass.bin) {
        // (Each group's boxes alone, binned by group: lit/formula_walk.wgsl `fbin_box`.)
        exec(fpass.planBin, null);
        exec(fpass.bin[0], F_BIN_ARGS);
        exec(fpass.planGroups, null);
        exec(fpass.bin[1], F_BIN_ARGS);
        marches.forEach((mPass, g) => exec(mPass, F_GROUP_ARGS + 16 * g));
      } else {
        exec(fpass.planMarch, null);
        for (const mPass of marches) exec(mPass, F_MARCH_ARGS);
      }
      // (The settling's size: written by the plan before the march.)
      exec(fpass.settle, F_SETTLE_ARGS);
      if (!lamp && every) {
        exec(every[1], F_SETTLE_ARGS);
      } else if (!lamp) {
        normals.forEach((nPass, g) => exec(nPass, grouped ? F_NORM_ARGS + 16 * g : F_SETTLE_ARGS));
      }
      exec(fpass.planWalk, null);
      exec(
        rIdx + 1 < rounds ? (lamp ? lampAgain! : eyeAgain) : (lamp ? fpass.leaveLamp : fpass.leaveEye),
        F_WALK_ARGS,
      );
    }
    this.done(cp);
  }
}
