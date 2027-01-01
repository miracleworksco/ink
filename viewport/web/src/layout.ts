// The byte layouts the passes share with the shaders (lit/common.wgsl, lit/mod.rs, frame.rs): the
// frame's per-pixel buffers, the formulas' scratch and indirect arguments, and the uniforms
// `cam`, `lay`, `lit` and `round`, packed here and nowhere else.

import type { SceneManifest } from './bundle';
import { F_MAX_GROUPS } from './shaders';
import type { V3 } from './nav';
import type { Frame } from './renderer/types';

// `lit.flags` (lit/common.wgsl).
export const LOOKS_FLAG = 1;
export const SHADOW_FLAG = 2;
export const GROUND_FLAG = 4;
export const QUICK_FLAG = 256;
export const CLEAR_FLAG = 512;
export const AO_FLAG = 1 << 17;

/** A pixel's `gbuf` and `veil` entries (`readHit`). */
export const GBUF_BYTES = 32;
export const VEIL_BYTES = 32;
export const LEFT_BYTES = 4 * 80;
/** The word of `left` that counts unfinished pixels (common.wgsl), and the painted ones (`PAINTED`). */
export const LEFT_UNFINISHED = 13;
export const LEFT_PAINTED = 15;

// fctl (16 words) and a binned march's groups' counts, runs and cursors (frame.rs `FORMULA_CTL_BYTES`).
export const FORMULA_CTL_WORDS = 16 + 3 * F_MAX_GROUPS;
export const FORMULA_CTL_BYTES = 4 * FORMULA_CTL_WORDS;
/** The word of `fatom` with the rounds a band used, its top bit an overflow (`F_USED`). */
export const FORMULA_USED = 10;
// (frame.rs `FORMULA_ARGS_BYTES`, then each group's normals: lit/formula_walk.wgsl `F_NORM_ARGS`.)
export const FORMULA_ARGS_BYTES = 4 * (28 + 8 * F_MAX_GROUPS + 4);
/** Which cells hold any of their part, a layer below the top (lit/formula_live.wgsl `F_LIVE_ARGS`). */
export const F_LIVE_ARGS = 4 * (28 + 8 * F_MAX_GROUPS);
/** The layers of blocks asked (lit/formula_walk.wgsl `LIVE_LAYERS`). */
export const LIVE_LAYERS = 4;
const FORMULA_JOB_WORDS = 9;
const FORMULA_BOX_WORDS = 8;
const FORMULA_RES_WORDS = 4;
/** `lit/formula_walk.wgsl` `F_KMOST`: a round leases at most one block this large per slot, then resets `F_BLOCKS`. */
export const FORMULA_BOXES_PER_SLOT = 31;
/** The first word of `flay` (lit/formula_walk.wgsl `FLay`) that says where in `fmem` the parts' cells are: 0, not asked. */
export const FLAY_LIVE_AT = 8;
export const FORMULA_ROUNDS = 8;
/**
 * The most a picture at rest runs, for the bands that still wait after `FORMULA_ROUNDS`: some 3,900 boxes a ray (a round
 * marches up to 31). Twelve bent cables whose boxes no fit could take left 19,500 pixels of 960,000 after 8 rounds.
 */
export const MOST_FORMULA_ROUNDS = 128;

export const F_WALK_ARGS = 0;
export const F_MARCH_ARGS = 16;
export const F_SETTLE_ARGS = 48;
/** The clear walls' tiles over a band's rows (lit/plan_sheets.wgsl; frame.rs `F_SHEETS_ARGS`). */
export const F_SHEETS_ARGS = 64;
/** The painted pixels the shade left to `shade_paint` (lit/plan_sheets.wgsl `plan_paint`; frame.rs `F_PAINT_ARGS`). */
export const F_PAINT_ARGS = 80;
/** A binned march's (frame.rs `F_BIN_ARGS`, `F_GROUP_ARGS`): a thread a box, then group g's march at F_GROUP_ARGS + 16 g. */
export const F_BIN_ARGS = 96;
export const F_GROUP_ARGS = 112;
/** Group g's normals at F_NORM_ARGS + 16 g: a thread a waiting slot, none where its group kept no box (lit/formula_walk.wgsl `F_NORM_ARGS`). */
export const F_NORM_ARGS = 4 * (28 + 4 * F_MAX_GROUPS);

/**
 * A moving picture's switches in `round.spare.x` (lit/common.wgsl; bit 0 is the formula walk's
 * parity): its eye's formula crossings closed to 2 µm (cross_sampling.wgsl `cross_fast`), and its
 * clear walls in one layer (lit/sheets.wgsl `one_layer`).
 */
/** The passes that finish the clear walls (`sheets_paint`, `sheets_left`) are still being made: none is left to them (lit/sheets.wgsl `all_here`). */
export const ROUND_ALL_HERE = 0x04000000;
/** A resting picture drawn in bands: its ghosts' formulas are not run (lit/sheets.wgsl `film_box`). */
export const ROUND_FILM = 0x08000000;
export const ROUND_FAST_CROSS = 0x40000000;
export const ROUND_ONE_LAYER = 0x80000000;

/**
 * Bits 1 to 6 of `round.spare.x`: the `n`th moving picture's clear walls traced for one pixel in each block of `1 << log` a
 * side (lit/veil_fill.wgsl), and which one: each of a block's once in turn, far from the one before (viewer/view/pace.rs `traced`).
 */
export function roundBlocks(log: number, n: number): number {
  const bit = (k: number) => (n >> k) & 1;
  let x = 0;
  let y = 0;
  for (let k = 0; k < log; k++) {
    x = (x << 1) | (bit(2 * k) ^ bit(2 * k + 1));
    y = (y << 1) | bit(2 * k);
  }
  return (log << 1) | (x << 3) | (y << 5);
}
export const ROUND_BLOCKS = 0x7e;

/** The veil's entries `lit/veil_fill.wgsl` puts the traced ones by in, past the picture's own `w` x `h` (its `put_by`). */
export function blocksOf(log: number, w: number, h: number): number {
  return ((w >> log) + 1) * ((h >> log) + 1);
}

/** The most bytes one binding of `device` may hold. */
export function bindLimit(device: GPUDevice): number {
  return Math.min(device.limits.maxStorageBufferBindingSize, device.limits.maxBufferSize);
}

/** `cam` (80 bytes): the eye, its right, up and (jittered) forward, the lens, and the pixels drawn. */
export function packCam(eye: V3, r: V3, u: V3, f: V3, lensScale: number, aspect: number, w: number, h: number, orthoDistance = 0): ArrayBuffer {
  const buf = new ArrayBuffer(80);
  const camF = new Float32Array(buf);
  const camU = new Uint32Array(buf);
  camF.set([eye[0], eye[1], eye[2], orthoDistance], 0);
  camF.set([r[0], r[1], r[2], 0], 4);
  camF.set([u[0], u[1], u[2], 0], 8);
  camF.set([f[0], f[1], f[2], 0], 12);
  camF[16] = lensScale;
  camF[17] = aspect;
  camU[18] = w;
  camU[19] = h;
  return buf;
}

/** `round` (48 bytes): the rows `[y0, y0 + rows)` a band draws, its switches (`ROUND_*`) and LOD radius. */
export function packRound(y0: number, rows: number, frame?: Frame, spare = frame?.roundSpare ?? 0): ArrayBuffer {
  const buf = new ArrayBuffer(48);
  const roundU = new Uint32Array(buf);
  roundU[0] = y0;
  roundU[1] = rows;
  roundU[2] = 0;
  roundU[3] = 0xffffffff;
  // Web rays have no work limit. The unused budget ladder carries the tile's
  // origin (including its gutter) and the size of the full picture for shade.wgsl.
  if (frame?.tile) roundU.set([frame.tile.ox, frame.tile.oy, frame.cw, frame.ch], 4);
  roundU[8] = 0;
  roundU[9] = 1;
  roundU[10] = spare;
  new Float32Array(buf)[11] = frame?.lodRad ?? 0;
  return buf;
}

/** `lay` (48 bytes): where the scene's sections are in `geo` and the tables, and `sum` in `image`. */
export function packLay(m: SceneManifest, irecAt: number, looksAt: number, sumAt: number, preset: number, geoSplit: number): ArrayBuffer {
  const buf = new ArrayBuffer(48);
  const layU = new Uint32Array(buf);
  const layF = new Float32Array(buf);
  layU[0] = m.meta_aidx;
  layU[1] = m.meta_ops;
  layU[2] = m.prg_len;
  layF[3] = m.cell;
  layU[4] = m.tree_at;
  layU[5] = m.surf_at;
  // (The shaders read the tables in 16-byte rows: each part starts on one.)
  if ((irecAt | looksAt) & 3) throw new Error('the tables\' parts start on 16-byte rows');
  layU[6] = irecAt;
  layU[7] = looksAt;
  layU[8] = 0; // sky table unused in //I: studio IBL mode
  layU[9] = sumAt;
  layU[10] = preset;
  layU[11] = geoSplit;
  return buf;
}

/** `lit` (96 bytes): the studio's light, the scene's floor and size, the frame's flags, roots and sample, and the slice plane. */
export function packLit(l: {
  sun: V3;
  sunE: number;
  sky: readonly number[];
  exposure: number;
  floorZ: number;
  center: V3;
  radius: number;
  flags: number;
  roots: readonly [number, number];
  sample: number;
  /** The slice plane's normal and the eye's height over it, or none. */
  slice: { normal: V3; h: number } | null;
}): ArrayBuffer {
  const buf = new ArrayBuffer(96);
  const litF = new Float32Array(buf);
  const litU = new Uint32Array(buf);
  litF.set([l.sun[0], l.sun[1], l.sun[2], l.sunE], 0);
  litF.set([l.sky[0], l.sky[1], l.sky[2], l.floorZ], 4);
  litF.set([l.center[0], l.center[1], l.center[2], l.radius * 2.4], 8);
  litF[12] = l.exposure;
  litF[13] = 2e-5 * l.radius;
  litU[14] = l.flags;
  litU[15] = 0;
  litU[16] = l.roots[0];
  litU[17] = l.roots[1];
  litU[18] = l.sample;
  litU[19] = 0;
  const n = l.slice?.normal;
  litF.set(n && Number.isFinite(l.slice!.h) ? [n[0], n[1], n[2], Math.max(-1e30, Math.min(1e30, l.slice!.h))] : [0, 0, 0, 0], 20);
  return buf;
}

/**
 * The formulas' scratch for `alloc` pixels within `maxBind`: `fmem`'s sections (words), its
 * pixels' and boxes' room, and where a direct bin's group bytes go (`lut`: its groups and words).
 * `liveRoom`: the words of the parts' cells asked each moment which hold any of them (`SceneState.live`).
 * `binned`: whether the scene bins boxes by group (`directBin` or `fbin_*`); single-shader scenes need no `fbin`.
 */
export function formulaScratch(
  alloc: number,
  maxBind: number,
  lut: { groups: number; words: { length: number } } | null,
  liveRoom = 0,
  binned = Boolean(lut),
) {
  // First size the band and logical box pool with room for binning, including on devices
  // where the storage binding limits the pool. That budget controls how much each ray walks.
  let cap = alloc;
  // (A box a pixel up to 2.3M where the binding allows, as Vulkan's 1 GiB does: a view inside a part
  // drawn from its formula, every pixel at its boxes, walks the whole picture in the first round.
  // Past the binding, as few as `fewer` but not under three quarters of 900,000, else fewer pixels.)
  const BASE_BOXES = 900_000;
  const wanted = Math.max(BASE_BOXES, Math.min(alloc, 2_304_000));
  let boxCap = wanted;
  const binRuns = lut ? lut.groups : 1;
  // (Its two last words with the live cells too: 0, no table. `f_direct_bin`)
  const lutWords = lut ? lut.words.length + 2 : liveRoom > 0 ? 2 : 0;
  const calcFmem = (c: number, bc: number, bins = binRuns * bc) => {
    const listWords = 2 * c + Math.min(c, bc);
    const jobAt = 0;
    const listAt = jobAt + c * FORMULA_JOB_WORDS;
    const carryAt = listAt + listWords;
    const boxAt = carryAt;
    const binAt = boxAt + bc * FORMULA_BOX_WORDS;
    const liveAt = binAt + bins;
    const lutAt = liveAt + liveRoom;
    const totalWords = lutAt + lutWords;
    return { jobAt, listAt, carryAt, boxAt, binAt, liveAt, lutAt, bytes: totalWords * 4 };
  };
  let layout = calcFmem(cap, boxCap);
  // Just past the cap: a little less room for boxes (each its box, its bins, a parked slot at most) before fewer
  // pixels. (Binned as parked, 8 groups' runs at 1920x1200 under Metal's 128 MiB leave ~485,000: still one band.)
  const fewer = Math.floor((maxBind - calcFmem(cap, 0).bytes) / 4 / (FORMULA_BOX_WORDS + binRuns + 1));
  if (layout.bytes > maxBind && fewer >= (lut ? 262_144 : 0.75 * BASE_BOXES)) {
    boxCap = Math.min(boxCap, fewer);
    layout = calcFmem(cap, boxCap);
  }
  // Scale formula scratch down if a device reports a tighter binding cap than 128 MiB.
  while (
    (layout.bytes > maxBind || (FORMULA_CTL_WORDS + boxCap * FORMULA_RES_WORDS) * 4 > maxBind) &&
    (cap > 4096 || boxCap > 4096)
  ) {
    cap = Math.max(4096, Math.floor(cap * 0.75));
    boxCap = Math.max(4096, Math.floor(boxCap * 0.75));
    layout = calcFmem(cap, boxCap);
  }
  // Keep the same capacity for the walk's pressure thresholds and the stride of each direct
  // bin. Only the boxes reachable in one round need records, results or packed bin entries.
  const boxes = Math.min(boxCap, cap * FORMULA_BOXES_PER_SLOT);
  const bins = lut ? lut.groups * boxCap : binned ? boxes : 0;
  layout = calcFmem(cap, boxes, bins);
  return {
    cap,
    limited: cap < alloc || boxCap < wanted,
    boxes,
    layout,
    fatomBytes: (FORMULA_CTL_WORDS + boxes * FORMULA_RES_WORDS) * 4,
    /** `flay`: the scratch's room and sections (`live_at` 0 till the cells are asked: `FLAY_LIVE_AT`). */
    flay: new Uint32Array([cap, 0, boxCap, layout.jobAt, layout.listAt, layout.carryAt, layout.boxAt, layout.binAt, 0, 0, 0, 0]),
  };
}

/**
 * What a pixel's `gbuf` and `veil` entries (read back together) say was hit: the nearest instance
 * and its distance, the solid's or the veil's nearer; null where the pixel is unfinished. A part
 * faded to a ghost (`ghosted`) is seen through to the solid behind it, and hit only before none; one
 * whose own material is clear is hit as any other.
 */
export function readHit(raw: ArrayBuffer, ghosted: Ghosted): { inst: number; t: number } | null {
  return hitAt(new DataView(raw), 0, GBUF_BYTES, ghosted);
}

/** The instances the unfinished pixels of `raw` (`gbuf` entries) wait on, added to `into` (lit/formula_walk.wgsl `waits_on`). */
export function waitsOn(raw: Uint32Array, into: Set<number>): void {
  for (let at = 0; at < raw.length; at += GBUF_BYTES / 4) {
    if ((raw[at + 6] & 4) !== 0 && raw[at + 5] >= 0x80000000) into.add(raw[at + 5] - 0x80000000);
  }
}

/** Whether an instance is shown as a ghost by an override. */
export type Ghosted = (inst: number) => boolean;

/** `readHit` of the pixel whose `gbuf` entry is at byte `g` of `dv`, its `veil` entry at `v`. */
function hitAt(dv: DataView, g: number, v: number, ghosted: Ghosted): { inst: number; t: number } | null {
  const flags = dv.getUint32(g + 24, true);
  // Reject unfinished pixels (UNFINISHED = 4u in common.wgsl) so a pending closer
  // formula box never yields a provisional/wrong hit.
  if ((flags & 4) !== 0) return null;
  let inst = dv.getInt32(g + 16, true);
  let t = dv.getFloat32(g, true);
  if ((flags & 1) !== 0) {
    const veilT = dv.getFloat32(v + 12, true);
    const veilInst = dv.getInt32(v + 28, true) & ~((1 << 30) | (1 << 29)); // UNSURE_HIT and VEIL_EXIT
    if (veilInst >= 0 && (inst < 0 || (veilT < t && !ghosted(veilInst)))) {
      inst = veilInst;
      t = veilT;
    }
  }
  return { inst, t };
}

/**
 * Rows of `w` pixels read back as each row's `gbuf` entries then its `veil` entries: per row, the
 * runs of columns `[first, last]` that pick `instance` (what `partOf` says a hit is of) and the first and last known hits on any
 * part. An unfinished pixel ends a run and marks the row incomplete.
 */
export function rowRuns(
  raw: ArrayBuffer,
  w: number,
  rows: number,
  instance: number,
  ghosted: Ghosted,
  partOf: (inst: number) => number = (inst) => inst,
): Array<{ runs: Array<[number, number]>; scene: [number, number] | null; complete: boolean }> {
  const dv = new DataView(raw);
  const stride = w * (GBUF_BYTES + VEIL_BYTES);
  const out: Array<{ runs: Array<[number, number]>; scene: [number, number] | null; complete: boolean }> = [];
  for (let row = 0; row < rows; row++) {
    const runs: Array<[number, number]> = [];
    let scene: [number, number] | null = null;
    let start = -1;
    let complete = true;
    for (let c = 0; c <= w; c++) {
      const hit = c < w ? hitAt(dv, row * stride + c * GBUF_BYTES, row * stride + w * GBUF_BYTES + c * VEIL_BYTES, ghosted) : null;
      if (c < w && !hit) complete = false;
      if (hit && hit.inst >= 0) {
        if (scene) scene[1] = c;
        else scene = [c, c];
      }
      if (hit && hit.inst >= 0 && partOf(hit.inst) === instance) {
        if (start < 0) start = c;
      } else if (start >= 0) {
        runs.push([start, c - 1]);
        start = -1;
      }
    }
    out.push({ runs, scene, complete });
  }
  return out;
}
