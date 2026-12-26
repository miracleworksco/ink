// The scene's packed tables for the GPU, [tlas (solid + clear) | irec | looks]: a binned-SAH TLAS
// over the instances' world boxes, as deep as the walks have room for, and the looks overrides make.
// Mirrors viewport/src/{scene/, lit/looks.rs}.

import type { InstanceMeta, SceneManifest } from '../bundle';
import type { PartOverride } from './scene';

export const NO_TREE = 0xffffffff;
const TLAS_DEPTH = 19;
const BINS = 16;
/** The most instances a tree holds. */
export const MOST_PLACED = 1 << (TLAS_DEPTH - 1);

export interface LeafBox {
  inst: number;
  clear: boolean;
  lo: [number, number, number];
  hi: [number, number, number];
}

/** The tables as built, and what a refit of their tree needs (`SceneState.refitTables`). */
export interface Tables {
  words: Uint32Array<ArrayBuffer>;
  floats: Float32Array<ArrayBuffer>;
  roots: [number, number];
  irecAt: number;
  looksAt: number;
  nodeCount: number;
  leafNodeOfInst: Int32Array;
  baseInternalSa: number;
}

/**
 * The depth a tree of bodies of at most `count` leaves is built to (`buildTables`), and so the room its walk
 * needs on the way back up (common.wgsl `Leaves`, `TREE_STACK`): a tree of n leaves is at most n deep, and a
 * balanced one 1 + log2(n); three more levels than that leave the area heuristic its choice of splits. At
 * least 4, at most the deepest tree's room (19).
 */
export function stackCapOf(count: number): number {
  return Math.min(19, Math.max(4, Math.min(count, Math.ceil(Math.log2(Math.max(count, 2))) + 3)));
}

/** Instance `inst` is drawn in the clear tree: as an override (ghost, `clear`) says, where the sheets can draw them. */
export function clearOf(inst: { clear: boolean }, ov: PartOverride | undefined, allowClear: boolean): boolean {
  return allowClear ? Boolean(ov?.ghost || (ov?.clear !== undefined ? ov.clear >= 0.3 : inst.clear)) : inst.clear;
}

function srgbToLinear(c: number): number {
  const x = Math.max(0, Math.min(1, c));
  return x <= 0.04045 ? x / 12.92 : Math.pow((x + 0.055) / 1.055, 2.4);
}

// Boxes in a tree node's layout (lo at +0..2, hi at +4..6): emptied, grown by another, and their area.
function empty(a: Float32Array | Float64Array, o: number): void {
  a[o] = a[o + 1] = a[o + 2] = Infinity;
  a[o + 4] = a[o + 5] = a[o + 6] = -Infinity;
}

function grow(a: Float32Array | Float64Array, o: number, b: Float32Array | Float64Array, p: number): void {
  for (let k = 0; k < 3; k++) {
    if (b[p + k] < a[o + k]) a[o + k] = b[p + k];
    if (b[p + 4 + k] > a[o + 4 + k]) a[o + 4 + k] = b[p + 4 + k];
  }
}

function areaOf(a: Float32Array | Float64Array, o: number): number {
  const dx = Math.max(0, a[o + 4] - a[o]), dy = Math.max(0, a[o + 5] - a[o + 1]), dz = Math.max(0, a[o + 6] - a[o + 2]);
  return dx * dy + dy * dz + dz * dx;
}

/** A look `base` as override `ov` changes it (`ghostFallback`: a ghost drawn as a muted solid). */
function overrideLook(base: readonly number[], ov: PartOverride, ghostFallback: boolean): number[] {
  const look = base.slice();
  if (ghostFallback) {
    // Fallback muted ghost tint in solid pass when multi-group formula sheets cannot run.
    look[0] = look[0] * 0.35 + 0.28;
    look[1] = look[1] * 0.35 + 0.33;
    look[2] = look[2] * 0.35 + 0.40;
    look[3] = 0.0;
    look[4] = 0.85;
    look[7] = 0;
  }
  if (ov.color) {
    look[0] = srgbToLinear(ov.color[0]);
    look[1] = srgbToLinear(ov.color[1]);
    look[2] = srgbToLinear(ov.color[2]);
    look[7] = 0; // override field paint so solid override color takes effect cleanly
  }
  if (ov.dim !== undefined && ov.dim > 0) {
    const d = Math.max(0, Math.min(1, ov.dim));
    const luma = 0.2126 * look[0] + 0.7152 * look[1] + 0.0722 * look[2];
    const muted = 0.16 + 0.35 * luma;
    look[0] = look[0] * (1 - d) + muted * d;
    look[1] = look[1] * (1 - d) + muted * d;
    look[2] = look[2] * (1 - d) + (muted * 1.04) * d;
    look[3] = look[3] * (1 - 0.6 * d);
    look[4] = Math.min(0.95, look[4] + (0.85 - look[4]) * 0.5 * d);
    look[7] = 0;
  }
  if (ov.highlight) {
    const s = Math.max(0, Math.min(1, ov.highlight[3]));
    for (let c = 0; c < 3; c++) look[c] = look[c] * (1 - s) + srgbToLinear(ov.highlight[c]) * s;
    look[7] = 0;
  }
  if (ov.clear !== undefined) {
    look[5] = Math.max(0, Math.min(0.98, ov.clear));
    look[7] = 0; // override field paint transmission so explicit clear takes effect cleanly
  }
  return look;
}

/** The packed tables of `instances` (with the pieces of `m`'s belts: `Belts`) at `leaves` (`SceneState.rebuildInstances`), as `overrides` show them. */
export function packTables(
  m: SceneManifest,
  instances: readonly InstanceMeta[],
  leaves: LeafBox[],
  overrides: ReadonlyMap<number, PartOverride>,
  allowClear: boolean,
): Tables {
  const nLeaves = leaves.length;
  const maxNodes = Math.max(2 * nLeaves + 2, 1);
  const tlasU32 = new Uint32Array(maxNodes * 8);
  const tlasF32 = new Float32Array(tlasU32.buffer);
  let nodeCount = 0;
  const roots: [number, number] = [NO_TREE, NO_TREE];

  // The leaf boxes flat, in a node's layout, for a cache-friendly, zero-allocation O(N log N) binned SAH.
  const lInst = new Uint32Array(nLeaves);
  const lBox = new Float32Array(nLeaves * 8);
  const lVol = new Float64Array(nLeaves);
  const solidIds: number[] = [];
  const clearIds: number[] = [];
  for (let i = 0; i < nLeaves; i++) {
    const b = leaves[i];
    lInst[i] = b.inst;
    lBox.set(b.lo, i * 8);
    lBox.set(b.hi, i * 8 + 4);
    lVol[i] = Math.max(1e-6, b.hi[0] - b.lo[0]) * Math.max(1e-6, b.hi[1] - b.lo[1]) * Math.max(1e-6, b.hi[2] - b.lo[2]);
    (b.clear ? clearIds : solidIds).push(i);
  }

  // Each tree as deep as the walks over it have room for (`stackCapOf`): the solid bodies' of any
  // instance; the clear ones' of the instances clear in the manifest, unless overrides made more clear.
  const clearMost = instances.reduce((n, inst) => n + (inst.clear ? 1 : 0), 0);
  const solidDepth = stackCapOf(instances.length);
  const clearDepth = clearIds.length <= clearMost ? stackCapOf(clearMost) : solidDepth;
  let maxDepth = solidDepth;
  const leastDepth = (n: number): number => 1 + (n <= 1 ? 0 : Math.ceil(Math.log2(n)));

  // Reusable scratch for the 16-bin SAH (0 allocations inside the recursive split): bins, a running box.
  const bins = new Float64Array(BINS * 8);
  const bCnt = new Int32Array(BINS);
  const rArea = new Float64Array(BINS);
  const smallAfter = new Float64Array(32);
  const run = new Float64Array(8);

  const centroidOf = (idx: number, axis: number): number => lBox[idx * 8 + axis] + lBox[idx * 8 + 4 + axis];
  const binOf = (idx: number, axis: number, lo0: number, scale: number): number =>
    Math.min(BINS - 1, Math.max(0, Math.floor((centroidOf(idx, axis) - lo0) * scale)));

  const insertionSortRange = (ids: Uint32Array, start: number, end: number, axis: number): void => {
    for (let i = start + 1; i < end; i++) {
      const v = ids[i];
      const kv = centroidOf(v, axis);
      let j = i - 1;
      while (j >= start) {
        const kj = centroidOf(ids[j], axis);
        if (kj > kv || (kj === kv && ids[j] > v)) {
          ids[j + 1] = ids[j];
          j--;
        } else {
          break;
        }
      }
      ids[j + 1] = v;
    }
  };

  // Node `at` over `ids[start..end]`; returns [repInst, repVol] so each internal TNode packs its
  // dominant representative instance in `b >> 2`.
  const split = (at: number, ids: Uint32Array, start: number, end: number, level: number): [number, number] => {
    const w = at * 8;
    empty(tlasF32, w);
    for (let p = start; p < end; p++) grow(tlasF32, w, lBox, ids[p] * 8);
    const n = end - start;
    if (n === 1) {
      const inst = lInst[ids[start]];
      tlasU32[w + 3] = inst;
      tlasU32[w + 7] = NO_TREE;
      return [inst, lVol[ids[start]]];
    }

    const fits = (k: number) => k > 0 && k < n && level + 1 + leastDepth(Math.max(k, n - k)) <= maxDepth;
    let bestAxis = 0;
    let splitK = n >>> 1;

    if (n <= 32) {
      let bestCost = Infinity;
      for (let axis = 0; axis < 3; axis++) {
        insertionSortRange(ids, start, end, axis);
        empty(run, 0);
        for (let k = n - 1; k >= 1; k--) {
          grow(run, 0, lBox, ids[start + k] * 8);
          smallAfter[k] = areaOf(run, 0) * (n - k);
        }
        empty(run, 0);
        for (let k = 1; k < n; k++) {
          grow(run, 0, lBox, ids[start + k - 1] * 8);
          if (!fits(k)) continue;
          const cost = areaOf(run, 0) * k + smallAfter[k];
          if (cost < bestCost) {
            bestCost = cost;
            bestAxis = axis;
            splitK = k;
          }
        }
      }
      if (bestAxis !== 2) insertionSortRange(ids, start, end, bestAxis);
    } else {
      const cLo = [Infinity, Infinity, Infinity];
      const cHi = [-Infinity, -Infinity, -Infinity];
      for (let p = start; p < end; p++) {
        for (let axis = 0; axis < 3; axis++) {
          const c = centroidOf(ids[p], axis);
          if (c < cLo[axis]) cLo[axis] = c;
          if (c > cHi[axis]) cHi[axis] = c;
        }
      }
      let bestCost = Infinity;
      let bestBinCut = 0;
      let bestOff = n;
      for (let axis = 0; axis < 3; axis++) {
        const span = cHi[axis] - cLo[axis];
        if (!(span > 0 && Number.isFinite(span))) continue;
        const scale = BINS / span;
        for (let b = 0; b < BINS; b++) {
          empty(bins, b * 8);
          bCnt[b] = 0;
        }
        for (let p = start; p < end; p++) {
          const bin = binOf(ids[p], axis, cLo[axis], scale);
          grow(bins, bin * 8, lBox, ids[p] * 8);
          bCnt[bin]++;
        }
        empty(run, 0);
        let rc = 0;
        for (let k = BINS - 1; k >= 1; k--) {
          if (bCnt[k] > 0) {
            grow(run, 0, bins, k * 8);
            rc += bCnt[k];
          }
          rArea[k] = rc > 0 ? areaOf(run, 0) * rc : 0;
        }
        empty(run, 0);
        let lc = 0;
        for (let k = 1; k < BINS; k++) {
          if (bCnt[k - 1] > 0) {
            grow(run, 0, bins, (k - 1) * 8);
            lc += bCnt[k - 1];
          }
          if (!fits(lc)) continue;
          const cost = areaOf(run, 0) * lc + rArea[k];
          const off = Math.abs(lc - (n - lc));
          if (cost < bestCost || (cost === bestCost && off < bestOff)) {
            bestCost = cost;
            bestAxis = axis;
            bestBinCut = k;
            bestOff = off;
          }
        }
      }
      if (bestCost < Infinity) {
        const scale = BINS / (cHi[bestAxis] - cLo[bestAxis]);
        let l = start;
        let r = end;
        while (l < r) {
          const idx = ids[l];
          if (binOf(idx, bestAxis, cLo[bestAxis], scale) < bestBinCut) {
            l++;
          } else {
            r--;
            ids[l] = ids[r];
            ids[r] = idx;
          }
        }
        splitK = l - start;
      } else {
        const ex = tlasF32[w + 4] - tlasF32[w], ey = tlasF32[w + 5] - tlasF32[w + 1], ez = tlasF32[w + 6] - tlasF32[w + 2];
        bestAxis = ex >= ey && ex >= ez ? 0 : ey >= ez ? 1 : 2;
        splitK = n >>> 1;
        // Deterministic sort preserves ascending instance order for coincident bounds.
        ids.subarray(start, end).sort((a, b) => (centroidOf(a, bestAxis) - centroidOf(b, bestAxis)) || (a - b));
      }
    }

    const first = nodeCount;
    nodeCount += 2;
    const [repL, volL] = split(first, ids, start, start + splitK, level + 1);
    const [repR, volR] = split(first + 1, ids, start + splitK, end, level + 1);
    const rep = volL >= volR ? repL : repR;
    tlasU32[w + 3] = first;
    tlasU32[w + 7] = ((bestAxis & 3) | ((rep << 2) >>> 0)) >>> 0;
    return [rep, volL >= volR ? volL : volR];
  };

  const groups = [solidIds, clearIds];
  for (let g = 0; g < 2; g++) {
    if (groups[g].length > MOST_PLACED) {
      throw new Error(
        `Scene has ${groups[g].length} ${g === 0 ? 'solid' : 'clear'} instances, exceeding TLAS capacity (${MOST_PLACED} at depth ${TLAS_DEPTH})`,
      );
    }
    if (groups[g].length > 0) {
      maxDepth = g === 0 ? solidDepth : clearDepth;
      const ids = Uint32Array.from(groups[g]);
      roots[g] = nodeCount;
      nodeCount += 1;
      split(roots[g], ids, 0, ids.length, 0);
    }
  }
  if (nodeCount === 0) nodeCount = 1;
  const tlasWordLen = nodeCount * 8;

  // Synthesize extra looks for instances with color/highlight/dim/clear overrides.
  const extraLooks: number[][] = [];
  const instLookOverride = new Map<number, number>();
  for (const [idx, ov] of overrides) {
    const ghostFallback = !allowClear && Boolean(ov.ghost);
    if (!ghostFallback && ov.color === undefined && ov.highlight === undefined && ov.dim === undefined && ov.clear === undefined) continue;
    const inst = instances[idx];
    if (!inst) continue;
    instLookOverride.set(idx, m.looks.length + extraLooks.length);
    extraLooks.push(overrideLook(m.looks[inst.look] ?? [0.5, 0.5, 0.5, 0, 0.5, 0, 0, 0], ov, ghostFallback));
  }

  const irecAt = tlasWordLen;
  const looksAt = irecAt + instances.length * 4;
  const totalLooks = m.looks.length + extraLooks.length;
  const words = new Uint32Array(Math.max(looksAt + totalLooks * 8, 8));
  words.set(tlasU32.subarray(0, tlasWordLen), 0);
  for (let i = 0; i < instances.length; i++) {
    const inst = instances[i];
    const ov = overrides.get(i);
    const o = irecAt + i * 4;
    words[o + 0] = (clearOf(inst, ov, allowClear) ? 1 : 0) | (allowClear && ov?.ghost ? 2 : 0);
    words[o + 1] = instLookOverride.get(i) ?? inst.look;
    words[o + 2] = NO_TREE;
    words[o + 3] = 0;
  }

  const floats = new Float32Array(words.buffer);
  m.looks.forEach((look, i) => floats.set(look, looksAt + i * 8));
  extraLooks.forEach((look, i) => floats.set(look, looksAt + (m.looks.length + i) * 8));
  const leafNodeOfInst = new Int32Array(instances.length).fill(-1);
  let baseInternalSa = 0;
  for (let n = 0; n < nodeCount; n++) {
    const w = n * 8;
    if (words[w + 7] === NO_TREE) {
      const inst = words[w + 3];
      if (inst < leafNodeOfInst.length) leafNodeOfInst[inst] = n;
    } else {
      baseInternalSa += areaOf(floats, w);
    }
  }
  return { words, floats, roots, irecAt, looksAt, nodeCount, leafNodeOfInst, baseInternalSa };
}
