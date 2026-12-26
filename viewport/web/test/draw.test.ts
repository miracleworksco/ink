import { F_WALK_ARGS } from '../src/layout';
import { GpuTimer } from '../src/timer';
import { geoSplitOf, makeGeoHi, readGeo, writeGeo, writeGeoHi } from '../src/geometry';
import { writesOver } from '../src/ops_reg64';
import { expect, test } from 'bun:test';
import { readFileSync } from 'fs';
import { parseBundleAsync } from '../src/bundle';
import { recordingPlayer, settle } from './recording_gpu';

test('the formula walk uses one piece per box across bands, as on native', () => {
  const { buffers } = recordingPlayer();
  const args = buffers.find(b => b.label === 'fargs')!.bytes();
  expect(new DataView(args.buffer, args.byteOffset).getUint32(F_WALK_ARGS + 12, true)).toBe(1);
});

test('a target switch during the last GPU band discards the old frame before shading', async () => {
  const { p } = recordingPlayer({ width: 16, height: 16 }, { width: 16, height: 16 });
  const bundle = await parseBundleAsync(readFileSync(new URL('./moving.inkb', import.meta.url)).buffer as ArrayBuffer);
  await p.loadBundle(bundle);
  await settle(p);
  // (The moving passes begun after the first picture: put to use before the frame under test.)
  await p.compileReady;
  const gpu = p as unknown as { pacedBands: boolean; device: GPUDevice };
  gpu.pacedBands = true;
  Object.assign(p, { fcap: 64 * 64, bandPxMs: 0 });
  p.playing = true;
  p.markDirty(true);
  let resume!: () => void;
  const queue = gpu.device.queue;
  const original = queue.onSubmittedWorkDone;
  queue.onSubmittedWorkDone = () => new Promise<void>((resolve) => { resume = resolve; });
  const drawing = p.step(0);
  expect(resume).toBeFunction();
  queue.onSubmittedWorkDone = original;
  const loading = p.loadBundle(bundle);
  resume();
  expect(await drawing).toBeNull();
  await loading;
  await settle(p);
  expect(p.presentedFrame?.time).toBe(0);
  // As for the first load, let the moving passes install before asking for a moving frame.
  // A single-band rest frame can finish while that swap still holds the queue.
  await p.compileReady;
  p.setTime(0.5);
  expect(p.presentedFrame?.time).toBe(0);
  await p.step(0);
  expect(p.presentedFrame?.time).toBe(0.5);
});

test('a motion upload crossing a texture row preserves adjacent words and pads only the final texel', () => {
  const writes: number[][] = [];
  const device = { queue: { writeTexture: (_dst: unknown, src: Uint32Array) => writes.push(Array.from(src)) } } as unknown as GPUDevice;
  const hi = new Uint32Array(4099).fill(9);
  const tex = {} as GPUTexture;
  writeGeoHi(device, tex, hi, 4095, new Uint32Array([1, 2]));
  writeGeoHi(device, tex, hi, 4097, new Uint32Array());
  expect(writes).toEqual([[9, 9, 9, 1], [2, 9, 9, 0]]);
  expect(hi[4095]).toBe(9);
  expect(() => writeGeoHi(device, tex, hi, 4098, new Uint32Array(2))).toThrow();
});

test('geo_hi always allocates at least two array layers so 2d-array views work on GLES/WebGPU', async () => {
  const sizes: number[][] = [];
  const device = {
    limits: { maxTextureArrayLayers: 256 },
    createTexture: (desc: { size: number[] }) => {
      sizes.push(desc.size);
      return {} as GPUTexture;
    },
    queue: { writeTexture: () => {} },
  } as unknown as GPUDevice;
  await makeGeoHi(device, null);
  await makeGeoHi(device, new Uint32Array(64));
  expect(sizes).toEqual([[1, 1, 2], [1024, 1, 2]]);
});

test('a scene past one buffer goes up in pieces, comes back word for word, and is let go of once another takes its place', async () => {
  // (Three layers of 16 MiB and a row's part, behind a piece and a little of Bank 0.)
  const low = (33 << 20) / 4;
  const words = Uint32Array.from({ length: low + (3 << 22) + 5 }, (_, i) => Math.imul(i, 2654435761));
  let waits = 0;
  let destroyed = 0;
  type Buf = { bytes: Uint8Array };
  const buffer = (size: number) => {
    const bytes = new Uint8Array(size);
    return { bytes, destroy: () => void destroyed++, mapAsync: async () => {}, getMappedRange: (at: number, n: number) => bytes.buffer.slice(at, at + n), unmap() {} };
  };
  const layers = new Map<number, Uint8Array>();
  const device = {
    limits: { maxTextureArrayLayers: 256 },
    createBuffer: (d: { size: number }) => buffer(d.size),
    createTexture: (d: { size: number[] }) => ({ height: d.size[1], destroy: () => void destroyed++ }),
    createCommandEncoder: () => ({
      copyBufferToBuffer: (from: Buf, a: number, to: Buf, b: number, n: number) => to.bytes.set(from.bytes.subarray(a, a + n), b),
      copyTextureToBuffer: (from: { origin: number[] }, to: { buffer: Buf }) => to.buffer.bytes.set(layers.get(from.origin[2])!),
      finish: () => ({}),
    }),
    queue: {
      writeBuffer: (b: Buf, at: number, d: Uint8Array) => b.bytes.set(d, at),
      writeTexture: (to: { origin: number[] }, src: ArrayBuffer, at: { offset: number; bytesPerRow: number }, size: number[]) =>
        void layers.set(to.origin[2], new Uint8Array(src, at.offset, at.bytesPerRow * size[1]).slice()),
      submit() {},
      onSubmittedWorkDone: async () => void waits++,
    },
  } as unknown as GPUDevice;
  const never = () => false;
  const bank0 = device.createBuffer({ size: low * 4, usage: 0 });
  // (Some of them another's, as the rewritten ops: each word is written once.)
  const all = writesOver(new Uint8Array(words.buffer, 0, low * 4), [{ at: 8, bytes: new Uint8Array(words.buffer.slice(8, 24)) }]);
  expect(await writeGeo(device, bank0, all, never)).toBe(true);
  expect(waits).toBe(1);
  const hi = (await makeGeoHi(device, words.subarray(low), never))!;
  expect([layers.size, waits]).toEqual([4, 2]);
  const back = await readGeo(device, bank0, hi, low, words.byteLength, never);
  expect(Bun.hash(back!)).toBe(Bun.hash(new Uint8Array(words.buffer)));
  // (Asked after each piece: the second is never read, or written.)
  let asked = 0;
  const later = () => ++asked > 0;
  destroyed = 0;
  expect(await readGeo(device, bank0, hi, low, words.byteLength, later)).toBeNull();
  expect(await writeGeo(device, bank0, all, later)).toBe(false);
  expect(await makeGeoHi(device, words.subarray(low), later)).toBeNull();
  expect([asked, destroyed]).toEqual([3, 2]);
});

test('a second profile cannot reuse timestamp buffers during readback', async () => {
  let resume!: () => void;
  const reading = new Promise<void>(resolve => { resume = resolve; });
  const timer = new GpuTimer({
    features: new Set(['timestamp-query']),
    createQuerySet: () => ({}),
    createBuffer: () => ({ mapAsync: () => reading, getMappedRange: () => new ArrayBuffer(16), unmap() {} }),
    createCommandEncoder: () => ({ resolveQuerySet() {}, copyBufferToBuffer() {}, finish() {} }),
    queue: { submit() {} },
  } as unknown as GPUDevice);
  const idle = async () => {};
  const first = timer.profile(idle, async () => { timer.passDesc('eye'); });
  await Promise.resolve();
  await Promise.resolve();
  expect(await timer.profile(idle, async () => { throw new Error('overlapping profile'); })).toEqual({});
  resume();
  expect(await first).toEqual({ eye: 0, totalGpuMs: 0 });
});

test('geometry reaching 4 GiB still fills the first bank', () => {
  const device = { limits: { maxStorageBufferBindingSize: 1 << 27, maxBufferSize: 1 << 28 } } as GPUDevice;
  expect(geoSplitOf(device, 2 ** 32).geoSplit).toBe(1 << 25);
});

test('geometry still being sent is written a piece at a time, each once it is here', async () => {
  const at: number[] = [];
  const device = {
    queue: { writeBuffer: (_: unknown, to: number) => void at.push(to), onSubmittedWorkDone: async () => {} },
  } as unknown as GPUDevice;
  const piece = 8 << 20;
  const bytes = new Uint8Array(3 * piece);
  const sent = [0, 1, 2].map(() => Promise.withResolvers<void>());
  let stale = false;
  const here = (p: Uint8Array) => sent[p.byteOffset / piece].promise;
  const turns = () => new Promise((r) => setTimeout(r, 0));
  const written = writeGeo(device, {} as GPUBuffer, [{ at: 0, bytes }], () => stale, here);
  await turns();
  expect(at).toEqual([]);
  sent[0].resolve();
  await turns();
  expect(at).toEqual([0]);
  sent[1].resolve();
  await turns();
  expect(at).toEqual([0, piece]);
  // (Another load begun: what comes after is not written.)
  stale = true;
  sent[2].resolve();
  expect(await written).toBe(false);
  expect(at).toEqual([0, piece]);
});
