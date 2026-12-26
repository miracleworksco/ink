// Deltas (bundle.rs `encode_delta`) parsed and applied, ops blobs rewritten alike for a load and a
// delta, and pipelines compiled once across loads: on mocks of WebGPU (no GPU under `bun test`).
import { describe, expect, test } from 'bun:test';
import { engineBundleUrl, parseDeltaAsync, parseBundleOrDelta, withoutGeometry, type SceneBundle, type SceneManifest } from '../src/bundle';
import { INST_S, INST_WORDS, NOT_RIGID, SceneState, rigidMotion, type V3 } from '../src/nav';
import { buildOpsReg64, rewriteOpsBlobReg64 } from '../src/ops_reg64';
import { PipelineCache } from '../src/pipelines';
import { WebGpuPlayer } from '../src/player';
import { noPasses, passFlagsOf, shaderPlan, type PlanFlags } from '../src/shader_plan';
import { paint, recordingPlayer, settle } from './recording_gpu';

(globalThis as Record<string, unknown>).GPUBufferUsage = { STORAGE: 128, COPY_DST: 8, COPY_SRC: 4, UNIFORM: 64, MAP_READ: 1 };
(globalThis as Record<string, unknown>).GPUMapMode ??= { READ: 1 };

/** `[magic | version | json_len | bin_len | json, padded to 16 | bin]` (bundle.rs `framed`). */
function framed(magic: string, version: number, manifest: object, bin: Uint8Array): ArrayBuffer {
  const json = new TextEncoder().encode(JSON.stringify(manifest));
  const at = (16 + json.length + 15) & ~15;
  const out = new Uint8Array(at + bin.length);
  out.set(new TextEncoder().encode(magic), 0);
  const v = new DataView(out.buffer);
  v.setUint32(4, version, true);
  v.setUint32(8, json.length, true);
  v.setUint32(12, bin.length, true);
  out.set(json, 16);
  out.set(bin, at);
  return out.buffer;
}

const body = { n: [8, 8, 8, 0], anchor: [4, 4, 4, 0], lo: [0, 0, 0], unit: [1, 1, 1], root: 0, depth: 1, la: 255, empty: false, bounds_lo: [0, 0, 0], bounds_hi: [8, 8, 8] };
const instance = (path: string, x: number) => ({ path, body: 0, look: 0, clear: false, xf: [1, 0, 0, x, 0, 1, 0, 0, 0, 0, 1, 0] });
const changing = (paths: string[], geoBytes: number) => ({
  name: 'm',
  lo: [0, 0, 0],
  hi: [8, 8, 8],
  cell: 0.01,
  clear_needs_formulas: false,
  bodies: [body],
  shown: [0],
  instances: paths.map((p, i) => instance(p, i * 10)),
  looks: [[0.5, 0.5, 0.5, 0, 0.5, 0, 0, 0]],
  moving_parts: [],
  time_span: null,
  motion: null,
  geo_bytes: geoBytes,
});

/** A bundle of 16 geo words, its ops at word 4 (an ops table naming one `254` blob, at word 8). */
function bundle(): SceneBundle {
  const geo = new Uint8Array(64);
  new DataView(geo.buffer).setUint32(16, 4, true);
  geo.set([254, 2, 2, 0, 0, 0, 0, 1], 20);
  const manifest = {
    ...changing(['a', 'b'], 64),
    meta_aidx: 4, meta_ops: 4, prg_len: 12, tree_at: 12, surf_at: 14, moment_at: 12, moment_words: 0, grids_at: 12, fence_at: 12,
    has_moving: false, marched: 0, interp: null, geo_offset: 0,
  };
  const read = parseBundleOrDelta(framed('INKB', 2, manifest, geo));
  if (read.kind !== 'full') throw new Error('a bundle');
  return read.bundle;
}

/** A delta from revision `base`: `words` appended after the bundle's 16, a `254` blob at its word 1. */
function delta(base: number, words: number, paths = ['a', 'b', 'c']) {
  const patch = new Uint8Array(words * 4);
  if (words > 0) patch.set([254, 1, 2, 0, 0, 0], 4);
  const manifest = {
    ...changing(paths, 64 + words * 4),
    base_revision: base, revision: base + 1,
    geo_mode: words > 0 ? 'append' : 'unchanged',
    base_geo_words: 16, patch_geo_offset: 0, patch_geo_bytes: words * 4,
    // (Byte offsets from `meta_ops * 4` = 16: the patch starts at byte 64.)
    patch_ops_offsets: words > 0 ? [64 + 4 - 16] : [],
  };
  return parseBundleOrDelta(framed('INKD', 1, manifest, patch));
}

describe('bundles and deltas', () => {
  test('only local engine loads negotiate plain frames and motion reuse', () => {
    const base = 'http://127.0.0.1:7800/view';
    expect(engineBundleUrl('/bundle', base)).toBe('http://127.0.0.1:7800/bundle?plain=1');
    expect(engineBundleUrl('/bundle?base=7', base)).toBe('http://127.0.0.1:7800/bundle?base=7&plain=1&keep_motion=1');
    for (const url of ['/assets/a.inkb', 'https://example.com/bundle?base=7', 'http://localhost/bundle?base=7&plain=0&keep_motion=0']) {
      expect(engineBundleUrl(url, base)).toBe(url);
    }
  });

  test('a delta parses apart from a bundle, its patch where its manifest says', () => {
    expect(bundle().manifest.instances.length).toBe(2);
    const d = delta(7, 4);
    if (d.kind !== 'delta') throw new Error('a delta');
    expect([d.delta.manifest.base_revision, d.delta.manifest.revision, d.delta.patch.byteLength]).toEqual([7, 8, 16]);
    expect('compiled_groups' in d.delta.manifest).toBe(false);
    expect(() => parseBundleOrDelta(framed('INKD', 1, { ...changing([], 64), base_geo_words: 15, patch_geo_offset: 0, patch_geo_bytes: 0, patch_ops_offsets: [] }, new Uint8Array(0)))).toThrow();
  });

  test('a load and a delta rewrite their 254 blobs alike', () => {
    const b = bundle();
    const geo = new Uint8Array(b.buffer, b.binOffset, 64);
    const loaded = buildOpsReg64(geo, 4, 12, 64);
    expect(loaded.ok).toBe(true);
    expect(loaded.writes.map((w) => [w.at, w.bytes[4]])).toEqual([[16, 253]]);
    const alone = geo.slice(20, 28);
    expect(rewriteOpsBlobReg64(alone, 0, alone.length)).toBe(true);
    expect(Array.from(alone)).toEqual(Array.from(loaded.writes[0].bytes.slice(4, 12)));
    // One an engine on this machine sent so already (bundle.rs `encode`) is uploaded as it came, with no copy made.
    const sent = geo.slice();
    sent.set(loaded.writes[0].bytes, 16);
    expect(buildOpsReg64(sent, 4, 12, 64)).toEqual({ ok: true, writes: [] });
    // A full bundle a patched scene made names its patch's blobs (`patch_ops_offsets`).
    const grown = new Uint8Array(80);
    grown.set(geo);
    grown.set([254, 1, 2, 0, 0], 68);
    const withPatch = buildOpsReg64(grown, 4, 12, 80, [68 - 16]);
    expect(withPatch.writes.map((w) => [w.at, w.bytes[w.at === 16 ? 4 : 0]])).toEqual([[16, 253], [68, 253]]);
    expect(buildOpsReg64(grown, 4, 12, 64, [68 - 16]).ok).toBe(false);
  });

  test('patch staging stays within both the view and bank, even on an odd backing offset', () => {
    expect(buildOpsReg64(new Uint8Array(), 0, 0, 0)).toEqual({ ok: true, writes: [] });
    for (let off = 0; off < 4; off++) {
      const view = new Uint8Array(12).fill(99).subarray(1, 9);
      view.set([254, 1, 2, 0, 0], off);
      const before = Array.from(view);
      const result = buildOpsReg64(view, 0, 0, 12, [off]);
      expect(result.ok).toBe(true);
      expect(result.writes.map(w => [w.at, w.bytes.length, w.bytes[off]])).toEqual([[0, 8, 253]]);
      expect(Array.from(view)).toEqual(before);
      for (const limit of [0, 4, 5, 6, 7]) {
        for (const [length, bank] of [[8, limit], [limit, 8]]) {
          expect(buildOpsReg64(view.subarray(0, length), 0, 0, bank, [off])).toEqual({ ok: false, writes: [] });
        }
      }
    }
    const bytes = new Uint8Array(12);
    bytes.set([254, 1, 2, 0, 0], 3);
    expect(buildOpsReg64(bytes, 0, 0, 8, [3]).writes[0].bytes.length).toBe(8);
    for (const off of [-1, 0.5, 8, NaN]) expect(buildOpsReg64(bytes, 0, 0, 8, [off]).ok).toBe(false);
    expect(buildOpsReg64(bytes, 0, 4, 16).ok).toBe(false);
    expect(rewriteOpsBlobReg64(bytes, 3, 16)).toBe(false);
    bytes[7] = 253;
    expect(buildOpsReg64(bytes, 0, 0, 8, [7]).ok).toBe(false);
  });

  test('a patch whose first 254 blob is off a word is written on whole words', () => {
    // (scene/patch.rs names a patch's `254` blobs alone: after a `255` blob the first named lies
    // at any byte, and `GPUQueue.writeBuffer` takes an offset and a size in whole words only.)
    const b = bundle();
    const grown = new Uint8Array(80);
    grown.set(new Uint8Array(b.buffer, b.binOffset, 64));
    grown.set([255, 9, 254, 1, 2, 0, 0], 68);
    const staged = buildOpsReg64(grown, 4, 12, 80, [70 - 16]);
    expect(staged.ok).toBe(true);
    const patch = staged.writes[staged.writes.length - 1];
    expect([patch.at, patch.bytes.byteLength]).toEqual([68, 12]);
    expect(Array.from(patch.bytes.slice(0, 3))).toEqual([255, 9, 253]);
    for (const w of staged.writes) expect([w.at % 4, w.bytes.byteLength % 4]).toEqual([0, 0]);
  });
});

/** A player on mocks: what it wrote to the GPU, and how many pipelines it compiled. */
function mockPlayer() {
  const writes: Array<{ label: string; at: number; bytes: number[] }> = [];
  let compiled = 0;
  // (Each with its bytes, as the GPU has them: what is written is what is read back.)
  const buffer = (d: { label?: string; size: number }) => {
    const bytes = new Uint8Array(d.size);
    return { label: d.label ?? '', size: d.size, bytes, destroy() {}, mapAsync: async () => {}, getMappedRange: (at = 0, n = d.size) => bytes.buffer.slice(at, at + n), unmap() {} };
  };
  type Held = ReturnType<typeof buffer>;
  const device = {
    limits: { maxStorageBufferBindingSize: 1 << 30, maxBufferSize: 1 << 30 },
    createBuffer: buffer,
    createShaderModule: (d: { code: string }) => d,
    createComputePipelineAsync: async () => {
      compiled++;
      return { getBindGroupLayout: () => ({}) };
    },
    createCommandEncoder: () => ({
      copyBufferToBuffer: (from: Held, a: number, to: Held, b: number, n: number) => to.bytes?.set(from.bytes.subarray(a, a + n), b),
      finish: () => ({}),
    }),
    queue: {
      writeBuffer: (b: Held, at: number, data: ArrayBufferView) => {
        const bytes = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
        b.bytes?.set(bytes, at);
        writes.push({ label: b.label, at, bytes: Array.from(bytes) });
      },
      submit() {},
      onSubmittedWorkDone: async () => {},
    },
  };
  const p = Object.create(WebGpuPlayer.prototype) as WebGpuPlayer & Record<string, unknown>;
  Object.assign(p, {
    device,
    pipes: new PipelineCache(device as unknown as GPUDevice),
    lodMode: 'auto',
    selectedSet: new Set<number>(),
    dirtyOverrideInsts: new Set<number>(),
    overrideTransformVersion: 0,
    lastOverrideEntries: null,
    inFlight: false,
    pendingWork: [],
    destroyed: false,
    generation: 1,
    time: 0,
    geoSplit: 16,
    geoCapBytes: 80,
    passFlags: '',
    opsReg64: true,
    passes: { ...noPasses(), eye: {} },
    instBuf: buffer({ label: 'insts', size: 16 }),
    geoBuf: buffer({ label: 'geo', size: 80 }),
    rebindAll() {},
    markDirty() {},
    uploadTables() {},
    uploadMoments() {},
  });
  const b = bundle();
  (p.geoBuf as unknown as Held).bytes.set(new Uint8Array(b.buffer, b.binOffset, 64));
  p.firstMoments = new Uint32Array(0);
  p.state = new SceneState(withoutGeometry(b));
  p.passFlags = passFlagsOf(b.manifest, false, true);
  p.revision = 7;
  return { p, writes, compiled: () => compiled };
}

describe('the player', () => {
  for (const kind of ['tile', 'proxy'] as const) test(`a ${kind} cannot give an exact pick between a delta and its first frame`, async () => {
    const { p, hooks } = recordingPlayer();
    await p.loadBundle(bundle(), { revision: 7 });
    await p.compileReady;
    await settle(p);
    paint(p, 32, 24, { inst: 1 });
    hooks.trace = () => paint(p, 32, 24, { inst: p.bundleRevision === 7 ? 0 : 1 });
    if (kind === 'tile') p.hiResGbufDirty = true;
    else p.lastLodRad = 1;
    expect(await p.pick(32, 24)).toMatchObject({ path: 'a' });
    const d = delta(7, 0);
    if (d.kind !== 'delta') throw new Error('a delta');
    expect(await p.applyDelta(d.delta)).toBe(true);
    expect(await p.pick(32, 24)).toBe('busy');
    expect(p.getSelectedInstances()).toEqual([0]);
    await settle(p);
    expect(await p.pick(32, 24)).toMatchObject({ path: 'b' });
  });

  test('a repeated path keeps its occurrence in selections and clicks across a delta', async () => {
    const { p } = recordingPlayer();
    const b = bundle();
    b.manifest.instances[1].path = 'a';
    await p.loadBundle(b, { revision: 7 });
    await p.compileReady;
    await settle(p);
    paint(p, 32, 24, { inst: 1 });
    p.selectInstances([1, 0]);
    const d = delta(7, 0, ['new', 'a', 'a']);
    if (d.kind !== 'delta') throw new Error('a delta');
    expect(await p.applyDelta(d.delta)).toBe(true);
    expect(p.getSelectedInstances()).toEqual([2, 1]);
    expect(await p.pick(32, 24)).toMatchObject({ instance: 2, path: 'a', fromPreviousScene: true });
    const removed = delta(8, 0, ['new', 'a']);
    if (removed.kind !== 'delta') throw new Error('a delta');
    expect(await p.applyDelta(removed.delta)).toBe(true);
    expect(p.getSelectedInstances()).toEqual([]);
    expect(await p.pick(32, 24)).toBeNull();
  });

  test('a full reload preserves both selected occurrences in their original selection order', async () => {
    const { p } = recordingPlayer();
    const b = bundle();
    b.manifest.instances[1].path = 'a';
    await p.loadBundle(b);
    p.selectInstances([1, 0]);
    const next = bundle();
    next.manifest.instances = [instance('new', 0), ...b.manifest.instances];
    await p.loadBundle(next, { preserveCamera: true });
    expect(p.getSelectedInstances()).toEqual([2, 1]);
  });

  test('a reload of the same shaders compiles no pipeline', async () => {
    const { p, compiled } = mockPlayer();
    const pipes = (p as unknown as { pipes: PipelineCache }).pipes;
    const make = pipes.compute.bind(pipes);
    const a = await make('eye', 'eye', 'code-a');
    expect(await make('eye-again', 'eye', 'code-a')).toBe(a);
    await make('lamp', 'lamp', 'code-a');
    await make('eye', 'eye', 'code-b');
    expect(compiled()).toBe(3);
  });

  test('a page keeps no shader\'s code once its pipelines are made, and knows it again', async () => {
    const { p, compiled } = mockPlayer();
    const pipes = p.pipes as PipelineCache & Record<'ids' | 'modules' | 'pipelines' | 'base', Map<string, unknown>>;
    const code = (n: number) => `fn f() -> f32 { return ${n}.0; }`.repeat(1000);
    await Promise.all([1, 2].flatMap((n) => ['fmarch', 'fnormal'].map((entry) => pipes.compute(entry, entry, code(n)))));
    await pipes.warmBase([{ label: 'eye', entry: 'eye', code: code(3) }]);
    pipes.made();
    const held = [pipes.ids, pipes.modules, pipes.pipelines, pipes.base].flatMap((m) => [...m.keys()]);
    expect(held.length).toBe(5);
    for (const key of held) expect(key.length).toBeLessThan(80);
    expect([1, 2, 3, 4].map((n) => pipes.ready(n === 3 ? 'eye' : 'fnormal', code(n)))).toEqual([true, true, true, false]);
    await pipes.compute('fmarch', 'fmarch', code(1));
    expect(compiled()).toBe(5);
  });

  test('a bundle still inflating has its passes compiled from its manifest, once', async () => {
    const { p, compiled } = mockPlayer();
    Object.assign(p, { fused: true, resolvedQuality: 'performance' });
    const player = p as unknown as {
      prewarm(m: SceneManifest): { flags: PlanFlags; plan: { jobs: { label: string; entry: string; code: string }[] } };
      pipes: PipelineCache;
    };
    const m = bundle().manifest;
    const warm = player.prewarm(m);
    // (A first picture's passes alone: the moving ones and AO's are made after it.)
    expect(warm.plan.jobs.map((j) => j.label)).toEqual(['eye', 'sheets', 'lamp', 'shade-no-ao', 'plan-sheets']);
    const distinct = new Set(warm.plan.jobs.map((j) => `${j.entry}\0${j.code}`)).size;
    expect(distinct).toBe(5);
    // (The lamp's waits for the first picture, whose quality casts no shadows.)
    expect(compiled()).toBe(distinct - 1);
    // (The payload read: the passes its flags ask for, the ones begun.)
    await Promise.all(shaderPlan(m, warm.flags, true, false).jobs.map((j) => player.pipes.compute(j.label, j.entry, j.code)));
    expect(compiled()).toBe(distinct);
  });

  test('a delta from another revision is refused, the scene as it was', async () => {
    const { p, writes } = mockPlayer();
    const d = delta(6, 4);
    if (d.kind !== 'delta') throw new Error('a delta');
    const before = (p as unknown as { state: SceneState }).state;
    expect(await p.applyDelta(d.delta)).toBe(false);
    expect((p as unknown as { state: SceneState }).state).toBe(before);
    expect([writes.length, p.bundleRevision]).toEqual([0, 7]);
  });

  for (const grouped of [false, true]) test(`changed → kept → replaced motion, grouped=${grouped}`, async () => {
    const { p } = mockPlayer();
    const d = delta(7, 0);
    if (d.kind !== 'delta') throw new Error('a delta');
    const read = (base: number, distance: number, kept = false) => {
      const motion = {
        times: [0, 1], moving_instances: [0], xf_offset: 0, moment_words: 1,
        moments_offset: grouped ? 144 : 96,
        ...(grouped ? { rigid_groups: [[0]], group_xf_offset: 0, member_rel_offset: 96 } : {}),
      };
      const manifest = { ...d.delta.manifest, base_revision: base, revision: base + 1, time_span: [0, 1], motion, motion_kept: kept };
      const rows = [...instance('a', 0).xf, ...instance('a', distance).xf, ...(grouped ? instance('a', 0).xf : []), 0, distance];
      const payload = kept ? new Uint8Array() : new Uint8Array(new Float32Array(rows).buffer);
      return parseDeltaAsync(framed('INKD', 1, manifest, payload));
    };
    expect(await p.applyDelta(await read(7, 8))).toBe(true);
    const shown = () => (p as unknown as { state: SceneState }).state.bundle;
    const before = shown();
    const kept = await read(8, 8, true);
    expect(await p.applyDelta(kept)).toBe(true);
    const held = shown();
    expect(held.manifest.motion).toBe(kept.manifest.motion);
    const fields = ['motionXf', 'motionGroupXf', 'motionMemberRel', 'motionMoments'] as const;
    for (const key of fields) {
      expect(kept[key]).toBeNull();
      expect(held[key]).toBe(before[key]);
    }
    const check = (distance: number) => {
      const state = (p as unknown as { state: SceneState }).state;
      const { moments } = state.setTime(0.5);
      expect(state.xf[3]).toBe(distance / 2);
      expect(new Float32Array(moments!.buffer)[0]).toBe(distance / 2);
    };
    check(8);
    expect(await p.applyDelta(await read(9, 22))).toBe(true);
    const replaced = shown();
    for (const key of fields) if (held[key]) expect(replaced[key]).not.toBe(held[key]);
    check(22);
  });

  test('a short, oversized or partial patch is refused before any scene changes', async () => {
    const { p, writes } = mockPlayer();
    const d = delta(7, 4);
    if (d.kind !== 'delta') throw new Error('a delta');
    const before = (p as unknown as { state: SceneState }).state;
    for (const size of [0, 12, 15, 20]) {
      expect(await p.applyDelta({ ...d.delta, patch: new Uint8Array(size) })).toBe(false);
    }
    expect((p as unknown as { state: SceneState }).state).toBe(before);
    expect([writes.length, p.bundleRevision]).toEqual([0, 7]);
  });

  test('an odd source view stays in sync with the restored bundle when reused during GPU drain', async () => {
    const { p, writes } = mockPlayer();
    const before = (await p.readLoadedBundle())!.bundle.buffer;
    const d = delta(7, 8);
    if (d.kind !== 'delta') throw new Error('a delta');
    const patch = new Uint8Array(34).fill(17).subarray(1, 33);
    d.delta.manifest.patch_ops_offsets = [];
    const pending = p.applyDelta({ ...d.delta, patch });
    patch.fill(23);
    d.delta.manifest.base_geo_words = 17;
    expect(await pending).toBe(true);
    const geo = writes.find(w => w.label === 'geo')!;
    expect(geo.at).toBe(64);
    expect(geo.bytes).toEqual(Array(32).fill(17));
    // The 32-byte append outgrew the buffer's 16 spare bytes. Both the old and new words survive.
    const grown = (await p.readLoadedBundle())!.bundle.buffer;
    expect(new Uint8Array(grown, 0, 64)).toEqual(new Uint8Array(before));
    expect(Array.from(new Uint8Array(grown, 64))).toEqual(geo.bytes);
  });

  test('a scene read back from the GPU loads as it was: its first moments, a delta\'s words after its own, and nothing kept in the page meanwhile', async () => {
    const { p } = mockPlayer();
    const held = p.geoBuf as unknown as { bytes: Uint8Array };
    const m = (p as unknown as { state: SceneState }).state.bundle.manifest;
    Object.assign(m, { moment_at: 14, moment_words: 1 });
    p.firstMoments = Uint32Array.of(0x01020304);
    // (Another moment is shown: its words are the GPU's now.)
    held.bytes.set([9, 9, 9, 9], 56);
    const d = delta(7, 4);
    if (d.kind !== 'delta') throw new Error('a delta');
    expect(await p.applyDelta(d.delta)).toBe(true);
    expect((p as unknown as { state: SceneState }).state.bundle.buffer.byteLength).toBe(0);
    const { bundle: whole, revision } = (await p.readLoadedBundle())!;
    expect(revision).toBe(8);
    const geo = new Uint8Array(whole.buffer, whole.binOffset + whole.manifest.geo_offset);
    expect(geo.length).toBe(80);
    expect(Array.from(geo.subarray(56, 60))).toEqual([4, 3, 2, 1]);
    expect(Array.from(geo.subarray(64))).toEqual(Array.from((p.geoBuf as unknown as { bytes: Uint8Array }).bytes.subarray(64, 80)));
    // (Its blobs are the GPU's already: a load takes them as they are.)
    const again = buildOpsReg64(geo, whole.manifest.meta_ops, whole.manifest.tree_at, 80, whole.manifest.patch_ops_offsets);
    expect(again.ok).toBe(true);
    const from = again.writes.at(-1)!;
    expect(Array.from(from.bytes)).toEqual(Array.from(geo.subarray(from.at)));
  });

  test('an LOD asked for takes hold though a delta comes while the scene is read back for it', async () => {
    const { p } = mockPlayer();
    Object.assign(p, { eyeLod: false });
    let loaded: number | null | undefined;
    p.loadBundle = async (_: unknown, o: { revision?: number }) => {
      loaded = o.revision;
      p.eyeLod = true;
    };
    // (The first read ends once the delta is in.)
    const device = p.device as unknown as { createBuffer(d: object): Record<string, unknown> };
    const make = device.createBuffer;
    let deltaIn!: () => void;
    const waiting = new Promise<void>((r) => (deltaIn = r));
    let reads = 0;
    device.createBuffer = (d) => ({ ...make(d), mapAsync: () => (++reads === 1 ? waiting : Promise.resolve()) });
    p.setLod(2.5);
    const d = delta(7, 4);
    if (d.kind !== 'delta') throw new Error('a delta');
    expect(await p.applyDelta(d.delta)).toBe(true);
    expect(loaded).toBeUndefined();
    deltaIn();
    for (let i = 0; i < 50 && !p.eyeLod; i++) await new Promise((r) => setTimeout(r, 0));
    expect([loaded, reads]).toEqual([8, 2]);
  });

  test('an unchanged delta writes no geometry, its instances shown', async () => {
    const { p, writes } = mockPlayer();
    const d = delta(7, 0);
    if (d.kind !== 'delta') throw new Error('a delta');
    expect(await p.applyDelta(d.delta)).toBe(true);
    expect(writes.filter((w) => w.label === 'geo')).toEqual([]);
    expect((p as unknown as { state: SceneState }).state.bundle.manifest.instances.map((i) => i.path)).toEqual(['a', 'b', 'c']);
    expect(p.bundleRevision).toBe(8);
  });

  test('a clear part not there yet refuses no patch, before it comes or as it does', async () => {
    const { p } = mockPlayer();
    const clear = (m: SceneManifest, empty: boolean) => {
      m.instances[1]!.clear = true;
      m.instances[1]!.body = 1;
      m.shown = [0, 1];
      m.bodies = [m.bodies[0]!, { ...m.bodies[0]!, empty }];
    };
    const load = p as unknown as { state: SceneState; passFlags: string; prewarm(m: SceneManifest, begin: boolean): { flags: PlanFlags } };
    const m = load.state.bundle.manifest;
    clear(m, true);
    load.passFlags = passFlagsOf(m, load.prewarm(m, false).flags.hasClear, true);
    for (const [base, empty] of [[7, true], [8, false]] as const) {
      const d = delta(base, 0, ['a', 'b']);
      if (d.kind !== 'delta') throw new Error('a delta');
      clear(d.delta.manifest, empty);
      expect(await p.applyDelta(d.delta)).toBe(true);
      expect(load.state.bundle.manifest.bodies[1]!.empty).toBe(empty);
    }
  });

  test('an appended delta writes its words once after the geometry, its 254 blobs rewritten', async () => {
    const { p, writes } = mockPlayer();
    const d = delta(7, 4);
    if (d.kind !== 'delta') throw new Error('a delta');
    expect(await p.applyDelta(d.delta)).toBe(true);
    const geo = writes.filter((w) => w.label === 'geo');
    expect(geo.map((w) => [w.at, w.bytes.length, w.bytes[4]])).toEqual([[64, 16, 253]]);
    expect(d.delta.patch[4]).toBe(254);
    // The next delta is from the revision this one made.
    const next = delta(8, 0);
    if (next.kind !== 'delta') throw new Error('a delta');
    next.delta.manifest.base_geo_words = 20;
    next.delta.manifest.geo_bytes = 80;
    expect(await p.applyDelta(next.delta)).toBe(true);
    expect(p.bundleRevision).toBe(9);
  });

  test('snapshot helpers save and restore bundle, slice plane, part overrides, and focus isolated instances', async () => {
    const { p } = mockPlayer();
    Object.assign(p as unknown as Record<string, unknown>, {
      slicePlane: null,
      canvas: { width: 800, height: 600 },
      pose: { eye: [100, -100, 100], yaw: 45, pitch: 25 },
      center: [0, 0, 0],
      radius: 100,
    });
    expect(p.getInstanceCount()).toBe(2);
    expect(p.getInstancePaths()).toEqual(['a', 'b']);
    expect((await p.readLoadedBundle())?.revision).toBe(7);

    p.setSlicePlane({ origin: [1, 2, 3], normal: [0, 0, 1] });
    expect(p.getSlicePlane()).toEqual({ origin: [1, 2, 3], normal: [0, 0, 1] });

    p.setPartOverrides({ a: { color: [1, 0, 0] } });
    const savedOverrides = p.getPartOverridesSnapshot();
    expect(savedOverrides).toHaveLength(1);

    // Temporarily isolate instance 1 by hiding instance 0 and focusing [1].
    p.setPartOverrides(new Map([[0, { hidden: true }]]));
    expect((p as unknown as { state: SceneState }).state.overrides.get(0)?.hidden).toBe(true);
    expect(p.focusInstances([1], false)).toBe(true);

    // Restore original overrides and clear slice plane cleanly.
    p.restorePartOverridesSnapshot(savedOverrides);
    expect((p as unknown as { state: SceneState }).state.overrides.get(0)?.hidden).toBeUndefined();
    expect((p as unknown as { state: SceneState }).state.overrides.get(0)?.color).toEqual([1, 0, 0]);
    p.restorePartOverridesSnapshot(null);
    expect((p as unknown as { state: SceneState }).state.overrides.size).toBe(0);
  });

  test('applyDelta preserves live overrides, selection, time, and slicePlane arriving during GPU drain, updates simOverlay paths, and setTime(same) is a no-op', async () => {
    const { p } = mockPlayer();
    let releaseWorkDone!: () => void;
    let blockWorkDone = false;
    (p.device as { queue: { onSubmittedWorkDone: () => Promise<void> } }).queue.onSubmittedWorkDone = () =>
      blockWorkDone ? new Promise<void>((r) => { releaseWorkDone = r; }) : Promise.resolve();
    const overlayPaths: string[][] = [];
    let overlayInvalidated = 0;
    let dirtyCalls: boolean[] = [];
    Object.assign(p as unknown as Record<string, unknown>, {
      slicePlane: { origin: [0, 0, 5], normal: [0, 0, 1] },
      selectedWords: new Uint32Array(4),
      selectedBuf: { label: 'sel', size: 16, destroy() {} },
      recomposite() {},
      markDirty(moving = true) { dirtyCalls.push(moving); },
      simOverlay: {
        setPartPaths(paths: string[]) { overlayPaths.push([...paths]); },
        invalidateScene() { overlayInvalidated++; },
      },
    });
    // Start at time 0 on a static model with part 'a' selected and offset [1,0,0].
    p.selectPart('a');
    p.setPartOverrides({ a: { offset: [1, 0, 0] } });
    dirtyCalls = [];
    // setTime() on a static model (no time_span / no moved parts) must NOT trigger a moving-res flash.
    p.setTime(0);
    p.setTime(1.5);
    expect(dirtyCalls).toEqual([]);

    // Hold GPU drain while applying a delta that also inserts a part and shifts indices.
    const d = delta(7, 4);
    if (d.kind !== 'delta') throw new Error('a delta');
    d.delta.manifest.time_span = [0, 10];
    d.delta.manifest.instances = [instance('z-new', 0), instance('a', 1), instance('b', 2), instance('c', 3)];
    blockWorkDone = true;
    // Seed a stale pendingMoments buffer (simulating a pre-delta playhead scrub on the old scene).
    p.pendingMoments = new Uint32Array([999]);
    const applying = p.applyDelta(d.delta);
    for (let i = 0; i < 8 && !releaseWorkDone; i++) await Promise.resolve();
    expect(releaseWorkDone).toBeDefined();
    // P1: idlePending must stay held while onSubmittedWorkDone() is pending so step() cannot start a frame!
    expect((p as unknown as { idlePending: number }).idlePending).toBeGreaterThan(0);

    // User scrubs joint override, clicks 'b', and moves playhead while GPU drain is pending.
    p.setPartOverrides({ b: { offset: [9, 8, 7] } });
    p.selectPart('b');
    p.setTime(4.25);

    blockWorkDone = false;
    releaseWorkDone();
    expect(await applying).toBe(true);
    expect((p as unknown as { idlePending: number }).idlePending).toBe(0);

    // Latest post-await user state won — NOT the stale pre-await snapshot!
    const st = (p as unknown as { state: SceneState }).state;
    expect(p.time).toBe(4.25);
    expect(p.pendingMoments).toBeNull();
    expect(p.motionDirty).toBe(false);
    expect(p.overridesDirty).toBe(false);
    expect(p.getSelectedInstances()).toEqual([2]); // 'b' shifted from index 1 -> 2
    expect(st.overrides.get(2)?.offset).toEqual([9, 8, 7]);
    expect(st.overrides.get(1)).toBeUndefined();
    expect(p.getSlicePlane()).toEqual({ origin: [0, 0, 5], normal: [0, 0, 1] });
    expect(overlayPaths).toEqual([['z-new', 'a', 'b', 'c']]);
    expect(overlayInvalidated).toBe(1);

    // P2: the bundle a snapshot puts back is complete, the delta's words after the scene's.
    const loaded = await p.readLoadedBundle();
    expect(loaded).not.toBeNull();
    expect(loaded!.bundle.manifest.geo_bytes).toBe(80);
    expect(loaded!.bundle.buffer.byteLength - loaded!.bundle.binOffset - loaded!.bundle.manifest.geo_offset).toBeGreaterThanOrEqual(80);

    // P2: restoreCameraState schedules a redraw even on a static scene when saved.time !== this.time.
    st.bundle.manifest.time_span = null;
    dirtyCalls = [];
    p.restoreCameraState({ eye: [1, 2, 3], center: [0, 0, 0], yaw: 10, pitch: 20, radius: 50, time: 0 });
    expect(dirtyCalls).toEqual([false]);

    // P2: pick() whose GPU readback finishes after a delta shifted indices remaps the hit by path instead of selecting the new occupant of the old index.
    const g = globalThis as Record<string, unknown>;
    g.GPUBufferUsage ??= { MAP_READ: 1, MAP_WRITE: 2, COPY_SRC: 4, COPY_DST: 8, INDEX: 16, VERTEX: 32, UNIFORM: 64, STORAGE: 128, INDIRECT: 256, QUERY_RESOLVE: 512 };
    g.GPUMapMode ??= { READ: 1, WRITE: 2 };
    const rawHit = new ArrayBuffer(64);
    const dv = new DataView(rawHit);
    dv.setFloat32(0, 10, true); // t = 10 > 0
    dv.setInt32(16, 2, true); // inst = 2 ('b' before the next delta)
    let releasePickMap!: () => void;
    const origCreateBuf = (p.device as { createBuffer: (desc: { label?: string; size: number; usage: number }) => unknown }).createBuffer;
    (p.device as { createBuffer: (desc: { label?: string; size: number; usage: number }) => unknown }).createBuffer = (desc) => {
      if (desc.usage === (GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ)) {
        return {
          label: 'pick-staging',
          size: desc.size,
          mapAsync: () => new Promise<void>((r) => { releasePickMap = r; }),
          getMappedRange: () => rawHit,
          unmap() {},
          destroy() {},
        };
      }
      return origCreateBuf(desc);
    };
    Object.assign(p as unknown as Record<string, unknown>, {
      canvas: { width: 64, height: 48, getBoundingClientRect: () => ({ left: 0, top: 0, width: 64, height: 48 }) },
      gbuf: { label: 'gbuf', size: 64 * 48 * 32 },
      veilBuf: { label: 'veil', size: 64 * 48 * 16 },
      gbufState: st,
      gbufPose: { eye: [0, 0, 100], yaw: 0, pitch: 0 },
      renderW: 64,
      renderH: 48,
      lastRenderAspect: 64 / 48,
      lastJitter: [0, 0],
      lastRenderPose: { eye: [0, 0, 100], yaw: 0, pitch: 0 },
      pose: { eye: [0, 0, 100], yaw: 0, pitch: 0 },
      lastLodRad: 0,
      hiResGbufDirty: false,
      pickPending: false,
    });
    const pickP = p.pick(32, 24);
    for (let i = 0; i < 8 && !releasePickMap; i++) await Promise.resolve();
    expect(releasePickMap).toBeDefined();
    // Apply a delta that moves 'b' from index 2 -> index 3 (with 'a' taking index 2) while pick's mapAsync is pending!
    const dShift = delta(8, 0);
    if (dShift.kind !== 'delta') throw new Error('a delta');
    dShift.delta.manifest.base_geo_words = 20;
    dShift.delta.manifest.geo_bytes = 80;
    dShift.delta.manifest.instances = [instance('z-new', 0), instance('extra', 1), instance('a', 2), instance('b', 3)];
    expect(await p.applyDelta(dShift.delta)).toBe(true);
    releasePickMap();
    const hit = await pickP;
    expect(hit?.path).toBe('b');
    expect(hit?.instance).toBe(3);
    expect(p.getSelectedInstances()).toEqual([3]);

    // P2: A click that starts AFTER the delta committed and AFTER the camera moved (before the next frame)
    // still reconstructs the 3D point using the G-buffer's rendered pose (gbufPose), not the live moved camera!
    p.pose = { eye: [500, -400, 300], yaw: 120, pitch: -45 };
    releasePickMap = undefined as unknown as () => void;
    const postDeltaPickP = p.pick(32, 24);
    for (let i = 0; i < 8 && !releasePickMap; i++) await Promise.resolve();
    expect(releasePickMap).toBeDefined();
    releasePickMap();
    const postHit = await postDeltaPickP;
    expect(postHit?.path).toBe('b');
    expect(postHit?.instance).toBe(3);
    expect(postHit?.point).toEqual(hit?.point);
    expect(hit?.fromPreviousScene).toBe(true);
    expect(postHit?.fromPreviousScene).toBe(true);

    // P3: Fractional numeric override keys (e.g. 0.5) are ignored without throwing on a loaded scene.
    expect(() => p.setPartOverrides(new Map([[0.5, { offset: [1, 2, 3] }]]))).not.toThrow();
    expect((p as unknown as { state: SceneState }).state.overrides.size).toBe(0);
  });
});

describe('rigid motion for the history (nav.ts `rigidMotion`, shade.rs `rigid_motion`)', () => {
  const turnZ = (deg: number, t: V3) => {
    const [s, c] = [Math.sin((deg * Math.PI) / 180), Math.cos((deg * Math.PI) / 180)];
    return Float32Array.from([c, -s, 0, t[0], s, c, 0, t[1], 0, 0, 1, t[2]]);
  };
  const place = (x: Float32Array, p: V3): V3 => [0, 1, 2].map((i) => x[i * 4] * p[0] + x[i * 4 + 1] * p[1] + x[i * 4 + 2] * p[2] + x[i * 4 + 3]) as V3;
  const carry = (m: Float32Array, p: V3): V3 => {
    const q = p.map(Math.fround);
    return [0, 1, 2].map((i) => Math.fround(m[i * 4] * q[0] + m[i * 4 + 1] * q[1] + m[i * 4 + 2] * q[2] + m[i * 4 + 3])) as V3;
  };

  test('an instance that stays moves only by the eye', () => {
    const xf = turnZ(30, [100_000, -2, 7]);
    const out = new Float32Array(12);
    rigidMotion(xf, xf, Uint8Array.of(0), [100_010.5, 3, 1], [99_990.25, 4, -2], out);
    expect(Array.from(out)).toEqual([1, 0, 0, -20.25, 0, 1, 0, 1, 0, 0, 1, -3]);
  });

  test('a point on a moved instance comes back to where it was, 100 m out', () => {
    const at = (d: V3): V3 => [100_000 + d[0], 100_000 + d[1], 5_000 + d[2]];
    const cases: [Float32Array, Float32Array, V3, V3][] = [
      [turnZ(0, at([0, 0, 0])), turnZ(0, at([12.5, -3, 0.75])), at([-400, 0, 50]), at([-400, 0, 50])],
      [turnZ(0, at([0, 0, 0])), turnZ(90, at([0, 0, 0])), at([-400, 0, 50]), at([-400, 0, 50])],
      [turnZ(10, at([1, 2, 3])), turnZ(55, at([-4, 9, 3.5])), at([-400, 20, 50]), at([-380, -95, 60])],
    ];
    for (const [before, now, eyeBefore, eyeNow] of cases) {
      const m = new Float32Array(12);
      rigidMotion(before, now, null, eyeBefore, eyeNow, m);
      for (const body of [[0, 0, 0], [10, -4, 2.5], [-30, 25, -8]] as V3[]) {
        const [was, is] = [place(before, body), place(now, body)];
        const back = carry(m, [is[0] - eyeNow[0], is[1] - eyeNow[1], is[2] - eyeNow[2]]);
        for (let k = 0; k < 3; k++) {
          const want = was[k] - eyeBefore[k];
          expect(Math.abs(back[k] - want)).toBeLessThan(1e-4 * Math.max(Math.abs(want), 1));
        }
      }
    }
  });

  test('an instance that changes shape or cannot be undone starts afresh', () => {
    const xf = turnZ(0, [1, 2, 3]);
    const flat = Float32Array.from([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    const before = Float32Array.from([...xf, ...xf, ...xf]);
    const now = Float32Array.from([...xf, ...turnZ(5, [0, 0, 0]), ...flat]);
    const out = new Float32Array(36);
    rigidMotion(before, now, Uint8Array.of(0, 1, 0), [0, 0, 0], [1, 1, 1], out);
    expect(Math.abs(out[3])).toBeLessThan(1e30);
    expect([out[15], out[27]]).toEqual([Math.fround(NOT_RIGID), Math.fround(NOT_RIGID)]);
  });

  test("an instance's words are shader.wgsl's `Inst`: map and box first, then its tree, anchor, low parts, corner and unit", () => {
    const b = bundle();
    Object.assign(b.manifest.bodies[0], { n: [8, 8, 8, 9], anchor: [1, 2, 3, 4], lo: [10, 11, 12], unit: [0.5, 0.25, 2], root: 5, depth: 3, la: 2 });
    const st = new SceneState(b);
    st.setEye([100, 30, 40]);
    const [f, u] = [new Float32Array(st.instWords.buffer), st.instWords];
    const at = INST_WORDS; // (the second instance's, placed 10 along x)
    // m0..m2: the inverse placement over the unit, the eye's place in the body's grid in w.
    expect([f[at], f[at + 5], f[at + 10]]).toEqual([2, 4, 0.5]);
    expect([f[at + 3], f[at + 7], f[at + 11]]).toEqual([(100 - 10 - 10) / 0.5, (30 - 11) / 0.25, (40 - 12) / 2]);
    expect(Array.from(f.subarray(at + 12, at + 16))).toEqual([8, 8, 8, 9]);
    expect(Array.from(u.subarray(at + 16, at + 20))).toEqual([5, 3, 2, 0]); // (root, depth, la, its body)
    expect(Array.from(f.subarray(at + 20, at + 24))).toEqual([1, 2, 3, 4]);
    // s0..s2: what the singles above round away (none here), from INST_S.
    expect(INST_S).toBe(24);
    expect(Array.from(f.subarray(at + INST_S, at + INST_S + 12))).toEqual(new Array(12).fill(0));
    expect(Array.from(f.subarray(at + 36, at + 40))).toEqual([10, 11, 12, 0]);
    expect(Array.from(f.subarray(at + 40, at + 44))).toEqual([0.5, 0.25, 2, 0]);
  });

  test('which instances deform: the bundle says, or no history is carried', () => {
    const b = bundle();
    const m = b.manifest;
    expect(Array.from(new SceneState(b).deformingInstances()!)).toEqual([0, 0]);
    m.deforming_bodies = [0];
    const changing = new SceneState(b);
    expect(Array.from(changing.deformingInstances()!)).toEqual([1, 1]);
    expect(changing.instFloats[43]).toBe(1);
    delete m.deforming_bodies;
    m.moment_words = 3;
    const unknown = new SceneState(b);
    expect(unknown.deformingInstances()).toBeNull();
    expect(unknown.instFloats[43]).toBe(1);
  });

  test('999→1000 keeps passFlagsOf stable for in-place deltas and setStudio clears stale seeds', () => {
    const mkManifest = (n: number): SceneManifest => ({
      ...bundle().manifest,
      instances: Array.from({ length: n }, (_, i) => instance(`p${i}`, i)),
    });
    expect(passFlagsOf(mkManifest(999), false, true)).toBe(passFlagsOf(mkManifest(1000), false, true));

    const { p } = mockPlayer();
    p.presetIndex = 0;
    p.studio = { rebuild() {} };
    p.seedFrom = { eye: [0, 0, 1], f0: [0, 0, -1], cam: new ArrayBuffer(64), root: 0, time: 0, preset: 0 };
    p.seedsLive = true;
    p.setStudio(1);
    expect(p.seedFrom).toBeNull();
    expect(p.seedsLive).toBe(false);
  });
});
