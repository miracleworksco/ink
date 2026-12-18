import { F_WALK_ARGS } from '../src/layout';
import { GpuTimer } from '../src/timer';
import { geoSplitOf, makeGeoHi, writeGeoHi } from '../src/geometry';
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

test('geo_hi always allocates at least two array layers so 2d-array views work on GLES/WebGPU', () => {
  const sizes: number[][] = [];
  const device = {
    limits: { maxTextureArrayLayers: 256 },
    createTexture: (desc: { size: number[] }) => {
      sizes.push(desc.size);
      return {} as GPUTexture;
    },
    queue: { writeTexture: () => {} },
  } as unknown as GPUDevice;
  makeGeoHi(device, null);
  makeGeoHi(device, new Uint32Array(64));
  expect(sizes).toEqual([[1, 1, 2], [1024, 1, 2]]);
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
