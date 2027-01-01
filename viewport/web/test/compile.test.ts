// What a load compiles before its first picture, and what after: on a mock of WebGPU (no GPU
// under `bun test`) that counts the shader modules and pipelines it is asked for.
import { describe, expect, spyOn, test } from 'bun:test';
import { fitPose, getLensScale, poseAxes, SceneState } from '../src/nav';
import { readFileSync } from 'fs';
import { parseBundleAsync, receiveBundle, type SceneDelta } from '../src/bundle';
import { NO_TREE, SceneState, stackCapOf } from '../src/nav';
import { BLIT_UNIFORM_BYTES, hiResTileOf } from '../src/display';
import { movingJitter } from '../src/jitter';
import { FORMULA_BOXES_PER_SLOT, FORMULA_CTL_WORDS, FORMULA_ROUNDS, MOST_FORMULA_ROUNDS, ROUND_ALL_HERE, formulaScratch } from '../src/layout';
import { COMPILE_BATCH, cutForRounds, PREVIEW_HELD_MS, REST_PIPELINE_MAX_MS, REST_SAMPLES, AT_REST_MS, LEFT_OLD_MS } from '../src/frame';
import { baseShaders, firstShaders, shaderPlan } from '../src/shader_plan';
import { PipelineCache } from '../src/pipelines';
import { CLEAR_WGSL, REPROJ_SEED_WGSL } from '../src/shaders';
import { WebGpuPlayer } from '../src/player';
import { AUTO_SURVIVAL, GhostGrain, normalizeQualityTier, parseQualityTier, QUALITY, type ResolvedQualityTier } from '../src/quality';
import { bendingIds, bindingsOf, buildLitFormulaBin, buildLitFormulaLive, F_DIRECT_GROUPS, F_MAX_GROUPS, formulaGroupLut, formulaGroupWgsl, formulaMineIds, formulasOf, liveWgsl, marchWgsl, rangesApart } from '../src/shaders';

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

/** A compute dispatch a frame encoded: its pass, its pipeline, its bind group, and `indirect` its arguments' offset. */
type RecordedBindGroup = { label?: string; entries: Map<number, unknown> };
type Dispatch = { pass: string; pipeline: string; indirect?: number; bindGroup?: RecordedBindGroup };

/**
 * A command encoder that notes its compute dispatches (in `out`) and, in `ops`, its commands: each compute
 * pass begun (`pass:<label>`), `clearBuffer`, `copyBufferToBuffer`, a render pass, `finish`. As WebGPU, a
 * command on the encoder while a compute pass is open is an error (noted in `ops` as `LOCKED:<command>`).
 */
function recordingEncoder(out: Dispatch[], ops: string[] = []) {
  let open = false;
  const note = (k: string) => {
    if (open) ops.push(`LOCKED:${k}`);
    ops.push(k);
  };
  return new Proxy({} as Record<string | symbol, unknown>, {
    get: (_, k) => {
      if (k === 'then') return undefined;
      if (k !== 'beginComputePass') {
        if (k === 'clearBuffer' || k === 'copyBufferToBuffer' || k === 'beginRenderPass' || k === 'finish') {
          return () => {
            note(k);
            return stub();
          };
        }
        return stub();
      }
      return (d?: { label?: string }) => {
        note(`pass:${d?.label ?? ''}`);
        open = true;
        let pipeline = '';
        let bindGroup: RecordedBindGroup | undefined;
        return new Proxy({} as Record<string | symbol, unknown>, {
          get: (_, f) => {
            if (f === 'then') return undefined;
            if (f === 'setPipeline') return (p: { label: string }) => void (pipeline = p.label);
            if (f === 'setBindGroup') return (_idx: number, bg: RecordedBindGroup) => void (bindGroup = bg);
            if (f === 'dispatchWorkgroups') return () => void out.push({ pass: d?.label ?? '', pipeline, bindGroup });
            if (f === 'dispatchWorkgroupsIndirect') return (_b: unknown, at: number) => void out.push({ pass: d?.label ?? '', pipeline, indirect: at, bindGroup });
            if (f === 'end') return () => void (open = false);
            return stub();
          },
        });
      };
    },
  });
}

/** A player whose pipelines resolve at once, except those `held` (till `release`). */
function mockPlayer(held: (label: string) => boolean, fails: (label: string) => boolean = () => false) {
  const modules: string[] = [];
  const pipelines: { label: string; entry: string; module?: { code: string } }[] = [];
  const bindGroups: { label?: string; bindings: number[] }[] = [];
  const dispatches: Dispatch[] = [];
  const ops: string[] = [];
  const waiting: (() => void)[] = [];
  const device = new Proxy(
    {
      createCommandEncoder: () => recordingEncoder(dispatches, ops),
      createBuffer: (d?: { label?: string; size?: number }) => {
        const meta: Record<string | symbol, unknown> = { label: d?.label, size: d?.size ?? 0, destroy: () => {} };
        return new Proxy(meta, { get: (t, k) => (k in t ? t[k] : k === 'then' ? undefined : stub()) });
      },
      createTexture: (d?: { label?: string }) => ({ label: d?.label, createView: () => stub(), destroy: () => {} }),
      createBindGroup: (d: { label?: string; entries: { binding: number; resource: unknown }[] }) => {
        bindGroups.push({ label: d.label, bindings: d.entries.map((e) => e.binding) });
        return { label: d.label, entries: new Map(d.entries.map((e) => [e.binding, e.resource])) };
      },
      limits: { maxStorageBufferBindingSize: 1 << 30, maxBufferSize: 1 << 30, maxTextureArrayLayers: 256, maxTextureDimension2D: 8192 },
      createShaderModule: (d: { label: string; code: string }) => {
        modules.push(d.code);
        return { label: d.label, code: d.code };
      },
      createComputePipelineAsync: (d: { label: string; compute: { entryPoint: string; module: { code: string } } }) => {
        pipelines.push({ label: d.label, entry: d.compute.entryPoint, module: d.compute.module });
        const pipe = { label: d.label, getBindGroupLayout: () => ({}) };
        if (fails(d.label)) return Promise.reject(new Error('no such pass'));
        return held(d.label) ? new Promise((r) => waiting.push(() => r(pipe))) : Promise.resolve(pipe);
      },
      createRenderPipelineAsync: (d: { label: string }) => {
        pipelines.push({ label: d.label, entry: '' });
        return Promise.resolve({ label: d.label });
      },
    } as Record<string | symbol, unknown>,
    { get: (t, k) => (k in t ? t[k] : k === 'then' ? undefined : stub()) },
  );
  const canvas = { width: 64, height: 48, clientWidth: 64, clientHeight: 48 };
  const Player = WebGpuPlayer as unknown as new (...a: unknown[]) => WebGpuPlayer;
  const made = (label: string) => ({ label, getBindGroupLayout: () => ({}) });
  const p = new Player(canvas, device, stub(), 'rgba8unorm', true, stub(), made('display-composite'), stub(), made('reproj-seed'), new Map()) as WebGpuPlayer &
    Record<string, unknown>;
  // (Its shaders are read in no time, one straight after another: `readGap` has a test of its own.)
  const { readGap } = p;
  p.readGap = () => 0;
  const release = async () => {
    while (waiting.length > 0) waiting.shift()!();
    for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 0));
  };
  return { p, modules, pipelines, bindGroups, dispatches, ops, release, readGap: readGap as (tookMs: number) => number };
}

/** What the player writes to its buffers from here on (`queue.writeBuffer`), each a copy, by buffer. */
function recordWrites(p: WebGpuPlayer) {
  const writes: { buf: unknown; at: number; data: ArrayBuffer }[] = [];
  const copy = (d: ArrayBuffer | ArrayBufferView) =>
    ArrayBuffer.isView(d) ? (d.buffer.slice(d.byteOffset, d.byteOffset + d.byteLength) as ArrayBuffer) : d.slice(0);
  (p.device as unknown as Record<string, unknown>).queue = new Proxy(
    { writeBuffer: (buf: unknown, at: number, data: ArrayBuffer | ArrayBufferView) => void writes.push({ buf, at, data: copy(data) }) } as Record<string | symbol, unknown>,
    { get: (t, k) => (k in t ? t[k] : k === 'then' ? undefined : stub()) },
  );
  return {
    writes,
    u32: (buf: unknown) => writes.filter((w) => w.buf === buf).map((w) => new Uint32Array(w.data)),
    f32: (buf: unknown) => writes.filter((w) => w.buf === buf).map((w) => new Float32Array(w.data)),
  };
}

const moving = () => parseBundleAsync(readFileSync(new URL('./moving.inkb', import.meta.url)).buffer as ArrayBuffer);
/** moving.inkb with its first look painted (its eighth number: part 0's paint), as a painted scene's. */
const painted = async () => {
  const b = await moving();
  b.manifest.looks[0][7] = 1;
  return b;
};

/** moving.inkb as an engine on this machine sends it, not gzipped: up to its tree and surface, then those (`rest`), or a failure. */
async function movingSent() {
  const b = await moving();
  const json = new TextEncoder().encode(JSON.stringify(b.manifest));
  const bin = new Uint8Array(b.buffer, b.binOffset);
  const at = (16 + json.length + 15) & ~15;
  const bytes = new Uint8Array(at + bin.length);
  bytes.set(new TextEncoder().encode('INKB'));
  new Uint32Array(bytes.buffer, 4, 3).set([2, json.length, bin.length]);
  bytes.set(json, 16);
  bytes.set(bin, at);
  let to!: ReadableStreamDefaultController<Uint8Array>;
  const body = new ReadableStream<Uint8Array>({ start: (c) => void (to = c) });
  const tree = at + b.manifest.geo_offset + b.manifest.tree_at * 4;
  to.enqueue(bytes.slice(0, tree));
  const read = await receiveBundle(body);
  if (read instanceof ArrayBuffer) throw new Error('a bundle');
  return { read, rest: () => (to.enqueue(bytes.slice(tree)), to.close()), fail: () => to.error(new Error('gone')) };
}

/** `code` without its comments (and the lines its marks left out). */
const live = (code: string) => code.split('\n').filter((l) => !l.trimStart().startsWith('//')).join('\n');

/** The shade's dispatches of one moving frame (`step`), in order: pipeline and indirect offset. */
async function shadeOfAFrame(p: WebGpuPlayer, dispatches: Dispatch[]) {
  dispatches.length = 0;
  p.markDirty(true);
  await p.step(0.016);
  return dispatches.filter((d) => /shade|plan-paint/.test(d.pipeline)).map((d) => (d.indirect === undefined ? d.pipeline : `${d.pipeline}@${d.indirect}`));
}

describe('compiling a load', () => {
  test('a first picture jumps ahead of warmup and shares its in-flight work', async () => {
    const { p, pipelines, release } = mockPlayer((label) => label === 'first');
    const pipes = new PipelineCache(p.device);
    const start = pipelines.length;
    const jobs = ['first', 'later', 'visible'].map((label) => ({ label, entry: 'eye', code: label }));
    const warm = pipes.warmBase(jobs);
    const first = pipes.compute('first', 'eye', 'first');
    await pipes.compute('visible', 'eye', 'visible');
    expect(pipelines.slice(start).map((p) => p.label)).toEqual(['first', 'visible']);
    await release();
    await Promise.all([first, warm]);
    expect(pipelines.slice(start).map((p) => p.label)).toEqual(['first', 'visible', 'later']);
  });

  test('a scene goes to the GPU as it is sent, the same words as one sent whole', async () => {
    /** What `geo` held after `w`'s writes, and how many of its bytes they were. */
    const geoOf = (p: WebGpuPlayer, { writes }: ReturnType<typeof recordWrites>) => {
      const geo = new Uint8Array((p.geoBuf as unknown as { size: number }).size);
      let n = 0;
      for (const w of writes) if (w.buf === p.geoBuf) (geo.set(new Uint8Array(w.data), w.at), (n += w.data.byteLength));
      return { geo, n };
    };
    const turns = async () => { for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 0)); };
    const whole = mockPlayer(() => false).p;
    const all = recordWrites(whole);
    const b = await moving();
    await whole.loadBundle(b);
    const want = geoOf(whole, all);
    expect(want.n).toBe(b.manifest.geo_bytes);

    const { p } = mockPlayer(() => false);
    const w = recordWrites(p);
    const s = await movingSent();
    const loaded = p.loadBundle(s.read);
    await turns();
    // (It is one piece, which waits for its last byte: `writeGeo`'s own test has more.)
    expect(p.geoBuf).not.toBeNull();
    expect(geoOf(p, w).n).toBe(0);
    expect(p.state).toBeNull();
    s.rest();
    await loaded;
    expect(geoOf(p, w)).toEqual(want);
    expect(p.state).not.toBeNull();

    // One whose sending fails is refused; one another load takes the place of writes no more.
    const torn = mockPlayer(() => false).p;
    const cut = await movingSent();
    const refused = torn.loadBundle(cut.read);
    refused.catch(() => {});
    await turns();
    cut.fail();
    await expect(refused).rejects.toThrow('gone');
    expect(torn.state).toBeNull();
    const late = await movingSent();
    const dropped = torn.loadBundle(late.read);
    await turns();
    const next = torn.loadBundle(await moving());
    const after = recordWrites(torn);
    late.rest();
    await Promise.all([dropped, next]);
    expect(geoOf(torn, after)).toEqual(want);

    // One sent while a scene is shown: that scene stays till all of the next is here, and where it never is.
    const { state, geoBuf } = torn;
    const lost = await movingSent();
    const over = torn.loadBundle(lost.read);
    over.catch(() => {});
    await turns();
    expect([torn.state, torn.geoBuf]).toEqual([state, geoBuf]);
    lost.fail();
    await expect(over).rejects.toThrow('gone');
    expect([torn.state, torn.geoBuf]).toEqual([state, geoBuf]);
    const good = await movingSent();
    const shown = torn.loadBundle(good.read);
    good.rest();
    await shown;
    expect(torn.state).not.toBe(state);
  });

  test('background shaders are read one at a time, and one that fails lets the next be', async () => {
    const { p } = mockPlayer(() => false);
    const made: string[] = [];
    const read: (() => void)[] = [];
    const device = {
      createShaderModule: ({ code }: { code: string }) => (made.push(code), { code, getCompilationInfo: () => new Promise<void>((r) => read.push(r)) }),
      createComputePipelineAsync: async ({ compute }: { compute: { module: { code: string } } }) => {
        if (compute.module.code === 'a') throw new Error('a does not compile');
        return compute.module.code;
      },
    } as unknown as typeof p.device;
    const pipes = new PipelineCache(device);
    const all = Promise.allSettled(['a', 'b', 'c'].map((c) => pipes.computeInTurn(c, 'eye', c)));
    const turn = () => new Promise((r) => setTimeout(r, 0));
    await turn();
    expect(made).toEqual(['a']);
    read[0]();
    await turn();
    expect(made).toEqual(['a', 'b']);
    // (What a picture waits for does not wait its turn.)
    void pipes.compute('now', 'eye', 'now');
    expect(made).toEqual(['a', 'b', 'now']);
    // (Nor, while a picture moves, at once after another's: `readGap`, no longer than it moves.)
    let gap = 1e6;
    pipes.readGap = () => gap;
    read[1]();
    await new Promise((r) => setTimeout(r, 40));
    expect(made.at(-1)).toBe('now');
    gap = 0;
    await new Promise((r) => setTimeout(r, 40));
    expect(made.at(-1)).toBe('c');
    expect((await all).map((r) => r.status)).toEqual(['rejected', 'fulfilled', 'fulfilled']);
  });

  test('after a long read the page draws once before the next, and what moved by then keeps it waiting', async () => {
    const made: string[] = [];
    const read: (() => void)[] = [];
    const pipes = new PipelineCache({
      createShaderModule: ({ code }: { code: string }) => (made.push(code), { getCompilationInfo: () => new Promise<void>((r) => read.push(r)) }),
      createComputePipelineAsync: async () => ({}),
    } as unknown as GPUDevice);
    const frames: (() => void)[] = [];
    const draw = globalThis.requestAnimationFrame;
    globalThis.requestAnimationFrame = (f) => frames.push(() => f(0));
    let now = 0;
    const clock = spyOn(performance, 'now').mockImplementation(() => now);
    const turn = () => new Promise((r) => setTimeout(r, 0));
    try {
      let moving = false;
      pipes.readGap = () => (moving ? 1e6 : 0);
      const all = ['a', 'b', 'c'].map((c) => pipes.computeInTurn(c, 'eye', c));
      await turn();
      now = 40;
      read[0]();
      await turn();
      expect(made).toEqual(['a', 'b']);
      now = 130;
      read[1]();
      await turn();
      expect(made).toEqual(['a', 'b']);
      moving = true;
      frames[0]();
      await new Promise((r) => setTimeout(r, 30));
      expect(made).toEqual(['a', 'b']);
      moving = false;
      await Promise.all(all);
      expect(made).toEqual(['a', 'b', 'c']);
    } finally {
      clock.mockRestore();
      globalThis.requestAnimationFrame = draw;
    }
  });

  test('background shaders are read apart while a picture moves, one after another at rest or where each picture is slow', async () => {
    const { p, release, readGap } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    expect(p.pipes.readGap).toBe(p.readGap);
    const gap = (tookMs = 125) => readGap(tookMs);
    p.lastMoveAt = -Infinity;
    expect(gap()).toBe(0);
    // (Not timed yet by the GPU: a picture's time from its submit holds what the reading kept it waiting.)
    p.orbit(4, 0);
    Object.assign(p, { lastGpuFrameMs: null, lastFrameMs: 400 });
    expect(gap()).toBe(225);
    p.lastGpuFrameMs = 5;
    expect(gap()).toBe(225);
    expect(gap(45)).toBe(0);
    p.lastGpuFrameMs = 60;
    expect(gap()).toBe(0);
    p.lastGpuFrameMs = 5;
    p.lastMoveAt = -Infinity;
    p.playing = true;
    expect(gap()).toBe(225);
  });

  test('device warmup covers model switches even after formula groups fill the cache', async () => {
    const { p, pipelines } = mockPlayer(() => false);
    const pipes = new PipelineCache(p.device);
    const library = baseShaders(true);
    await pipes.warmBase(library.jobs);
    for (let i = 0; i < 128; i++) await pipes.compute('formula', 'fmarch', String(i));
    const before = pipelines.length;
    for (const [size, depth, high, registers, formulas] of [
      [2, 1, false, true, false], [300, 3, true, true, true], [5000, 8, false, true, true], [70, 4, false, false, true],
    ] as const) {
      const { manifest: m } = await moving();
      m.instances = Array.from({ length: size }, (_, i) => ({ ...m.instances[0], clear: i < size / 4 }));
      for (const body of m.bodies) body.depth = depth;
      m.marched = formulas ? m.marched : 0;
      m.clear_has_formulas = false;
      const plan = shaderPlan(m, { useGeoHi: high, opsReg64: registers, hasClear: true }, true, false);
      const jobs = [...plan.jobs, ...Object.values(plan.moving), ...Object.values(plan.aoJobs), plan.groundJob];
      for (const j of jobs) {
        if (!j || ['fmarch', 'fnormal', 'fsettle'].includes(j.entry)) continue;
        expect(pipes.ready(j.entry, j.code)).toBe(true);
        await pipes.compute(j.label, j.entry, j.code);
      }
      expect(plan.parked).toBe(formulas);
      expect(plan.moving.eyeFast.bindings.includes(5)).toBe(high || !registers);
      expect(pipelines.length).toBe(before);
    }
  });

  test('only a moving exterior eye may use a tiny rigid cell, before parking or solving it', () => {
    const { scene } = baseShaders(true).single;
    for (const parked of [true, false]) {
      const walk = scene(parked);
      const fast = live(walk.full.eyeFast.code);
      expect(fast).toContain('const FAST_F32: bool = true;');
      expect(fast).toContain('FAST_F32 && EYE_RAY && !SEAM_WALLS && outside && came_in > 0.0 && all(cap_n == vec3f(0.0))');
      expect(fast).toContain('I.unit.w != 0.0 || dot(extent, extent) >= limit * limit');
      expect(fast).toContain('let extent = f32(size) * I.unit.xyz;');
      expect(fast.indexOf('if detail && tiny_cell(')).toBeGreaterThan(0);
      expect(fast.indexOf('if detail && tiny_cell(')).toBeLessThan(fast.indexOf('let s = solve_w0('));
      if (parked) expect(fast.indexOf('if detail && tiny_cell(')).toBeLessThan(fast.indexOf('park_offer(ii, prog,'));
      expect(live(walk.eye.code)).toContain('const FAST_F32: bool = false;');
      expect(live(walk.full.lampFast.code)).toContain('const EYE_RAY: bool = false;');
    }
  });

  test('the first picture waits for its own passes alone: moving ones after it, AO when it is on', async () => {
    const { p, modules, pipelines, release } = mockPlayer((l) => l.endsWith('-fast'));
    await p.loadBundle(await moving());
    // (Loaded, its moving passes not begun: they wait for its first picture, which then has the GPU alone.)
    expect(p.passes.eye).not.toBeNull();
    expect(pipelines.map((x) => x.label).filter((l) => l.endsWith('-fast'))).toEqual([]);
    expect(await p.step(0)).not.toBeNull();
    await new Promise((r) => setTimeout(r, 0));
    const labels = pipelines.map((x) => x.label);
    // (Begun with the picture drawn, though not made.)
    expect(p.passes.eyeFast).toBeNull();
    expect(p.passes.lampFast).toBeNull();
    expect(labels).toContain('eye-fast');
    expect(labels).toContain('lamp-fast');
    expect(labels.filter((l) => /^ao|shade-ao|^arrows/.test(l))).toEqual([]);

    // One module a text: the formulas' plan (7 entries).
    const plan = new Set(pipelines.filter((x) => /^f(plan|leave)_/.test(x.entry)).map((x) => x.module));
    expect(pipelines.filter((x) => /^f(plan|leave)_/.test(x.entry)).length).toBe(7);
    expect(plan.size).toBe(1);
    const marches = pipelines.filter((x) => x.entry === 'fmarch' || x.entry === 'fnormal');
    expect(marches.length).toBeGreaterThan(0);
    // (A browser draws nothing while it reads one: a march's holds its formulas' values alone, the normals' their slopes.)
    expect(new Set(marches.map((x) => x.module)).size).toBe(marches.length);
    for (const { entry, module } of marches) {
      const [values, slopes] = [/^fn changing\d+\(/m, /^fn changing\d+_slope\(/m].map((f) => f.test(module!.code));
      expect([values, slopes]).toEqual([entry === 'fmarch', entry === 'fnormal']);
    }
    expect(new Set(modules).size).toBe(modules.length);
    expect(modules.length).toBeLessThan(pipelines.length);
    // (The plan's module is the walk's header alone: not its 1,300 lines.)
    const [planCode] = [...plan].map((x) => x!.code);
    expect(planCode.includes('fn try_box')).toBe(false);
    expect(planCode.length).toBeLessThan(20_000);

    await release();
    await p.compileReady;
    expect(p.passes.eyeFast).not.toBeNull();
    expect(p.passes.lampFast).not.toBeNull();
    // Small scene (< 128 solid instances): lamp and lamp-fast skip blocker seed lookup to keep VGPRs lean.
    for (const [label, pass] of [['lamp', p.passes.lamp], ['lamp-fast', p.passes.lampFast]] as const) {
      const pipe = pipelines.find((x) => x.label === label)!;
      expect(live(pipe.module!.code)).not.toContain('var seeds: texture_2d<u32>');
      expect((pass as { bindings: number[] }).bindings).not.toContain(32);
    }

    p.setAo(true);
    await release();
    expect(pipelines.map((x) => x.label).filter((l) => /^ao|shade-ao/.test(l)).sort()).toEqual(
      ['ao', 'ao-fast', 'ao-filter-1', 'ao-filter-2', 'ao-filter-fast', 'shade-ao'],
    );
    expect(p.passes.ao).not.toBeNull();
    expect((p.passes.shade as unknown[])[1]).not.toBeNull();
  });

  test('late floor shading and AO redraw without changing what a pointer can hit', async () => {
    const { p, release } = mockPlayer((label) => label === 'ground-cast' || label === 'ao');
    await p.loadBundle(await moving());
    expect(p.passes.ground).toBeNull();
    const pick = p.pickEpoch;
    const frame = p.dirtyEpoch;
    await release();
    expect(p.passes.ground).not.toBeNull();
    expect(p.dirtyEpoch).toBeGreaterThan(frame);
    expect(p.pickEpoch).toBe(pick);

    p.setAo(true);
    const next = p.dirtyEpoch;
    const hit = p.pickEpoch;
    await release();
    expect(p.passes.ao).not.toBeNull();
    expect(p.dirtyEpoch).toBeGreaterThan(next);
    expect(p.pickEpoch).toBe(hit);
    p.orbit(5, 0);
    expect(p.pickEpoch).toBeGreaterThan(hit);
  });

  test("moving quads turn their representative pixel and AO leaves the floor to its map", async () => {
    const { p, pipelines, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    p.setAo(true);
    await release();
    const code = (label: string) => live(pipelines.find((x) => x.label === label)!.module!.code);
    // (`//G:`: no short rays off the floor, at rest or moving: its shade is `ground_shade`'s.)
    for (const label of ['ao', 'ao-fast']) expect(code(label)).toMatch(/if s\.ground \{\s*return 0u;\s*\}/);
    expect(code('shade-ao')).toContain('occlusion = select(occlusion, 0.0, ground);');
    // The floor alone can shade a formula cell by its entry instead of sampling the surface.
    const cell = 'res = Hit(best, 0.0, 0.0, 1.0, i32(prog), i32(ii));';
    expect(code('ground-cast')).toContain(cell);
    expect(code('ground-cast')).toContain('if I.unit.w == 0.0 && all(lit.slice.xyz == vec3f(0.0))');
    for (const label of ['eye', 'lamp', 'ao']) expect(code(label)).not.toContain(cell);
    // (The quad's first pixel turns with the moving frame, `cam.up.w`; AO's direction steps with it.)
    for (const label of ['lamp-fast', 'ao-fast']) expect(code(label)).toContain('let phase = u32(cam.up.w) & 3u;');
    expect(code('ao-fast')).toContain('select(lit.sample, u32(cam.up.w), lit.sample == 0u)');
  });

  test('a reload of the same scene makes no module or pipeline; AO on before it is made with it', async () => {
    const { p, modules, pipelines, release } = mockPlayer(() => false);
    const b = await moving();
    await p.loadBundle(b);
    await release();
    await p.compileReady;
    const n = pipelines.length;
    p.setAo(true);
    await release();
    const [m, withAo] = [modules.length, pipelines.length];
    expect(withAo).toBe(n + 6);
    await p.loadBundle(b, { preserveCamera: true });
    await release();
    await p.compileReady;
    expect([modules.length, pipelines.length]).toEqual([m, withAo]);
    // (The reload, AO on: its passes made again, from the pipelines kept.)
    expect(p.passes.ao).not.toBeNull();
  });

  test('a scene with paint: the shade leaves its painted pixels to shade_paint, planned by plan_paint', async () => {
    const { p, pipelines, dispatches, release } = mockPlayer(() => false);
    await p.loadBundle(await painted());
    await release();
    await p.compileReady;
    const of = (label: string) => pipelines.find((x) => x.label === label)!;
    // (The shade without paint: no paint's code, no interpreter's registers; it lists the painted pixels.)
    const plain = of('shade-no-ao');
    expect(plain.entry).toBe('shade');
    expect(live(plain.module!.code).includes('fn changing_paint')).toBe(false);
    expect(live(plain.module!.code).includes('var<workgroup> fw')).toBe(false);
    // (A group's painted pixels side by side in `left`, one count added for them all.)
    expect(live(plain.module!.code).includes('atomicAdd(&wg_paint_n, 1u)')).toBe(true);
    expect(live(plain.module!.code).includes('atomicAdd(&left[PAINTED], n)')).toBe(true);
    const paint = of('shade-paint-no-ao');
    expect(paint.entry).toBe('shade_paint');
    expect(live(paint.module!.code).includes('fn changing_paint')).toBe(true);
    expect(live(paint.module!.code).includes('wg_paint_n')).toBe(false);
    // (`shade_paint` alone, in groups of 32: the interpreter's registers a column of 32 threads.)
    expect(live(paint.module!.code).includes('fn shade(')).toBe(false);
    expect(live(paint.module!.code).includes('@compute @workgroup_size(32)')).toBe(true);
    // (The painted pixels' groups are planned from the clear walls' plan's module.)
    expect(of('plan-paint').entry).toBe('plan_paint');
    expect(of('plan-paint').module).toBe(of('plan-sheets').module);
    expect(await shadeOfAFrame(p, dispatches)).toEqual(['shade-no-ao', 'plan-paint', 'shade-paint-no-ao@80']);

    // AO on: both made with it, and drawn with it.
    p.setAo(true);
    await release();
    expect(pipelines.map((x) => x.label).filter((l) => /^shade-(paint-)?ao$/.test(l)).sort()).toEqual(['shade-ao', 'shade-paint-ao']);
    expect(of('shade-paint-ao').entry).toBe('shade_paint');
    expect(live(of('shade-paint-ao').module!.code).includes('direct &= LAMP_MASK')).toBe(true);
    expect(await shadeOfAFrame(p, dispatches)).toEqual(['shade-ao', 'plan-paint', 'shade-paint-ao@80']);

    // A reload, AO on: the same passes, from the pipelines kept.
    const n = pipelines.length;
    await p.loadBundle(await painted(), { preserveCamera: true });
    await release();
    await p.compileReady;
    expect(pipelines.length).toBe(n);
    expect(await shadeOfAFrame(p, dispatches)).toEqual(['shade-ao', 'plan-paint', 'shade-paint-ao@80']);
  });

  test("a scene painted by the interpreter: shade_paint's registers the common size its paints fit, a column of 32 threads", async () => {
    // (Without the paint's code, as a model whose paint is too long for it; then from a bundle
    // older than the paints' registers, slots and grids: every register, a grid's read.)
    for (const [interp, regs, grids] of [
      [{ wide: false, slots: 40, slope_slots: 40, paint_wide: false, paint_regs: 16, paint_slots: 0, paint_grids: false }, 32, false],
      [{ wide: false, slots: 40, slope_slots: 40, paint_wide: false }, 63, true],
    ] as const) {
      const { p, pipelines, release } = mockPlayer(() => false);
      const b = await painted();
      b.manifest.compiled_paint = null;
      b.manifest.interp = { ...interp };
      await p.loadBundle(b);
      await release();
      await p.compileReady;
      const code = live(pipelines.find((x) => x.label === 'shade-paint-no-ao')!.module!.code);
      expect(code.includes('fn fp_run')).toBe(true);
      expect(code.includes('var<private> fp_r:')).toBe(true);
      expect(code.includes('var<workgroup> fw:')).toBe(false);
      expect(code.includes(`const F_REGS: u32 = ${regs}u;`)).toBe(true);
      expect(code.includes('F_LANES')).toBe(false);
      expect(code.includes('fn grid_value')).toBe(grids);
      // (No formula's spill slots: a paint has none.)
      expect(code.includes('var<private> fs:')).toBe(false);
    }
  });

  test("what is made ahead is the next player's, unless its device is lost", async () => {
    const devices: { lose: () => void; labels: string[] }[] = [];
    const requestDevice = async () => {
      const labels: string[] = [];
      let lose!: () => void;
      const lost = new Promise<object>((r) => (lose = () => r({ reason: 'unknown', message: '' })));
      devices.push({ lose, labels });
      const own: Record<string | symbol, unknown> = {
        lost,
        createBuffer: () => new Proxy({}, { get: (_, k) => (k === 'getMappedRange' ? () => new ArrayBuffer(32) : k === 'then' ? undefined : stub()) }),
        createComputePipelineAsync: async ({ label }: { label: string }) => (labels.push(label), stub()),
        createRenderPipelineAsync: async () => stub(),
        limits: { maxStorageBufferBindingSize: 1 << 30, maxBufferSize: 1 << 30, maxTextureArrayLayers: 256, maxTextureDimension2D: 8192 },
      };
      return new Proxy(own, { get: (t, k) => (k in t ? t[k] : k === 'then' ? undefined : stub()) });
    };
    const before = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
    const gpu = { requestAdapter: async () => ({ limits: {}, features: new Set(), requestDevice }), getPreferredCanvasFormat: () => 'rgba8unorm' };
    Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { gpu } });
    const canvas = { width: 64, height: 48, clientWidth: 64, clientHeight: 48, getContext: () => stub() } as unknown as HTMLCanvasElement;
    try {
      // (Opened before they are made, its first picture's are made on, though it was touched just now.)
      const making = WebGpuPlayer.prepare();
      const early = await WebGpuPlayer.create(canvas);
      (early as unknown as { lastMoveAt: number }).lastMoveAt = performance.now();
      for (let i = 0; i < 60; i++) await new Promise((r) => setTimeout(r, 0));
      expect(devices[0].labels).toContain('fsettle');
      early.destroy();
      await making;
      expect(devices).toHaveLength(1);
      (await WebGpuPlayer.create(canvas)).destroy();
      expect(devices).toHaveLength(2);
      expect(devices[1].labels).not.toContain('shade-paint-no-ao');
      await WebGpuPlayer.prepare();
      devices[2].lose();
      (await WebGpuPlayer.create(canvas)).destroy();
      expect(devices).toHaveLength(4);
    } finally {
      Object.defineProperty(globalThis, 'navigator', before!);
    }
  });

  test('a first picture waits for no shader of its own once the common ones are made, whatever sizes its formulas take', async () => {
    for (const [interp, small] of [
      { wide: false, slots: 0, slope_slots: 0, paint_wide: false, paint_regs: 16 },
      { wide: false, slots: 8, slope_slots: 0, paint_wide: false, paint_regs: 40 },
      { wide: true, slots: 80, slope_slots: 80, paint_wide: true, paint_regs: 63 },
      { wide: true, slots: 16, slope_slots: 16, paint_wide: false, paint_regs: 24 },
    ].flatMap((sizes) => [[sizes, false], [sizes, true]] as const)) {
      let ahead = true;
      const { p, pipelines, release } = mockPlayer(() => !ahead);
      await (p.pipes as PipelineCache).warmBase(firstShaders(true, false));
      const made = pipelines.length;
      ahead = false;
      const b = await painted();
      // (A small group of its own takes the interpreter's place once it is made. Its few clear walls have a `sheets` of their own.)
      if (small) b.manifest.marched = 1000;
      else b.manifest.compiled_groups = [];
      b.manifest.compiled_paint = null;
      b.manifest.interp = { ...interp, paint_slots: 0, paint_grids: false };
      const load = p.loadBundle(b);
      while (!p.state) await new Promise((r) => setTimeout(r, 0));
      expect(pipelines.slice(made).map((x) => x.label).filter((l) => /^(eye|shade|plan|f)/.test(l) && !/fast/.test(l))).toEqual([]);
      ahead = true;
      await release();
      await load;
    }
  });

  test('AMD uses a separate workgroup column per lane in all three interpreted paint passes', async () => {
    const { p, pipelines, release } = mockPlayer(() => false);
    Object.defineProperty(p.device, 'adapterInfo', { value: { vendor: 'amd' } });
    const b = await painted();
    b.manifest.compiled_paint = null;
    b.manifest.clear_has_formulas = false;
    b.manifest.instances[0].clear = true;
    b.manifest.looks[0][5] = 0.8;
    b.manifest.interp = { wide: false, slots: 0, slope_slots: 0, paint_regs: 63 };
    await p.loadBundle(b);
    await release();
    await p.compileReady;
    for (const label of ['shade-paint-no-ao', 'sheets-paint', 'sheets-fast-paint']) {
      const code = live(pipelines.find((x) => x.label === label)!.module!.code);
      expect(code).toContain('@compute @workgroup_size(32)');
      expect(code).toContain('const F_LANES: u32 = 32u;');
      expect(code).toContain('var<workgroup> fw: array<f32, F_REGS * F_LANES>');
      expect(code).not.toContain('var<private> fp_r:');
    }
  });

  test('a scene without paint: one shade, which leaves no pixel', async () => {
    const { p, pipelines, dispatches, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    expect(pipelines.filter((x) => /paint/.test(x.label))).toEqual([]);
    expect(live(pipelines.find((x) => x.label === 'shade-no-ao')!.module!.code).includes('left[PAINTED]')).toBe(false);
    expect(await shadeOfAFrame(p, dispatches)).toEqual(['shade-no-ao']);
    p.setAo(true);
    await release();
    expect(await shadeOfAFrame(p, dispatches)).toEqual(['shade-ao']);
  });

  test('a small scene omits LOD proxies and dull clear-face shading, with a slim clear stack', async () => {
    const { p, pipelines, release } = mockPlayer(() => false);
    const b = await moving();
    b.manifest.instances[0].clear = true;
    b.manifest.looks[b.manifest.instances[0].look][5] = 0.8;
    await p.loadBundle(b);
    await release();
    await p.compileReady;
    const of = (label: string) => pipelines.find((x) => x.label === label)!;
    expect(live(of('eye-fast').module!.code).includes('const USE_LOD: bool = false;')).toBe(true);
    expect(live(of('sheets-fast').module!.code).includes('const USE_LOD: bool = false;')).toBe(true);
    expect(live(of('sheets-fast').module!.code).includes('const CLEAR_DULL: bool = false;')).toBe(true);
    expect(live(of('sheets-fast').module!.code).includes('const TREE_STACK: u32 = 4u;')).toBe(true);
    // A moving picture's clear walls keep every face a resting one's do (no glass that pops in when
    // the eye stops): the same depth and the same lines, in singles alone.
    const depth = (label: string) => live(of(label).module!.code).match(/const SHEETS_FACES: u32 = \d+u;\nconst SHEETS_KEEP: u32 = \d+u;/)?.[0];
    expect(depth('sheets-fast')).toBe('const SHEETS_FACES: u32 = 32u;\nconst SHEETS_KEEP: u32 = 16u;');
    expect(depth('sheets-fast')).toBe(depth('sheets'));
    const body = (label: string) => live(of(label).module!.code).replace(/const FAST_F32: bool = (true|false);/, '');
    expect(body('sheets-fast')).toBe(body('sheets'));
  });

  test('a picture with nothing over it is shown from the history it wrote; with arrows, from display-out', async () => {
    const { p, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    const q = p as unknown as { display: { shownTex: unknown; histTex: unknown[]; dispTex: unknown }; histIdx: number };
    p.markDirty(true);
    await p.step(0.016);
    // (The history written is the one the next frame reads: `histIdx` after the frame.)
    expect(q.display.shownTex).toBe(q.display.histTex[q.histIdx]);
    p.setArrows([{ from: [0, 0, 0], to: [1, 0, 0] }]);
    await release();
    p.markDirty(true);
    await p.step(0.016);
    expect(q.display.shownTex).toBe(q.display.dispTex);
  });

  test('arrows are compiled with the first arrows', async () => {
    const { p, pipelines, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    p.setArrows([]);
    expect(pipelines.filter((x) => x.label.startsWith('arrows'))).toEqual([]);
    p.setArrows([{ from: [0, 0, 0], to: [1, 0, 0] }]);
    await release();
    expect(pipelines.filter((x) => x.label.startsWith('arrows')).length).toBe(3);
  });

  test('painted clear parts split sheets and sheets-fast into paint-free tiles + 32-lane private sheets_paint', async () => {
    const { p, pipelines, dispatches, release } = mockPlayer(() => false);
    const b = await painted();
    b.manifest.compiled_paint = null;
    b.manifest.clear_has_formulas = false;
    b.manifest.instances[0].clear = true;
    b.manifest.looks[0][5] = 0.8;
    b.manifest.interp = { wide: false, slots: 40, slope_slots: 40, paint_wide: false, paint_regs: 24, paint_slots: 0, paint_grids: false };
    await p.loadBundle(b);
    await release();
    await p.compileReady;
    const of = (label: string) => pipelines.find((x) => x.label === label)!;
    for (const lbl of ['sheets', 'sheets-fast']) {
      const code = live(of(lbl).module!.code);
      expect(of(lbl).entry).toBe('sheets_tiled');
      expect(code.includes('fn changing_paint')).toBe(false);
      expect(code.includes('var<workgroup> fw')).toBe(false);
      expect(code.includes('const CLEAR_DULL: bool = false;')).toBe(true);
      expect(code.includes('atomicAdd(&wg_sheet_n, 1u)')).toBe(true);
      expect(code.includes('fn sheets_paint(')).toBe(false);
    }
    for (const lbl of ['sheets-paint', 'sheets-fast-paint']) {
      const code = live(of(lbl).module!.code);
      expect(of(lbl).entry).toBe('sheets_paint');
      expect(code.includes('fn changing_paint')).toBe(true);
      expect(code.includes('var<private> fp_r:')).toBe(true);
      expect(code.includes('var<workgroup> fw')).toBe(false);
      expect(code.includes('@compute @workgroup_size(32)')).toBe(true);
      expect(code.includes('fn sheets_tiled(')).toBe(false);
      expect(code.includes('const CLEAR_DULL: bool = true;')).toBe(true);
    }
    dispatches.length = 0;
    p.markDirty(true);
    await p.step(0.016);
    const sheetSteps = dispatches.filter((d) => /sheets|plan-paint/.test(d.pipeline)).map((d) => (d.indirect === undefined ? d.pipeline : `${d.pipeline}@${d.indirect}`));
    expect(sheetSteps.slice(0, 4)).toEqual(['plan-sheets', 'sheets-fast@64', 'plan-paint', 'sheets-fast-paint@80']);
    // Dynamic part overrides lazily compile a pass for what has to be marched among them, and only that.
    const left = () => pipelines.filter((x) => x.label.startsWith('sheets-left')).map((x) => x.label);
    expect(left()).toEqual([]);
    p.setPartOverrides({ 0: { ghost: true } });
    await release();
    await release();
    expect(left()).toEqual(['sheets-left', 'sheets-left-fast']);
    // Their tiles are drawn as fitted, 64 a group, and only the pixels that met a formula's box by the
    // march (all of them were, by `instance`: a robot's ghosts took an M4 316 ms a moving frame). A
    // moving picture's in singles, a resting one's exact.
    const code = live(of('sheets-left').module!.code);
    expect(of('sheets-left').entry).toBe('sheets_left');
    expect(code).toContain('f_spill_tid = group * 16u + lane;');
    // The window's text, which has no such pass, holds nothing of it (frame.rs cuts with neither mark).
    expect(readFileSync(new URL('../../src/lit/sheets.wgsl', import.meta.url), 'utf8')).not.toMatch(/^(?!\/\/(L|XL|Y):).*(left_most|cross_film|cross_spent|sheet_film)/m);
    const drawn = async (moving: boolean) => {
      dispatches.length = 0;
      if (!moving) (p as any).lastMoveAt = 0;
      p.markDirty(moving);
      await p.step(0.016);
      return [...new Set(dispatches.filter((d) => d.pipeline?.startsWith('sheets')).map((d) => `${d.pipeline}@${d.indirect}`))];
    };
    expect(await drawn(true)).toEqual(['sheets-fast@64', 'sheets-left-fast@80']);
    expect(await drawn(false)).toEqual(['sheets@64', 'sheets-left@80']);
    // Traced a pixel a block while it turns (`GhostGrain`), the rest filled in last; never at rest, nor where something clear is what is looked at.
    const inOrder = async (moving: boolean) => {
      dispatches.length = 0;
      if (!moving) (p as any).lastMoveAt = 0;
      p.markDirty(moving);
      await p.step(0.016);
      return dispatches.map((d) => d.pipeline).filter((x) => /sheets|veil/.test(x));
    };
    // (By what the last such picture cost, though a slow rest came between: `pacedBands`.)
    Object.assign(p as any, { bandPxMs: 1, pacedBands: true, watchdogBand: false, fcap: 65536, moved: { rest: 1e-6, ghosts: 1e-6 } });
    // (A canvas this small has no room past the picture for what is put by.)
    Object.assign(p.canvas, { width: 256, height: 192 });
    (p as any).grain.log = 1;
    p.movingScale = 0.75;
    expect(await inOrder(true)).toEqual(['veil-plan-coarse', 'sheets-fast', 'sheets-left-fast', 'veil-plan-fill', 'veil-gather', 'veil-fill']);
    // A one-row canvas has room for the blocks, but a second-row sample would miss every ghost.
    Object.assign(p.canvas, { height: 1 });
    (p as any).grain.log = 1;
    p.movingScale = 0.5;
    expect((await inOrder(true)).filter((x) => x.startsWith('veil'))).toEqual([]);
    Object.assign(p.canvas, { height: 192 });
    (p as any).grain.log = 1;
    p.movingScale = 0.75;
    // (Nor where they would not fit one submission: then a pixel each, of no more pixels than that had.)
    (p as any).moved = { rest: 1, ghosts: 1 };
    expect((await inOrder(true)).filter((x) => x.startsWith('veil'))).toEqual([]);
    expect((p as any).renderW).toBe(256 * QUALITY.performance.floor | 0);
    (p as any).moved = { rest: 1e-6, ghosts: 1e-6 };
    expect((await inOrder(false)).filter((x) => x.startsWith('veil'))).toEqual([]);
    // A rest after such pictures is cut into bands by what it costs with its ghosts a pixel each, not by what they did.
    const restSheets = async (eachDearer: number) => {
      Object.assign(p as any, { bandPxMs: 100 / (256 * 192), eachDearer, restBands: { px: 1e-6, paced: false }, pacedBands: false });
      return (await inOrder(false)).filter((x) => x === 'sheets').length;
    };
    expect(await restSheets(1)).toBe(1);
    expect(await restSheets(6)).toBeGreaterThan(1);
    Object.assign(p as any, { bandPxMs: 1e-6, eachDearer: 1 });
    (p as any).state.ghostsAloneClear = false;
    expect((await inOrder(true)).filter((x) => x.startsWith('veil'))).toEqual([]);
    expect(live(of('sheets-left-fast').module!.code)).toContain('const FAST_F32: bool = true;');
  });

  test('a first picture waits for no pass it is right without: a clear wall\'s own paint, a lamp that casts nothing', async () => {
    const b = await painted();
    b.manifest.compiled_paint = null;
    b.manifest.clear_has_formulas = false;
    b.manifest.instances[0].clear = true;
    b.manifest.looks[0][5] = 0.8;
    b.manifest.interp = { wide: false, slots: 0, slope_slots: 0, paint_regs: 63 };
    const lates = ['sheets-paint', 'lamp', 'lamp_again'];
    const { p, pipelines, dispatches, release } = mockPlayer((label) => lates.includes(label));
    const q = p as any;
    q.setQuality('performance');
    await p.loadBundle(b);
    const asked = () => pipelines.map((x) => x.label).filter((x) => lates.includes(x)).sort();
    expect(asked()).toEqual([]);
    const { u32 } = recordWrites(p);
    const drawn = async () => {
      dispatches.length = 0;
      const from = u32(q.roundBuf).length;
      p.markDirty(false);
      await p.step(0.016);
      const plain = u32(q.roundBuf).slice(from).map((w) => (w[10] & ROUND_ALL_HERE) !== 0);
      expect(new Set(plain).size).toBe(1);
      return { plain: plain[0], labels: dispatches.map((d) => d.pipeline) };
    };
    // (The clear walls stand in for themselves whole: none is left to a pass that is not there.)
    const first = await drawn();
    expect(first.plain).toBe(true);
    expect(first.labels).toContain('sheets');
    // (Its own shape in place of the box round it, and nothing of it left for later.)
    expect(live(pipelines.find((x) => x.label === 'sheets')!.module!.code).match(/!?all_here\(\) (\|\||&&)/g)).toEqual(['all_here() ||', '!all_here() &&']);
    for (const label of lates) expect(first.labels).not.toContain(label);
    // (A click then reads a row traced again: of a plain clear wall too, not of what is behind it.)
    const from = u32(q.roundBuf).length;
    q.retraceRow(p.device.createCommandEncoder(), q.geoBuf, 0, 8);
    expect(u32(q.roundBuf).slice(from).map((w) => w[10] & ROUND_ALL_HERE)).toEqual([ROUND_ALL_HERE]);
    for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 0));
    expect(asked()).toEqual([...lates].sort());
    // A quality that casts shadows casts none till its passes are in, and judges nothing by it.
    const judged: boolean[] = [];
    const plan = q.planFrame.bind(q);
    q.planFrame = (...a: unknown[]) => {
      const frame = plan(...a);
      judged.push(frame.judgeTier);
      return frame;
    };
    q.bgUpgrading = false;
    await drawn();
    q.setQuality('standard');
    expect((await drawn()).labels).not.toContain('lamp');
    expect(new Set(judged)).toEqual(new Set([false]));
    // A picture asked for as a file waits for what it draws with; the one on the screen is drawn again, unasked.
    let filed = false;
    const inUse = q.latesUsed().then(() => (filed = true));
    q.dirty = false;
    for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 0));
    expect(filed).toBe(false);
    await release();
    await inUse;
    await p.compileReady;
    expect(q.dirty).toBe(true);
    const whole = await drawn();
    expect(whole.plain).toBe(false);
    for (const label of ['sheets-paint', 'lamp']) expect(whole.labels).toContain(label);
    for (const pass of [q.passes.sheetsPaint, q.passes.lamp]) expect(pass.group).not.toBeNull();
    expect(judged.at(-1)).toBe(true);
    // A quality that casts them from the start waits for them.
    const lit = mockPlayer((label) => label === 'lamp');
    (lit.p as any).setQuality('standard');
    let loaded = false;
    const load = lit.p.loadBundle(await moving()).then(() => (loaded = true));
    for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 0));
    expect(loaded).toBe(false);
    await lit.release();
    await load;
    expect(lit.p.passes.lamp).not.toBeNull();
  });

  test('a late pass that cannot be made is said, and no picture without it is taken for whole', async () => {
    const b = await painted();
    b.manifest.instances[0].clear = true;
    b.manifest.looks[0][5] = 0.8;
    for (const [quality, bad] of [['performance', 'sheets-paint'], ['standard', 'lamp']] as const) {
      const { p } = mockPlayer(() => false, (label) => label === bad);
      const q = p as any;
      q.setQuality('performance');
      const said: string[] = [];
      q.onErrorCb = (msg: string) => void said.push(msg);
      await p.loadBundle(b);
      await p.compileReady;
      expect(said).toEqual([`${bad}: no such pass`]);
      q.setQuality(quality);
      await expect(p.capturePng()).rejects.toThrow('no such pass');
      // (No more of it is to come: `auto` judges what is drawn.)
      expect(q.passesLate).toBe(false);
    }
  });

  test('a scene is drawn only once the display is made, and the shaders of scenes to come are begun after its own', async () => {
    const { p, pipelines } = mockPlayer(() => false);
    const q = p as any;
    let made!: () => void;
    q.display.made = new Promise<void>((r) => (made = r));
    const before: string[][] = [];
    q.warmLibrary = () => before.push(pipelines.map((x) => x.label));
    let loaded = false;
    const load = p.loadBundle(await moving()).then(() => (loaded = true));
    for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 0));
    expect(pipelines.map((x) => x.label)).toContain('eye');
    expect(loaded).toBe(false);
    made();
    await load;
    expect(before).toEqual([]);
    await p.compileReady;
    // (Once: another scene finds them begun.)
    await p.loadBundle(await moving());
    await p.compileReady;
    expect(before).toHaveLength(1);
    expect(before[0]).toContain('eye-fast');
  });

  test('a scene still shown has its late passes whatever becomes of a load begun after it', async () => {
    const b = await painted();
    b.manifest.instances[0].clear = true;
    b.manifest.looks[0][5] = 0.8;
    const { p, release } = mockPlayer((label) => label === 'sheets-paint');
    const q = p as any;
    q.setQuality('performance');
    await p.loadBundle(b);
    let filed = false;
    const inUse = q.latesUsed().then(() => (filed = true));
    for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 0));
    const torn = Promise.reject<typeof b>(new Error('torn'));
    torn.catch(() => {});
    await expect(p.loadBundle({ manifest: b.manifest, bundle: torn }, { preserveCamera: true })).rejects.toThrow('torn');
    expect(filed).toBe(false);
    await release();
    await inUse;
    expect(q.sheetsLate || q.passesLate).toBe(false);
    expect(q.passes.sheetsPaint.group).not.toBeNull();
  });

  test('parts made ghosts while their scene still loads draw whole, and leave its paint its own plan', async () => {
    for (const bundle of [await moving(), await painted()]) {
      // (The ghosts' passes are made before the scene's first ones are all in, and the scene is put to use after.)
      const { p, dispatches, release } = mockPlayer((label) => label === 'shade-no-ao');
      const load = p.loadBundle(bundle);
      while (!(p as any).sheetsOverrideJobs) await new Promise((r) => setTimeout(r, 0));
      p.setPartOverrides({ 0: { ghost: true } });
      for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 0));
      expect((p as any).passes.sheetsOverrideFast).not.toBeNull();
      expect((p as any).passes.eye).toBeNull();
      await release();
      await load;
      await release();
      for (const moves of [true, false]) {
        dispatches.length = 0;
        if (!moves) (p as any).lastMoveAt = 0;
        p.markDirty(moves);
        await p.step(0.016);
        const drawn = dispatches.map((d) => d.pipeline);
        expect(drawn).toContain(moves ? 'sheets-left-fast' : 'sheets-left');
        expect(drawn.includes('shade-paint-no-ao')).toBe(bundle.manifest.looks[0][7] !== 0);
      }
    }
  });

  test('a resting picture drawn in bands is left where the user begins to move it, but not a capture', async () => {
    const { p, dispatches, release } = mockPlayer(() => false);
    p.canvas.height = 128;
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    const q = p as any;
    const bands = (): number => dispatches.filter((d) => d.pipeline === 'eye').length;
    // (The last resting picture took a second a band, and the moving ones since a millisecond.)
    const draw = async (hold: boolean, onBand: () => void) => {
      Object.assign(q, { lastMoveAt: 0, holdFrame: hold, pacedBands: false, watchdogBand: false, bandPxMs: 1e-6, restBands: { px: 1, paced: true } });
      p.markDirty(false);
      dispatches.length = 0;
      const { device } = q;
      const queue = new Proxy({ onSubmittedWorkDone: async () => onBand() } as Record<string | symbol, unknown>, { get: (t, k) => (k in t ? t[k] : stub()) });
      q.device = new Proxy(device, { get: (t, k) => (k === 'queue' ? queue : t[k]) });
      const drawn = await p.step(0.016);
      Object.assign(q, { device, holdFrame: false });
      return drawn;
    };
    const turn = () => p.orbit(1, 0);
    for (const [hold, move] of [[false, () => {}], [true, turn]] as const) {
      q.fcap = 64 * 16; // (rows of 16 at most)
      expect((await draw(hold, move))?.moving).toBe(false);
      expect(bands()).toBeGreaterThan(1);
    }
    // The old image still occupies the same buffer, with a different stride. Selection
    // must not show it mixed with the interrupted picture's first band.
    p.canvas.width = 65;
    await draw(false, () => {});
    const image = q.imageBuf;
    p.canvas.width = 66;
    expect(await draw(false, turn)).toBeNull();
    expect(q.imageBuf).toBe(image);
    expect(bands()).toBe(1);
    expect(q.gbufState).toBeNull();
    dispatches.length = 0;
    p.selectInstance(0);
    expect(dispatches).toHaveLength(0);
    // (The background passes may be waiting for it to end, to be put to use.)
    let next = null;
    for (let i = 0; i < 10 && !next; i++) next = await p.step(0.016);
    expect(next?.moving).toBe(true);
    expect(q.gbufState).toBe(q.state);
    // An interpreter's is left as well where something waits for the frame to end; a compiled one is not.
    const wait = () => {
      q.idlePending = 1;
    };
    for (const upgrading of [true, false]) {
      Object.assign(q, { bgUpgrading: upgrading, idlePending: 0 });
      const drawn = await draw(false, wait);
      expect([drawn === null, bands() === 1]).toEqual([upgrading, upgrading]);
    }
    q.idlePending = 0;
  });

  test('large assemblies (>= 128 solids) enable temporal shadow-blocker reuse in lamp and lamp-fast', async () => {
    const { p, pipelines, release } = mockPlayer(() => false);
    const b = await moving();
    const base = b.manifest.instances[0];
    b.manifest.instances = Array.from({ length: 128 }, (_, i) => ({ ...base, clear: false, path: `p${i}` }));
    await p.loadBundle(b);
    await release();
    await p.compileReady;
    for (const [label, pass] of [['lamp', p.passes.lamp], ['lamp-fast', p.passes.lampFast]] as const) {
      const pipe = pipelines.find((x) => x.label === label)!;
      expect(live(pipe.module!.code)).toContain('var seeds: texture_2d<u32>');
      expect((pass as { bindings: number[] }).bindings).toContain(32);
    }
  });

  test("each walk's pass is its entry point alone, its stacks as deep as the scene's trees", async () => {
    const { p, pipelines, release } = mockPlayer(() => false);
    const b = await moving();
    const was = b.manifest.instances;
    b.manifest.instances = Array.from({ length: 300 }, (_, i) => ({ ...was[i % 2], clear: i === 0, path: `p${i}` }));
    await p.loadBundle(b);
    p.setAo(true);
    await release();
    await p.compileReady;
    const code = (label: string) => live(pipelines.find((x) => x.label === label)!.module!.code);
    // (No other entry point's walk, nor the formulas' plan.)
    expect(code('eye-fast')).toContain('fn eye(');
    expect(code('eye-fast')).not.toContain('fn eye_again(');
    expect(code('eye-fast')).not.toContain('fn fplan_march(');
    expect(code('lamp-fast')).toContain('fn lamp_half(');
    expect(code('lamp-fast')).not.toContain('fn lamp(');
    expect(code('ao-fast')).toContain('fn ao_half(');
    expect(code('ao-fast')).not.toContain('fn ao(');
    // 300 instances: trees 12 deep (`stackCapOf`), not 19; their bodies' trees of blocks 1 or 3 deep, not 8.
    for (const label of ['eye-fast', 'lamp-fast', 'ao-fast']) {
      expect(code(label)).toContain('const TREE_STACK: u32 = 12u;');
      expect(code(label)).toContain('const BRICK_DEPTH: u32 = 3u;');
    }
    expect(code('sheets-fast')).toContain('const BRICK_DEPTH: u32 = 3u;');
  });

  test('a tree of bodies is built no deeper than its walk has room for', async () => {
    expect([1, 2, 3, 4, 5, 20, 32, 58, 300, 1123, 1 << 20].map(stackCapOf)).toEqual([4, 4, 4, 4, 5, 8, 8, 9, 12, 14, 19]);
    const b = await moving();
    const base = b.manifest.instances[0];
    const n = 300;
    b.manifest.instances = Array.from({ length: n }, (_, i) => ({ ...base, clear: false, path: `p${i}` }));
    const state = new SceneState(b);
    // Boxes each in the next (the area heuristic's worst: it would peel them one a level, 300 deep).
    const leaves = Array.from({ length: n }, (_, i) => {
      const r = 1.05 ** i;
      return { inst: i, clear: false, lo: [-r, -r, -r] as [number, number, number], hi: [r, r, r] as [number, number, number] };
    });
    const { words, roots } = state.buildTables(leaves);
    const depth = (at: number): number => (words[at * 8 + 7] === NO_TREE ? 1 : 1 + Math.max(depth(words[at * 8 + 3]), depth(words[at * 8 + 3] + 1)));
    const count = (at: number): number => (words[at * 8 + 7] === NO_TREE ? 1 : count(words[at * 8 + 3]) + count(words[at * 8 + 3] + 1));
    expect(count(roots[0])).toBe(n);
    expect(depth(roots[0])).toBeLessThanOrEqual(stackCapOf(n));
    expect(depth(roots[0])).toBeGreaterThan(Math.ceil(Math.log2(n)));
  });

  test('large scenes scatter both halves of a moving eye and refresh all words after placements change', async () => {
    const { p, dispatches, release } = mockPlayer((label) => label === 'update-eye');
    const b = await moving();
    const n = 32_769;
    const part = b.manifest.instances[0];
    while (b.manifest.instances.length < n) b.manifest.instances.push(part);
    await p.loadBundle(b);
    const { writes, u32 } = recordWrites(p);
    const frame = async () => {
      writes.length = dispatches.length = 0;
      p.markDirty(true);
      await p.step(0.016);
      await p.idle();
      return u32(p.instBuf).length;
    };
    expect(await frame()).toBe(1); // Pipeline still compiling.
    await release();
    await p.compileReady;
    p.pose.eye = [1e9 + 0.125, -2.3, 7.125];
    expect(await frame()).toBe(0);
    const scatter = dispatches.find((d) => d.pipeline === 'update-eye')!;
    const origins = u32(scatter.bindGroup!.entries.get(0).buffer)[0];
    expect(origins.length).toBe(6 * n);
    expect(scatter.bindGroup!.entries.get(1).buffer).toBe(p.instBuf);
    const ref = new SceneState(b);
    ref.setEye(p.pose.eye);
    for (const i of [0, n - 1]) {
      expect(Array.from(origins.subarray(6 * i, 6 * i + 6))).toEqual([3, 27, 7, 31, 11, 35].map((k) => ref.instWords[i * 44 + k]));
    }
    expect(await frame()).toBe(0);
    expect(dispatches.some((d) => d.pipeline === 'update-eye')).toBe(false);
    p.setTime(0.5);
    expect(await frame()).toBe(1);
    p.setPartOverrides(new Map([[0, { offset: [0, 0, 1] }]]));
    expect(await frame()).toBe(1);
  });

  test('moving frames refresh changed floor shadows immediately and still size the next frame', async () => {
    const { p, release, ops } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    const writes = recordWrites(p);
    let sized = 0;
    p.adaptMovingScale = () => { sized++; };
    const draw = async () => {
      ops.length = 0;
      p.markDirty(true);
      await p.step(0.016);
      await p.idle();
      return ops.filter(op => op === 'pass:ground-cast').length;
    };
    expect(await draw()).toBe(1);
    expect(await draw()).toBe(0);
    p.setTime(0.5);
    expect(await draw()).toBe(1);
    p.setSlicePlane({ origin: [0, 0, 0], normal: [0, 0, 1] });
    expect(await draw()).toBe(1);
    expect(sized).toBe(4);
    p.setPartOverrides(new Map([[0, { offset: [0, 0, 1] }]]));
    expect(await draw()).toBe(1);
    // Only the time change can reuse stationary hits. A cut or placement changes the rays or their targets.
    expect(writes.f32(p.ground.placeBuf).map(w => w[4])).toEqual([0, 1, 0, 0]);
    p.lastMoveAt = -Infinity;
    writes.writes.length = 0;
    expect((await p.step(0))?.sample).toBe(1);
    p.setTime(0.5);
    expect((await p.step(0))?.sample).toBe(2);
    expect(writes.u32(p.instBuf)).toHaveLength(1);
  });

  test('moving frames pipeline 2-in-flight: step returns after submit, the third waits for the first', async () => {
    const resolvers: (() => void)[] = [];
    const { p, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    const dev = p.device as Record<string, unknown>;
    dev.queue = new Proxy(
      {
        onSubmittedWorkDone: () => new Promise<void>((r) => resolvers.push(r)),
      } as Record<string | symbol, unknown>,
      { get: (t, k) => (k in t ? t[k] : k === 'then' ? undefined : stub()) },
    );
    // Steady-state after first frame: unpaced single-band fast path is active on moving frames.
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;

    // Frames 1 and 2 (moving): each returns right after its submit, the GPU work of both still pending.
    p.markDirty(true);
    expect(await p.step(0.016)).not.toBeNull();
    expect(resolvers.length).toBe(1);
    p.markDirty(true);
    expect(await p.step(0.016)).not.toBeNull();
    expect(resolvers.length).toBe(2);

    // Frame 3 (moving): waits for frame 1 (MOVING_IN_FLIGHT = 2), not for frame 2.
    let s3Done = false;
    p.markDirty(true);
    const p3 = p.step(0.016).then((st) => {
      s3Done = true;
      return st;
    });
    await Promise.resolve();
    await Promise.resolve();
    expect(s3Done).toBe(false);
    resolvers.shift()!();
    expect(await p3).not.toBeNull();
    expect(resolvers.length).toBe(2);

    // A rest frame waits for every moving frame still on the GPU before it is drawn.
    p.lastMoveAt = 0;
    p.dirty = true;
    let restDone = false;
    const pr = p.step(0).then(() => {
      restDone = true;
    });
    await Promise.resolve();
    await Promise.resolve();
    expect(restDone).toBe(false);
    resolvers.shift()!();
    await Promise.resolve();
    await Promise.resolve();
    expect(restDone).toBe(false);
    resolvers.shift()!();
    while (!restDone) {
      if (resolvers.length) resolvers.shift()!();
      await new Promise((r) => setTimeout(r, 0));
    }
    await pr;
  });

  test('moving formula frames run the rounds the scene last used, within their quality; the interpreter at least 4', async () => {
    const { p, dispatches, release } = mockPlayer(() => false);
    const b = await moving();
    b.manifest.has_moving = true;
    b.manifest.marched = 100;
    await p.loadBundle(b);
    await release();
    await p.compileReady;

    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    // (No counts read back: the mock's are no GPU's. `readMovingStats` has a test of its own.)
    p.movingStatBusy = true;
    // The eye's rounds (before the lamp's pass) and the lamp's (its parked quads', after it).
    const rounds = async (used: number, lampUsed = 1) => {
      dispatches.length = 0;
      p.movingEyeRounds = used;
      p.movingLampRounds = lampUsed;
      p.markDirty(true);
      await p.step(0.016);
      await p.flushPendingWork();
      const order = dispatches.map((d) => d.pipeline);
      const lampAt = order.findIndex((x) => x === 'lamp-fast' || x === 'lamp');
      const eye = order.slice(0, lampAt < 0 ? order.length : lampAt).filter((x) => x === 'fplan_march').length;
      const lamp = lampAt < 0 ? 0 : order.slice(lampAt).filter((x) => x === 'fplan_march').length;
      return [eye, lamp];
    };
    // Compiled: what the scene used (fatom[F_USED], at rest), held within the quality's rounds; the
    // lamp's parked quads (none where the quality draws no shadows) the same of its own.
    p.usingInterp = false;
    const want: [ResolvedQualityTier, number, number, number, number][] = [
      ['performance', 1, 1, 1, 0], ['performance', 5, 2, 5, 0],
      ['standard', 1, 2, 1, 2], ['standard', 3, 3, 3, 3], ['standard', 8, 3, 8, 4],
      ['studio', 1, 2, 1, 4], ['studio', 8, 4, 8, 8],
    ];
    for (const [tier, used, n, lampUsed, lampN] of want) {
      p.setQuality(tier);
      expect([tier, used, lampUsed, await rounds(used, lampUsed)]).toEqual([tier, used, lampUsed, [n, lampN]]);
    }

    // Isolated grazing silhouette pixels (< 512 / < 0.2%) never escalate moving frames to
    // FORMULA_ROUNDS (protecting Dawn/Vulkan dispatch latency on normal orbits), while a real
    // tear (flying inside a belt) escalates to FORMULA_ROUNDS till 30 clean frames pass.
    p.setQuality('standard');
    p.noteMovingStats(48, false);
    expect(p.movingOverflowHold).toBe(0);
    expect((await rounds(2))[0]).toBe(2);
    p.noteMovingStats(1_142_209, false);
    expect(p.movingOverflowHold).toBe(30);
    expect((await rounds(8))[0]).toBe(8);
    for (let k = 0; k < 29; k++) p.noteMovingStats(0, false);
    expect((await rounds(8))[0]).toBe(8);
    p.noteMovingStats(0, false);
    expect(p.movingOverflowHold).toBe(0);
    expect((await rounds(8))[0]).toBe(3);
    // (Boxes past their room, none left unfinished, hold it too.)
    p.noteMovingStats(0, true);
    expect(p.movingOverflowHold).toBe(30);
    p.movingOverflowHold = 0;

    // Interpreter mode: must encode at least 4 indirect rounds (not hard-capped at 2), at any quality.
    p.usingInterp = true;
    for (const tier of ['performance', 'studio'] as const) {
      p.setQuality(tier);
      expect((await rounds(1))[0]).toBe(4);
    }
  });

  test("a moving frame's unfinished count is read back unawaited; any left holds the eye's rounds up", async () => {
    const { p, ops, release } = mockPlayer(() => false);
    const b = await moving();
    b.manifest.has_moving = true;
    b.manifest.marched = 100;
    await p.loadBundle(b);
    await release();
    await p.compileReady;
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    p.setQuality('standard');
    // The readback buffer: its map resolved by hand (`mapped`), as the GPU's finish would.
    let counts = [0];
    let mapped: (() => void) | null = null;
    let unmapped = 0;
    p.movingStatRead = {
      mapAsync: () => new Promise<void>((r) => (mapped = r)),
      getMappedRange: () => new Uint32Array(counts).buffer,
      unmap: () => void unmapped++,
      destroy: () => {},
    };
    const frame = async () => {
      ops.length = 0;
      p.markDirty(true);
      await p.step(0.016);
      await p.flushPendingWork();
    };
    // (Copied after the eye's rounds and after the frame's last pass, never awaited: the frame is done before the map.)
    await frame();
    expect(ops).toEqual([
      'pass:ground-cast', 'pass:ground-gather', 'pass:ground-smooth', 'finish',
      'pass:frame-compute', 'copyBufferToBuffer', 'pass:frame-compute', 'copyBufferToBuffer', 'copyBufferToBuffer', 'beginRenderPass', 'finish',
    ]);
    expect(p.movingStatBusy).toBe(true);
    // (While one is mapped, none is copied in.)
    await frame();
    expect(ops).toEqual(['pass:frame-compute', 'beginRenderPass', 'finish']);
    // Inside a belt (a 1,155-body robot, 1920 x 1080 on an 8060S): 55% of the picture left unfinished.
    counts = [1_142_209];
    mapped!();
    for (let i = 0; i < 5; i++) await Promise.resolve();
    expect([unmapped, p.movingStatBusy, p.movingOverflowHold, p.movingEyeRounds]).toEqual([1, false, 30, 8]);
    // Clean frames count it down.
    counts = [0];
    await frame();
    mapped!();
    for (let i = 0; i < 5; i++) await Promise.resolve();
    expect([unmapped, p.movingOverflowHold]).toEqual([2, 29]);
  });


  test('the boxes of a part in windows are asked once a moment which hold any of it, from when the pass that asks is made', async () => {
    const { p, dispatches, release } = mockPlayer((l) => l === 'flive');
    const rec = recordWrites(p);
    const b = await moving();
    const [part] = b.manifest.moving_parts;
    // (An older bundle: nothing asked.)
    expect(new SceneState(b).live).toEqual({ parts: [], places: 0, cells: 0, room: 0 });
    b.manifest.compiled_ranges = 'fn changing_range(k: u32, ax: vec2f, ay: vec2f, az: vec2f, pieces: u32) -> vec2f {\n  return vec2f(1.0);\n}\n';
    part.ranged = 5;
    await p.loadBundle(b);
    await p.step(0);
    const inst = b.manifest.instances.findIndex((i) => i.body === part.body);
    const places = 64 ** 3 + 16 ** 3 + 4 ** 3 + 1;
    expect(p.state!.live).toEqual({ parts: [{ body: part.body, inst, formula: 5, at: 0 }], places, cells: 64 ** 3, room: 2 * places + 64 ** 3 + 16 ** 3 });
    expect(p.state!.instFloats[inst * 44 + 43]).toBe(2);
    const frame = async (t: number) => {
      p.setTime(t);
      dispatches.length = 0;
      p.markDirty(true);
      await p.step(0.016);
      await p.flushPendingWork();
      return dispatches.filter((d) => d.pipeline.startsWith('flive')).map((d) => (d.indirect === undefined ? d.pipeline : `${d.pipeline}@${d.indirect}`));
    };
    // Till it is made every box is held: `live_at` 0, and nothing dispatched.
    const flay = () => rec.u32(p.flayBuf);
    expect(await frame(0.1)).toEqual([]);
    expect(flay().every((w) => (w[8] ?? w[0]) === 0)).toBe(true);
    // (And a moving picture runs the rounds that takes: the resting one's, at least a moving one's; twice as many where rays
    // were still on their way, no more for what no round finishes, and as many as were used after.)
    const eyeRounds = () => dispatches.slice(0, dispatches.findIndex((d) => /^(fleave_eye|shade)/.test(d.pipeline))).filter((d) => d.pipeline === 'fplan_march').length;
    const told = async (unfinished: number, used: number) => {
      const { mapWords } = p;
      p.mapWords = async () => new Uint32Array([unfinished, 0, used, 0]);
      p.movingStatBusy = false;
      await frame(0.2);
      p.mapWords = mapWords;
      return eyeRounds();
    };
    await frame(0.2);
    await p.compileReady;
    p.eyeRounds = 1;
    expect(await told(0, 1)).toBe(2);
    p.eyeRounds = 20;
    p.unasked.eye = 0;
    expect([await told(9, 21), await told(9, 41), await told(9, 45), await told(1, 3), await told(1, 3)]).toEqual([20, 40, 80, 46, 4]);
    await release();
    await p.compileReady;
    // (Held still till a frame has asked: a pick may walk first.)
    expect([...flay().at(-1)!]).toEqual([0, 0, 0]);
    // The top of its grid, then what each layer left; again only at another moment.
    const asked = ['flive', 'flive_next', 'flive@1136', 'flive_next', 'flive@1136', 'flive_next', 'flive@1136'];
    expect(await frame(0.1)).toEqual(asked);
    expect(eyeRounds()).toBeLessThanOrEqual(FORMULA_ROUNDS);
    // One formula shader (unbinned): `live` begins directly at `bin_at` with no unused `fbin` run.
    const at = flay()[0][7];
    expect([...flay().at(-1)!]).toEqual([at, at + 2 * places, at + 2 * places + 64 ** 3]);
    expect(await frame(0.1)).toEqual([]);
    expect(await frame(0.5)).toEqual(asked);
    expect(await frame(0.1)).toEqual(asked);
    // (One that cannot be made is waited for no longer.)
    const failing = mockPlayer(() => false);
    const make = failing.p.device.createComputePipelineAsync;
    (failing.p.device as any).createComputePipelineAsync = (d: any) => (d.label === 'flive' ? Promise.reject(new Error('flive does not compile')) : make(d));
    await failing.p.loadBundle(b);
    await failing.release();
    expect([failing.p.unasked, failing.p.passes.formula!.live]).toEqual([null, undefined]);
  });

  test('a few groups\' shaders march boxes the walk binned as it parked them; more, binned by `fbin_*`; one shader every box', async () => {
    // moving.inkb with `n` groups' shaders, group g marking formula g (its one group marks formula 0).
    const withGroups = async (n: number) => {
      const b = await moving();
      const [g0] = b.manifest.compiled_groups!;
      const mine0 = 'fn changing_mine(k: u32) -> bool {\n  switch k {\n    case 0u: { return true; }';
      expect(g0).toContain(mine0);
      b.manifest.compiled_groups = Array.from({ length: n }, (_, g) => g0.replace(mine0, mine0.replace('case 0u', `case ${g}u`)));
      return b;
    };
    const load = async (n: number) => {
      const m = mockPlayer(() => false);
      const rec = recordWrites(m.p);
      await m.p.loadBundle(await withGroups(n));
      m.p.bandPxMs = 1e-6;
      m.p.pacedBands = false;
      m.p.fcap = 65536;
      return { ...m, rec };
    };
    // A moving frame's first round of the eye's formulas: from its plan to its next walk.
    const round = async (p: WebGpuPlayer & Record<string, unknown>, dispatches: Dispatch[]) => {
      dispatches.length = 0;
      p.markDirty(true);
      await p.step(0.016);
      await p.flushPendingWork();
      const steps = dispatches.map((d) => (d.indirect === undefined ? d.pipeline : `${d.pipeline}@${d.indirect}`));
      const from = steps.findIndex((x) => /^fplan_(march|direct|bin)$/.test(x));
      const to = steps.findIndex((x, i) => i > from && /^(eye_again|fleave_eye)/.test(x));
      return steps.slice(from, to + 1);
    };
    // The two words that end fmem (how many formulas its group bytes tell, where they begin) and the bytes.
    const lutOf = (p: WebGpuPlayer & Record<string, unknown>, rec: ReturnType<typeof recordWrites>) => {
      const w = rec.writes.filter((x) => x.buf === p.fmemBuf);
      const tail = w.filter((x) => x.data.byteLength === 8).map((x) => [...new Uint32Array(x.data)]);
      const bytes = w.filter((x) => x.data.byteLength !== 8).map((x) => ({ at: x.at / 4, words: [...new Uint32Array(x.data)] }));
      return { tail, bytes };
    };

    // Two groups.
    const two = await load(2);
    // (Booted on the interpreter, one shader: every box offered it; the group bytes there, told as none.)
    expect(two.p.passes.formula!.bin).toBeNull();
    expect(two.p.passes.formula!.directBin).toBe(false);
    expect(await round(two.p, two.dispatches)).toEqual(['fplan_march', 'fmarch-0@16', 'fsettle@48', 'fnormal-0@48', 'fplan_walk', 'eye_again@0']);
    const booted = lutOf(two.p, two.rec);
    expect(booted.bytes.length).toBe(1);
    expect(booted.bytes[0].words).toEqual([0xffff0100]);
    expect(booted.tail).toEqual([[0, booted.bytes[0].at]]);

    await two.release();
    await two.p.compileReady;
    expect(two.p.passes.formula!.marches.length).toBe(2);
    expect(two.p.passes.formula!.directBin).toBe(true);
    expect(two.p.passes.formula!.bin).toBeNull();
    // No binning passes: one plan, each group's march, the settling, the normals.
    const direct = (...normals: string[]) => ['fplan_direct', 'fmarch-fast-0@112', 'fmarch-fast-1@128', 'fsettle-fast@48', ...normals, 'fplan_walk', 'eye_again-fast@0'];
    expect(await round(two.p, two.dispatches)).toEqual(direct('fnormal-0@48'));
    // A round past those that lately had boxes to march is one pass over any there are, the interpreter's, of the eye's and the lamp's.
    {
      const steps = two.dispatches.map((d) => (d.indirect === undefined ? d.pipeline : `${d.pipeline}@${d.indirect}`)).join(' ');
      expect(two.p.eyeBusy).toBeLessThan(steps.split('fplan_walk').length - 1);
      expect(steps).toContain('eye_again-fast@0 fplan_march fmarch-0@16 fsettle-fast@48 fnormal-0@48 fplan_walk');
      expect(steps.match(/fmarch-fast-0@/g)!.length).toBe(two.p.eyeBusy + (steps.includes('lamp') ? two.p.lampBusy : 0));
    }
    // (A first picture counts as more of the model come in: the next may be on its way.)
    expect(two.p.lastAddedAt).toBeGreaterThan(0);
    // The groups' own normals are made once nothing has moved for a while, not before; each on its own count.
    const later = async (p: Record<string, unknown>, playing: boolean, adding = false) => {
      Object.assign(p, { playing, lastMoveAt: -Infinity, lastAddedAt: adding ? performance.now() : -Infinity });
      await new Promise((r) => setTimeout(r, AT_REST_MS / 3));
    };
    const normals = () => two.pipelines.filter((x) => x.label.startsWith('fnormal-fast-')).length;
    await later(two.p, true);
    expect(normals()).toBe(0);
    // (Nor while more of the model comes in.)
    await later(two.p, false, true);
    expect(normals()).toBe(0);
    await later(two.p, false);
    expect(normals()).toBe(2);
    expect(await round(two.p, two.dispatches)).toEqual(direct('fnormal-fast-0@624', 'fnormal-fast-1@640'));
    expect(two.dispatches.some((d) => /^fbin_|fplan_settle|fplan_bin|fplan_groups/.test(d.pipeline))).toBe(false);
    expect(two.pipelines.filter((x) => /fbin_|fplan_settle/.test(x.label))).toEqual([]);
    // (Told now: two formulas, as many as the bytes say, the bytes where they were.)
    expect(lutOf(two.p, two.rec).tail.at(-1)).toEqual([2, booted.bytes[0].at]);
    // (Past each group's run of fbin, one a group, box_cap words each.)
    const flay = two.rec.u32(two.p.flayBuf).at(-1)!;
    expect(booted.bytes[0].at).toBe(flay[7] + 2 * flay[2]);
    const code = (label: string) => two.pipelines.find((x) => x.label === label)!.module!.code;
    expect(code('fmarch-fast-0')).toContain('const F_GROUP: u32 = 0u;');
    expect(code('fmarch-fast-1')).toContain('const F_GROUP: u32 = 1u;');
    expect(code('fmarch-0')).toContain('const F_GROUP: u32 = 4294967295u;');
    expect(two.pipelines.find((x) => x.label === 'fplan_direct')!.entry).toBe('fplan_direct');

    // A resting frame walks again exactly (`eye_again`), never in singles.
    two.dispatches.length = 0;
    two.p.lastMoveAt = 0;
    two.p.dirty = true;
    two.p.restSample = 0;
    await two.p.step(0.016);
    const rest = two.dispatches.map((d) => d.pipeline);
    expect(rest).toContain('eye_again');
    expect(rest).not.toContain('eye_again-fast');

    // A sampled replacement for the last (interpreted) group only runs during motion.
    const hybrid = mockPlayer(() => false);
    const b = await withGroups(2);
    b.manifest.hybrid = { ...b.manifest.interp!, ids: [1], moving: b.manifest.compiled_groups!.pop() };
    await hybrid.p.loadBundle(b);
    await hybrid.p.compileReady;
    await later(hybrid.p, false);
    const movingRound = await round(hybrid.p, hybrid.dispatches);
    expect(movingRound).toContain('fmarch-fast-0@112');
    expect(movingRound).toContain('fmarch-moving-1@128');
    expect(movingRound).toContain('fnormal-moving-1@640');
    hybrid.dispatches.length = 0;
    hybrid.p.lastMoveAt = -Infinity;
    hybrid.p.dirty = true;
    hybrid.p.restSample = 0;
    await hybrid.p.step(0.016);
    const settled = hybrid.dispatches.map((d) => d.pipeline);
    expect(settled).toContain('fmarch-fast-1');
    expect(settled).toContain('fnormal-fast-1');
    expect(settled.some((s) => s.includes('-moving-'))).toBe(false);

    // Nine: past F_DIRECT_GROUPS, binned by `fbin_*` (no group bytes at all), normals on each group's count still.
    const nine = await load(9);
    await nine.release();
    await nine.p.compileReady;
    await later(nine.p, false);
    expect(nine.p.passes.formula!.directBin).toBe(false);
    expect(nine.p.passes.formula!.bin).not.toBeNull();
    expect(lutOf(nine.p, nine.rec)).toEqual({ tail: [], bytes: [] });
    const steps = await round(nine.p, nine.dispatches);
    expect(steps.slice(0, 5)).toEqual(['fplan_bin', 'fbin_count-fast@96', 'fplan_groups', 'fbin_scatter-fast@96', 'fmarch-fast-0@112']);
    expect(steps.filter((x) => x.startsWith('fnormal-'))).toEqual(Array.from({ length: 9 }, (_, g) => `fnormal-fast-${g}@${624 + 16 * g}`));
    expect(steps.slice(-2)).toEqual(['fplan_walk', 'eye_again-fast@0']);
    expect(steps).not.toContain('fplan_settle');
    const bin = nine.pipelines.find((x) => x.label === 'fbin_count-fast')!.module!.code;
    expect(bin).toContain('case 0u: { return 0u; }');
    expect(bin).toContain('case 8u: { return 8u; }');
    expect(bin).not.toContain('fn try_box');
  });

  test("the parts that bend are marched by a small shader of their own till their group's is made", async () => {
    // moving.inkb's formula 0, made to read a moment, in one group with formula 1, which does not and is most of its text.
    const b = await moving();
    const g0 = b.manifest.compiled_groups![0].replace(/^(fn changing0(?:_slope)?\(.*\n)/gm, '$1  let m = changing_moment(0u);\n');
    const still = (name: string, of: string) => `fn ${name}(p: vec3f, pieces: u32) -> ${of} {\n${'  let still = p.x;\n'.repeat(8000)}  return ${of}(p.x);\n}\n`;
    const text = g0
      .replace(/^fn changing0\(/m, `${still('changing1', 'f32')}${still('changing1_slope', 'vec4f')}fn changing0(`)
      .replace(/^(.*case )0u(: \{ return changing)0((?:_slope)?\(p, pieces\); \}\n)/gm, '$&$11u$21$3')
      .replace('case 0u: { return true; }', 'case 0u, 1u: { return true; }');
    b.manifest.compiled_groups = [text];
    expect(formulaMineIds(text)).toEqual([0, 1]);
    expect(bendingIds(text)).toEqual([0]);
    const small = formulasOf(text, [0]);
    expect(formulaMineIds(small)).toEqual([0]);
    expect(small).not.toContain('changing1');
    expect(small.length).toBeLessThan(text.length / 10);
    expect(small.replace(/\s/g, '')).toBe(g0.replace(/\s/g, ''));

    const { p, dispatches, pipelines, release } = mockPlayer((label) => /-(first|fast)/.test(label));
    await p.loadBundle(b);
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    const marches = async () => {
      dispatches.length = 0;
      p.markDirty(true);
      await p.step(0.016);
      await p.flushPendingWork();
      return [...new Set(dispatches.map((d) => d.pipeline).filter((x) => /^fmarch/.test(x)))];
    };
    expect(await marches()).toEqual(['fmarch-0']);
    // The bending parts' and the interpreter's, each formula marched by one of them.
    const firsts = pipelines.filter((x) => /^fmarch-first/.test(x.label)).map((x) => formulaMineIds(x.module!.code));
    expect(firsts).toEqual([[0], [1]]);
    expect(pipelines.some((x) => /^fmarch-fast/.test(x.label))).toBe(false);
    await release();
    expect(await marches()).toContain('fmarch-first-0');
    while (p.bgUpgrading) await release();
    expect(await marches()).toEqual(['fmarch-fast-0']);
  });

  test('parts in windows are asked by a shader for each shape, three at most, every part by one of them', async () => {
    // As shapes.rs `wgsl_ranges` writes it: a text a shape, and a table of each part's formula, its shape and its own words.
    const text = (shapes: number[], table: number[]) => [
      'fn changing_moment(i: u32) -> f32 {\n  return 1.0;\n}\n',
      ...shapes.map((n, k) => `fn changing${k}_ranged(ax: vec2f, ay: vec2f, az: vec2f, at: u32) -> vec2f {\n${'  let a = ax.x;\n'.repeat(n)}  return ax;\n}\n`),
      `const RANGED0: array<u32, ${table.length}> = array<u32, ${table.length}>(${table.map((w) => `${w}u`).join(', ')});\n`,
      'fn ranged_word(i: u32) -> u32 {\n  return RANGED0[i - 0u];\n}\n',
      `fn changing_ranged(k: u32, ax: vec2f, ay: vec2f, az: vec2f, pieces: u32) -> vec2f {\n  switch k {\n${shapes.map((_, k) => `    case ${k}u: { return changing${k}_ranged(ax, ay, az, pieces); }\n`).join('')}    default: { return vec2f(1.0); }\n  }\n}\n`,
      `fn changing_range(k: u32, ax: vec2f, ay: vec2f, az: vec2f, pieces: u32) -> vec2f {\n  var i = 0u;\n  while i < ${shapes.length > 0 ? 3 * (table.length / 3) : 0}u && ranged_word(i) != k {\n    i += 3u;\n  }\n  return changing_ranged(ranged_word(i + 1u), ax, ay, az, ranged_word(i + 2u));\n}\n`,
    ].join('');
    const asks = (t: string) => [
      [...t.matchAll(/^fn changing(\d+)_ranged\(/gm)].map((m) => Number(m[1])),
      [...t.matchAll(/return changing(\d+)_ranged\(/g)].map((m) => Number(m[1])),
      /fn ranged_mine[^]*?case ([^:]*):/.exec(t)?.[1],
    ];
    const four = text([1, 9, 5, 2], [40, 0, 0, 41, 1, 0, 42, 1, 0, 43, 2, 0, 44, 3, 0]);
    expect(rangesApart(four).map(asks)).toEqual([[[1], [1], '41u, 42u'], [[2], [2], '43u'], [[0, 3], [0, 3], '40u, 44u']]);
    for (const t of rangesApart(four)) expect(t).toContain('const RANGED0');
    // One shape, a part of a shape that is not there, and an older bundle's: as they are, and asking of every part.
    for (const one of [text([3], [7, 0, 0]), text([1, 2], [7, 0, 0, 8, 5, 0]), 'fn changing5_range() {\n}\n']) expect(rangesApart(one)).toEqual([one]);
    expect(buildLitFormulaLive(true, text([3], [7, 0, 0]), 'flive')).toMatch(/fn ranged_mine\(k: u32\) -> bool \{\n  return true;/);

    const { p, dispatches, release } = mockPlayer(() => false);
    const b = await moving();
    b.manifest.compiled_ranges = four;
    b.manifest.moving_parts[0].ranged = 41;
    await p.loadBundle(b);
    await release();
    await p.compileReady;
    dispatches.length = 0;
    p.setTime(0.3);
    p.markDirty(true);
    await p.step(0.016);
    const layer = ['flive_next', 'flive@1136', 'flive@1136', 'flive@1136'];
    expect(dispatches.filter((d) => d.pipeline.startsWith('flive')).map((d) => (d.indirect === undefined ? d.pipeline : `${d.pipeline}@${d.indirect}`)))
      .toEqual(['flive', 'flive', 'flive', ...layer, ...layer, ...layer]);
  });

  test('the group bytes: a formula a byte, its group, 0xff none; null where binning as parked cannot tell', () => {
    expect(formulaGroupLut([[0, 5], [2], []])).toEqual({ groups: 3, count: 6, words: new Uint32Array([0xff01ff00, 0xffff00ff]) });
    expect(formulaGroupLut([[0], [0]])).toBeNull();
    expect(formulaGroupLut([[0], null])).toBeNull();
    expect(formulaGroupLut([[0]])).toBeNull();
    expect(formulaGroupLut([[], []])).toBeNull();
    expect(formulaGroupLut(Array.from({ length: F_DIRECT_GROUPS + 1 }, (_, g) => [g]))).toBeNull();
    expect(formulaGroupLut(Array.from({ length: F_DIRECT_GROUPS }, (_, g) => [g]))!.words).toEqual(new Uint32Array([0x03020100, 0x07060504]));
    // (The walk reads them so: lit/formula_walk.wgsl `f_group_lut`, the bytes and the two words after them.)
    const walk = readFileSync(new URL('../../src/lit/formula_walk.wgsl', import.meta.url), 'utf8');
    expect(walk).toContain('return (fmem[fmem[n - 1u] + (fid >> 2u)] >> ((fid & 3u) * 8u)) & 0xffu;');
    expect(walk).toContain('return n > flay.bin_at + flay.box_cap + 2u && fmem[n - 2u] > 0u;');
  });

  test('a frame\'s compute work is one compute pass, its clears dispatches in it; profiling keeps a timed pass each', async () => {
    const { p, dispatches, ops, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    const frame = async (moving: boolean) => {
      dispatches.length = 0;
      ops.length = 0;
      if (moving) {
        p.markDirty(true);
      } else {
        p.lastMoveAt = 0;
        p.dirty = true;
        p.restSample = 0;
      }
      await p.step(0.016);
      await p.flushPendingWork();
    };
    // Moving twice (the second from the first's guesses: the seed's pass is in it too), with the lamp's shadows.
    p.setQuality('standard');
    p.movingStatBusy = true; // (no counts read back: `readMovingStats`'s own test)
    await frame(true);
    await frame(true);
    expect(ops.filter((o) => o.startsWith('LOCKED:'))).toEqual([]);
    expect(ops).toEqual(['pass:frame-compute', 'beginRenderPass', 'finish']);
    expect(new Set(dispatches.map((d) => d.pass))).toEqual(new Set(['frame-compute']));
    const order = dispatches.map((d) => d.pipeline);
    const at = (x: string) => order.indexOf(x);
    const last = (x: string) => order.lastIndexOf(x);
    expect(order.slice(0, 3)).toEqual(['reproj-seed', 'clear_frame', 'eye-fast']);
    expect(order).toContain('eye_again-fast');
    expect(order).not.toContain('eye_again');
    expect(at('eye-fast')).toBeLessThan(at('fplan_march'));
    expect(at('fleave_eye')).toBeLessThan(at('lamp-fast'));
    // (The lamp's quads parked as the resting lamp's rays: its own rounds, its later walks in singles.)
    expect(at('fleave_eye')).toBeLessThan(at('clear_fatom'));
    expect(at('clear_fatom')).toBeLessThan(at('lamp-fast'));
    expect(last('fplan_march')).toBeGreaterThan(at('lamp-fast'));
    expect(order).not.toContain('lamp_again');
    expect(at('lamp-fast')).toBeLessThan(at('fleave_lamp'));
    expect(at('fleave_lamp')).toBeLessThan(at('shade-no-ao'));
    expect(order.at(-1)).toBe('display-composite');
    // Studio with >1 lamp round uses single-precision `lamp_again-fast` (never rest `lamp_again`).
    p.setQuality('studio');
    p.movingLampRounds = 2;
    await frame(true);
    const ultraOrder = dispatches.map((d) => d.pipeline);
    expect(ultraOrder).toContain('lamp_again-fast');
    expect(ultraOrder).not.toContain('lamp_again');
    p.setQuality('standard');

    // At rest (its counts read back): ended for each copy, and begun again after it; never a `clearBuffer`.
    await frame(false);
    expect(ops.filter((o) => o.startsWith('LOCKED:'))).toEqual([]);
    expect(ops).not.toContain('clearBuffer');
    // (The floor's map, made again at rest, is a submission of its own: ground.ts.)
    expect(ops.filter((o) => o.startsWith('pass:') && !o.startsWith('pass:ground-'))).toEqual(['pass:frame-compute', 'pass:frame-compute', 'pass:frame-compute']);
    const rest = dispatches.map((d) => d.pipeline);
    expect(rest.filter((x) => x.startsWith('clear_'))).toEqual(['clear_frame', 'clear_fatom']);
    expect(rest).toContain('eye_again');
    expect(rest).not.toContain('eye_again-fast');
    expect(rest).toContain('lamp_again');
    expect(rest).not.toContain('lamp_again-fast');

    // Profiling: a pass each, timed and named as before (the clears `clearBuffer`s between them).
    ops.length = 0;
    dispatches.length = 0;
    await p.profilePasses(true);
    expect(ops.filter((o) => o.startsWith('LOCKED:'))).toEqual([]);
    expect(ops).not.toContain('pass:frame-compute');
    expect(ops).toContain('clearBuffer');
    const passes = ops.filter((o) => o.startsWith('pass:'));
    for (const name of ['eye', 'eye-formula', 'lamp', 'shade', 'composite']) expect(passes).toContain(`pass:${name}`);
    expect(dispatches.some((d) => d.pipeline.startsWith('clear_'))).toBe(false);
  });

  test('moving jitter visits the four quadrants every four frames, each its own offset, within +-0.47 of the centre', () => {
    for (let c = 0; c < 64; c++) {
      const cycle = [0, 1, 2, 3].map((q) => movingJitter(4 * c + q));
      // (Each frame of a cycle in its own quadrant, in the order `lamp_half`'s quad phase is kept apart from.)
      expect(cycle.map(([x, y]) => [Math.sign(x), Math.sign(y)])).toEqual([[-1, -1], [1, 1], [1, -1], [-1, 1]]);
      for (const [x, y] of cycle) {
        expect(Math.abs(x)).toBeLessThanOrEqual(0.47);
        expect(Math.abs(y)).toBeLessThanOrEqual(0.47);
        expect(Math.abs(x)).toBeGreaterThanOrEqual(0.03);
        expect(Math.abs(y)).toBeGreaterThanOrEqual(0.03);
      }
      // (Within their quadrants, four offsets apart: not the same one four times.)
      const inner = cycle.map(([x, y]) => `${(x - Math.sign(x) * 0.25).toFixed(4)},${(y - Math.sign(y) * 0.25).toFixed(4)}`);
      expect(new Set(inner).size).toBe(4);
    }
    // (Over its 64 cycles each quadrant takes 64 offsets.)
    const q0 = new Set(Array.from({ length: 64 }, (_, c) => movingJitter(4 * c).join(',')));
    expect(q0.size).toBe(64);
  });

  test('binning tells groups apart only where each formula is one group\'s', () => {
    const mine = (ids: number[] | null) =>
      ids === null
        ? 'fn changing_mine(k: u32) -> bool {\n  return true;\n}\n'
        : ids.length === 0
          ? 'fn changing_mine(k: u32) -> bool {\n  return false;\n}\n'
          : `fn changing_mine(k: u32) -> bool {\n  switch k {\n    case ${ids.map((k) => `${k}u`).join(', ')}: { return true; }\n    default: { return false; }\n  }\n}\n`;
    expect([[3, 17], [], null].map((ids) => formulaMineIds(mine(ids)))).toEqual([[3, 17], [], null]);
    expect(formulaGroupWgsl([[3, 17], [], [5]])).toBe(
      'fn formula_group(k: u32) -> u32 {\n  switch k {\n    case 3u, 17u: { return 0u; }\n    case 5u: { return 2u; }\n    default: { return 0xffffffffu; }\n  }\n}\n',
    );
    expect(formulaGroupWgsl([[3]])).toBeNull();
    expect(formulaGroupWgsl([[3], [3]])).toBeNull();
    expect(formulaGroupWgsl([[3], null])).toBeNull();
    expect(formulaGroupWgsl(Array.from({ length: F_MAX_GROUPS + 1 }, (_, g) => [g]))).toBeNull();
  });

  test('redrawCompositeOnly defers while pipelined moving work is in flight and flushes when done', async () => {
    const resolvers: (() => void)[] = [];
    const displayFlags: number[] = [];
    let submits = 0;
    const { p, release, ops } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    const dev = p.device as Record<string, unknown>;
    dev.queue = new Proxy(
      {
        writeBuffer: (buf: GPUBuffer, _at: number, data: ArrayBuffer) => {
          if (buf.label === 'disp') displayFlags.push(new Uint32Array(data)[5]);
        },
        submit: () => { submits++; },
        onSubmittedWorkDone: () => new Promise<void>((r) => resolvers.push(r)),
      } as Record<string | symbol, unknown>,
      { get: (t, k) => (k in t ? t[k] : k === 'then' ? undefined : stub()) },
    );
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;

    ops.length = 0;
    p.markDirty(true);
    await p.step(0.016);
    // Initial floor map, then one fused frame. Selection waits for that frame.
    expect(ops.slice(0, 4)).toEqual(['pass:ground-cast', 'pass:ground-gather', 'pass:ground-smooth', 'finish']);
    expect(submits).toBe(2);
    expect(resolvers.length).toBe(1);

    // Trigger a selection re-composite while Frame 1 is still pending on the GPU.
    p.selectInstance(0);
    expect(submits).toBe(2);

    // Once Frame 1 completes, the deferred composite flushes immediately.
    resolvers.shift()!();
    await Promise.resolve();
    await Promise.resolve();
    expect(submits).toBe(3);
    // The same jittered outline as the moving frame, even when selection alone changed.
    expect(displayFlags.map((flags) => flags & (1 | 8))).toEqual([1, 1 | 8]);
  });

  test('display.wgsl never decodes stale cross-stride image_buf RGB for unfinished pixels', async () => {
    const wgsl = await Bun.file(new URL('../src/display.wgsl', import.meta.url)).text();
    expect(wgsl).toContain('fn sample_img_valid(p: vec2i) -> vec4f');
    expect(wgsl).toContain('return vec4f(0.0, 0.0, 0.0, 0.0);');
    expect(wgsl).toContain('if !any_valid {');
    // Unfinished pixels must never fall through to decode_rgb(c) when alpha == 0.
    expect(wgsl).not.toContain('fn sample_img(p: vec2i) -> vec3f');
  });

  test('fitPose keeps tall bounding boxes inside viewport safe area with fitInsets', () => {
    const lo: [number, number, number] = [-350, -350, 0];
    const hi: [number, number, number] = [350, 350, 2300];
    const aspect = 1520 / 900;
    const insets = { top: 0.06, bottom: 0.22 };
    const { pose } = fitPose(lo, hi, aspect, -55, 30, insets);
    const [r, u, f] = poseAxes(pose);
    const lens = getLensScale();
    const scaleX = lens * aspect;
    const minNdcY = 2 * insets.bottom - 1;
    const maxNdcY = 1 - 2 * insets.top;

    for (let corner = 0; corner < 8; corner++) {
      const cx = corner & 1 ? hi[0] : lo[0];
      const cy = corner & 2 ? hi[1] : lo[1];
      const cz = corner & 4 ? hi[2] : lo[2];
      const vx = cx - pose.eye[0];
      const vy = cy - pose.eye[1];
      const vz = cz - pose.eye[2];
      const depth = vx * f[0] + vy * f[1] + vz * f[2];
      expect(depth).toBeGreaterThan(0);
      const ndcX = (vx * r[0] + vy * r[1] + vz * r[2]) / (depth * scaleX);
      const ndcY = (vx * u[0] + vy * u[1] + vz * u[2]) / (depth * lens);
      expect(Math.abs(ndcX)).toBeLessThan(0.95);
      expect(ndcY).toBeGreaterThan(minNdcY);
      expect(ndcY).toBeLessThan(maxNdcY);
    }
  });

  test('SceneState.sweptBounds spans full motion range and restores initial transforms', () => {
    const bundle: SceneBundle = {
      manifest: {
        name: 'elevator-bounds-test',
        lo: [-100, -100, 0],
        hi: [100, 100, 500],
        cell: 10,
        meta_aidx: 0,
        meta_ops: 0,
        prg_len: 1,
        tree_at: 0,
        surf_at: 0,
        moment_at: 0,
        grids_at: 0,
        fence_at: 0,
        has_moving: true,
        marched: 0,
        interp: null,
        bodies: [
          {
            n: [1, 1, 1, 0],
            anchor: [0, 0, 0, 0],
            lo: [-100, -100, 0],
            unit: [10, 10, 10],
            root: 0,
            depth: 1,
            la: 0,
            empty: false,
            bounds_lo: [-100, -100, 0],
            bounds_hi: [100, 100, 500],
          },
        ],
        shown: [0],
        instances: [
          {
            path: 'carriage',
            body: 0,
            look: 0,
            clear: false,
            xf: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0],
          },
        ],
        looks: [[0.5, 0.5, 0.5, 0, 0.5, 0, 0, 0]],
        moving_parts: [],
        time_span: [0, 1.5],
        motion: {
          times: [0, 1.5],
          moving_instances: [0],
          xf_offset: 0,
          moments_offset: 0,
          moment_words: 0,
        },
        geo_offset: 0,
      },
      prg: new Uint32Array(1),
      geo: new Uint32Array(1),
      motionXf: new Float32Array([
        1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0,
        1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 1800,
      ]),
      motionGroupXf: null,
      motionMemberRel: null,
      motionMoments: null,
      strands: [],
    };
    const state = new SceneState(bundle);
    const [lo, hi] = state.sweptBounds();
    expect(lo).toEqual([-100, -100, 0]);
    expect(hi[2]).toBeCloseTo(2300, 3);
    // Initial t=0 transform must remain untouched after sweptBounds sampling.
    expect(state.baseXf[11]).toBe(0);

    // Exploded, the carriage is fitted wherever its travel is drawn, and assembled again as before.
    expect(state.drawnBounds()).toEqual([lo, hi]);
    state.updateDirtyInstances(state.setOverrides([[0, { offset: [300, 0, -50] }]]).dirtyTransformInsts);
    const drawn = state.drawnBounds();
    expect(drawn[0]).toEqual([-100, -100, -50]);
    expect(drawn[1][0]).toBeCloseTo(400, 3);
    expect(drawn[1][2]).toBeCloseTo(2300, 3);
    expect([state.baseXf[11], state.xf[3], state.xf[11]]).toEqual([0, 300, -50]);
    state.updateDirtyInstances(state.clearOverrides().dirtyTransformInsts);
    expect(state.drawnBounds()).toEqual([lo, hi]);
  });

  test('SceneState.refitTables updates moving AABBs in-place and falls back to full SAH on bloat', () => {
    const makeInst = (path: string, z: number) => ({
      path,
      body: 0,
      look: 0,
      clear: false,
      xf: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, z] as [
        number, number, number, number,
        number, number, number, number,
        number, number, number, number,
      ],
    });
    const bundle: SceneBundle = {
      manifest: {
        name: 'refit-test',
        lo: [-10, -10, 0],
        hi: [10, 10, 100],
        cell: 1,
        meta_aidx: 0,
        meta_ops: 0,
        prg_len: 1,
        tree_at: 0,
        surf_at: 0,
        moment_at: 0,
        grids_at: 0,
        fence_at: 0,
        has_moving: true,
        marched: 0,
        interp: null,
        bodies: [
          {
            n: [1, 1, 1, 0],
            anchor: [0, 0, 0, 0],
            lo: [-5, -5, -5],
            unit: [1, 1, 1],
            root: 0,
            depth: 1,
            la: 0,
            empty: false,
            bounds_lo: [-5, -5, -5],
            bounds_hi: [5, 5, 5],
          },
        ],
        shown: [0],
        instances: [makeInst('static-a', 0), makeInst('static-b', 20), makeInst('mover', 10)],
        looks: [[0.5, 0.5, 0.5, 0, 0.5, 0, 0, 0]],
        moving_parts: [],
        time_span: [0, 1],
        motion: {
          times: [0, 0.5, 1],
          moving_instances: [2],
          xf_offset: 0,
          moments_offset: 0,
          moment_words: 0,
        },
        geo_offset: 0,
      },
      prg: new Uint32Array(1),
      geo: new Uint32Array(1),
      motionXf: new Float32Array([
        1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 10,
        1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 12,
        1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 5000,
      ]),
      motionGroupXf: null,
      motionMemberRel: null,
      motionMoments: null,
      strands: [],
    };
    const state = new SceneState(bundle);
    state.buildTables(state.rebuildInstances());

    // Small motion: fast O(N) in-place TLAS refit (full = false).
    state.setTime(0.5);
    const small = state.refitTables();
    expect(small.full).toBe(false);
    const fSmall = new Float32Array(small.words.buffer, small.words.byteOffset, small.tlasWordLen);
    expect(fSmall[2]).toBeCloseTo(-5, 2);
    expect(fSmall[6]).toBeCloseTo(25, 2);

    // Huge motion: >1.85x internal surface-area bloat triggers a clean full SAH rebuild.
    state.setTime(1.0);
    const huge = state.refitTables();
    expect(huge.full).toBe(true);
    const fHuge = new Float32Array(huge.words.buffer, huge.words.byteOffset, huge.tlasWordLen);
    expect(fHuge[6]).toBeCloseTo(5005, 1);
  });

  test('switching to explicit detail reloads the same picture without losing its revision', async () => {
    const { p, release } = mockPlayer(() => false);
    await p.loadBundle(await moving(), { revision: 7 });
    await p.compileReady;
    expect(p.eyeLod).toBe(false);
    p.setLod(2.5);
    await release();
    await p.compileReady;
    expect(p.eyeLod).toBe(true);
    expect(p.bundleRevision).toBe(7);
  });

  test('nativeHiRes tiles 5K canvas with FLAG_TILE_WRITE and blits atomically on the final tile', async () => {
    const { p, dispatches, release } = mockPlayer(() => false);
    const canvas = p.canvas as { width: number; height: number };
    canvas.width = 5120;
    canvas.height = 2880;
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;

    // Sample 1 settles base 2023x1138 frame.
    p.lastMoveAt = -Infinity;
    p.dirty = true;
    p.restSample = 0;
    const s1 = await p.step(0.016);
    expect(s1).not.toBeNull();
    expect(s1!.width * s1!.height).toBeLessThanOrEqual(2_304_000);
    expect(p.hiResValid).toBe(false);

    // Subsequent settled steps render off-axis native 5K tiles and atomically present 5120x2880 on final tile.
    const rec = recordWrites(p);
    let tileSteps = 0;
    let lastSt = s1;
    while (tileSteps < 16) {
      const st = await p.step(0.016);
      if (!st) break;
      tileSteps++;
      // The lens fall-off and grain are anchored to the canvas, including tile gutters.
      const t = p.hiResTiles[tileSteps - 1]!;
      const { ox, oy } = hiResTileOf(t, canvas.width, canvas.height, false);
      expect(Array.from(rec.u32(p.roundBuf).at(-1)!.slice(4, 8))).toEqual([ox, oy, 5120, 2880]);
      lastSt = st;
    }
    expect(tileSteps).toBeGreaterThanOrEqual(8);
    expect(p.hiResValid).toBe(true);
    expect(lastSt!.width).toBe(5120);
    expect(lastSt!.height).toBe(2880);

    // The G-buffer contains the last tile. Never composite that as a whole-frame outline.
    const epoch = p.dirtyEpoch;
    dispatches.length = 0;
    p.selectInstance(0);
    expect(dispatches).toHaveLength(0);
    expect(p.display.shownTex).toBe(p.display.hiResTex);
    expect((await p.step(0))?.width).toBe(s1!.width);
    expect(p.hiResGbufDirty).toBe(false);
    expect(p.display.shownTex).toBe(p.display.dispTex);
    expect(Array.from(rec.u32(p.roundBuf).at(-1)!.slice(4, 8))).toEqual([0, 0, 0, 0]);

    // The same click preserves refinement. A clear during a tile restarts from the whole picture.
    await p.step(0);
    expect(p.hiResTileIdx).toBe(1);
    p.selectInstance(0);
    expect(p.hiResTileIdx).toBe(1);
    const tile = p.step(0);
    p.selectInstance(null);
    await tile;
    expect(p.hiResTileIdx).toBe(0);
    expect((await p.step(0))?.width).toBe(s1!.width);
    expect(p.hiResGbufDirty).toBe(false);
    expect(p.dirtyEpoch).toBe(epoch);

    // A change while the last tile is still rendering must not show a mixed selection.
    for (let i = 1; i < tileSteps; i++) await p.step(0);
    expect(p.hiResTileIdx).toBe(tileSteps - 1);
    const last = p.step(0);
    p.selectInstance(0);
    await last;
    expect(p.display.shownTex).not.toBe(p.display.hiResTex);
    expect(p.hiResTileIdx).toBe(0);
    expect((await p.step(0))?.width).toBe(s1!.width);
    for (let i = 0; i < tileSteps; i++) await p.step(0);
    expect(p.hiResValid).toBe(true);
    expect(p.display.shownTex).toBe(p.display.hiResTex);

    // New user input immediately cancels/clears native hi-res state.
    p.markDirty(true);
    expect(p.hiResValid).toBe(false);
    expect(p.hiResTiles.length).toBe(0);
  });

  test('lowPowerMode sheds moving AO and restores full AO on settle', async () => {
    const { p, dispatches, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    p.setAo(true);
    await release();
    await new Promise((r) => setTimeout(r, 20));
    p.setLowPowerMode(true);

    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    dispatches.length = 0;
    p.markDirty(true);
    await p.step(0.016);
    await p.flushPendingWork();
    expect(dispatches.some((d) => d.pipeline === 'ao' || d.pipeline === 'ao-fast')).toBe(false);

    dispatches.length = 0;
    p.lastMoveAt = 0;
    p.dirty = true;
    p.restSample = 0;
    await p.step(0.016);
    expect(dispatches.some((d) => d.pipeline === 'ao')).toBe(true);
  });

  test('animation playback preserves temporal seeds across setTime steps via refitTables', async () => {
    const { p, dispatches, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;

    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    p.lastMoveAt = -Infinity;
    p.playing = true;
    await p.step(0.016);
    await p.flushPendingWork();
    dispatches.length = 0;

    // Next playback frame at a new time still runs temporal reproj-seed!
    await p.step(0.016);
    await p.flushPendingWork();
    expect(dispatches.some((d) => d.pipeline === 'reproj-seed')).toBe(true);

    p.playing = false;
    expect((await p.step(0.016))?.sample).toBe(1);
    p.setView('top');
    expect((await p.step(0))?.moving).toBe(true);
    expect((await p.step(0.25))?.sample).toBe(1);
    p.orbit(1, 0);
    p.endDrag();
    expect((await p.step(0.016))?.sample).toBe(1);
    p.setTime(0.5);
    p.pan(1, 0);
    p.endDrag();
    expect((await p.step(0.016))?.moving).toBe(true);
  });
  test('liveWgsl strips dead fn sky / binding 20 from fbin_count and fbin_scatter', () => {
    const groups = 'fn formula_group(k: u32) -> u32 {\n  switch k {\n    case 0u: { return 0u; }\n    default: { return 0xffffffffu; }\n  }\n}\n';
    for (const entry of ['fbin_count', 'fbin_scatter'] as const) {
      const code = buildLitFormulaBin(true, groups, entry, {});
      expect(code).not.toContain('fn sky(');
      expect(bindingsOf(code)).toEqual([4, 7, 49, 50, 52]);
      const codeGeoHi = buildLitFormulaBin(true, groups, entry, { geoHi: true });
      expect(bindingsOf(codeGeoHi)).toEqual([4, 5, 7, 49, 50, 52]);
    }
  });

  test('a first picture has the GPU to itself: the background passes begin after it, and the interpreter\'s picture is drawn once while they are made', async () => {
    const { p, pipelines, release } = mockPlayer((l) => /-fast(-\d+)?$/.test(l));
    const b = await moving();
    const g0 = 'fn changing_mine(k: u32) -> bool {\n  switch k {\n    case 0u: { return true; }\n    default: { return false; }\n  }\n}\n';
    const g1 = 'fn changing_mine(k: u32) -> bool {\n  switch k {\n    case 1u: { return true; }\n    default: { return false; }\n  }\n}\n';
    b.manifest.compiled_groups = [g0, g1];
    b.manifest.compiled_empty = 'fn changing_mine(k: u32) -> bool { return false; }\n';
    const background = () => pipelines.filter((x) => /-fast(-\d+)?$/.test(x.label)).map((x) => x.label);
    await p.loadBundle(b);
    expect(p.bgUpgrading).toBe(true);
    // (A 1,155-body robot's sixteen, begun with the load, held its first picture back 0.9 s for 0.18.)
    expect(background()).toEqual([]);
    // (The floor's map's pass made: when it comes it is a change, drawn.)
    await new Promise((r) => setTimeout(r, 0));
    p.lastMoveAt = 0;
    expect(await p.step(0.016)).not.toBeNull();
    await new Promise((r) => setTimeout(r, 0));
    expect(background()).toContain('eye-fast');
    expect(background().some((l) => l.startsWith('fmarch-fast-'))).toBe(true);
    // The picture shown is the interpreter's one sample till the compiled passes take its place: not drawn again.
    expect(await p.step(0.016)).toBeNull();
    expect(await p.step(0.016)).toBeNull();
    // (A change is still drawn.)
    p.markDirty(false);
    expect(await p.step(0.016)).not.toBeNull();
    expect(await p.step(0.016)).toBeNull();
    for (let i = 0; i < 6; i++) await release();
    await p.compileReady;
    expect(p.bgUpgrading).toBe(false);
    // (And the compiled passes' picture, its samples from the first.)
    const first = await p.step(0.016);
    expect(first?.sample).toBe(1);
    expect((await p.step(0.016))?.sample).toBe(2);

    // A picture taken of a scene just loaded is the compiled passes': the capture begins them and waits.
    const b3 = await moving();
    b3.manifest.compiled_groups = [g0 + '// third-0\n', g1 + '// third-1\n'];
    b3.manifest.compiled_empty = 'fn changing_mine(k: u32) -> bool { return false; }\n// third\n';
    await p.loadBundle(b3);
    expect(p.bgUpgrading).toBe(true);
    let taken: { upgrading: boolean; sample: number } | null = null;
    (p.display as Record<string, unknown>).snapshot = async () => {
      taken = { upgrading: Boolean(p.bgUpgrading), sample: p.restSample as number };
      return { pngBase64: 'ok', width: 64, height: 48 };
    };
    const capture = p.capturePng();
    for (let i = 0; i < 6; i++) await release();
    expect((await capture).pngBase64).toBe('ok');
    expect(taken!).toEqual({ upgrading: false, sample: 1 });

    // A load that supersedes one still waiting for its picture leaves that one's passes unbegun.
    const b2 = await moving();
    b2.manifest.compiled_groups = [g0 + '// second-0\n', g1 + '// second-1\n'];
    b2.manifest.compiled_empty = 'fn changing_mine(k: u32) -> bool { return false; }\n// second\n';
    await p.loadBundle(b2);
    const begun = background().length;
    await p.loadBundle(b, { preserveCamera: true });
    await new Promise((r) => setTimeout(r, 0));
    expect(background().length).toBe(begun);
  });

  async function previewScene() {
    const { p, release } = mockPlayer((l) => l.startsWith('fmarch-fast-'));
    p.canvas.width = 1600;
    p.canvas.height = 1000;
    const b = await moving();
    const mine = (k: number) => `fn changing_mine(k: u32) -> bool {\n  switch k {\n    case ${k}u: { return true; }\n    default: { return false; }\n  }\n}\n// long-${k}\n`;
    b.manifest.compiled_groups = [mine(0), mine(1)];
    b.manifest.compiled_empty = 'fn changing_mine(k: u32) -> bool { return false; }\n// long\n';
    return { p, release, b };
  }

  test('a refresh wakes the held preview so it sharpens even if the refresh fails', async () => {
    const refresh = await movingSent();
    const { p, b } = await previewScene();
    await p.loadBundle(b);
    p.lastMoveAt = -Infinity;
    expect((await p.step(0.016))!.width).toBeLessThan(1600);
    expect(p.needsFrame()).toBe(false);

    let awake = false;
    p.requestFrame = () => void (awake = true);
    const load = p.loadBundle(refresh.read, { preserveCamera: true });
    expect(awake).toBe(true);
    refresh.fail();
    await expect(load).rejects.toThrow('gone');
    expect((await p.step(0.016))!.width).toBe(1600);
  });

  test('an interpreter\'s picture whose compiled passes are long in coming is sharpened at rest, once, and theirs drawn when they come', async () => {
    const { p, release, b } = await previewScene();
    const real = globalThis.setTimeout;
    const later: (() => void)[] = [];
    globalThis.setTimeout = ((f: () => void, ms?: number) => (ms === PREVIEW_HELD_MS ? later.push(f) : real(f, ms))) as typeof setTimeout;
    try {
      await p.loadBundle(b);
      await new Promise((r) => setTimeout(r, 0));
      p.lastMoveAt = 0;
      // The first picture small and unsampled, and left so.
      const first = await p.step(0.016);
      expect(first!.sample).toBe(0);
      expect(first!.width).toBeLessThan(1600);
      await new Promise((r) => setTimeout(r, 0));
      expect(await p.step(0.016)).toBeNull();
      expect(later.length).toBe(1);
      // (A picture of more than half a second counts as settled, and one is on the GPU as the wait ends: small, it is not what is left.)
      const end = p.endFrame as (f: unknown) => unknown;
      p.endFrame = (f: unknown) => {
        p.lastFrameMs = 800;
        return end.call(p, f);
      };
      p.markDirty(false);
      const drawing = p.step(0.016);
      later[0]();
      expect((await drawing)!.width).toBeLessThan(1600);
      delete p.endFrame;
    } finally {
      globalThis.setTimeout = real;
    }
    expect(p.bgUpgrading).toBe(true);
    const samples: number[] = [];
    for (let st = await p.step(0.016); st; st = await p.step(0.016)) {
      expect(st.width).toBe(1600);
      samples.push(st.sample);
    }
    expect(samples).toEqual(Array.from({ length: REST_SAMPLES }, (_, i) => i + 1));
    // (Moved, it is small again while it moves.)
    p.markDirty(true);
    expect((await p.step(0.016))!.width).toBeLessThan(1600);
    p.lastMoveAt = 0;
    for (let i = 0; i < 6; i++) await release();
    await p.compileReady;
    expect(p.bgUpgrading).toBe(false);
    expect((await p.step(0.016))!.sample).toBe(1);
  });

  test('compiled passes that fail to compile leave the interpreter\'s picture drawn as it was: a late floor map still shows', async () => {
    const { p } = mockPlayer(() => false);
    const b = await moving();
    const g0 = 'fn changing_mine(k: u32) -> bool {\n  switch k {\n    case 0u: { return true; }\n    default: { return false; }\n  }\n}\n// fails-0\n';
    const g1 = 'fn changing_mine(k: u32) -> bool {\n  switch k {\n    case 1u: { return true; }\n    default: { return false; }\n  }\n}\n// fails-1\n';
    b.manifest.compiled_groups = [g0, g1];
    b.manifest.compiled_empty = 'fn changing_mine(k: u32) -> bool { return false; }\n// fails\n';
    const device = p.device as Record<string, (...a: unknown[]) => Promise<unknown>>;
    const create = device.createComputePipelineAsync;
    device.createComputePipelineAsync = (d: unknown) =>
      (d as { label: string }).label.startsWith('fmarch-fast-') ? Promise.reject(new Error('no such pipeline')) : create(d);
    const warn = console.warn;
    console.warn = () => {};
    try {
      await p.loadBundle(b);
      await new Promise((r) => setTimeout(r, 0));
      p.lastMoveAt = 0;
      expect(await p.step(0.016)).not.toBeNull();
      expect(p.previewHeld).toBe(true);
      await p.compileReady;
    } finally {
      console.warn = warn;
    }
    expect(p.bgUpgrading).toBe(true);
    expect(p.previewHeld).toBe(false);
    // (What a pass of its own made late changes, no `markDirty`: drawn.)
    (p as unknown as { invalidateShading(): void }).invalidateShading();
    expect(await p.step(0.016)).not.toBeNull();
  });

  test('multi-group bgUpgrading -> rapid zoom -> 5K tile settle -> model switch uses valid bindings and clears prior textures', async () => {
    const { p, bindGroups, release } = mockPlayer((l) => l.endsWith('-fast'));
    const canvas = p.canvas as { width: number; height: number };
    canvas.width = 3840;
    canvas.height = 2160;

    // Load a multi-group formula bundle (like a large robot assembly's) that defers compiled groups (`bgUpgrading = true`).
    const b1 = await moving();
    const g0 = 'fn changing_mine(k: u32) -> bool {\n  switch k {\n    case 0u: { return true; }\n    default: { return false; }\n  }\n}\n';
    const g1 = 'fn changing_mine(k: u32) -> bool {\n  switch k {\n    case 1u: { return true; }\n    default: { return false; }\n  }\n}\n';
    b1.manifest.compiled_groups = [g0, g1];
    b1.manifest.compiled_empty = 'fn changing_mine(k: u32) -> bool { return false; }\n';
    await p.loadBundle(b1);
    expect(p.bgUpgrading).toBe(true);

    // Frame 1 during bgUpgrading keeps full clamped dispW x dispH (no top-left quadrant shrink)
    // and traces near the 640K pixel budget (never double-downsampled to ~160K).
    p.lastMoveAt = 0;
    p.dirty = true;
    const f1 = await p.step(0.016);
    expect(f1).not.toBeNull();
    expect(p.dispW * p.dispH).toBeGreaterThan(2_000_000);
    expect(f1!.width * f1!.height).toBeGreaterThan(500_000);

    // Release moving passes + all batched background compiled groups (`COMPILE_BATCH = 8`).
    for (let i = 0; i < 6; i++) await release();
    await p.compileReady;
    expect(p.bgUpgrading).toBe(false);

    // Two groups: binned as the walk parks them, no `fbin_*` bind group at all; `fplan_direct`'s match its auto layout.
    expect(bindGroups.filter((bg) => bg.label?.startsWith('fbin_'))).toEqual([]);
    const directGroups = bindGroups.filter((bg) => bg.label === 'fplan_direct');
    expect(directGroups.length).toBeGreaterThanOrEqual(1);
    for (const bg of directGroups) {
      expect(bg.bindings).toEqual([49, 52, 54]);
    }

    // Rapid zoom frames + settle into native 5K tiled snap-back with a simultaneous resize.
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    for (let i = 0; i < 6; i++) {
      p.zoom(i % 2 === 0 ? -120 : 120);
      await p.step(0.016);
      await p.flushPendingWork();
    }
    // Settle base sample 1 (after glide completes), then trigger 5K tile pass even when display/frame buffers grow.
    p.zoomLeft = 0;
    p.lastMoveAt = 0;
    p.dirty = true;
    p.restSample = 0;
    await p.step(0.016);
    p.display.hiResDispGroup = null;
    const tileStep = await p.step(0.016);
    expect(tileStep).not.toBeNull();
    expect(p.display.hiResDispGroup).not.toBeNull();
    expect(p.display.hiResBlitGroup).not.toBeNull();

    // Switching to another model (`!preserveCamera`) drops old display/history/hiRes textures.
    const destroyed: string[] = [];
    for (const tex of [p.display.dispTex, p.display.hiResTex, ...(p.display.histTex ?? [])] as Array<{ destroy: () => void } | null>) {
      if (tex) tex.destroy = () => destroyed.push('tex');
    }
    await p.loadBundle(await moving(), { preserveCamera: false });
    expect(destroyed.length).toBeGreaterThanOrEqual(4);
    expect(p.display.dispTex).toBeNull();
    expect(p.display.histTex).toBeNull();
    expect(p.display.hiResTex).toBeNull();
  });

  test('handleUncapturedGpuError preserves the first root error and suppresses cascading Invalid CommandBuffer noise', async () => {
    const { p } = mockPlayer(() => false);
    const seen: string[] = [];
    p.onErrorCb = (msg: string) => seen.push(msg);

    const root = 'In entries[2], binding index 20 not present in the bind group layout.';
    const cascade1 = '[Invalid BindGroup] is invalid due to a previous error.';
    const cascade2 = '[Invalid CommandBuffer from CommandEncoder "frame"] is invalid due to a previous error.';
    p.handleUncapturedGpuError(root);
    p.handleUncapturedGpuError(cascade1);
    p.handleUncapturedGpuError(cascade2);
    expect(seen).toEqual([root]);

    // Loading a new bundle resets rootGpuError so future real errors still surface.
    await p.loadBundle(await moving());
    p.handleUncapturedGpuError('Another root error');
    expect(seen).toEqual([root, 'Another root error']);
  });

  test("liveWgsl never takes a struct's member for a read of a declaration of its name", () => {
    // (`Meta`'s member `sky` is not `fn sky`, whose `lit` is binding 20.)
    const code =
      '@group(0) @binding(20) var<uniform> lit: vec4f;\n' +
      'fn sky() -> f32 {\n  return lit.x;\n}\n' +
      'struct Meta {\n  sky: u32,\n  @align(16) far: f32,\n}\n' +
      '@group(0) @binding(4) var<storage, read> meta: Meta;\n' +
      '@compute @workgroup_size(1) fn main() {\n  _ = meta.sky;\n}\n';
    const live = liveWgsl(code, 'main');
    expect(live).not.toContain('fn sky');
    expect(bindingsOf(live)).toEqual([4]);
    // (A member's type is still read: a struct of a struct keeps it.)
    expect(liveWgsl('struct A {\n  x: f32,\n}\nstruct B {\n  a: A,\n}\nvar<private> b: B;\n@compute @workgroup_size(1) fn main() {\n  _ = b;\n}\n', 'main')).toContain('struct A');

    // A binned march's binning binds what it reads alone: never `lit` (binding 20), which an
    // auto layout drops, so its bind group would not match it (a large robot's every frame once its
    // groups' shaders were made).
    const groups = formulaGroupWgsl([[0], [1]])!;
    for (const entry of ['fbin_count', 'fbin_scatter'] as const) {
      for (const fused of [false, true]) {
        const lo = buildLitFormulaBin(fused, groups, entry);
        expect([entry, fused, bindingsOf(lo)]).toEqual([entry, fused, [4, 7, 49, 50, 52]]);
        expect(lo).not.toContain('fn sky');
        expect([entry, fused, bindingsOf(buildLitFormulaBin(fused, groups, entry, { geoHi: true }))]).toEqual([entry, fused, [4, 5, 7, 49, 50, 52]]);
      }
    }
  });

  test('inside a belt never tears: thin walls stepped exactly, room shared under pressure, a box a pixel where it fits', async () => {
    const lit = (f: string) => readFileSync(new URL(`../../src/lit/${f}`, import.meta.url), 'utf8');
    // A ray that starts in material (not `entered`) looks for where it leaves it as a resting one does:
    // no over-relaxed, truncated stepping past a belt's thin wall.
    expect(live(lit('formula_march.wgsl'))).toContain('cross_fast = !lamp && entered && (round.spare.x & ROUND_FAST_CROSS) != 0u;');
    // Under pressure a pixel keeps fewer boxes (half the room taken: one; a quarter: two), the room's
    // tail to the last box; the march strides by the round's own k, never a pixel's fewer.
    const walk = live(lit('formula_walk.wgsl'));
    expect(walk).toMatch(/if f_k > 1u && used >= \(room >> 1u\) \{\s*f_k = 1u;\s*\} else if f_k > 2u && used >= \(room >> 2u\) \{\s*f_k = 2u;/);
    expect(walk).toMatch(/if f_base < room && f_base \+ f_k > room \{\s*f_k = room - f_base;\s*f_full = false;/);
    expect(walk).toContain('atomicStore(&fatom[F_K], f_k_round);');
    expect(walk).not.toContain('atomicStore(&fatom[F_K], f_k);');

    // The boxes' room: a box a pixel (up to 2.3M) where the binding allows; under Metal's 128 MiB
    // as many as fit, never fewer pixels a band than the picture's.
    const room = async (maxBind: number) => {
      const { p, release } = mockPlayer(() => false);
      Object.assign(p.canvas as object, { width: 1920, height: 1080 });
      (p.device as unknown as Record<string, unknown>).limits = {
        maxStorageBufferBindingSize: maxBind, maxBufferSize: maxBind, maxTextureArrayLayers: 256, maxTextureDimension2D: 8192,
      };
      const rec = recordWrites(p);
      await p.loadBundle(await moving());
      await release();
      await p.compileReady;
      const flay = rec.u32(p.flayBuf);
      const [cap, , boxCap] = flay[flay.length - 1];
      return { cap, boxCap, bytes: (p.fmemBuf as { size: number }).size };
    };
    const vulkan = await room(1 << 30);
    expect([vulkan.cap, vulkan.boxCap]).toEqual([1920 * 1080, 1920 * 1080]);
    const metal = await room(128 << 20);
    expect(metal.cap).toBe(1920 * 1080);
    expect(metal.boxCap).toBeGreaterThanOrEqual(900_000);
    expect(metal.boxCap).toBeLessThan(1920 * 1080);
    expect(metal.bytes).toBeLessThanOrEqual(128 << 20);
  });

  test('formula scratch allocates at most F_KMOST boxes per slot and omits unused fbin on single-shader scenes', () => {
    const walk = readFileSync(new URL('../../src/lit/formula_walk.wgsl', import.meta.url), 'utf8');
    expect(walk).toContain(`const F_KMOST: u32 = ${FORMULA_BOXES_PER_SLOT}u;`);

    const pixels = 64 * 40;
    const boxes = pixels * FORMULA_BOXES_PER_SLOT;
    const single = formulaScratch(pixels, 128 << 20, null);
    expect(single.boxes).toBe(boxes);
    expect(single.flay[2]).toBe(900_000);
    expect(single.layout.liveAt).toBe(single.layout.binAt);
    expect(single.fatomBytes).toBe((FORMULA_CTL_WORDS + boxes * 4) * 4);
    expect(single.layout.bytes + single.fatomBytes).toBeLessThan(4 << 20);

    // Direct bins use the logical pool as their stride. Packed bins need only one entry per reachable box.
    const direct = formulaScratch(pixels, 128 << 20, { groups: 8, words: new Uint32Array(2) });
    expect(direct.flay[2]).toBe(single.flay[2]);
    expect(direct.layout.lutAt).toBe(direct.layout.binAt + 8 * direct.flay[2]);
    const packed = formulaScratch(pixels, 128 << 20, null, 0, true);
    expect(packed.layout.liveAt).toBe(packed.layout.binAt + boxes);

    // Live cells without a group table leave two zero words for f_direct_bin.
    const live = formulaScratch(pixels, 128 << 20, null, 1_000_000);
    expect(live.layout.bytes / 4).toBe(live.layout.binAt + 1_000_000 + 2);

    // Omitting bins at the Metal binding limit must not change the walk's budget.
    const hd = formulaScratch(1920 * 1080, 128 << 20, null);
    const withBins = formulaScratch(1920 * 1080, 128 << 20, null, 0, true);
    expect(hd.flay).toEqual(withBins.flay);
    expect(withBins.layout.bytes - hd.layout.bytes).toBe(hd.boxes * 4);
  });

  test('a window drag reuses storage without changing the formula budget, guesses or pick stride', async () => {
    const { p, release } = mockPlayer(() => false);
    Object.assign(p.device.limits, { maxStorageBufferBindingSize: 128 << 20 });
    Object.assign(p.canvas, { width: 1280, height: 800 });
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    const writes = recordWrites(p);
    const grow = (width: number, height: number) => {
      const pixels = width * height;
      p.ensureFrameBuffers(pixels);
      expect(p.roomPixels).toBe(pixels);
      const layout = writes.u32(p.flayBuf).at(-1)!;
      expect(layout.slice(0, 8)).toEqual(formulaScratch(pixels, 128 << 20, null).flay.slice(0, 8));
    };
    grow(1281, 800);
    const buffers = [p.gbuf, p.fmemBuf];
    Object.assign(p, { gbufState: p.state, seedFrom: {}, histValid: true });
    grow(1282, 800);
    expect(p.gbuf).toBe(buffers[0]);
    expect(p.fmemBuf).toBe(buffers[1]);
    expect([p.gbufState, p.seedFrom, p.histValid]).toEqual([null, null, false]);
    // Near the binding limit spare pixels would leave fewer boxes for each ray.
    grow(1920, 1080);
    grow(1921, 1080);
    expect(p.gbuf.size).toBe(1921 * 1080 * 32);
  });

  test('a smaller pane releases pixel storage after seeding from the previous hits, keeping formula and ghost room', async () => {
    const { p, dispatches, release } = mockPlayer(() => false);
    Object.assign(p.device.limits, { maxStorageBufferBindingSize: 128 << 20 });
    Object.assign(p.canvas, { width: 3840, height: 2160 });
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    p.setQuality('standard');
    const draw = async (width: number, height: number) => {
      Object.assign(p.canvas, { width, height });
      p.markDirty(true);
      p.movingScale = 1;
      dispatches.length = 0;
      await p.step(0.016);
      await p.flushPendingWork();
    };
    await draw(3840, 2160);
    await draw(3840, 2160);
    const { roomPixels, fmemBuf, fatomBuf, fcap } = p;
    for (const [w, h] of [[800, 500], [3840, 2160]]) {
      const { gbuf, imageBuf } = p;
      await draw(w, h);
      const bound = (pass: string, binding: number) =>
        (dispatches.find((d) => d.pipeline === pass)!.bindGroup!.entries.get(binding) as GPUBufferBinding).buffer;
      expect(bound('reproj-seed', 2)).toBe(gbuf);
      expect(bound('reproj-seed', 4)).toBe(imageBuf);
      expect(bound('eye-fast', 21)).toBe(p.gbuf);
      expect(bound('display-composite', 1)).toBe(p.imageBuf);
      expect(bound('display-composite', 2)).toBe(p.gbuf);
      expect(p.gbuf.size).toBe(Math.min(roomPixels, w * h) * 32);
      expect(p.fmemBuf).toBe(fmemBuf);
      expect(p.fatomBuf).toBe(fatomBuf);
      expect([p.roomPixels, p.fcap]).toEqual([roomPixels, fcap]);
    }
    // The moving resolution floor holds the width at 37, so the ghost blocks spill past 37 × 200.
    p.setPartOverrides({ '*': { ghost: true } });
    await release();
    (p as any).grain.log = 1;
    p.moved = { rest: 1e-6, ghosts: 1e-6 };
    await draw(37, 200);
    expect(dispatches.some((d) => d.pipeline === 'veil-fill')).toBe(true);
    expect(p.veilBuf.size).toBeGreaterThanOrEqual((37 * 170 + 19 * 86) * 32);
  });

  test('loading a small canvas sizes fmem and fatom to reachable boxes and skips fbin for one shader group', async () => {
    const { p, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    const alloc = 64 * 48;
    const expected = formulaScratch(alloc, 1 << 30, null, 0, false);
    expect((p.fmemBuf as { size: number }).size).toBe(expected.layout.bytes);
    expect((p.fatomBuf as { size: number }).size).toBe(expected.fatomBytes);
    expect((p.fmemBuf as { size: number }).size + (p.fatomBuf as { size: number }).size).toBeLessThan(5 * 1024 * 1024);
  });

  test("a moving lamp's quads park their formula boxes as the resting lamp's rays do, and settle the quad", async () => {
    const { p, pipelines, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    const code = (label: string) => live(pipelines.find((x) => x.label === label)!.module!.code);
    const quad = code('lamp-fast');
    expect(quad).toContain('fn lamp_half(');
    expect(quad).toContain('fslot = (rep_px.y - round.y0) * cam.width + rep_px.x;');
    expect(quad).toContain('park_begin(false, false);');
    expect(quad).toContain('fjob_set_quad(fslot, need);');
    expect(quad).toContain('park(max(kept, 0.0), F_LAMP);');
    expect(quad).toContain('const FAST_F32: bool = true;');
    expect((p.passes.lampFast as { bindings: number[] }).bindings).toEqual(expect.arrayContaining([49, 50, 52]));
    // (Its later walks in singles too, the answer put to the quad; a first walk's slot its pixel's alone.)
    const again = code('lamp_again-fast');
    expect(again).toContain('fn lamp_again(');
    expect(again).toContain('const FAST_F32: bool = true;');
    expect(again).toContain('fsun_put(fslot, i, k);');
    expect(code('lamp')).toContain('fjob_set_quad(fslot, 0u);');
    // (Settled: the quad's pixels each the answer; out of rounds, left lit, never grey.)
    const settle = code('fsettle');
    expect(settle).toContain('fsun_put(slot, i, select(0u, 3u, u));');
    expect(settle).toContain('fsun_put(slot, i, select(1u, 4u, u));');
    expect(settle).toMatch(/if fjob_quad\(slot\) == 0u \{\s*gbuf\[i\]\.flags \|= UNFINISHED;/);
    expect(code('fleave_lamp')).toMatch(/if fjob_quad\(slot\) != 0u \{\s*return;/);
    // A scene without formulas: the quad pass as ever, nothing parked.
    const plain = await moving();
    plain.manifest.has_moving = false;
    const q = mockPlayer(() => false);
    await q.p.loadBundle(plain);
    await q.release();
    await q.p.compileReady;
    const quadPlain = live(q.pipelines.find((x) => x.label === 'lamp-fast')!.module!.code);
    expect(quadPlain).not.toContain('park_begin');
    expect(q.pipelines.some((x) => x.label === 'lamp_again-fast')).toBe(false);
  });

  test('the history keeps a surface in one r32uint texel; AO filters and the seeds read only what they need', () => {
    const web = (f: string) => readFileSync(new URL(`../src/${f}`, import.meta.url), 'utf8');
    const display = live(web('display.wgsl'));
    expect(display).toContain('@group(0) @binding(4) var prev_meta: texture_2d<u32>;');
    expect(display).toContain('@group(0) @binding(5) var curr_meta: texture_storage_2d<r32uint, write>;');
    expect(display).not.toMatch(/prev_meta\[|curr_meta\[|array<vec2u>/);
    expect(display).toContain('return pinst == i32(u32(reproj_inst) % 65533u) && abs(pt - expected_t) <= depth_tol;');
    // (pack_meta's round trip, as the shader does it: bfloat16 depth within 0.8%, the floor and nothing kept apart.)
    const f32 = new Float32Array(1);
    const u32 = new Uint32Array(f32.buffer);
    const pack = (t: number, inst: number) => {
      f32[0] = t;
      const instU = inst >= 0 ? inst % 65533 : inst === -2 ? 0xfffe : 0xffff;
      return ((u32[0] & 0xffff0000) | instU) >>> 0;
    };
    const unpack = (w: number) => {
      u32[0] = (w & 0xffff0000) >>> 0;
      const lo = w & 0xffff;
      return [f32[0], lo >= 0xfffe ? (lo === 0xfffe ? -2 : -1) : lo];
    };
    for (const [t, inst] of [[1234.567, 7], [0.0123, 65532], [5e6, -2], [1e30, -1], [42, 70000]]) {
      const [pt, pi] = unpack(pack(t, inst));
      expect(Math.abs(pt - t) / t).toBeLessThan(0.008);
      expect(pi).toBe(inst >= 0 ? inst % 65533 : inst);
      expect(pack(pt, pi)).toBe(pack(t, inst));
    }
    // AO's filters: a tile's AO first, its surfaces only where some is.
    const ao = live(web('ao_filter.wgsl'));
    const tile = ao.slice(ao.indexOf('fn load_tile20('), ao.indexOf('fn filter_to_scratch('));
    expect(tile.indexOf('if any_ao == 0u')).toBeGreaterThan(0);
    expect(tile.indexOf('if any_ao == 0u')).toBeLessThan(tile.indexOf('load_geo('));
    expect(tile).not.toContain('gbuf[2u * q_idx]');
    const second = ao.slice(ao.indexOf('fn filter_to_gbuf('), ao.indexOf('fn filter_fast('));
    expect(second.indexOf('workgroupUniformLoad(&s2_flag) == 0u')).toBeLessThan(second.indexOf('gbuf['));
    // The native pass reads 16-byte rows. The web pass can also read the display hits.
    const seed = live(readFileSync(new URL('../../src/lit/reproj_seed.wgsl', import.meta.url), 'utf8'));
    expect(bindingsOf(seed)).toEqual([0, 1, 2, 3]);
    expect(bindingsOf(REPROJ_SEED_WGSL)).toEqual([0, 1, 2, 3, 4]);
    expect(seed).toContain('@group(0) @binding(2) var<storage, read> gbuf: array<vec4u>;');
    expect(seed).toContain('fn seed(');
    expect(seed).not.toContain('struct G {');
    expect(seed).toMatch(/if g0\.inst >= 0 \{\s*let t0 = dot\(before\.eye\.xyz \+ dir_of\(before, q0\) \* depth_at\(i0\), d\);/);
    expect(seed).toContain('} else if blockers {');
  });

  test('stopping only sharpens: each quality draws the same shadows, glass and AO moving and at rest', async () => {
    const { p, dispatches, pipelines, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    const rec = recordWrites(p);
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    p.movingStatBusy = true; // (no counts read back: `readMovingStats`'s own test)
    const frame = async (moving: boolean) => {
      dispatches.length = 0;
      rec.writes.length = 0;
      if (moving) {
        p.markDirty(true);
      } else {
        p.lastMoveAt = 0;
        p.dirty = true;
        p.restSample = 0;
      }
      const st = await p.step(0.016);
      await p.flushPendingWork();
      const lit = rec.u32(p.litBuf);
      const rounds = rec.u32(p.roundBuf).map((r) => r[10]);
      const order = dispatches.map((d) => d.pipeline);
      const lampAt = order.findIndex((x) => x === 'lamp' || x === 'lamp-fast');
      return {
        st: st!,
        lamp: lampAt >= 0,
        // (The lamp's formula rounds: its parked rays' march, after its pass.)
        lampFormula: lampAt >= 0 && order.slice(lampAt).includes('fleave_lamp'),
        shadow: (lit[lit.length - 1][14] & 2) !== 0,
        ao: order.some((x) => x === 'ao' || x === 'ao-fast'),
        // (`round.spare.x`, less the eye's coarser crossings of a moving picture: one clear layer or none.)
        oneLayer: [...new Set(rounds.map((r) => (r & 0x80000000) >>> 0))],
      };
    };
    const want: Record<ResolvedQualityTier, { shadows: boolean; oneLayer: boolean; ao: boolean }> = {
      performance: { shadows: false, oneLayer: true, ao: false },
      standard: { shadows: true, oneLayer: false, ao: false },
      studio: { shadows: true, oneLayer: false, ao: true },
    };
    for (const tier of ['performance', 'standard', 'studio'] as const) {
      p.setQuality(tier);
      // (Studio's AO, made when it is first wanted: never at a load that starts lower.)
      await release();
      await new Promise((r) => setTimeout(r, 20));
      const w = want[tier];
      expect(QUALITY[tier].shadows).toBe(w.shadows);
      expect(QUALITY[tier].oneLayerGlass).toBe(w.oneLayer);
      expect(QUALITY[tier].ao).toBe(w.ao);
      for (const isMoving of [true, false]) {
        const f = await frame(isMoving);
        expect([tier, isMoving, f.st.resolvedQuality]).toEqual([tier, isMoving, tier]);
        expect([tier, isMoving, f.lamp, f.shadow, f.lampFormula]).toEqual([tier, isMoving, w.shadows, w.shadows, w.shadows]);
        expect([tier, isMoving, f.oneLayer]).toEqual([tier, isMoving, [w.oneLayer ? 0x80000000 : 0]]);
        expect([tier, isMoving, f.ao]).toEqual([tier, isMoving, w.ao]);
      }
    }
    // (Moving and at rest alike, the eye's crossings alone coarser while moving.)
    p.setQuality('performance');
    expect((await frame(true)).st.moving).toBe(true);
    expect([...new Set(rec.u32(p.roundBuf).map((r) => r[10]))]).toEqual([0xc0000000]);
    await frame(false);
    expect([...new Set(rec.u32(p.roundBuf).map((r) => r[10]))]).toEqual([0x80000000]);
    // AO was compiled only once a quality drew it; `setAo` still overrides any quality.
    expect(pipelines.filter((x) => x.label === 'ao-fast').length).toBe(1);
    p.setAo(false);
    p.setQuality('studio');
    expect((await frame(true)).ao).toBe(false);
    p.setAo(true);
    p.setQuality('standard');
    expect((await frame(true)).ao).toBe(true);
    expect((await frame(false)).ao).toBe(true);
    p.setAo(null);
    expect((await frame(true)).ao).toBe(false);
  });

  test('a load at auto (performance) compiles no AO; studio makes it when first drawn', async () => {
    const { p, pipelines, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    expect([p.getQuality(), p.getResolvedQuality()]).toEqual(['auto', 'performance']);
    expect(pipelines.filter((x) => /^ao|shade-ao/.test(x.label))).toEqual([]);
    p.setQuality('studio');
    await release();
    expect(pipelines.map((x) => x.label).filter((l) => /^ao|shade-ao/.test(l)).sort()).toEqual(
      ['ao', 'ao-fast', 'ao-filter-1', 'ao-filter-2', 'ao-filter-fast', 'shade-ao'],
    );
  });

  test('qualities by name: three in order of cost, every old name taken as its new, others refused', () => {
    expect(Object.keys(QUALITY)).toEqual(['performance', 'standard', 'studio']);
    for (const t of ['auto', 'performance', 'standard', 'studio']) expect(parseQualityTier(t)).toBe(t);
    const legacy = { low: 'performance', light: 'performance', medium: 'standard', high: 'standard', balanced: 'standard', ultra: 'studio' };
    for (const [old, now] of Object.entries(legacy)) expect([old, parseQualityTier(old), normalizeQualityTier(old)]).toEqual([old, now, now]);
    expect([parseQualityTier('fast'), parseQualityTier('toString'), parseQualityTier('')]).toEqual([null, null, null]);
    expect([normalizeQualityTier('High'), normalizeQualityTier('bogus'), normalizeQualityTier(null), normalizeQualityTier(undefined)]).toEqual(['auto', 'auto', 'auto', 'auto']);
    // (Each dearer quality spends no less on any effect.)
    const order = ['performance', 'standard', 'studio'] as const;
    for (let i = 1; i < order.length; i++) {
      const [a, b] = [QUALITY[order[i - 1]], QUALITY[order[i]]];
      expect(b.displayPixels).toBeGreaterThanOrEqual(a.displayPixels);
      expect(b.floor).toBeGreaterThanOrEqual(a.floor);
      expect(b.rounds[1]).toBeGreaterThanOrEqual(a.rounds[1]);
      expect(b.lampRounds[1]).toBeGreaterThanOrEqual(a.lampRounds[1]);
      expect(Number(b.shadows) + Number(!b.oneLayerGlass) + Number(b.ao)).toBeGreaterThan(Number(a.shadows) + Number(!a.oneLayerGlass) + Number(a.ao));
    }
    const { p } = mockPlayer(() => false);
    const seen: string[] = [];
    p.setOnQualityChange((q) => seen.push(`${q.tier}:${q.resolved}`));
    p.setQuality('ultra');
    p.setQuality('low');
    p.setQuality('balanced');
    p.setQuality('high');
    p.setQuality('light');
    expect(seen).toEqual(['studio:studio', 'performance:performance', 'standard:standard', 'performance:performance']);
    expect(() => p.setQuality('bogus' as never)).toThrow('unknown quality: bogus');
    expect(p.getQuality()).toBe('performance');
  });

  test('auto steps between qualities by measured moving frames alone, with hysteresis; a set quality holds', () => {
    const { p } = mockPlayer(() => false);
    const seen: string[] = [];
    p.setOnQualityChange((q) => seen.push(`${q.tier}:${q.resolved}`));
    expect([p.getQuality(), p.getResolvedQuality()]).toEqual(['auto', 'performance']);
    const adapt = (p as unknown as { adaptMovingScale: (ms: number, scale: number) => void }).adaptMovingScale.bind(p);
    const frame = (ms: number) => adapt(ms, p.movingScale);
    const runWhile = (tier: ResolvedQualityTier, ms: number, most: number) => {
      let k = 0;
      while (p.getResolvedQuality() === tier && k < most) {
        frame(ms);
        k++;
      }
      return k;
    };
    p.movingScale = 1;
    p.smoothMs = 8;

    // Headroom: up a step after AUTO_UP_FRAMES (20) moving frames in a row, not before; then again.
    for (let i = 0; i < 19; i++) frame(6);
    expect(p.getResolvedQuality()).toBe('performance');
    frame(6);
    expect(p.getResolvedQuality()).toBe('standard');
    expect(runWhile('standard', 6, 100)).toBe(20);
    expect(p.getResolvedQuality()).toBe('studio');

    // An isolated spike (a GC pause, a screenshot) moves neither the scale nor the quality.
    frame(250);
    expect([p.movingScale, p.getResolvedQuality()]).toEqual([1, 'studio']);
    frame(6);

    // Sustained heavy frames: down a step only after 6 frames at the scale's end, then again.
    for (const [from, to] of [['studio', 'standard'], ['standard', 'performance']] as const) {
      expect(runWhile(from, 40, 200)).toBeGreaterThan(6);
      expect(p.getResolvedQuality()).toBe(to);
      expect(p.movingScale).toBeGreaterThanOrEqual(QUALITY[from].emergencyFloor - 1e-9);
    }
    for (let i = 0; i < 30; i++) frame(20);
    expect(p.movingScale).toBeGreaterThanOrEqual(QUALITY.performance.emergencyFloor - 1e-9);

    // Light again: the scale recovers, but no move up for a while after a move down.
    for (let i = 0; i < 100; i++) frame(5);
    expect([p.getResolvedQuality(), p.movingScale]).toEqual(['performance', 1]);
    expect(runWhile('performance', 5, 200)).toBeLessThan(100);
    expect(p.getResolvedQuality()).toBe('standard');
    expect(seen).toEqual(['auto:standard', 'auto:studio', 'auto:standard', 'auto:performance', 'auto:standard']);

    // A quality asked for holds, whatever the frames cost, within its own floor.
    p.setQuality('studio');
    for (let i = 0; i < 60; i++) frame(45);
    expect([p.getQuality(), p.getResolvedQuality()]).toEqual(['studio', 'studio']);
    expect(p.movingScale).toBeGreaterThanOrEqual(QUALITY.studio.floor - 1e-9);
    p.setQuality('auto');
    expect([p.getQuality(), p.getResolvedQuality()]).toEqual(['auto', 'performance']);
    expect(seen.slice(5)).toEqual(['studio:studio', 'auto:performance']);
    expect(() => p.setQuality('extreme' as never)).toThrow();
  });

  test('ghosts are traced coarser only where they hold the solid parts back, and `auto` never climbs on what that saves', () => {
    // A GPU whose ghosts cost `ghosts` ms and all else `rest` ms a full picture, a pixel each: where it settles, and its changes of block.
    const settled = (ghosts: number, rest: number, measured = true, log = 0, frames = 400) => {
      const { p } = mockPlayer(() => false);
      const at = p as unknown as { grain: GhostGrain; quality: string; adaptMovingScale: (...a: unknown[]) => void };
      at.grain.log = log;
      const logs: number[] = [log];
      for (let i = 0; i < frames; i++) {
        const { log } = at.grain;
        const s = Math.min(p.movingScale, GhostGrain.MOST[log]);
        // (A 4 x 4 block's one pixel costs more than a sixteenth: 71 -> 11 ms on an M4.)
        const [g, r] = [(ghosts * [1, 0.35, 0.15][log] * s * s), rest * s * s + 1.2];
        const quality = at.quality !== 'auto' || p.getResolvedQuality() === 'performance';
        at.adaptMovingScale(g + r, s, p.getResolvedQuality(), true, true, quality ? log : null, quality && measured ? g / (g + r) : null);
        if (logs.at(-1) !== at.grain.log) logs.push(at.grain.log);
      }
      return { logs, scale: p.movingScale, tier: p.getResolvedQuality() };
    };
    // Light, or not the ghosts' doing: a pixel each.
    expect(settled(10, 4).logs).toEqual([0]);
    expect(settled(8, 40).logs).toEqual([0]);
    // Heavy: coarser, the solid parts larger for it, and it stays there (the M4's Voron close up: 0.4 before).
    const heavy = settled(90, 13);
    expect(heavy.logs).toEqual([0, 1, 2]);
    expect(heavy.scale).toBeGreaterThan(0.6);
    // (Not where a GPU tells no times: nothing says it is the ghosts.)
    expect(settled(90, 13, false).logs).toEqual([0]);
    // Come to a view with next to none of them: a pixel each again, and `auto` up as it ever was.
    expect(settled(0, 6, true, 2)).toMatchObject({ logs: [2, 1, 0], tier: 'studio' });
    // Far too heavy a pixel each, light in blocks: still the look it had, moving and at rest.
    expect(settled(60, 2).tier).toBe('performance');
    // Room again: a finer grain a step at a time.
    const grain = new GhostGrain();
    grain.log = 2;
    const steps: number[] = [];
    for (let i = 0; i < 60; i++) if (grain.judge(QUALITY.performance, 0.95, 3, 0.4) !== null) steps.push(grain.log);
    expect(steps).toEqual([1, 0]);
  });

  test('auto goes below performance on a GPU too slow for it, and back once the frames are light', () => {
    const { p } = mockPlayer(() => false);
    const adapt = (p as unknown as { adaptMovingScale: (ms: number, scale: number) => void }).adaptMovingScale.bind(p);
    const frame = (ms: number) => adapt(ms, p.movingScale);
    const below = () => (p as unknown as { auto: { survival: boolean } }).auto.survival;
    // (A frame's cost as its pixels: `base` ms at scale 1, a fixed 2 ms besides.)
    const gpu = (base: number) => frame(2 + (base - 2) * p.movingScale ** 2);
    expect(p.getResolvedQuality()).toBe('performance');
    p.movingScale = 1;
    p.smoothMs = 14;
    // A GPU that takes 400 ms a full frame: at performance's emergency floor (0.3) still over 30 ms.
    // Below it only after the scale has sat at performance's floor 6 frames in a row, slow.
    const scales: number[] = [];
    let k = 0;
    for (; k < 60 && !below(); k++) {
      gpu(400);
      scales.push(p.movingScale);
    }
    expect(k).toBeGreaterThan(6);
    expect(k).toBeLessThan(30);
    expect(scales.slice(-6).every((x) => x <= QUALITY.performance.floor + 1e-9)).toBe(true);
    expect(scales.every((x) => x >= QUALITY.performance.emergencyFloor - 1e-9)).toBe(true);
    // Then the scale goes below that floor, to what the GPU affords; still `performance`.
    for (let i = 0; i < 40; i++) gpu(400);
    expect(p.getResolvedQuality()).toBe('performance');
    expect(p.movingScale).toBeLessThan(QUALITY.performance.emergencyFloor - 1e-9);
    expect(p.movingScale).toBeGreaterThanOrEqual(AUTO_SURVIVAL.floor - 1e-9);
    expect(p.smoothMs).toBeLessThan(AUTO_SURVIVAL.ms);
    // Never below its own floor, however slow.
    for (let i = 0; i < 40; i++) gpu(2000);
    expect(p.movingScale).toBeCloseTo(AUTO_SURVIVAL.floor, 9);
    // The GPU free again: the scale climbs back, and past performance's floor it is performance again.
    for (let i = 0; i < 60; i++) gpu(12);
    expect([p.movingScale, below()]).toEqual([1, false]);
    // (Then up as ever, once the hold after the move down has passed.)
    for (let i = 0; i < 200 && p.getResolvedQuality() === 'performance'; i++) gpu(8);
    expect(p.getResolvedQuality()).toBe('standard');
    // A quality asked for never goes below its own floor.
    p.setQuality('performance');
    p.movingScale = 1;
    for (let i = 0; i < 80; i++) gpu(400);
    expect(p.movingScale).toBeGreaterThanOrEqual(QUALITY.performance.emergencyFloor - 1e-9);
    expect(below()).toBe(false);
  });

  test("a quality's display target resolves motion past one pass's pixels; RCAS sharpens what was scaled up alone", async () => {
    const { p, release } = mockPlayer(() => false);
    const canvas = p.canvas as { width: number; height: number };
    canvas.width = 5120;
    canvas.height = 2880;
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    const rec = recordWrites(p);
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    // (The blit's uniform: blit.wgsl `Blit`, two vec4f.)
    expect(BLIT_UNIFORM_BYTES).toBe(32);
    const blit = readFileSync(new URL('../src/blit.wgsl', import.meta.url), 'utf8');
    expect(blit).toMatch(/struct Blit \{\s*uv: vec4f,[^\n]*\n\s*params: vec4f,/);
    expect(blit).toContain('var<uniform> blit: Blit;');

    const sizes: Record<string, number[]> = {};
    for (const tier of ['performance', 'standard', 'studio'] as const) {
      p.setQuality(tier);
      rec.writes.length = 0;
      p.markDirty(true);
      const st = (await p.step(0.016))!;
      await p.flushPendingWork();
      expect(st.width * st.height).toBeLessThanOrEqual(2_304_000);
      const dw = st.displayWidth!;
      const dh = st.displayHeight!;
      sizes[tier] = [dw, dh];
      expect(dw * dh).toBeLessThanOrEqual(QUALITY[tier].displayPixels);
      expect(Math.abs(dw / dh - 16 / 9)).toBeLessThan(0.01);
      const b = rec.f32(p.display.blitUniform);
      expect(b.every((u) => u.length === 8)).toBe(true);
      const last = b[b.length - 1];
      // (Scaled up from what the passes drew, 2.5x and more: the quality's whole strength.)
      expect([tier, last[6]]).toEqual([tier, Math.fround(QUALITY[tier].rcas)]);
      expect([last[4], last[5]]).toEqual([Math.fround(1 / p.display.dispTexSize[0]), Math.fround(1 / p.display.dispTexSize[1])]);
    }
    expect(sizes.performance[0] * sizes.performance[1]).toBeLessThanOrEqual(2_304_000);
    expect(sizes.standard).toEqual([3840, 2160]);
    expect(sizes.studio).toEqual([3840, 2160]);

    // Settled: the native tiles' last is shown as drawn, unsharpened.
    p.lastMoveAt = 0;
    p.dirty = true;
    p.restSample = 0;
    await p.step(0.016);
    let last: Float32Array | null = null;
    for (let k = 0; k < 16 && !p.hiResValid; k++) {
      rec.writes.length = 0;
      await p.step(0.016);
      const b = rec.f32(p.display.blitUniform);
      if (b.length > 0) last = b[b.length - 1];
    }
    expect(p.hiResValid).toBe(true);
    expect(last![6]).toBe(0);
  });

  test('a picture no larger than the canvas it is drawn for is shown unsharpened', async () => {
    const { p, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    const rec = recordWrites(p);
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    p.lastMoveAt = 0;
    p.dirty = true;
    p.restSample = 0;
    // (64 x 48: the passes draw it whole, at rest.)
    await p.step(0.016);
    const b = rec.f32(p.display.blitUniform);
    expect(b[b.length - 1][6]).toBe(0);
  });

  test('belt fly-through regression: inside-solid rays ignore internal voxel seams and Frame 0 inside a belt gets full formula rounds', async () => {
    const shader = readFileSync(new URL('../../src/shader.wgsl', import.meta.url), 'utf8');
    expect(shader).toContain('cross_begin(rec, pm, md, search, (outside && (!EYE_RAY || came_in > 0.0) && seam && !seam_walls) || capped, far);');
    expect(shader).toContain('park_offer(ii, prog, t0 + te, I.lo.xyz + (A + x) * I.unit.xyz, span, (outside && (!EYE_RAY || came_in > 0.0) && seam && !seam_walls) || cap_pending, cap_pending);');
    const walk = live(readFileSync(new URL('../../src/lit/formula_walk.wgsl', import.meta.url), 'utf8'));
    expect(walk).toContain('const F_KMOST: u32 = 31u;');
    expect(walk).toContain('else if f_k > 4u && used >= (room >> 3u)');

    const { p, dispatches, release } = mockPlayer(() => false);
    const b = await moving();
    b.manifest.has_moving = true;
    b.manifest.marched = 100;
    b.manifest.deforming_bodies = [b.manifest.instances[0].body];
    await p.loadBundle(b);
    await release();
    await p.compileReady;
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    p.movingStatBusy = true;
    p.setQuality('standard');
    p.movingOverflowHold = 0;
    p.movingEyeRounds = 2;

    // Far from the belt: standard stays at 2 eye rounds.
    const state = p.state as SceneState;
    const leaves = state.rebuildInstances();
    const beltLeaf = leaves[0];
    const center: [number, number, number] = [
      0.5 * (beltLeaf.lo[0] + beltLeaf.hi[0]),
      0.5 * (beltLeaf.lo[1] + beltLeaf.hi[1]),
      0.5 * (beltLeaf.lo[2] + beltLeaf.hi[2]),
    ];
    const ext = Math.max(beltLeaf.hi[0] - beltLeaf.lo[0], beltLeaf.hi[1] - beltLeaf.lo[1], beltLeaf.hi[2] - beltLeaf.lo[2]);
    expect(state.eyeNearFormulaBody([center[0] + ext * 4, center[1], center[2]])).toBe(false);
    expect(state.eyeNearFormulaBody(center)).toBe(true);

    // Flying camera inside the belt on Frame 0 (hold == 0): immediately grants all 8 formula rounds!
    p.setCameraPose(center, [center[0] + 1, center[1], center[2]], false);
    dispatches.length = 0;
    p.markDirty(true);
    await p.step(0.016);
    await p.flushPendingWork();
    const order = dispatches.map((d) => d.pipeline);
    const lampAt = order.findIndex((x) => x === 'lamp-fast' || x === 'lamp');
    const eyeRounds = order.slice(0, lampAt < 0 ? order.length : lampAt).filter((x) => x === 'fplan_march').length;
    expect(eyeRounds).toBe(8);

    // Tight tearThreshold: a 300-px tear on 1920x1200 escalates immediately (instead of old 4608-px blind spot).
    p.renderW = 1920;
    p.renderH = 1200;
    p.movingOverflowHold = 0;
    p.noteMovingStats(300, false);
    expect(p.movingOverflowHold).toBe(30);
  });

  test('studio preserves full-res per-pixel cast shadows and full formula lamp rounds while moving', async () => {
    const { p, dispatches, release } = mockPlayer(() => false);
    const b = await moving();
    b.manifest.has_moving = true;
    b.manifest.marched = 100;
    await p.loadBundle(b);
    await release();
    await p.compileReady;
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    p.movingStatBusy = true;

    const runMoving = async (tier: ResolvedQualityTier) => {
      p.setQuality(tier);
      await release();
      dispatches.length = 0;
      p.markDirty(true);
      await p.step(0.016);
      await p.flushPendingWork();
      const order = dispatches.map((d) => d.pipeline);
      const lampAt = order.findIndex((x) => x === 'lamp' || x === 'lamp-fast');
      return {
        lampPass: lampAt >= 0 ? order[lampAt] : null,
        lampRounds: lampAt >= 0 ? order.slice(lampAt).filter((x) => x === 'fplan_march').length : 0,
      };
    };

    expect(QUALITY.studio.fullResShadows).toBe(true);
    expect(QUALITY.standard.fullResShadows).toBe(false);

    // Standard uses coherent 2x2 lamp-fast; studio keeps full-res lamp + >=4 formula lamp rounds even fresh.
    const std = await runMoving('standard');
    expect(std.lampPass).toBe('lamp-fast');
    expect(std.lampRounds).toBeGreaterThanOrEqual(2);
    const stu = await runMoving('studio');
    expect(stu.lampPass).toBe('lamp');
    expect(stu.lampRounds).toBeGreaterThanOrEqual(4);
  });

  test('GPU timestamp-query drives moving dynamic scaling and auto promotion without Dawn wall-clock IPC bias', async () => {
    const { p, ops, release } = mockPlayer(() => false);
    // Simulate a fast GPU (e.g. RTX 3080): 6.5 ms GPU compute inside a fused pass.
    let fakeGpuNs = 6_500_000n;
    const makeReadBuf = () => ({
      mapAsync: () => Promise.resolve(),
      getMappedRange: () => new BigUint64Array([1000n, 1000n + fakeGpuNs]).buffer,
      unmap: () => {},
      destroy: () => {},
    });
    const resolveOffsets: number[] = [];
    const dev = p.device as Record<string, unknown>;
    const origCreateEnc = dev.createCommandEncoder as () => Record<string | symbol, unknown>;
    dev.createCommandEncoder = () => {
      const enc = origCreateEnc();
      return new Proxy(enc, {
        get: (t, k) =>
          k === 'resolveQuerySet'
            ? (_qs: unknown, _first: number, _cnt: number, _dst: unknown, off: number) => void resolveOffsets.push(off)
            : Reflect.get(t, k),
      });
    };
    dev.features = new Set(['timestamp-query']);
    p.timer.frameQuerySet = { destroy: () => {} };
    p.timer.frameResolveBuf = { destroy: () => {} };
    p.timer.frameReadBufs = [makeReadBuf(), makeReadBuf()];
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    p.movingStatBusy = true;
    p.setQuality('auto');
    p.movingScale = 0.75;
    p.smoothMs = 14;

    // Single fused frame-compute pass stays fused (no per-pass split), and 6.5 ms GPU time recovers
    // to 1.00 scale and promotes auto: performance -> standard -> studio cleanly.
    ops.length = 0;
    p.markDirty(true);
    await p.step(0.016);
    await p.flushPendingWork();
    expect(ops.filter((o) => o.startsWith('pass:'))).toEqual(['pass:ground-cast', 'pass:ground-gather', 'pass:ground-smooth', 'pass:frame-compute']);
    expect(p.lastGpuFrameMs).toBeCloseTo(6.5, 2);

    for (let k = 0; k < 55; k++) {
      p.markDirty(true);
      await p.step(0.016);
      await p.flushPendingWork();
    }
    // Every resolveQuerySet destinationOffset must satisfy WebGPU's 256-byte alignment across both ring slots.
    expect(resolveOffsets.length).toBeGreaterThanOrEqual(50);
    expect(resolveOffsets.every((off) => off % 256 === 0)).toBe(true);
    expect(new Set(resolveOffsets)).toEqual(new Set([0, 256]));
    expect(p.movingScale).toBe(1);
    expect(p.getResolvedQuality()).toBe('studio');

    // Heavy GPU time (24 ms) scales down smoothly without dropping below studio's floor (0.65) when explicit.
    p.setQuality('studio');
    p.movingScale = 1;
    p.smoothMs = 15;
    fakeGpuNs = 24_000_000n;
    for (let k = 0; k < 10; k++) {
      p.markDirty(true);
      await p.step(0.016);
      await p.flushPendingWork();
    }
    expect(p.movingScale).toBeLessThan(1);
    expect(p.movingScale).toBeGreaterThanOrEqual(QUALITY.studio.floor - 1e-9);
  });

  test('resting seeding invalidates on studio change and native hi-res tiles, and runs reproj-seed at most once per settle', async () => {
    const { p, dispatches, release } = mockPlayer(() => false);
    const b = await moving();
    const baseInst = b.manifest.instances[0];
    b.manifest.instances = Array.from({ length: 1000 }, (_, i) => ({
      ...baseInst,
      path: `p/${i}`,
      xf: [1, 0, 0, i * 0.01, 0, 1, 0, 0, 0, 0, 1, 0],
    }));
    await p.loadBundle(b);
    await release();
    await p.compileReady;
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    p.movingStatBusy = true;

    const stepAndCountSeeds = async () => {
      dispatches.length = 0;
      await p.step(0.016);
      await p.flushPendingWork();
      return dispatches.filter((d) => d.pipeline === 'reproj-seed').length;
    };

    // The first moving frame has no guesses. The next can pack the display hits for
    // sample 1 to read. Rest samples reuse the guesses, reclaiming that space for the sum.
    const writes = recordWrites(p);
    p.markDirty(true);
    await stepAndCountSeeds();
    p.markDirty(true);
    expect(await stepAndCountSeeds()).toBe(1);
    expect(writes.f32(p.seedCamBuf).at(-1)![7]).toBe(0);
    p.lastMoveAt = -Infinity;
    p.markDirty(false);
    expect(await stepAndCountSeeds()).toBe(1);
    expect(writes.f32(p.seedCamBuf).at(-1)![7]).toBe(p.roomPixels);
    expect(await stepAndCountSeeds()).toBe(0);
    expect(await stepAndCountSeeds()).toBe(0);

    // Studio change invalidates old-light blocker guesses: sample 1 runs cold, sample 2 seeds once, sample 3 reuses.
    p.setStudio(1);
    p.lastMoveAt = -Infinity;
    expect(await stepAndCountSeeds()).toBe(0);
    expect(await stepAndCountSeeds()).toBe(1);
    expect(writes.f32(p.seedCamBuf).at(-1)![7]).toBe(0);
    expect(await stepAndCountSeeds()).toBe(0);

    // A 90° un-animated camera jump rejects the old view on sample 1, seeds once on sample 2, then reuses.
    p.setView({ yaw: p.pose.yaw + 90, pitch: p.pose.pitch }, false);
    p.lastMoveAt = -Infinity;
    expect(await stepAndCountSeeds()).toBe(0);
    expect(await stepAndCountSeeds()).toBe(1);
    expect(await stepAndCountSeeds()).toBe(0);
    expect(await stepAndCountSeeds()).toBe(0);

    // A native hi-res tile overwrites gbuf: disabling nativeHiRes afterward must not reproject tile gbuf on sample 1.
    p.setNativeHiRes(true);
    p.canvas.width = 5120;
    p.canvas.height = 2880;
    p.lastMoveAt = -Infinity;
    p.dirty = true;
    p.restSample = 0;
    await stepAndCountSeeds(); // settles base 2023x1138 frame
    expect(p.seedFrom).not.toBeNull();
    await stepAndCountSeeds(); // renders native hi-res tile 0, overwriting gbuf
    expect(p.hiResTileIdx).toBe(1);
    expect(p.seedFrom).toBeNull();
    // Resize directly between steps. Releasing the tiled picture must also restart
    // the full-sized hit buffer and the tile cursor when the canvas grows back.
    Object.assign(p.canvas, { width: 800, height: 500 });
    await stepAndCountSeeds();
    expect(p.display.hiResTex).toBeNull();
    Object.assign(p.canvas, { width: 5120, height: 2880 });
    await stepAndCountSeeds();
    expect(p.gbufState).toBe(p.state);
    await stepAndCountSeeds();
    expect(p.hiResTileIdx).toBe(1);
    p.setNativeHiRes(false);
    p.lastMoveAt = -Infinity;
    p.markDirty(false);
    expect(await stepAndCountSeeds()).toBe(0);
    expect(await stepAndCountSeeds()).toBe(1);
    expect(await stepAndCountSeeds()).toBe(0);
  });

  test('in-memory delta crossing 999→1000 instances applies cleanly and enables resting eye+lamp seeding', async () => {
    const { p, pipelines, bindGroups, dispatches, release } = mockPlayer(() => false);
    const b = await moving();
    const baseInst = { ...b.manifest.instances[0], clear: false };
    const mkInstances = (n: number) =>
      Array.from({ length: n }, (_, i) => ({
        ...baseInst,
        path: `p/${i}`,
        xf: [1, 0, 0, i * 0.01, 0, 1, 0, 0, 0, 0, 1, 0],
      }));
    b.manifest.instances = mkInstances(999);
    await p.loadBundle(b, { revision: 7 });
    await release();
    await p.compileReady;
    p.setQuality('standard');
    await release();
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    p.movingStatBusy = true;

    const stepAndCountSeeds = async () => {
      dispatches.length = 0;
      await p.step(0.016);
      await p.flushPendingWork();
      return dispatches.filter((d) => d.pipeline === 'reproj-seed').length;
    };

    // At 999 solid instances, resting lamp already compiles with blocker seeds (runtime-gated at 1,000),
    // and resting samples do not dispatch reproj-seed.
    expect(live(pipelines.find((x) => x.label === 'lamp')!.module!.code)).toContain('var seeds: texture_2d<u32>');
    expect((p.passes.lamp as { bindings: number[] }).bindings).toContain(32);
    p.markDirty(true);
    await stepAndCountSeeds();
    p.lastMoveAt = -Infinity;
    p.markDirty(false);
    expect(await stepAndCountSeeds()).toBe(0);

    // A valid in-memory delta adding one instance (999 → 1,000) applies in place and advances revision 7 → 8.
    const m = b.manifest;
    const delta: SceneDelta = {
      manifest: {
        name: m.name,
        lo: m.lo,
        hi: m.hi,
        cell: m.cell,
        clear_needs_formulas: m.clear_needs_formulas,
        clear_has_formulas: m.clear_has_formulas,
        bodies: m.bodies,
        shown: m.shown,
        instances: mkInstances(1000),
        looks: m.looks,
        moving_parts: m.moving_parts,
        deforming_bodies: m.deforming_bodies,
        time_span: m.time_span,
        motion: m.motion,
        geo_bytes: m.geo_bytes,
        base_revision: 7,
        revision: 8,
        geo_mode: 'unchanged',
        base_geo_words: m.geo_bytes >>> 2,
        patch_geo_offset: 0,
        patch_geo_bytes: 0,
        patch_ops_offsets: [],
      },
      patch: new Uint8Array(0),
      motionXf: b.motionXf,
      motionGroupXf: b.motionGroupXf,
      motionMemberRel: b.motionMemberRel,
      motionMoments: b.motionMoments,
      strands: b.strands,
    };
    bindGroups.length = 0;
    expect(await p.applyDelta(delta)).toBe(true);
    expect(p.bundleRevision).toBe(8);
    // Shaders no picture waits for wait till no more of the model comes in; another scene waits only while it is moved.
    p.lastMoveAt = -Infinity;
    let begun = false;
    let gone = false;
    const later = p.allIn(() => gone).then((go: boolean) => (begun = go));
    expect(await p.atRest(() => false)).toBe(true);
    expect(begun).toBe(false);
    gone = true;
    await later;
    expect(p.getInstanceCount()).toBe(1000);
    expect(bindGroups.some((g) => g.label === 'lamp' && g.bindings.includes(32))).toBe(true);
    const initialLampSeedView = (p.passes.lamp as { group: RecordedBindGroup }).group.entries.get(32);

    // Now at 1,000 instances (standard quality, cast shadows on), moving → resting resizes the seed texture,
    // dispatches reproj-seed once, and rebinds resting lamp to the exact seed view written by reproj-seed.
    bindGroups.length = 0;
    p.markDirty(true);
    await stepAndCountSeeds();
    p.lastMoveAt = -Infinity;
    p.markDirty(false);
    expect(await stepAndCountSeeds()).toBe(1);
    const seedDispatch = dispatches.find((d) => d.pipeline === 'reproj-seed');
    const lampDispatch = dispatches.find((d) => d.pipeline === 'lamp');
    expect(seedDispatch).toBeDefined();
    expect(lampDispatch).toBeDefined();
    const writtenSeedView = seedDispatch!.bindGroup!.entries.get(3);
    const lampReadSeedView = lampDispatch!.bindGroup!.entries.get(32);
    expect(writtenSeedView).toBeDefined();
    expect(writtenSeedView).not.toBe(initialLampSeedView);
    expect(lampReadSeedView).toBe(writtenSeedView);
    // Sample 2 reuses the same seed texture without re-running reproj-seed.
    expect(await stepAndCountSeeds()).toBe(0);
    expect(dispatches.find((d) => d.pipeline === 'lamp')?.bindGroup?.entries.get(32)).toBe(writtenSeedView);
  });

  test('a still picture is refined after one slow sample; one whose samples are all slow is left at its second', async () => {
    const { p, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    p.nativeHiRes = false;
    p.fcap = 65536;
    p.mapWords = async (_: unknown, bytes: number) => new Uint32Array(bytes / 4); // (No pixel left unfinished.)
    const { now } = performance;
    let late = 0;
    let slow = (_sample: number) => 0;
    const trace = p.traceBand as (f: { sample: number }, ...a: unknown[]) => unknown;
    p.traceBand = (f: { sample: number }, ...rest: unknown[]) => {
      queueMicrotask(() => (late += slow(f.sample))); // (Once it is sent.)
      return trace.call(p, f, ...rest);
    };
    performance.now = () => now.call(performance) + late;
    try {
      const samples = async (ms: (sample: number) => number) => {
        slow = ms;
        p.markDirty(false);
        p.lastMoveAt = -Infinity;
        let most = 0;
        for (let i = 0; i < 40; i++) {
          most = Math.max(most, (await p.step(0.016))?.sample ?? 0);
          await p.flushPendingWork();
        }
        return most;
      };
      expect(await samples((sample) => (sample === 1 ? 900 : 0))).toBe(REST_SAMPLES);
      expect(await samples((sample) => (sample === 9 ? 900 : 0))).toBe(REST_SAMPLES);
      expect(await samples(() => 900)).toBe(2);
      expect(await samples(() => 300)).toBe(8);
      expect(await samples(() => 0)).toBe(REST_SAMPLES);
    } finally {
      performance.now = now;
    }
  });

  test('resting samples 2..16 fuse into one compute pass, pipeline adaptively (<40 ms vs >=40 ms), and preempt cleanly on drag', async () => {
    const { p, ops, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    const resolvers: (() => void)[] = [];
    let submits = 0;
    const dev = p.device as Record<string, unknown>;
    dev.queue = new Proxy(
      {
        submit: () => void submits++,
        onSubmittedWorkDone: () => new Promise<void>((r) => resolvers.push(r)),
      } as Record<string | symbol, unknown>,
      { get: (t, k) => (k in t ? t[k] : k === 'then' ? undefined : stub()) },
    );
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    p.lastMoveAt = -Infinity;
    p.groundDirty = false;
    p.dirty = true;
    p.restSample = 0;

    // Sample 1 checks unfinished pixels synchronously (2 submits: trace+post+statCopy, then blit).
    submits = 0;
    const s1 = await p.step(0.016);
    expect(s1?.sample).toBe(1);
    expect(submits).toBe(2);
    expect((p.pendingWork as unknown[]).length).toBe(0);

    // Sample 2 fuses into one compute pass and one submit, returning before onSubmittedWorkDone resolves.
    ops.length = 0;
    submits = 0;
    p.lastRestMs = REST_PIPELINE_MAX_MS - 10;
    const s2 = await p.step(0.016);
    expect(s2?.sample).toBe(2);
    expect(submits).toBe(1);
    expect(ops.filter((o) => o.startsWith('pass:'))).toEqual(['pass:frame-compute']);
    expect((p.pendingWork as unknown[]).length).toBe(1);

    // Fast resting (<40 ms): sample 3 pipelines 2-in-flight without waiting for sample 2.
    submits = 0;
    const s3 = await p.step(0.016);
    expect(s3?.sample).toBe(3);
    expect(submits).toBe(1);
    expect((p.pendingWork as unknown[]).length).toBe(2);

    // User pointer drag while 2 resting frames are in flight waits only for the oldest (1), then submits moving immediately.
    p.orbit(4, 0);
    let dragDone = false;
    const dragP = p.step(0.016).then((st) => {
      dragDone = true;
      return st;
    });
    await Promise.resolve();
    expect(dragDone).toBe(false);
    resolvers.shift()!();
    const dragSt = await dragP;
    expect(dragSt?.moving).toBe(true);
    while (resolvers.length > 0) resolvers.shift()!();
    await p.flushPendingWork();

    // Heavy resting (>=40 ms) or unmeasured resting (lastRestMs == null, lastFrameMs == 45): sample 3 stays 1-in-flight,
    // and orbiting while waiting inside waitFrames causes the resumed step to draw a moving frame (not resting sample 1).
    p.lastMoveAt = -Infinity;
    p.groundDirty = false;
    p.dirty = true;
    p.restSample = 0;
    await p.step(0.016);
    p.lastRestMs = null;
    p.lastFrameMs = 45;
    await p.step(0.016); // sample 2 submitted (1 in flight)
    expect((p.pendingWork as unknown[]).length).toBe(1);
    let s3Done = false;
    const s3P = p.step(0.016).then((st) => {
      s3Done = true;
      return st;
    });
    await Promise.resolve();
    expect(s3Done).toBe(false);
    p.orbit(3, 0); // drag arrives mid-wait
    resolvers.shift()!();
    const resumed = await s3P;
    expect(resumed?.moving).toBe(true);
    while (resolvers.length > 0) resolvers.shift()!();
    await p.flushPendingWork();
  });

  test('the scene shown is drawn, and moved, till the first passes of the one that takes its place are made', async () => {
    let hold = false;
    const { p, release } = mockPlayer(() => hold);
    await p.loadBundle(await moving());
    await p.compileReady;
    await release();
    const { state } = p;
    hold = true;
    const next = p.loadBundle(await painted(), { preserveCamera: true });
    for (let i = 0; i < 3; i++) {
      await new Promise((r) => setTimeout(r, 0));
      p.orbit(3, 0);
      expect((await p.step(0.016))?.moving).toBe(true);
      expect(p.state).toBe(state);
    }
    // A resting frame waits between two of its bands as that one goes: it is left there.
    p.lastMoveAt = -Infinity;
    p.markDirty(false);
    Object.assign(p, { rowsPerBand: 16, pacedBands: true });
    const { device } = p as unknown as { device: { queue: object } };
    const { queue } = device;
    let drained = () => {};
    device.queue = new Proxy(queue, { get: (q, k) => (k === 'onSubmittedWorkDone' ? () => new Promise<void>((r) => (drained = r)) : Reflect.get(q, k)) });
    const resting = p.step(0.016);
    await new Promise((r) => setTimeout(r, 0));
    hold = false;
    await release();
    device.queue = queue;
    drained();
    expect(await resting).toBeNull();
    await next;
    expect(p.state).not.toBe(state);
    expect(p.passes.shadePaint).not.toBeNull();
  });

  test('an entry of a march is all of its text that entry reaches', () => {
    const fns = '// One.\nfn help(a: f32) -> f32 {\n  return a;\n}\nfn help_slope(a: f32) -> f32 {\n  return a;\n}\nfn unread() {\n}\nconst K: f32 = 2.0;\n';
    const formula = (k: number) => `fn changing${k}(p: vec3f) -> f32 {\n  return help(p.x) * K;\n}\nfn changing${k}_slope(p: vec3f) -> vec4f {\n  return vec4f(help_slope(p.x));\n}\n`;
    const all = (of: string) => `fn changing_${of}(p: vec3f) {\n  _ = changing1${of === 'slope' ? '_slope' : ''}(p);\n  _ = changing2${of === 'slope' ? '_slope' : ''}(p);\n}\n`;
    const code = `${fns}${formula(1)}${formula(2)}${all('value')}${all('slope')}@compute @workgroup_size(1)\nfn fmarch() {\n  changing_value(vec3f());\n}\n@compute @workgroup_size(1)\nfn fnormal() {\n  changing_slope(vec3f());\n}\n`;
    const sorted = (text: string) => text.split(/^(?=fn |@|const )/m).map((f) => f.trim()).sort();
    for (const entry of ['fmarch', 'fnormal'] as const) {
      expect(sorted(marchWgsl(code, entry))).toEqual(sorted(liveWgsl(code, entry)));
      expect(marchWgsl(code, entry)).not.toContain('unread');
    }
  });

  test('a scene that takes the place of one turned by hand waits till it is let go of; of one that plays, for its compiled passes', async () => {
    for (const plays of [false, true]) {
      let hold = false;
      const { p, pipelines, release } = mockPlayer((l) => hold && l.startsWith('fmarch-fast-'));
      await p.loadBundle(await moving());
      await p.compileReady;
      const { state } = p;
      const made = pipelines.length;
      const b = await moving();
      const mine = (k: number) => `fn changing_mine(k: u32) -> bool {\n  switch k {\n    case ${k}u: { return true; }\n    default: { return false; }\n  }\n}\n// turned-${k}\n`;
      b.manifest.compiled_groups = [mine(0), mine(1)];
      b.manifest.compiled_empty = 'fn changing_mine(k: u32) -> bool { return false; }\n// turned\n';
      hold = true;
      if (plays) p.playing = true;
      else p.orbit(3, 0);
      const next = p.loadBundle(b, { preserveCamera: true });
      for (let i = 0; i < 5; i++) {
        await new Promise((r) => setTimeout(r, 0));
        if (!plays) p.orbit(3, 0);
        expect((await p.step(0.016))?.moving).toBe(true);
        expect(p.state).toBe(state);
      }
      expect(pipelines.length > made).toBe(plays);
      if (plays) await release();
      else p.lastMoveAt = -Infinity;
      await next;
      expect(p.state).not.toBe(state);
      expect(p.bgUpgrading).toBe(!plays);
      await release();
    }
  });

  test('a scene takes the place of one that never stands still: played by the clock of the page, or turned on and on by hand', async () => {
    for (const byHand of [false, true]) {
      const { p } = mockPlayer(() => false);
      await p.loadBundle(await moving());
      await p.compileReady;
      const { state } = p;
      let t = 0.5;
      const move = () => (byHand ? p.orbit(1, 0) : p.setTime((t += 0.016) % 1));
      move();
      expect(performance.now() - p.lastMoveAt).toBeLessThan(AT_REST_MS);
      const moves = setInterval(move, 4);
      const now = performance.now.bind(performance);
      let ahead = 0;
      const clock = spyOn(performance, 'now').mockImplementation(() => now() + ahead);
      try {
        const b = await moving();
        b.manifest.compiled_empty = `fn changing_mine(k: u32) -> bool { return false; }\n// moved ${byHand}\n`;
        const next = p.loadBundle(b, { preserveCamera: true });
        if (byHand) {
          await new Promise((r) => setTimeout(r, 20));
          expect(p.state).toBe(state);
          ahead = LEFT_OLD_MS;
        }
        await next;
        expect(p.state).not.toBe(state);
      } finally {
        clock.mockRestore();
        clearInterval(moves);
      }
    }
  });

  test('a resting picture runs the rounds its rays need, and no more for those that are refused', async () => {
    // Rays through a thicket of boxes that take 24 rounds; some refused, whatever the rounds; and some always on their way.
    const cases = [
      { waits: (n: number) => (n < 24 ? 19_521 : 0), used: (n: number) => Math.min(n + 1, 24), runs: [3, 8, 16, 32], stuck: false, then: 25 },
      { waits: () => 40, used: () => 2, runs: [3], stuck: true, then: 3 },
      { waits: () => 40, used: (n: number) => n + 1, runs: [3, 8, 16, 32, 64, 128], stuck: true, then: 8 },
    ];
    for (const { waits, used, runs, stuck, then } of cases) {
      const { p, release } = mockPlayer(() => false);
      await p.loadBundle(await moving());
      await release();
      await p.compileReady;
      p.setQuality('performance'); // (no lamp)
      await release();
      Object.assign(p, { bandPxMs: 1e-6, pacedBands: false, fcap: 65536, lastMoveAt: -Infinity });
      const ran: number[] = [];
      const trace = p.traceBand as (f: { eyeRounds: number }, ...a: unknown[]) => unknown;
      p.traceBand = (f: { eyeRounds: number }, ...rest: unknown[]) => {
        ran.push(f.eyeRounds);
        return trace.call(p, f, ...rest);
      };
      // (Read back where a view was given up on: a pixel that is whole, whatever its look, and two that wait on part 1.)
      const pixel = (look: number, flags: number) => [0, 0, 0, 0, 0, look, flags, 0];
      const said: string[][] = [];
      p.onUndrawnCb = (paths: string[]) => said.push(paths);
      p.mapWords = async (_: unknown, bytes: number) => {
        if (bytes > 16) return Uint32Array.from([...pixel(0x80000000, 0), ...pixel(0x80000001, 4), ...pixel(0x80000001, 5)]);
        const n = waits(ran.at(-1)!);
        // (`left`'s count alone for a later sample; else a band's eye and lamp waiting, and the rounds each used.)
        return bytes === 4 ? Uint32Array.of(n) : Uint32Array.of(n, n, used(ran.at(-1)!), 0);
      };
      p.markDirty(false);
      p.lastMoveAt = -Infinity;
      expect((await p.step(0.016))!.sample).toBe(1);
      expect(ran).toEqual(runs);
      expect([p.restStuck, p.eyeRounds]).toEqual([stuck, then]);
      // Its other samples are drawn, and then nothing: whatever has no answer keeps no GPU at it.
      let steps = 0;
      while (await p.step(0.016)) if (++steps > 40) break;
      await p.flushPendingWork();
      expect(await p.step(0.016)).toBeNull();
      expect(steps).toBe(15);
      expect(ran.slice(runs.length)).toEqual(Array(15).fill(then));
      // The part it waits on is said, once; and that none is, once a view is whole.
      const { path } = p.state.bundle.manifest.instances[1];
      expect(said).toEqual(stuck ? [[path]] : []);
      p.setUndrawn([]);
      expect(said).toEqual(stuck ? [[path], []] : []);
    }
  });

  test('rays that need many rounds hold up no drag, and no submission is long for them', async () => {
    const { p, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    p.setQuality('performance');
    await release();
    Object.assign(p, { bandPxMs: 1e-6, pacedBands: false, fcap: 65536 });
    const ran: number[] = [];
    const trace = p.traceBand as (f: { eyeRounds: number }, ...a: unknown[]) => unknown;
    p.traceBand = (f: { eyeRounds: number }, ...rest: unknown[]) => {
      ran.push(f.eyeRounds);
      return trace.call(p, f, ...rest);
    };
    p.mapWords = async (_: unknown, bytes: number) => {
      if (ran.at(-1) === 16) p.orbit(3, 0);
      return Uint32Array.from({ length: bytes / 4 }, (_, i) => [40, 40, ran.at(-1)! + 1, 0][i % 4]);
    };
    p.markDirty(false);
    p.lastMoveAt = -Infinity;
    expect(await p.step(0.016)).toBeNull();
    expect(ran).toEqual([3, 8, 16]);
    expect((await p.step(0.016))!.moving).toBe(true);
    // Rows that took 10 ms each with half the rounds: 8 of them are a third of a second, but no band is under 16.
    expect(cutForRounds([[0, 40], [100, 9]], 10)).toEqual([[0, 16], [16, 16], [32, 8], [100, 9]]);
    expect(cutForRounds([[0, 800]], 0.1)).toEqual([[0, 800]]);
    expect(cutForRounds([[0, 800]], 1).map((b) => b[1])).toEqual([87, 87, 87, 87, 87, 87, 87, 87, 87, 17]);
  });

  test('async rest unfinished-pixel check bumps rounds, holds floor across restarted settle, and never clobbers user moves', async () => {
    const { p, release } = mockPlayer(() => false);
    await p.loadBundle(await moving());
    await release();
    await p.compileReady;
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;

    let reportedUnfin = 0;
    let releaseMap: (() => void) | null = null;
    let holdNextMap = false;
    const mkRestBuf = () => ({
      mapAsync: () => (holdNextMap ? new Promise<void>((r) => { releaseMap = r; }) : Promise.resolve()),
      getMappedRange: () => new Uint32Array([reportedUnfin]).buffer,
      unmap: () => {},
      destroy: () => {},
    });
    p.restStatRead = [mkRestBuf(), mkRestBuf()];

    // Settle sample 1 cleanly at standard quality (shadows on), then recover eye first and lamp second:
    // both accumulated floors must be preserved across consecutive restarts (no alternating 1 -> 2 -> 1 -> 2 loop).
    p.setQuality('standard');
    await release();
    p.lastMoveAt = -Infinity;
    p.dirty = true;
    p.restSample = 0;
    await p.step(0.016);
    p.eyeRounds = 3;
    p.lampRounds = MOST_FORMULA_ROUNDS;
    reportedUnfin = 5;
    const s2 = await p.step(0.016);
    expect(s2?.sample).toBe(2);
    await p.flushPendingWork();
    expect(p.eyeRounds).toBe(FORMULA_ROUNDS);
    expect(p.restEyeFloor).toBe(FORMULA_ROUNDS);
    expect(p.dirty).toBe(true);
    expect(p.restSample).toBe(0);

    // Restarted sample 1 (clean, eyeUsed = 0) keeps eye floor, then sample 2 recovers lamp while keeping eye floor intact.
    reportedUnfin = 0;
    const restartedS1 = await p.step(0.016);
    expect(restartedS1?.sample).toBe(1);
    expect(p.eyeRounds).toBe(FORMULA_ROUNDS);
    p.lampRounds = 3;
    reportedUnfin = 2;
    await p.step(0.016);
    await p.flushPendingWork();
    // (Which of the two left them is not told: both take more, the eye's twice what it ran.)
    expect(p.restEyeFloor).toBe(2 * FORMULA_ROUNDS);
    expect(p.restLampFloor).toBe(FORMULA_ROUNDS);
    reportedUnfin = 0;
    await p.step(0.016);
    expect(p.eyeRounds).toBe(2 * FORMULA_ROUNDS);
    expect(p.lampRounds).toBe(FORMULA_ROUNDS);
    // Moving the camera clears the per-view floors so new views adapt down normally.
    p.orbit(1, 0);
    expect(p.restEyeFloor).toBe(0);
    expect(p.restLampFloor).toBe(0);

    // At performance quality (shadows off), eyeRounds == MOST_FORMULA_ROUNDS already caps rounds so unfinished
    // pixels on sample 2 halve overflowBandRows even when lampRounds < FORMULA_ROUNDS.
    p.setQuality('performance');
    await release();
    p.lastMoveAt = -Infinity;
    reportedUnfin = 0;
    await p.step(0.016);
    p.eyeRounds = MOST_FORMULA_ROUNDS;
    p.lampRounds = 3;
    p.overflowBandRows = 0;
    reportedUnfin = 3;
    await p.step(0.016);
    await p.flushPendingWork();
    expect(p.overflowBandRows).toBe((p.renderH + 1) >> 1);
    expect(p.dirty).toBe(true);
    expect(p.restSample).toBe(0);

    // If the user moves before the async check resolves, stale unfinished stats must not reset the user's move.
    p.overflowBandRows = 0;
    reportedUnfin = 0;
    await p.step(0.016);
    p.eyeRounds = 3;
    p.lampRounds = 3;
    reportedUnfin = 4;
    holdNextMap = true;
    await p.step(0.016);
    p.orbit(5, 0); // user moves, bumping dirtyEpoch
    const epochAfterMove = p.dirtyEpoch;
    holdNextMap = false;
    releaseMap!();
    await p.flushPendingWork();
    expect(p.dirtyEpoch).toBe(epochAfterMove);
  });

  test('background compile pool caps superseding loads, reuses prewarmed clear cache, and idle() never races step() or capturePng()', async () => {
    const { p, pipelines, release } = mockPlayer((l) => l.endsWith('-fast') || l.includes('-fast-'));
    // Pre-warm CLEAR_WGSL into the player's own PipelineCache (mirroring WebGpuPlayer.create()): loadBundle must reuse it with 0 duplicate compiles.
    const cache = p.pipes as PipelineCache;
    for (const entry of ['clear_frame', 'clear_left', 'clear_fatom', 'clear_painted'] as const) {
      await cache.compute(entry, entry, liveWgsl(CLEAR_WGSL, entry));
    }
    const clearsBefore = pipelines.filter((x) => x.label.startsWith('clear_')).length;
    expect(clearsBefore).toBe(4);

    const b = await moving();
    const g0 = 'fn changing_mine(k: u32) -> bool {\n  switch k {\n    case 0u: { return true; }\n    default: { return false; }\n  }\n}\n';
    const g1 = 'fn changing_mine(k: u32) -> bool {\n  switch k {\n    case 1u: { return true; }\n    default: { return false; }\n  }\n}\n';
    b.manifest.compiled_groups = [g0, g1];
    b.manifest.compiled_empty = 'fn changing_mine(k: u32) -> bool { return false; }\n';

    // Track peak concurrent background pipeline compiles across two superseding loadBundle calls.
    let activeBg = 0;
    let peakBg = 0;
    const origCreatePipe = (p.device as Record<string, (...a: unknown[]) => Promise<unknown>>).createComputePipelineAsync;
    (p.device as Record<string, unknown>).createComputePipelineAsync = (d: { label: string; compute: { entryPoint: string; module: { code: string } } }) => {
      const isBg = d.label.endsWith('-fast') || d.label.includes('-fast-');
      if (isBg) {
        activeBg++;
        peakBg = Math.max(peakBg, activeBg);
      }
      return origCreatePipe(d).finally(() => {
        if (isBg) activeBg--;
      });
    };

    await p.loadBundle(b);
    expect(pipelines.filter((x) => x.label.startsWith('clear_')).length).toBe(clearsBefore);
    // (No picture is drawn here: asking for the background passes begins them.)
    void p.compileReady;
    await new Promise((r) => setTimeout(r, 0));
    // While moving `-fast` passes are still compiling, upgrade `-fast` passes already fill remaining COMPILE_BATCH slots.
    const started = pipelines.map((x) => x.label);
    expect(started).toContain('eye-fast');
    expect(started.some((l) => l.startsWith('fnormal-fast-') || l.startsWith('fmarch-fast-'))).toBe(true);
    expect(peakBg).toBeLessThanOrEqual(COMPILE_BATCH);

    // Superseding loadBundle with distinct shader keys while previous background compiles are still outstanding
    // must NEVER exceed COMPILE_BATCH (8).
    const b2 = await moving();
    b2.manifest.compiled_groups = [g0 + '// b2-0\n', g1 + '// b2-1\n'];
    b2.manifest.compiled_empty = 'fn changing_mine(k: u32) -> bool { return false; }\n// b2-empty\n';
    await p.loadBundle(b2);
    void p.compileReady;
    expect(peakBg).toBeLessThanOrEqual(COMPILE_BATCH);
    for (let i = 0; i < 6; i++) await release();
    await p.compileReady;
    expect(p.bgUpgrading).toBe(false);
    expect(peakBg).toBeLessThanOrEqual(COMPILE_BATCH);

    // A reload with all its passes already compiled should never draw the interpreter preview.
    await p.loadBundle(b2, { preserveCamera: true });
    expect(p.bgUpgrading).toBe(false);
    expect(p.usingInterp).toBe(false);

    // Empty-queue idle() -> step() AND step() -> idle() must NEVER resolve idle() while inFlight is true.
    let releaseStatMap: (() => void) | null = null;
    p.statRead = {
      mapAsync: () => new Promise<void>((r) => { releaseStatMap = r; }),
      getMappedRange: () => new Uint32Array(4).buffer,
      unmap: () => {},
      destroy: () => {},
    };
    p.bandPxMs = 1e-6;
    p.pacedBands = false;
    p.fcap = 65536;
    p.lastMoveAt = -Infinity;
    p.dirty = true;
    p.restSample = 0;
    // Order 1: idle() before step() on empty queue — step() yields to idlePending so idle() finishes cleanly.
    let idleBeforeInFlight: boolean | null = null;
    const idleBeforeP = (p as unknown as { idle(): Promise<void> }).idle().then(() => {
      idleBeforeInFlight = Boolean(p.inFlight);
    });
    const yieldedStepP = p.step(0.016);
    expect(await yieldedStepP).toBeNull();
    await idleBeforeP;
    expect(idleBeforeInFlight).toBe(false);

    // Order 2: step() starts just before idle() on empty queue (resting holding statRead, and moving holding queue work):
    // step() enters drawFrame() synchronously without a pre-draw microtask gap, and idle() waits until inFlight and pendingWork are clear.
    releaseStatMap = null;
    let restIdleResolved = false;
    const earlyRestStepP = p.step(0.016);
    expect(p.inFlight).toBe(true);
    expect(releaseStatMap).not.toBeNull();
    const restIdleP = (p as unknown as { idle(): Promise<void> }).idle().then(() => {
      restIdleResolved = true;
      expect(p.inFlight).toBe(false);
      expect((p.pendingWork as unknown[]).length).toBe(0);
    });
    await Promise.resolve();
    expect(restIdleResolved).toBe(false);
    releaseStatMap!();
    releaseStatMap = null;
    await earlyRestStepP;
    await restIdleP;
    expect(restIdleResolved).toBe(true);

    let resolveMovingWork!: () => void;
    const origQueue = (p.device as Record<string, unknown>).queue;
    (p.device as Record<string, unknown>).queue = new Proxy(
      { onSubmittedWorkDone: () => new Promise<void>((r) => { resolveMovingWork = r; }) } as Record<string | symbol, unknown>,
      { get: (t, k) => (k in t ? t[k] : k === 'then' ? undefined : stub()) },
    );
    p.orbit(2, 0); // moving, empty queue
    let movingIdleResolved = false;
    const earlyMovingStepP = p.step(0.016);
    expect((p.pendingWork as unknown[]).length).toBe(1);
    const movingIdleP = (p as unknown as { idle(): Promise<void> }).idle().then(() => {
      movingIdleResolved = true;
      expect(p.inFlight).toBe(false);
      expect((p.pendingWork as unknown[]).length).toBe(0);
    });
    expect((await earlyMovingStepP)?.moving).toBe(true);
    await Promise.resolve();
    expect(movingIdleResolved).toBe(false);
    resolveMovingWork();
    await movingIdleP;
    expect(movingIdleResolved).toBe(true);
    (p.device as Record<string, unknown>).queue = origQueue;
    p.lastMoveAt = -Infinity;

    // Order 3: step() already inside drawFrame() holding its stats readback — idle() waits until releaseStatMap().
    p.dirty = true;
    p.restSample = 0;
    const activeStepP = p.step(0.016);
    await Promise.resolve();
    await Promise.resolve();
    expect(p.inFlight).toBe(true);
    let midFrameIdleResolved = false;
    const midIdleP = (p as unknown as { idle(): Promise<void> }).idle().then(() => {
      midFrameIdleResolved = true;
      expect(p.inFlight).toBe(false);
    });
    await Promise.resolve();
    expect(midFrameIdleResolved).toBe(false);
    releaseStatMap!();
    await activeStepP;
    await midIdleP;
    expect(midFrameIdleResolved).toBe(true);
    p.statRead = {
      mapAsync: () => Promise.resolve(),
      getMappedRange: () => new Uint32Array(4).buffer,
      unmap: () => {},
      destroy: () => {},
    };

    // A step() already blocked inside waitFrames() must yield when idle() starts waiting, so idle() never resolves while inFlight is true.
    let resolveWork!: () => void;
    const workP = new Promise<void>((r) => { resolveWork = r; });
    (p.pendingWork as Promise<void>[]).push(workP);
    p.lastMoveAt = -Infinity;
    p.dirty = true;
    p.restSample = 0;
    const stepP = p.step(0.016); // enters waitFrames(0), sets inFlight = true
    const idleP = (p as unknown as { idle(): Promise<void> }).idle().then(() => {
      expect(p.inFlight).toBe(false);
    });
    // Also start capturePng while idlePending > 0: capture must wait for idle() and render a non-dirty frame before snapshotting.
    let snappedDirty: boolean | null = null;
    (p.display as Record<string, unknown>).snapshot = async () => {
      snappedDirty = Boolean(p.dirty);
      return { pngBase64: 'ok', width: 64, height: 48 };
    };
    const capP = p.capturePng();
    (p.pendingWork as Promise<void>[]).length = 0;
    resolveWork();
    expect(await stepP).toBeNull();
    await idleP;
    const snap = await capP;
    expect(snap.pngBase64).toBe('ok');
    expect(snappedDirty).toBe(false);

    // If every capturePng render attempt is invalidated before snapshotting, capturePng must reject instead of snapping a dirty frame.
    const origStep = p.step.bind(p);
    p.step = (async (dt: number) => {
      const st = await origStep(dt);
      p.markDirty(false);
      return st;
    }) as typeof p.step;
    p.dirty = true;
    p.restSample = 0;
    await expect(p.capturePng()).rejects.toThrow('Viewport display texture is not ready.');
    p.step = origStep;
  });

  test('loadBundle(preserveCamera) keeps live orbit, zoom, joint overrides, playhead, and slicePlane across awaits; fresh model clears slicePlane', async () => {
    const { p } = mockPlayer(() => false);
    const b1 = await moving();
    b1.manifest.time_span = [0, 10];
    b1.manifest.instances[0].path = 'root/arm';
    if (b1.manifest.instances[1]) b1.manifest.instances[1].path = 'root/base';
    await p.loadBundle(b1, { revision: 1 });
    await p.compileReady;

    // Set slice plane, start wheel zoom glide, and select part.
    p.setSlicePlane({ origin: [0, 0, 12], normal: [0, 0, 1] });
    p.selectPart('root/arm');
    p.setPartOverrides({ 'root/arm': { offset: [1, 0, 0] } });
    p.setTime(1.0);
    const yawBefore = p.pose.yaw;

    // Begin a preserveCamera reload whose PendingBundle waits for decompression.
    const b2 = await moving();
    b2.manifest.time_span = [0, 10];
    b2.manifest.instances[0].path = 'root/arm';
    if (b2.manifest.instances[1]) b2.manifest.instances[1].path = 'root/base';
    let finishDecompress!: (b: typeof b2) => void;
    const pendingBundle = {
      manifest: b2.manifest,
      bundle: new Promise<typeof b2>((r) => { finishDecompress = r; }),
    };
    const reloadP = p.loadBundle(pendingBundle, { preserveCamera: true, revision: 2 });
    await Promise.resolve();
    await Promise.resolve();

    // User orbits, zooms, scrubs joint override (including out-of-range 2**32 ignored without wrapping to 0),
    // selects by query then overrides with selectInstance(1), and moves playhead while decompression is in flight.
    p.orbit(40, 10);
    p.zoom(2);
    const yawDuringReload = p.pose.yaw;
    expect(yawDuringReload).not.toBe(yawBefore);
    p.setPartOverrides(new Map([[0, { offset: [5, 6, 7] }], [2 ** 32, { offset: [99, 99, 99] }]]));
    p.selectPart('arm');
    const expectedSelIdx = b2.manifest.instances.length > 1 ? 1 : 0;
    p.selectInstance(expectedSelIdx); // later index selection must supersede earlier query selection
    p.setTime(3.5);

    finishDecompress(b2);
    await reloadP;
    await p.compileReady;

    // Camera did NOT snap back to yawBefore, zoom glide survived, 2**32 did NOT wrap to 0, and latest selection won.
    expect(p.pose.yaw).toBe(yawDuringReload);
    expect(p.zoomLeft).not.toBe(0);
    expect(p.time).toBe(3.5);
    expect((p.state as { overrides: Map<number, { offset?: number[] }> }).overrides.get(0)?.offset).toEqual([5, 6, 7]);
    expect(p.getSelectedInstances()).toEqual([expectedSelIdx]);
    expect(p.getSlicePlane()).toEqual({ origin: [0, 0, 12], normal: [0, 0, 1] });

    // P2: A preserveCamera refresh superseding a fresh open (preserveCamera: false) before it commits
    // must NOT inherit the previous model's camera pose or playhead.
    const bFresh = await moving();
    bFresh.manifest.time_span = [0, 10];
    let finishFresh!: (b: typeof bFresh) => void;
    const freshPending = {
      manifest: bFresh.manifest,
      bundle: new Promise<typeof bFresh>((r) => { finishFresh = r; }),
    };
    const freshP = p.loadBundle(freshPending, { preserveCamera: false, revision: 1 });
    await Promise.resolve();
    const bRefresh = await moving();
    bRefresh.manifest.time_span = [0, 10];
    const refreshP = p.loadBundle(bRefresh, { preserveCamera: true, revision: 2 });
    finishFresh(bFresh);
    await Promise.all([freshP, refreshP]);
    await p.compileReady;
    expect(p.pose.yaw).toBe(-55);
    expect(p.time).toBe(0);
    expect(p.getSlicePlane()).toBeNull();
    expect(p.getSelectedInstances()).toEqual([]);
    expect((p.state as { overrides: Map<number, unknown> }).overrides.size).toBe(0);
  });

  test('pauseWarm suspends speculative warmup launches until resumeWarm', async () => {
    const { p, pipelines, release } = mockPlayer(() => false);
    const pipes = new PipelineCache(p.device);
    const start = pipelines.length;
    pipes.pauseWarm();
    const warm = pipes.warmBase([
      { label: 'w0', entry: 'eye', code: 'w0' },
      { label: 'w1', entry: 'lamp', code: 'w1' },
    ]);
    await release();
    expect(pipelines.slice(start)).toEqual([]);
    pipes.resumeWarm();
    await warm;
    expect(pipelines.slice(start).map((x) => x.label).sort()).toEqual(['w0', 'w1']);
  });

  test('shaders for other models that waited for nothing to move wait for a load begun meanwhile too', async () => {
    const { p, pipelines } = mockPlayer(() => false);
    const pipes = new PipelineCache(p.device);
    const job = (label: string) => ({ label, entry: 'eye', code: label });
    const made = () => pipelines.map((x) => x.label).filter((l) => l.startsWith('w'));
    let still!: () => void;
    const rest = new Promise<void>((r) => (still = r));
    const warm = pipes.warmBase(['w0', 'w1', 'w2'].map(job), () => rest);
    for (let i = 0; i < 10; i++) await new Promise((r) => setTimeout(r, 0));
    expect(made()).toEqual(['w0']);
    pipes.pauseWarm();
    still();
    for (let i = 0; i < 10; i++) await new Promise((r) => setTimeout(r, 0));
    expect(made()).toEqual(['w0']);
    pipes.resumeWarm();
    await warm;
    expect(made().sort()).toEqual(['w0', 'w1', 'w2']);
  });

  test('shaders for other models are made only while nothing moves', async () => {
    const { p, pipelines } = mockPlayer(() => false);
    const pipes = new PipelineCache(p.device);
    const job = (label: string) => ({ label, entry: 'eye', code: label });
    const made = () => pipelines.map((x) => x.label).filter((l) => l.startsWith('w'));
    p.playing = true;
    // (The first is begun whatever moves: nothing does before a model is open.)
    const warm = pipes.warmBase(['w0', 'w1', 'w2'].map(job), () => p.atRest(() => false));
    await new Promise((r) => setTimeout(r, AT_REST_MS / 3));
    expect(made()).toEqual(['w0']);
    p.playing = false;
    await warm;
    expect(made().sort()).toEqual(['w0', 'w1', 'w2']);
  });

  test('compiled formula upgrade installs ahead of held moving passes', async () => {
    const isMoving = (l: string) => /^(eye|lamp|sheets|eye_again|lamp_again).*-fast$/.test(l);
    const { p, pipelines, release } = mockPlayer(isMoving);
    const b = await moving();
    const g0 = 'fn changing_mine(k: u32) -> bool {\n  switch k {\n    case 0u: { return true; }\n    default: { return false; }\n  }\n}\n';
    const g1 = 'fn changing_mine(k: u32) -> bool {\n  switch k {\n    case 1u: { return true; }\n    default: { return false; }\n  }\n}\n';
    b.manifest.compiled_groups = [g0, g1];
    b.manifest.compiled_empty = 'fn changing_mine(k: u32) -> bool { return false; }\n';
    await p.loadBundle(b);
    expect(p.bgUpgrading).toBe(true);
    // Draw the first picture to kick off bgCompile; moving passes stay held while upgrade passes resolve.
    expect(await p.step(0.016)).not.toBeNull();
    for (let i = 0; i < 10; i++) await new Promise((r) => setTimeout(r, 0));
    expect(p.bgUpgrading).toBe(false);
    expect(p.previewHeld).toBe(false);
    expect(p.passes.eyeFast).toBeNull();
    const firstBg = pipelines.findIndex((x) => x.label.startsWith('fmarch-0') || x.label.startsWith('fnormal-0'));
    const firstMoving = pipelines.findIndex((x) => isMoving(x.label));
    expect(firstBg).toBeGreaterThanOrEqual(0);
    expect(firstMoving).toBeGreaterThan(firstBg);
    await release();
    await p.compileReady;
    expect(p.passes.eyeFast).not.toBeNull();
  });
});

test('late warmup reuses a foreground pipeline even while it is compiling', async () => {
  const { p, pipelines, release } = mockPlayer((label) => label === 'foreground');
  const pipes = new PipelineCache(p.device);
  const job = { label: 'warm', entry: 'eye', code: 'same shader' };
  const first = pipes.compute('foreground', job.entry, job.code);
  const warming = pipes.warmBase([job]);
  await release();
  await warming;
  expect(pipes.compute('reload', job.entry, job.code)).toBe(first);
  expect(pipelines.filter(({ label }) => label === 'warm')).toHaveLength(0);
});
