// A scene's state on the CPU: its instances' placements (timeline, overrides) in f64, their packed
// GPU `Inst` words split eye-relative, and its tables (tables.ts), refit as parts move.
// Mirrors viewport/src/scene/ (mod.rs and its parts).

import type { BodyPlacing, SceneBundle } from '../bundle';
import type { V3 } from './pose';
import { compileMoment } from './moment';
import { NO_TREE, clearOf, packTables, type LeafBox, type Tables } from './tables';
import { affineBoxInto, blendXf, composeXfInto, invertXfInto } from './xf';

// Per-instance packed GPU Inst struct: 176 bytes (44 f32/u32 words)
// Layout (shader.wgsl `Inst`, scene.rs `GpuInst`): m0..m2 (12), n (4), root, depth, la, body (4),
// anchor (4), s0..s2 (12), lo (4), unit (4): what a moving walk reads first, in its first 64 bytes.
export const INST_WORDS = 44;
/** Where an `Inst`'s low parts of its map (`s0..s2`) start, in words. */
export const INST_S = 24;


export interface PartOverride {
  /** Override base sRGB color in [0..1]. */
  color?: [number, number, number];
  /** Blend a highlight sRGB color onto the part: [r, g, b, strength (0..1)]. */
  highlight?: [number, number, number, number];
  /** Dim/mute factor in [0..1] (0 = unchanged, 1 = muted neutral context). */
  dim?: number;
  /** Render part as translucent X-ray ghost using the existing GPU veil/sheets pass. */
  ghost?: boolean;
  /** Explicit translucency in [0..1] (>= 0.3 moves part into clear sheets pass). */
  clear?: number;
  /** Omit part from TLAS completely (0 ray cost). */
  hidden?: boolean;
  /** World-space translation offset [dx, dy, dz] in mm (for exploded / step animation). */
  offset?: [number, number, number];
  /**
   * World-space rigid transform delta (12-float row-major 3x4 SE(3) matrix):
   * `[r00, r01, r02, tx,  r10, r11, r12, ty,  r20, r21, r22, tz]`.
   * Left-multiplied onto the part's world transform (`world' = transform * baseWorld`); `offset`,
   * when also given, is added to the result's translation. Ignored unless all 12 entries are finite.
   */
  transform?: Float32Array | readonly number[];
}

/** A copy of `ov` whose `transform` (12 singles) and `offset` are its own. */
export function cloneOverride(ov: PartOverride): PartOverride {
  const out: PartOverride = { ...ov };
  if (ov.transform) out.transform = Float32Array.from(Array.prototype.slice.call(ov.transform, 0, 12) as number[]);
  if (ov.offset) out.offset = [ov.offset[0], ov.offset[1], ov.offset[2]];
  return out;
}

function finiteXf(t: ArrayLike<number> | undefined): t is ArrayLike<number> {
  if (!t || t.length < 12) return false;
  for (let k = 0; k < 12; k++) if (!Number.isFinite(t[k])) return false;
  return true;
}

function sameNums(a: ArrayLike<number> | undefined, b: ArrayLike<number> | undefined): boolean {
  if (a === b) return true;
  if (!a || !b || a.length !== b.length) return false;
  for (let k = 0; k < a.length; k++) if (a[k] !== b[k] && !(Number.isNaN(a[k]) && Number.isNaN(b[k]))) return false;
  return true;
}

/** What `SceneState.setOverrides` changed: whether the tables must be rebuilt, and whose placements moved. */
export interface OverrideDiff {
  /** Some instance's `hidden`/`ghost`/`clear`/`color`/`highlight`/`dim` changed (or no tables yet). */
  structural: boolean;
  /** Instances whose `transform` or `offset` was added, changed, or removed (each once). */
  dirtyTransformInsts: number[];
}

export class SceneState {
  readonly bundle: SceneBundle;
  /** Un-offset transforms (bundle initial poses + time-evaluated motion). */
  readonly baseXf: Float32Array;
  /** Effective transforms (`transform * baseXf + offset` per part override). */
  readonly xf: Float32Array;
  readonly shown: Uint32Array;
  readonly instWords: Uint32Array<ArrayBuffer>;
  readonly instFloats: Float32Array<ArrayBuffer>;
  readonly toBody: Float64Array; // flat nInst * 12 inv(xf) buffer (0 per-instance heap objects)
  readonly overrides = new Map<number, PartOverride>();
  /** True when the active sheets pipeline supports formulas (or the model has no formulas). */
  allowClearOverrides = true;
  private movingInsts: Uint32Array;
  private placedAt: number | null = null;
  private lastTables: Tables | null = null;
  private readonly momentAt: ReturnType<typeof compileMoment> | null;
  private leadScratch = new Float32Array(12);

  constructor(bundle: SceneBundle) {
    this.bundle = bundle;
    const m = bundle.manifest;
    this.momentAt = m.motion?.moment_program ? compileMoment(m.motion.moment_program) : null;
    const nInst = m.instances.length;
    this.baseXf = new Float32Array(nInst * 12);
    this.xf = new Float32Array(nInst * 12);
    for (let i = 0; i < nInst; i++) {
      this.baseXf.set(m.instances[i].xf, i * 12);
    }
    this.xf.set(this.baseXf);
    this.shown = Uint32Array.from(m.shown);
    this.instWords = new Uint32Array(nInst * INST_WORDS);
    this.instFloats = new Float32Array(this.instWords.buffer);
    this.toBody = new Float64Array(nInst * 12);
    // Precompute the set of instances that can move or change body window during playback
    // so setTime() only updates moving instances instead of re-inverting the whole assembly.
    const dyn = new Set<number>();
    if (m.motion) {
      if (m.motion.rigid_groups && m.motion.rigid_groups.length > 0) {
        for (const g of m.motion.rigid_groups) for (const idx of g) dyn.add(idx);
      } else {
        for (const idx of m.motion.moving_instances) dyn.add(idx);
      }
    }
    const dynBodies = new Set<number>();
    for (const mp of m.moving_parts) {
      if (mp.bodies.length > 1) dynBodies.add(mp.body);
    }
    if (dynBodies.size > 0) {
      for (let i = 0; i < nInst; i++) {
        if (dynBodies.has(m.instances[i].body)) dyn.add(i);
      }
    }
    this.movingInsts = Uint32Array.from(dyn);
    // Inst.lo.w is fixed for the scene. The floor can reuse hits on the other bodies.
    for (const i of dyn) this.instFloats[i * INST_WORDS + 39] = 1;
    this.rebuildInstances();
  }

  /**
   * Replace every override (each cloned, so a caller reusing its arrays cannot change what is
   * stored): what changed, so a placement-only change can skip rebuilding the tables.
   */
  setOverrides(entries: Iterable<[number, PartOverride]>): OverrideDiff {
    const prev = new Map(this.overrides);
    this.overrides.clear();
    const nInst = this.bundle.manifest.instances.length;
    for (const [idx, ov] of entries) {
      if (Number.isInteger(idx) && idx >= 0 && idx < nInst) {
        this.overrides.set(idx, cloneOverride(ov));
      }
    }
    return this.diffOverrides(prev);
  }

  clearOverrides(): OverrideDiff {
    const prev = new Map(this.overrides);
    this.overrides.clear();
    return this.diffOverrides(prev);
  }

  /** True when an active override moves its part (`transform` or `offset`). */
  hasTransformOverrides(): boolean {
    return this.placedCount > 0;
  }

  /** True when an active override changes how its part looks or whether it is drawn (anything but `transform`/`offset`). */
  hasAppearanceOverrides(): boolean {
    return this.appearanceCount > 0;
  }

  private placedCount = 0;
  private appearanceCount = 0;

  private diffOverrides(prev: Map<number, PartOverride>): OverrideDiff {
    this.placedCount = 0;
    this.appearanceCount = 0;
    for (const ov of this.overrides.values()) {
      if (ov.transform || ov.offset) this.placedCount++;
      for (const k in ov) {
        if (k !== 'transform' && k !== 'offset' && (ov as Record<string, unknown>)[k] !== undefined) {
          this.appearanceCount++;
          break;
        }
      }
    }
    let structural = this.lastTables === null;
    const dirty: number[] = [];
    const check = (idx: number) => {
      const a = prev.get(idx);
      const b = this.overrides.get(idx);
      if (
        !structural &&
        (a?.hidden !== b?.hidden ||
          a?.ghost !== b?.ghost ||
          a?.clear !== b?.clear ||
          a?.dim !== b?.dim ||
          !sameNums(a?.color, b?.color) ||
          !sameNums(a?.highlight, b?.highlight))
      ) {
        structural = true;
      }
      if (!sameNums(a?.transform, b?.transform) || !sameNums(a?.offset, b?.offset)) dirty.push(idx);
    };
    for (const idx of prev.keys()) check(idx);
    for (const idx of this.overrides.keys()) if (!prev.has(idx)) check(idx);
    return { structural, dirtyTransformInsts: dirty };
  }

  private deformingCache: Uint8Array | null | undefined;
  private formulaInstsCache: Int32Array | null = null;
  private sweptBoundsCache: [V3, V3] | null = null;

  /**
   * True when `eye` is inside or immediately adjacent to any deforming / formula-marched body's
   * world AABB (e.g. flying into or inside a timing belt). Runs in O(K) over formula instances
   * directly against the live refit TLAS leaf AABBs (~1 us).
   */
  eyeNearFormulaBody(eye: V3): boolean {
    const lt = this.lastTables;
    if (!lt) return false;
    if (this.formulaInstsCache === null) {
      const def = this.deformingInstances();
      const list: number[] = [];
      if (def) {
        for (let i = 0; i < def.length; i++) if (def[i]) list.push(i);
      } else if (this.bundle.manifest.has_moving) {
        const moving = new Set<number>();
        for (const mp of this.bundle.manifest.moving_parts) moving.add(mp.body);
        const insts = this.bundle.manifest.instances;
        for (let i = 0; i < insts.length; i++) {
          if (moving.has(insts[i].body)) list.push(i);
        }
      }
      this.formulaInstsCache = Int32Array.from(list);
    }
    const insts = this.formulaInstsCache;
    if (insts.length === 0) return false;
    const tf = lt.floats;
    const leafNode = lt.leafNodeOfInst;
    const ex = eye[0], ey = eye[1], ez = eye[2];
    for (let k = 0; k < insts.length; k++) {
      const node = leafNode[insts[k]];
      if (node === undefined || node < 0) continue;
      const o = node * 8;
      const lx = tf[o], ly = tf[o + 1], lz = tf[o + 2];
      const hx = tf[o + 4], hy = tf[o + 5], hz = tf[o + 6];
      const maxExt = Math.max(hx - lx, hy - ly, hz - lz);
      const pad = 0.25 * maxExt;
      if (ex >= lx - pad && ex <= hx + pad && ey >= ly - pad && ey <= hy + pad && ez >= lz - pad && ez <= hz + pad) {
        return true;
      }
    }
    return false;
  }

  /** Playback can advance body windows even without a motion table. */
  get motionSpan() {
    const m = this.bundle.manifest;
    const span = m.time_span;
    return span && span[1] > span[0] && (m.motion || m.moving_parts.some((mp) => mp.bodies.length > 1)) ? span : null;
  }

  /**
   * World-space manifest bounds expanded by nine playback samples.
   * Cached per scene and restores the state's transforms cleanly after sampling.
   */
  sweptBounds(): [V3, V3] {
    if (this.sweptBoundsCache) return this.sweptBoundsCache;
    const m = this.bundle.manifest;
    const lo: V3 = [m.lo[0], m.lo[1], m.lo[2]];
    const hi: V3 = [m.hi[0], m.hi[1], m.hi[2]];
    if (this.motionSpan) this.growBySweep(this.baseXf, lo, hi);
    this.sweptBoundsCache = [lo, hi];
    return this.sweptBoundsCache;
  }

  /** `sweptBounds`, and wherever the overrides (an explosion, a posed joint) draw a part past them. */
  drawnBounds(): [V3, V3] {
    const [lo, hi] = this.sweptBounds().map((v) => [...v]) as [V3, V3];
    if (this.hasTransformOverrides()) {
      if (this.motionSpan) this.growBySweep(this.xf, lo, hi);
      else this.growByInstances(this.xf, lo, hi);
    }
    return [lo, hi];
  }

  private growByInstances(xf: Float32Array, lo: V3, hi: V3): void {
    const m = this.bundle.manifest;
    for (let i = 0; i < m.instances.length; i++) growByCorners(xf, i * 12, m.bodies[this.shown[m.instances[i].body]], lo, hi);
  }

  /** `growByInstances` at nine moments of the playback, the state's transforms put back after. */
  private growBySweep(xf: Float32Array, lo: V3, hi: V3): void {
    const [t0, t1] = this.motionSpan!;
    const savedBaseXf = this.baseXf.slice();
    const savedShown = this.shown.slice();
    const savedTime = this.placedAt;
    const samples = 9;
    for (let s = 0; s < samples; s++) {
      this.setTime(t0 + ((t1 - t0) * s) / (samples - 1));
      this.growByInstances(xf, lo, hi);
    }
    this.baseXf.set(savedBaseXf);
    this.shown.set(savedShown);
    this.placedAt = savedTime;
    this.rebuildInstances();
  }

  /**
   * Per instance, 1 where its body's shape changes with time (`deforming_bodies`, the windows of
   * `moving_parts`); null where the bundle cannot say (an older one with moment words), so no
   * instance's history is carried rigidly across moments.
   */
  deformingInstances(): Uint8Array | null {
    if (this.deformingCache !== undefined) return this.deformingCache;
    const m = this.bundle.manifest;
    if (!m.deforming_bodies && (m.motion?.moment_words ?? m.moment_words ?? 0) > 0) {
      this.deformingCache = null;
      return null;
    }
    const bodies = new Set<number>(m.deforming_bodies ?? []);
    for (const mp of m.moving_parts) if (mp.bodies.length > 1) bodies.add(mp.body);
    this.deformingCache = Uint8Array.from(m.instances, (inst) => (bodies.has(inst.body) ? 1 : 0));
    return this.deformingCache;
  }

  /** Set time t (seconds); returns moment words to upload to prg[moment_at..], or null. */
  setTime(t: number): { moments: Uint32Array<ArrayBuffer> | null; moved: boolean } {
    const m = this.bundle.manifest;
    if (!m.time_span || t === this.placedAt) return { moments: null, moved: false };
    this.placedAt = t;
    const [t0, t1] = m.time_span;
    const tc = Math.max(t0, Math.min(t1, t));
    let moved = false;

    // Update time-windowed body roots (e.g. deforming CoreXY belts)
    for (const mp of m.moving_parts) {
      const nb = mp.bodies.length;
      if (nb <= 1) continue;
      const wIdx = Math.min(nb - 1, Math.max(0, Math.floor(((tc - t0) / Math.max(t1 - t0, 1e-12)) * nb)));
      const b = mp.bodies[wIdx];
      if (this.shown[mp.body] !== b) {
        this.shown[mp.body] = b;
        moved = true;
      }
    }

    // Interpolate rigid placements. Use the stored timestamps for both uniform and adaptive tracks.
    let moments: Uint32Array<ArrayBuffer> | null = null;
    if (m.motion) {
      const times = m.motion.times;
      const nT = times.length;
      let k = 0;
      while (k + 1 < nT && times[k + 1] <= tc) k++;
      const s = k + 1 < nT && tc > times[k] ? (tc - times[k]) / (times[k + 1] - times[k]) : 0;

      const groups = m.motion.rigid_groups;
      const groupXf = this.bundle.motionGroupXf;
      const memberRel = this.bundle.motionMemberRel;
      if (groups && groups.length > 0 && groupXf && memberRel) {
        const k1 = Math.min(k + 1, nT - 1);
        const stride = groups.length * 12;
        const lead = this.leadScratch;
        let memIdx = 0;
        for (let g = 0; g < groups.length; g++) {
          blendXf(groupXf, k * stride + g * 12, groupXf, k1 * stride + g * 12, s, lead, 0);
          const members = groups[g];
          for (let j = 0; j < members.length; j++) composeXfInto(lead, 0, memberRel, memIdx++ * 12, this.baseXf, members[j] * 12);
        }
        moved = true;
      } else {
        const moving = m.motion.moving_instances;
        const xfs = this.bundle.motionXf;
        if (xfs && moving.length > 0) {
          const stride = moving.length * 12;
          const k1 = Math.min(k + 1, nT - 1);
          for (let j = 0; j < moving.length; j++) {
            const inst = moving[j];
            blendXf(xfs, k * stride + j * 12, xfs, k1 * stride + j * 12, s, this.baseXf, inst * 12);
          }
          moved = true;
        }
      }

      const mm = this.bundle.motionMoments;
      const mw = m.motion.moment_words;
      if (this.momentAt) {
        moments = this.momentAt(tc);
      } else if (mm && mw > 0) {
        moments = new Uint32Array(mw);
        const k1 = Math.min(k + 1, nT - 1);
        if (s === 0 || k === k1) {
          moments.set(mm.subarray(k * mw, (k + 1) * mw));
        } else {
          const f32 = new Float32Array(mm.buffer, mm.byteOffset, mm.length);
          const outF = new Float32Array(moments.buffer);
          for (let w = 0; w < mw; w++) {
            const a = f32[k * mw + w];
            const b = f32[k1 * mw + w];
            outF[w] = a + (b - a) * s;
          }
        }
      }
    }

    if (moved) {
      this.updateMovingInstances();
    }
    return { moments, moved };
  }

  /** Fast incremental update for only moving/window-swapped instances (zero allocations, skips static parts). */
  private updateMovingInstances(): void {
    const dyn = this.movingInsts;
    for (let idx = 0; idx < dyn.length; idx++) this.applyInstanceTransform(dyn[idx]);
  }

  /** Re-place only `indices` (their overrides' `transform`/`offset` changed): `xf`, `toBody` and their `Inst` words. */
  updateDirtyInstances(indices: ArrayLike<number>): void {
    const n = this.bundle.manifest.instances.length;
    for (let k = 0; k < indices.length; k++) {
      const i = indices[k];
      if (i >= 0 && i < n) this.applyInstanceTransform(i);
    }
  }

  /**
   * Instance `i`'s effective placement `xf = transform * baseXf (+ offset)` (composed in f64), its
   * inverse `toBody` (f64), and its `Inst` words: the inverse over the unit split hi/lo, then the
   * shown body's tree, anchor, corner and unit. (shader.wgsl turns normals by `m0..m2` transposed,
   * exact for any invertible placement once `toBody = inv(xf)`.)
   */
  private applyInstanceTransform(i: number): void {
    const m = this.bundle.manifest;
    const f = this.instFloats;
    const u = this.instWords;
    const inst = m.instances[i];
    const ov = this.overrides.get(i);
    const xOff = i * 12;
    const xf = this.xf;
    if (ov && finiteXf(ov.transform)) {
      composeXfInto(ov.transform, 0, this.baseXf, xOff, xf, xOff);
    } else {
      for (let k = 0; k < 12; k++) xf[xOff + k] = this.baseXf[xOff + k];
    }
    if (ov?.offset) {
      xf[xOff + 3] += ov.offset[0];
      xf[xOff + 7] += ov.offset[1];
      xf[xOff + 11] += ov.offset[2];
    }
    const b: BodyPlacing = m.bodies[this.shown[inst.body]];
    invertXfInto(xf, xOff, this.toBody, xOff);
    const base = i * INST_WORDS;
    for (let r = 0; r < 3; r++) {
      const invU = 1 / b.unit[r];
      for (let c = 0; c < 3; c++) {
        const v = this.toBody[xOff + r * 4 + c] * invU;
        const hi = Math.fround(v);
        f[base + r * 4 + c] = hi;
        f[base + INST_S + r * 4 + c] = Math.fround(v - hi);
      }
    }
    f[base + 12] = b.n[0]; f[base + 13] = b.n[1]; f[base + 14] = b.n[2]; f[base + 15] = b.n[3];
    u[base + 16] = b.root;
    u[base + 17] = b.depth;
    u[base + 18] = b.la;
    u[base + 19] = inst.body;
    f[base + 20] = b.anchor[0]; f[base + 21] = b.anchor[1]; f[base + 22] = b.anchor[2]; f[base + 23] = b.anchor[3];
    f[base + 36] = b.lo[0]; f[base + 37] = b.lo[1]; f[base + 38] = b.lo[2];
    f[base + 40] = b.unit[0]; f[base + 41] = b.unit[1]; f[base + 42] = b.unit[2]; f[base + 43] = this.deformingInstances()?.[i] ?? 1;
  }

  /**
   * Fast O(N) bottom-up TLAS BVH refit for animation frames (zero allocations).
   * Refits the leaves of the timeline's moving instances (unless `includeMoving` is false) and of
   * `extraInsts` (parts whose override placement changed); falls back to a full SAH `buildTables()`
   * only if no cached topology exists or the refit bloated the internal nodes' area by > 1.85x.
   */
  refitTables(
    extraInsts?: ArrayLike<number>,
    opts?: { includeMoving?: boolean },
  ): {
    words: Uint32Array<ArrayBuffer>;
    roots: [number, number];
    irecAt: number;
    looksAt: number;
    tlasWordLen: number;
    full: boolean;
  } {
    const lt = this.lastTables;
    if (!lt) {
      const t = this.buildTables(this.rebuildInstances());
      return { ...t, tlasWordLen: t.irecAt, full: true };
    }
    const m = this.bundle.manifest;
    const tf = lt.floats;
    const tu = lt.words;
    const leafNode = lt.leafNodeOfInst;
    const refitLeaf = (i: number) => {
      const node = leafNode[i];
      if (node < 0) return;
      const b = m.bodies[this.shown[m.instances[i].body]];
      affineBoxInto(this.xf, i * 12, b.bounds_lo, b.bounds_hi, 1e-3, tf, node * 8);
    };

    // 1. Update leaf AABBs in place for only the moving instances and `extraInsts`.
    if (opts?.includeMoving !== false) {
      const dyn = this.movingInsts;
      for (let idx = 0; idx < dyn.length; idx++) refitLeaf(dyn[idx]);
    }
    if (extraInsts) {
      const n = leafNode.length;
      for (let idx = 0; idx < extraInsts.length; idx++) {
        const i = extraInsts[idx];
        if (i >= 0 && i < n) refitLeaf(i);
      }
    }

    // 2. Bottom-up refit: parents always have lower indices than their children (`first = nodeCount; nodeCount += 2`).
    let totalInternalSa = 0;
    for (let n = lt.nodeCount - 1; n >= 0; n--) {
      const w = n * 8;
      if (tu[w + 7] === NO_TREE) continue;
      const a = tu[w + 3] * 8;
      const b = a + 8;
      const lx = tf[a + 0] < tf[b + 0] ? tf[a + 0] : tf[b + 0];
      const ly = tf[a + 1] < tf[b + 1] ? tf[a + 1] : tf[b + 1];
      const lz = tf[a + 2] < tf[b + 2] ? tf[a + 2] : tf[b + 2];
      const hx = tf[a + 4] > tf[b + 4] ? tf[a + 4] : tf[b + 4];
      const hy = tf[a + 5] > tf[b + 5] ? tf[a + 5] : tf[b + 5];
      const hz = tf[a + 6] > tf[b + 6] ? tf[a + 6] : tf[b + 6];
      tf[w + 0] = lx; tf[w + 1] = ly; tf[w + 2] = lz;
      tf[w + 4] = hx; tf[w + 5] = hy; tf[w + 6] = hz;
      const dx = hx - lx, dy = hy - ly, dz = hz - lz;
      totalInternalSa += dx * dy + dy * dz + dz * dx;
    }

    // 3. Guard against BVH overlap bloat when parts travel far: trigger a clean SAH rebuild only if
    //    total internal-node surface area grows > 1.85x from the last SAH build.
    if (lt.baseInternalSa > 0 && totalInternalSa > lt.baseInternalSa * 1.85) {
      const t = this.buildTables(this.rebuildInstances());
      return { ...t, tlasWordLen: t.irecAt, full: true };
    }
    return {
      words: lt.words,
      roots: lt.roots,
      irecAt: lt.irecAt,
      looksAt: lt.looksAt,
      tlasWordLen: lt.nodeCount * 8,
      full: false,
    };
  }

  rebuildInstances(): LeafBox[] {
    const m = this.bundle.manifest;
    const leaves: LeafBox[] = [];
    const box = [0, 0, 0, 0, 0, 0, 0, 0];
    for (let i = 0; i < m.instances.length; i++) {
      this.applyInstanceTransform(i);
      const inst = m.instances[i];
      const ov = this.overrides.get(i);
      const b: BodyPlacing = m.bodies[this.shown[inst.body]];
      if (b.empty || ov?.hidden) continue;
      affineBoxInto(this.xf, i * 12, b.bounds_lo, b.bounds_hi, 1e-3, box, 0);
      leaves.push({ inst: i, clear: clearOf(inst, ov, this.allowClearOverrides), lo: [box[0], box[1], box[2]], hi: [box[4], box[5], box[6]] });
    }
    return leaves;
  }

  /** Double-precision eye-to-body split (mirrors Scene::set_eye). */
  setEye(eye: V3): void {
    const m = this.bundle.manifest;
    const f = this.instFloats;
    const tb = this.toBody;
    const ex = eye[0], ey = eye[1], ez = eye[2];
    const nInst = m.instances.length;
    for (let i = 0; i < nInst; i++) {
      const b = m.bodies[this.shown[m.instances[i].body]];
      const off = i * 12;
      const base = i * INST_WORDS;
      for (let r = 0; r < 3; r++) {
        const o = off + r * 4;
        const v = (tb[o] * ex + tb[o + 1] * ey + tb[o + 2] * ez + tb[o + 3] - b.lo[r]) / b.unit[r];
        const hi = Math.fround(v);
        f[base + r * 4 + 3] = hi;
        f[base + INST_S + r * 4 + 3] = Math.fround(v - hi);
      }
    }
  }

  /** Build packed tables buffer: [tlas (solid + clear) | irec | looks]. */
  buildTables(leaves: LeafBox[]): { words: Uint32Array<ArrayBuffer>; roots: [number, number]; irecAt: number; looksAt: number } {
    const t = packTables(this.bundle.manifest, leaves, this.overrides, this.allowClearOverrides);
    this.lastTables = { ...t, roots: [t.roots[0], t.roots[1]] };
    return { words: t.words, roots: t.roots, irecAt: t.irecAt, looksAt: t.looksAt };
  }
}

/**
 * `lo`/`hi` grown by the 8 corners of body `b`'s box placed by `xf[off..+12]` (none where it is
 * missing or empty).
 */
export function growByCorners(xf: ArrayLike<number>, off: number, b: BodyPlacing | undefined, lo: V3, hi: V3): void {
  if (!b || b.empty) return;
  for (let corner = 0; corner < 8; corner++) {
    const px = corner & 1 ? b.bounds_hi[0] : b.bounds_lo[0];
    const py = corner & 2 ? b.bounds_hi[1] : b.bounds_lo[1];
    const pz = corner & 4 ? b.bounds_hi[2] : b.bounds_lo[2];
    for (let r = 0; r < 3; r++) {
      const v = xf[off + r * 4] * px + xf[off + r * 4 + 1] * py + xf[off + r * 4 + 2] * pz + xf[off + r * 4 + 3];
      if (v < lo[r]) lo[r] = v;
      if (v > hi[r]) hi[r] = v;
    }
  }
}
