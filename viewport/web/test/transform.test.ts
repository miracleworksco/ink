// Live SE(3) per-joint overrides (`PartOverride.transform`): the placement math, the exact boxes the
// tables refit to, and a player on mocks of WebGPU (no GPU under `bun test`) that moves a part by
// refitting its leaf, carries the history by its rigid motion, and picks the part where it went.
import { describe, expect, test } from 'bun:test';
import { readFileSync } from 'fs';
import { parseBundleAsync, parseBundleOrDelta, type SceneBundle } from '../src/bundle';
import type { ViewportHandle } from '../src/index';
import { INST_S, INST_WORDS, SceneState, affineBox, composeXf, type PartOverride, type V3 } from '../src/nav';
import { WebGpuPlayer } from '../src/player';

// ---------------------------------------------------------------------------------------------
// Helpers

type Xf = Float64Array;

/** Rotation by `deg` about the unit `axis` through `pivot`, as a 3x4 row-major delta. */
function turn(axis: V3, deg: number, pivot: V3 = [0, 0, 0]): Xf {
  const a = (deg * Math.PI) / 180;
  const [x, y, z] = axis;
  const c = Math.cos(a), s = Math.sin(a), k = 1 - c;
  const R = [
    c + x * x * k, x * y * k - z * s, x * z * k + y * s,
    y * x * k + z * s, c + y * y * k, y * z * k - x * s,
    z * x * k - y * s, z * y * k + x * s, c + z * z * k,
  ];
  const out = new Float64Array(12);
  for (let r = 0; r < 3; r++) {
    for (let col = 0; col < 3; col++) out[r * 4 + col] = R[r * 3 + col];
    out[r * 4 + 3] = pivot[r] - (R[r * 3] * pivot[0] + R[r * 3 + 1] * pivot[1] + R[r * 3 + 2] * pivot[2]);
  }
  return out;
}

const apply = (x: ArrayLike<number>, p: V3, off = 0): V3 =>
  [0, 1, 2].map((r) => x[off + r * 4] * p[0] + x[off + r * 4 + 1] * p[1] + x[off + r * 4 + 2] * p[2] + x[off + r * 4 + 3]) as V3;

function corners(lo: ArrayLike<number>, hi: ArrayLike<number>): V3[] {
  const out: V3[] = [];
  for (let c = 0; c < 8; c++) out.push([c & 1 ? hi[0] : lo[0], c & 2 ? hi[1] : lo[1], c & 4 ? hi[2] : lo[2]]);
  return out;
}

function expectClose(a: ArrayLike<number>, b: ArrayLike<number>, tol: number) {
  expect(a.length).toBe(b.length);
  for (let i = 0; i < a.length; i++) {
    if (Math.abs(a[i] - b[i]) > tol) throw new Error(`index ${i}: ${a[i]} vs ${b[i]} (tol ${tol})`);
  }
}

/** `[magic | version | json_len | bin_len | json, padded to 16 | bin]` (bundle.rs `framed`). */
function framed(manifest: object, bin: Uint8Array): ArrayBuffer {
  const json = new TextEncoder().encode(JSON.stringify(manifest));
  const at = (16 + json.length + 15) & ~15;
  const out = new Uint8Array(at + bin.length);
  out.set(new TextEncoder().encode('INKB'), 0);
  const v = new DataView(out.buffer);
  v.setUint32(4, 2, true);
  v.setUint32(8, json.length, true);
  v.setUint32(12, bin.length, true);
  out.set(json, 16);
  out.set(bin, at);
  return out.buffer;
}

type BodySpec = { lo: V3; hi: V3; unit?: V3 };

/** A static bundle: `bodies` (their local boxes), and instances `[body, xf]`. */
function scene(bodies: BodySpec[], instances: Array<[number, ArrayLike<number>]>): SceneBundle {
  const manifest = {
    name: 'm',
    lo: [-1000, -1000, -1000],
    hi: [1000, 1000, 1000],
    cell: 0.01,
    clear_needs_formulas: false,
    bodies: bodies.map((b) => ({
      n: [8, 8, 8, 0], anchor: [4, 4, 4, 0], lo: b.lo, unit: b.unit ?? [1, 1, 1], root: 0, depth: 1, la: 255, empty: false,
      bounds_lo: b.lo, bounds_hi: b.hi,
    })),
    shown: bodies.map((_, i) => i),
    instances: instances.map(([body, xf], i) => ({ path: `root/p${i}`, body, look: 0, clear: false, xf: Array.from(xf) })),
    looks: [[0.5, 0.5, 0.5, 0, 0.5, 0, 0, 0]],
    moving_parts: [],
    time_span: null,
    motion: null,
    geo_bytes: 64,
    meta_aidx: 4, meta_ops: 4, prg_len: 12, tree_at: 12, surf_at: 14, moment_at: 12, moment_words: 0, grids_at: 12, fence_at: 12,
    has_moving: false, marched: 0, interp: null, geo_offset: 0,
  };
  const read = parseBundleOrDelta(framed(manifest, new Uint8Array(64)));
  if (read.kind !== 'full') throw new Error('a bundle');
  return read.bundle;
}

const IDENT = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0];
const at = (t: V3) => [1, 0, 0, t[0], 0, 1, 0, t[1], 0, 0, 1, t[2]];

type Tables = { floats: Float32Array; leafNodeOfInst: Int32Array; nodeCount: number; roots: [number, number]; words: Uint32Array };
const tablesOf = (st: SceneState) => (st as unknown as { lastTables: Tables }).lastTables;

/** The leaf box the tables hold for instance `i`: `[lo, hi]`. */
function leafBox(st: SceneState, i: number): [V3, V3] {
  const t = tablesOf(st);
  const n = t.leafNodeOfInst[i];
  expect(n).toBeGreaterThanOrEqual(0);
  const f = t.floats;
  return [[f[n * 8], f[n * 8 + 1], f[n * 8 + 2]], [f[n * 8 + 4], f[n * 8 + 5], f[n * 8 + 6]]];
}

/** Every corner of instance `i`'s box strictly inside its leaf, and the leaf within `1e-3 + 1e-4` of them. */
function expectTightLeaf(st: SceneState, i: number) {
  const m = st.bundle.manifest;
  const b = m.bodies[st.shown[m.instances[i].body]];
  const [lo, hi] = leafBox(st, i);
  const tlo: V3 = [Infinity, Infinity, Infinity];
  const thi: V3 = [-Infinity, -Infinity, -Infinity];
  for (const c of corners(b.bounds_lo, b.bounds_hi)) {
    const p = apply(st.xf, c, i * 12);
    for (let r = 0; r < 3; r++) {
      expect(p[r]).toBeGreaterThan(lo[r]);
      expect(p[r]).toBeLessThan(hi[r]);
      tlo[r] = Math.min(tlo[r], p[r]);
      thi[r] = Math.max(thi[r], p[r]);
    }
  }
  for (let r = 0; r < 3; r++) {
    // (Plus the singles' rounding of the stored box, which far from the origin is more than 1e-4.)
    expect(tlo[r] - lo[r]).toBeLessThanOrEqual(1e-3 + Math.max(1e-4, ulp32(lo[r])));
    expect(hi[r] - thi[r]).toBeLessThanOrEqual(1e-3 + Math.max(1e-4, ulp32(hi[r])));
  }
}

/** The gap between `v` and the next single. */
function ulp32(v: number): number {
  const a = Math.abs(v);
  return a === 0 ? 1.4e-45 : 2 ** (Math.floor(Math.log2(a)) - 23);
}

/** Every internal node of the solid tree holds both its children. */
function expectNested(st: SceneState) {
  const t = tablesOf(st);
  const f = t.floats;
  const u = t.words;
  for (let n = 0; n < t.nodeCount; n++) {
    const w = n * 8;
    if (u[w + 7] === 0xffffffff) continue;
    for (const c of [u[w + 3], u[w + 3] + 1]) {
      for (let r = 0; r < 3; r++) {
        expect(f[c * 8 + r]).toBeGreaterThanOrEqual(f[w + r]);
        expect(f[c * 8 + 4 + r]).toBeLessThanOrEqual(f[w + 4 + r]);
      }
    }
  }
}

/** Set overrides as the player does: re-place the moved parts, then refit their leaves. */
function move(st: SceneState, entries: Array<[number, PartOverride]>) {
  const diff = st.setOverrides(entries);
  st.updateDirtyInstances(diff.dirtyTransformInsts);
  return { diff, tables: st.refitTables(diff.dirtyTransformInsts, { includeMoving: false }) };
}

/** A base pose that is not the identity: turned 30 deg about x, then placed at (5, -3, 7). */
const BASE = (() => {
  const x = turn([1, 0, 0], 30);
  x[3] = 5; x[7] = -3; x[11] = 7;
  return x;
})();

// ---------------------------------------------------------------------------------------------

describe('SE(3) placement math', () => {
  test("a delta is left-multiplied onto the part's placement: world' = D * B, about an off-origin pivot", () => {
    const D = turn([0, 0, 1], 90, [10, 0, 0]);
    const W = composeXf(D, BASE);
    // The pivot is fixed by D; a body point lands where D takes where B put it.
    expectClose(apply(D, [10, 0, 0]), [10, 0, 0], 1e-12);
    for (const p of [[0, 0, 0], [1, 2, 3], [-4, 5, -6]] as V3[]) expectClose(apply(W, p), apply(D, apply(BASE, p)), 1e-12);
    // Composition is not commuted: B * D is another placement.
    expect(Math.abs(composeXf(BASE, D)[3] - W[3])).toBeGreaterThan(1);

    const st = new SceneState(scene([{ lo: [-1, -1, -1], hi: [1, 1, 1] }], [[0, IDENT], [0, BASE]]));
    // (No tables yet: any change is structural, the first build places everything.)
    expect(st.setOverrides([[1, { offset: [0, 0, 0] }]]).structural).toBe(true);
    st.clearOverrides();
    st.buildTables(st.rebuildInstances());
    const diff = st.setOverrides([[1, { transform: Float32Array.from(D) }]]);
    expect(diff).toEqual({ structural: false, dirtyTransformInsts: [1] });
    st.updateDirtyInstances(diff.dirtyTransformInsts);
    expectClose(st.xf.subarray(12, 24), W, 1e-5);
    expectClose(st.xf.subarray(0, 12), IDENT, 0); // (the other part, untouched)
    expectClose(st.baseXf.subarray(12, 24), Float32Array.from(BASE), 0); // (its base, kept)

    // `offset` with `transform`: added to the composed translation; alone, as it always was.
    st.setOverrides([[1, { transform: Array.from(D), offset: [1, 2, 3] }]]);
    st.rebuildInstances();
    expectClose(st.xf.subarray(12, 24), W.map((v, k) => v + (k === 3 ? 1 : k === 7 ? 2 : k === 11 ? 3 : 0)), 1e-5);
    st.setOverrides([[1, { offset: [1, 2, 3] }]]);
    st.rebuildInstances();
    expectClose(st.xf.subarray(12, 24), Array.from(BASE, (v, k) => v + (k === 3 ? 1 : k === 7 ? 2 : k === 11 ? 3 : 0)), 1e-5);
    // A transform that is short or not finite is no transform.
    st.setOverrides([[1, { transform: [1, 0, 0] }], [0, { transform: [NaN, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0] }]]);
    st.rebuildInstances();
    expectClose(st.xf.subarray(12, 24), Float32Array.from(BASE), 0);
    expectClose(st.xf.subarray(0, 12), IDENT, 0);
  });

  test("an instance's inverse, its Inst words' hi/lo split, and its turned normals are exact", () => {
    const unit: V3 = [0.5, 0.25, 2];
    const st = new SceneState(scene([{ lo: [-2, -1, -3], hi: [2, 1, 3], unit }], [[0, BASE]]));
    const D = turn([1 / Math.sqrt(3), 1 / Math.sqrt(3), 1 / Math.sqrt(3)], 73, [4, -2, 9]);
    st.setOverrides([[0, { transform: Float32Array.from(D), offset: [0.25, -0.5, 1] }]]);
    st.updateDirtyInstances([0]);
    const xf = st.xf.subarray(0, 12);
    const tb = st.toBody.subarray(0, 12);
    // toBody * world == I (f64 inverse of the f32 placement).
    for (let r = 0; r < 3; r++) {
      for (let c = 0; c < 4; c++) {
        let v = tb[r * 4] * xf[c] + tb[r * 4 + 1] * xf[4 + c] + tb[r * 4 + 2] * xf[8 + c] + (c === 3 ? tb[r * 4 + 3] : 0);
        expect(Math.abs(v - (r === c ? 1 : 0))).toBeLessThan(1e-12);
      }
    }
    // m0..m2 + s0..s2 == toBody / unit, to f64's last bits (hi/lo split).
    const f = st.instFloats;
    for (let r = 0; r < 3; r++) {
      for (let c = 0; c < 3; c++) {
        const want = tb[r * 4 + c] / unit[r];
        const hi = f[r * 4 + c];
        const lo = f[INST_S + r * 4 + c];
        expect(hi).toBe(Math.fround(want));
        expect(Math.abs(hi + lo - want)).toBeLessThan(Math.abs(want) * 1e-13 + 1e-15);
      }
    }
    expect(INST_WORDS).toBeGreaterThan(INST_S + 12);
    // shader.wgsl: n_world ∝ m0.xyz * g.x + m1.xyz * g.y + m2.xyz * g.z, g the grid gradient (n_body * unit).
    const W = composeXf(D, BASE);
    for (const nb of [[1, 0, 0], [0, 1, 0], [0, 0, 1], [0.6, -0.8, 0]] as V3[]) {
      const g = [nb[0] * unit[0], nb[1] * unit[1], nb[2] * unit[2]];
      const n = [0, 1, 2].map((c) => (f[c] + f[INST_S + c]) * g[0] + (f[4 + c] + f[INST_S + 4 + c]) * g[1] + (f[8 + c] + f[INST_S + 8 + c]) * g[2]);
      const len = Math.hypot(n[0], n[1], n[2]);
      const want = [0, 1, 2].map((r) => W[r * 4] * nb[0] + W[r * 4 + 1] * nb[1] + W[r * 4 + 2] * nb[2]);
      expectClose(n.map((v) => v / len), want, 2e-6);
    }
  });

  test("Arvo's box is exact: every corner inside, no slack beyond the pad", () => {
    const D = composeXf(turn([0, 1, 0], 37, [3, 3, 3]), BASE);
    const lo: V3 = [-2, -1, -3], hi: V3 = [5, 1, 4];
    const [wl, wh] = affineBox(D, 0, lo, hi);
    const tl = [Infinity, Infinity, Infinity], th = [-Infinity, -Infinity, -Infinity];
    for (const c of corners(lo, hi)) {
      const p = apply(D, c);
      for (let r = 0; r < 3; r++) {
        tl[r] = Math.min(tl[r], p[r]);
        th[r] = Math.max(th[r], p[r]);
      }
    }
    expectClose(wl, tl.map((v) => v - 1e-3), 1e-12);
    expectClose(wh, th.map((v) => v + 1e-3), 1e-12);
  });
});

describe('refitting the tables to moved parts', () => {
  // An arm on a hood pivot amid fixed parts spread wide (so its swing is a refit, not a rebuild).
  const arm = () =>
    new SceneState(
      scene(
        [{ lo: [0, -2, -2], hi: [40, 2, 2] }, { lo: [-10, -10, -10], hi: [10, 10, 10] }],
        [[0, at([0, 0, 0])], [1, at([-200, -200, 0])], [1, at([200, -200, 0])], [1, at([-200, 200, 0])], [1, at([200, 200, 0])]],
      ),
    );

  test('a bounded joint (0 -> 45 -> 90 -> 135 deg about an off-origin pivot) refits a tight exact leaf, never clipping', () => {
    const st = arm();
    st.buildTables(st.rebuildInstances());
    const builds = countBuilds(st);
    expectTightLeaf(st, 0);
    for (const deg of [0, 45, 90, 135, 90, 0]) {
      const D = turn([0, 1, 0], -deg, [2, 0, 0]);
      const { diff, tables } = move(st, [[0, { transform: Float32Array.from(D) }]]);
      expect(diff.structural).toBe(false);
      expect(tables.full).toBe(false);
      expectClose(st.xf.subarray(0, 12), D, 1e-6);
      expectTightLeaf(st, 0);
      expectNested(st);
    }
    expect(builds()).toBe(0);
    // The same pose from scratch: the refit leaf is the rebuilt one.
    const refit = leafBox(st, 0);
    st.buildTables(st.rebuildInstances());
    expectClose(leafBox(st, 0).flat(), refit.flat(), 1e-5);
  });

  test('a spinning drive (0 -> 1440 deg) refits in place every frame from a reused scratch buffer', () => {
    const st = arm();
    st.buildTables(st.rebuildInstances());
    const builds = countBuilds(st);
    const scratch = new Float32Array(12);
    let fulls = 0;
    for (let deg = 0; deg <= 1440; deg += 7.5) {
      scratch.set(turn([0, 0, 1], deg, [20, 0, 0]));
      const { diff, tables } = move(st, [[0, { transform: scratch }]]);
      if (deg > 0) expect(diff.dirtyTransformInsts).toEqual([0]);
      if (tables.full) fulls++;
      // What is stored is its own: the caller reusing its scratch changes nothing until it sets again.
      const stored = st.overrides.get(0)!.transform as Float32Array;
      expect(stored).not.toBe(scratch);
      scratch.fill(0);
      expectClose(stored, Float32Array.from(turn([0, 0, 1], deg, [20, 0, 0])), 0);
      expectTightLeaf(st, 0);
      if (deg % 360 === 0) expectClose(st.xf.subarray(0, 12), IDENT, 1e-5);
    }
    expect(fulls).toBe(0);
    expect(builds()).toBe(0);
    // The same pose again is no change; dropping the transform re-places the part.
    scratch.set(turn([0, 0, 1], 1440, [20, 0, 0]));
    expect(st.setOverrides([[0, { transform: scratch }]])).toEqual({ structural: false, dirtyTransformInsts: [] });
    expect(st.hasTransformOverrides()).toBe(true);
    expect(st.hasAppearanceOverrides()).toBe(false);
    expect(st.clearOverrides()).toEqual({ structural: false, dirtyTransformInsts: [0] });
    expect(st.hasTransformOverrides()).toBe(false);
    // Appearance is structural; placement alongside it is still named.
    expect(st.setOverrides([[0, { color: [1, 0, 0], offset: [1, 0, 0] }]])).toEqual({ structural: true, dirtyTransformInsts: [0] });
    expect(st.setOverrides([[0, { color: [1, 0, 0], offset: [1, 0, 0] }]])).toEqual({ structural: false, dirtyTransformInsts: [] });
    expect(st.setOverrides([[0, { color: [1, 0, 0], offset: [1, 0, 0] }], [1, { hidden: true }]]).structural).toBe(true);
  });

  test('a part sent far off center bloats the tree: a clean full rebuild with exact bounds', () => {
    const st = arm();
    st.buildTables(st.rebuildInstances());
    const D = turn([0, 0, 1], 60, [-5000, 3000, 0]);
    D[11] += 4000;
    const { tables } = move(st, [[0, { transform: Float32Array.from(D) }]]);
    expect(tables.full).toBe(true);
    expect(tables.tlasWordLen).toBe(tables.irecAt);
    for (let i = 0; i < 5; i++) expectTightLeaf(st, i);
    expectNested(st);
    // ...and back, a refit of the fresh tree.
    expect(move(st, [[0, { transform: Float32Array.from(composeXf(D, turn([0, 0, 1], 1, [-5000, 3000, 4000]))) }]]).tables.full).toBe(false);
    expectTightLeaf(st, 0);
    // A plain refit (no arguments) still works as before for the timeline's callers.
    expect(st.refitTables().full).toBe(false);
  });

  test('a hidden part moved has no leaf to refit, and is placed when shown', () => {
    const st = arm();
    st.setOverrides([[0, { hidden: true }]]);
    st.buildTables(st.rebuildInstances());
    expect(tablesOf(st).leafNodeOfInst[0]).toBe(-1);
    const D = turn([0, 1, 0], 45, [2, 0, 0]);
    const { tables } = move(st, [[0, { hidden: true, transform: Float32Array.from(D) }]]);
    expect(tables.full).toBe(false);
    st.setOverrides([[0, { transform: Float32Array.from(D) }]]);
    st.buildTables(st.rebuildInstances());
    expectTightLeaf(st, 0);
  });
});

function countBuilds(st: SceneState): () => number {
  let n = 0;
  const orig = st.buildTables.bind(st);
  st.buildTables = (leaves) => {
    n++;
    return orig(leaves);
  };
  return () => n;
}

const moving = () => parseBundleAsync(readFileSync(new URL('./moving.inkb', import.meta.url)).buffer as ArrayBuffer);

describe('with the timeline', () => {
  test("setTime and a transform override together: world' = D * B(t), refit with the moving parts", async () => {
    const b = await moving();
    const st = new SceneState(b);
    const plain = new SceneState(await moving());
    st.buildTables(st.rebuildInstances());
    const D = turn([0, 0, 1], 90, [3, 0, 0]);
    // Instance 0 (the slider) moves with time; instance 1 is placed by its override alone.
    move(st, [[0, { transform: Float32Array.from(D) }], [1, { transform: Float32Array.from(turn([1, 0, 0], 45, [0, 10, 0])) }]]);
    for (const t of [0, 0.25, 0.5, 0.75, 1]) {
      const { moved } = st.setTime(t);
      plain.setTime(t);
      expect(moved).toBe(true);
      expectClose(st.baseXf, plain.baseXf, 0); // (the timeline's placement, untouched by overrides)
      expectClose(st.xf.subarray(0, 12), composeXf(D, plain.baseXf.subarray(0, 12)), 1e-5);
      expectClose(st.xf.subarray(12, 24), composeXf(turn([1, 0, 0], 45, [0, 10, 0]), plain.baseXf.subarray(12, 24)), 1e-5);
      const tables = st.refitTables();
      expect(tables.full).toBe(false);
      expectTightLeaf(st, 0);
    }
    // A joint moved mid-play: its leaf and the moving ones refit together.
    st.setTime(0.3);
    const D2 = turn([0, 0, 1], 180, [3, 0, 0]);
    const diff = st.setOverrides([[0, { transform: Float32Array.from(D2) }], [1, { transform: Float32Array.from(turn([1, 0, 0], 45, [0, 10, 0])) }]]);
    expect(diff.dirtyTransformInsts).toEqual([0]);
    st.updateDirtyInstances(diff.dirtyTransformInsts);
    expect(st.refitTables(diff.dirtyTransformInsts).full).toBe(false);
    expectTightLeaf(st, 0);
  });
});

// ---------------------------------------------------------------------------------------------
// A player on mocks (as compile.test.ts): what it wrote to which buffer, and what it picks.

/** Anything at all: a call, a property, a `new`, each another (never a promise). */
function stub(): any {
  return new Proxy(function () {}, {
    get: (_, k) => (k === 'then' ? undefined : k === Symbol.toPrimitive ? () => 1 : stub()),
    apply: () => stub(),
    construct: () => stub(),
  });
}
const flags = new Proxy({}, { get: () => 1 });
const g = globalThis as Record<string, unknown>;
for (const k of ['GPUBufferUsage', 'GPUTextureUsage', 'GPUShaderStage', 'GPUMapMode']) g[k] ??= flags;

function mockPlayer() {
  const writes: Array<{ label: string; at: number; bytes: number; data: ArrayBuffer }> = [];
  /** What a mapped buffer reads back (pick's G-buffer and veil pixel). */
  const readback = { bytes: new ArrayBuffer(256) };
  const buffer = (d: { label?: string; size: number }) =>
    new Proxy(
      {
        label: d.label ?? '',
        size: d.size,
        destroy() {},
        unmap() {},
        mapAsync: async () => {},
        getMappedRange: () => readback.bytes.slice(0, Math.max(d.size, 0)),
      } as Record<string | symbol, unknown>,
      { get: (t, k) => (k in t ? t[k] : k === 'then' ? undefined : stub()) },
    );
  const device = new Proxy(
    {
      limits: { maxStorageBufferBindingSize: 1 << 30, maxBufferSize: 1 << 30, maxTextureArrayLayers: 256, maxTextureDimension2D: 8192 },
      createBuffer: buffer,
      createShaderModule: (d: { label: string; code: string }) => ({ label: d.label, code: d.code }),
      createComputePipelineAsync: (d: { label: string }) => Promise.resolve({ label: d.label, getBindGroupLayout: () => ({}) }),
      createRenderPipelineAsync: (d: { label: string }) => Promise.resolve({ label: d.label }),
      queue: new Proxy(
        {
          writeBuffer: (b: { label?: string }, at: number, data: ArrayBufferView | ArrayBuffer, off = 0, len?: number) => {
            const view = data instanceof ArrayBuffer ? new Uint8Array(data) : new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
            const el = data instanceof ArrayBuffer ? 1 : (data as unknown as { BYTES_PER_ELEMENT?: number }).BYTES_PER_ELEMENT ?? 1;
            const bytes = len !== undefined ? len * el : view.byteLength - off * el;
            writes.push({ label: b?.label ?? '', at, bytes, data: view.slice(off * el, off * el + bytes).buffer });
          },
          submit() {},
          onSubmittedWorkDone: async () => {},
        } as Record<string | symbol, unknown>,
        { get: (t, k) => (k in t ? t[k] : k === 'then' ? undefined : stub()) },
      ),
    } as Record<string | symbol, unknown>,
    { get: (t, k) => (k in t ? t[k] : k === 'then' ? undefined : stub()) },
  );
  const canvas = { width: 64, height: 48, clientWidth: 64, clientHeight: 48, getBoundingClientRect: () => ({ left: 0, top: 0, width: 64, height: 48 }) };
  const Player = WebGpuPlayer as unknown as new (...a: unknown[]) => WebGpuPlayer;
  const p = new Player(canvas, device, stub(), 'rgba8unorm', true, stub(), stub(), stub(), stub(), new Map()) as WebGpuPlayer & Record<string, any>;
  return { p, writes, readback };
}

async function frames(p: WebGpuPlayer, n: number) {
  for (let i = 0; i < n; i++) {
    p.markDirty(true);
    await p.step(0.016);
  }
}

describe('the player with transform overrides', () => {
  test('says it supports them, as does the viewport handle', () => {
    const { p } = mockPlayer();
    expect(p.supportsTransformOverrides).toBe(true);
    const handleSays: ViewportHandle['supportsTransformOverrides'] = true;
    expect(handleSays).toBe(true);
    expect(readFileSync(new URL('../src/index.ts', import.meta.url), 'utf8')).toContain('supportsTransformOverrides: true as const');
  });

  test('a spinning drive refits only the tree each frame and carries the history by its rigid motion', async () => {
    const { p, writes } = mockPlayer();
    await p.loadBundle(await moving());
    await p.compileReady;
    await frames(p, 3);
    const st = p.state as SceneState;
    const builds = countBuilds(st);
    const D = (deg: number) => turn([0, 0, 1], deg, [0, 0, 0]);
    const scratch = new Float32Array(12);
    let rigidWrites = 0;
    for (let k = 1; k <= 24; k++) {
      scratch.set(D(k * 60)); // 0 -> 1440 deg
      const version = p.overrideTransformVersion;
      p.setPartOverrides(new Map([[0, { transform: scratch }]]));
      expect(p.overridesDirty).toBe(false);
      expect(p.overrideTransformVersion).toBe(version + 1);
      // Placed at once (before any frame): what focus and pick read.
      expectClose(st.xf.subarray(0, 12), composeXf(D(k * 60), st.baseXf.subarray(0, 12)), 1e-5);
      scratch.fill(0); // (the caller reusing its buffer)
      writes.length = 0;
      await frames(p, 1);
      const tables = writes.filter((w) => w.label === 'tables');
      expect(tables.length).toBe(1);
      expect(tables[0].bytes).toBe(tablesOf(st).nodeCount * 8 * 4); // (the tree alone)
      expect(p.seedFrom).not.toBeNull();
      if (writes.some((w) => w.label === 'rigid-motion')) rigidWrites++;
      expectTightLeaf(st, 0);
    }
    expect(builds()).toBe(0);
    // After the first spun frame the history is carried by each instance's motion every frame.
    expect(rigidWrites).toBeGreaterThanOrEqual(23);
    expect(p.histValid).toBe(true);
    // The snapshot is a deep copy of what was set.
    const snap = p.getPartOverridesSnapshot()!;
    const snapXf = snap[0].override.transform as Float32Array;
    expectClose(snapXf, Float32Array.from(D(1440)), 0);
    snapXf.fill(9);
    expectClose(p.getPartOverridesSnapshot()![0].override.transform!, Float32Array.from(D(1440)), 0);

    // An appearance change is structural: the tables rebuilt, the history dropped.
    p.setPartOverrides(new Map([[0, { transform: Float32Array.from(D(30)), color: [1, 0, 0] }]]));
    expect(p.overridesDirty).toBe(true);
    expect(p.histValid).toBe(false);
    writes.length = 0;
    await frames(p, 1);
    expect(builds()).toBe(1);
    expect(writes.filter((w) => w.label === 'tables')[0].bytes).toBeGreaterThan(tablesOf(st).nodeCount * 8 * 4);

    // Clearing a placement-only override is a refit too.
    p.setPartOverrides(new Map([[0, { transform: Float32Array.from(D(30)) }]]));
    await frames(p, 1);
    const b0 = builds();
    p.clearPartOverrides();
    expect(p.overridesDirty).toBe(false);
    expectClose(st.xf.subarray(0, 12), st.baseXf.subarray(0, 12), 0);
    await frames(p, 1);
    expect(builds()).toBe(b0);
  });

  test('timeline playback and a joint turned together: refits, and no more rebuilds than the timeline alone makes', async () => {
    const play = async (turned: boolean) => {
      const { p, writes } = mockPlayer();
      await p.loadBundle(await moving());
      await p.compileReady;
      await frames(p, 2);
      const st = p.state as SceneState;
      const builds = countBuilds(st);
      let refits = 0;
      for (let k = 0; k <= 10; k++) {
        p.setTime(k / 10);
        // (The growing part turned about its own center.)
        if (turned) p.setPartOverrides(new Map([[1, { transform: Float32Array.from(turn([1, 0, 0], k * 36, [0, 10, 0])) }]]));
        writes.length = 0;
        const before = builds();
        await frames(p, 1);
        const tw = writes.filter((w) => w.label === 'tables').map((w) => w.bytes);
        if (builds() === before) {
          expect(tw).toEqual([tablesOf(st).nodeCount * 32]); // (the tree alone)
          refits++;
        }
        expectTightLeaf(st, 0);
        if (turned) expectClose(st.xf.subarray(12, 24), composeXf(turn([1, 0, 0], k * 36, [0, 10, 0]), st.baseXf.subarray(12, 24)), 1e-5);
      }
      return { builds: builds(), refits };
    };
    const alone = await play(false);
    const turned = await play(true);
    expect(turned.builds).toBe(alone.builds);
    expect(turned.refits).toBeGreaterThanOrEqual(9);
  });

  test('pick finds a rotated part where it went, and focus frames it there', async () => {
    const { p, readback } = mockPlayer();
    await p.loadBundle(await moving());
    await p.compileReady;
    await frames(p, 2);
    const st = p.state as SceneState;
    const D = turn([0, 1, 0], 90, [30, 0, 0]);
    p.setPartOverrides(new Map([[0, { transform: Float32Array.from(D) }]]));
    // Focus reads the re-placed part at once.
    expect(p.focusInstances([0], false)).toBe(true);
    const m = st.bundle.manifest;
    const body = m.bodies[st.shown[m.instances[0].body]];
    const [lo, hi] = affineBox(st.xf, 0, body.bounds_lo, body.bounds_hi, 0);
    const center: V3 = [(lo[0] + hi[0]) / 2, (lo[1] + hi[1]) / 2, (lo[2] + hi[2]) / 2];
    expectClose(p.center, center, 1e-6);
    expect(center[0]).toBeGreaterThan(20); // (swung about the pivot at x = 30)
    await frames(p, 2);
    // The G-buffer says: the slider, at the distance from the eye to its center.
    const eye = p.lastRenderPose.eye as V3;
    const dist = Math.hypot(center[0] - eye[0], center[1] - eye[1], center[2] - eye[2]);
    const dv = new DataView(readback.bytes);
    dv.setFloat32(0, dist, true);
    dv.setInt32(16, 0, true);
    dv.setUint32(24, 0, true);
    const hit = await p.pick(32, 24);
    expect(hit).not.toBeNull();
    expect(hit!.instance).toBe(0);
    expect(hit!.path).toBe('root/slider');
    // The point is on the rotated part (within a pixel's spread of its center), not where it was.
    for (let r = 0; r < 3; r++) {
      expect(hit!.point[r]).toBeGreaterThan(lo[r] - 0.5);
      expect(hit!.point[r]).toBeLessThan(hi[r] + 0.5);
    }
    expect(Math.hypot(hit!.point[0], hit!.point[1], hit!.point[2])).toBeGreaterThan(20);
  });
});
