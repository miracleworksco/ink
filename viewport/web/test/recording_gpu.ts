// A player on a recording stand-in for WebGPU (no GPU under `bun test`): its buffers hold real
// bytes, copies and clears run in queue order, and every write, copy, clear, dispatch and submit is
// logged, so a readback reads what a test put in the G-buffer and the commands can be compared.
import { WebGpuPlayer } from '../src/player';

/** Anything at all: a call, a property, a `new`, each another (never a promise). */
function stub(): any {
  return new Proxy(function () {}, {
    get: (_, k) => (k === 'then' ? undefined : k === Symbol.toPrimitive ? () => 1 : stub()),
    apply: () => stub(),
    construct: () => stub(),
  });
}
const lenient = <T extends object>(t: T): T =>
  new Proxy(t, { get: (o, k) => (k in o ? (o as Record<string | symbol, unknown>)[k] : k === 'then' ? undefined : stub()) });

const g = globalThis as Record<string, unknown>;
for (const k of ['GPUBufferUsage', 'GPUTextureUsage', 'GPUShaderStage', 'GPUMapMode']) g[k] ??= new Proxy({}, { get: () => 1 });

export interface FakeBuffer {
  readonly label: string;
  readonly size: number;
  /** Its bytes, made when first touched. */
  bytes(): Uint8Array;
}

/**
 * `trace(row)`, when set, is what the `eye` pass draws: called as one is dispatched, with the first
 * row `round` asks for, it may write that row of the G-buffer as an exact trace would.
 */
export function recordingPlayer(css = { width: 64, height: 48 }, backing = { width: 64, height: 48 }) {
  const log: string[] = [];
  const hooks: { trace: ((row: number) => void) | null } = { trace: null };
  const buffers: FakeBuffer[] = [];
  const buffer = (d: { label?: string; size: number }) => {
    let mem: Uint8Array | null = null;
    const b = lenient({
      label: d.label ?? '',
      size: d.size,
      bytes: () => (mem ??= new Uint8Array(d.size)),
      destroy() {},
      unmap() {},
      mapAsync: async () => {},
      getMappedRange: () => b.bytes().slice().buffer,
    });
    buffers.push(b);
    return b;
  };
  const name = (b: { label?: string }) => b?.label || '?';
  const check = (b: FakeBuffer, at: number, size: number) => {
    if (at % 4 !== 0 || size % 4 !== 0 || at < 0 || size < 0 || at + size > b.size) {
      throw new Error(`Invalid transfer of ${size} bytes at ${at} in ${name(b)} (${b.size} bytes)`);
    }
  };
  const encoder = () => {
    const ops: Array<() => void> = [];
    const rec = (s: string, run?: () => void) => {
      ops.push(() => {
        log.push(s);
        run?.();
      });
    };
    let pipeline = '';
    const round = () => new DataView(buffers.find((b) => b.label === 'round')!.bytes().buffer).getUint32(0, true);
    const pass = lenient({
      setPipeline: (p: { label?: string }) => {
        pipeline = p?.label ?? '?';
        rec(`  pipeline ${pipeline}`);
      },
      dispatchWorkgroups: (x: number, y = 1, z = 1) => {
        const eye = pipeline === 'eye';
        rec(`  dispatch ${x}x${y}x${z}`, () => eye && hooks.trace?.(round()));
      },
      dispatchWorkgroupsIndirect: (b: { label?: string }, at: number) => rec(`  dispatch indirect ${name(b)}@${at}`),
      setBindGroup() {},
      end() {},
    });
    return lenient({
      copyBufferToBuffer: (src: FakeBuffer, so: number, dst: FakeBuffer, dO: number, size: number) => {
        check(src, so, size);
        check(dst, dO, size);
        rec(`copy ${name(src)}@${so} -> ${name(dst)}@${dO} (${size})`, () => dst.bytes().set(src.bytes().subarray(so, so + size), dO));
      },
      clearBuffer: (b: FakeBuffer, at = 0, size?: number) =>
        rec(`clear ${name(b)}@${at} (${size ?? 'all'})`, () => b.bytes().fill(0, at, size === undefined ? undefined : at + size)),
      beginComputePass: () => {
        rec('compute pass');
        return pass;
      },
      finish: () => ops,
    });
  };
  const device = lenient({
    limits: { maxStorageBufferBindingSize: 1 << 30, maxBufferSize: 1 << 30, maxTextureArrayLayers: 256, maxTextureDimension2D: 8192 },
    createBuffer: buffer,
    createCommandEncoder: encoder,
    createShaderModule: (d: { label: string; code: string }) => ({ label: d.label, code: d.code }),
    createComputePipelineAsync: (d: { label: string }) => Promise.resolve({ label: d.label, getBindGroupLayout: () => ({}) }),
    createRenderPipelineAsync: (d: { label: string }) => Promise.resolve({ label: d.label }),
    queue: lenient({
      writeBuffer: (b: FakeBuffer, at: number, data: ArrayBufferView | ArrayBuffer, offset = 0, size?: number) => {
        const unit = 'BYTES_PER_ELEMENT' in data ? Number(data.BYTES_PER_ELEMENT) : 1;
        const start = offset * unit;
        const length = size === undefined ? data.byteLength - start : size * unit;
        if (start < 0 || start + length > data.byteLength) throw new Error('Write outside source view');
        check(b, at, length);
        const view = data instanceof ArrayBuffer
          ? new Uint8Array(data, start, length)
          : new Uint8Array(data.buffer, data.byteOffset + start, length);
        log.push(`write ${name(b)}@${at} [${Array.from(view.subarray(0, 16)).join(',')}${view.length > 16 ? ',..' : ''}]`);
        if (typeof b?.bytes === 'function') b.bytes().set(view, at);
      },
      submit: (lists: Array<Array<() => void>>) => {
        log.push('submit');
        for (const list of lists) if (Array.isArray(list)) for (const op of list) op();
      },
      onSubmittedWorkDone: async () => {},
    }),
  });
  const canvas = {
    width: backing.width,
    height: backing.height,
    clientWidth: css.width,
    clientHeight: css.height,
    getBoundingClientRect: () => ({ left: 0, top: 0, width: css.width, height: css.height }),
  };
  const Player = WebGpuPlayer as unknown as new (...a: unknown[]) => WebGpuPlayer;
  const p = new Player(canvas, device, stub(), 'rgba8unorm', true, stub(), stub(), stub(), stub(), new Map()) as WebGpuPlayer & Record<string, any>;
  return { p, log, buffers, hooks };
}

/** Draws frames until the picture is at rest: no flight or glide, and a resting sample of the view drawn. */
export async function settle(p: WebGpuPlayer & Record<string, any>) {
  for (let i = 0; i < 8 && !(p.restSample >= 1 && !p.fly && p.zoomLeft === 0); i++) {
    p.lastMoveAt = -Infinity;
    await p.step(1);
  }
  p.lastMoveAt = -Infinity;
  if (!(p.restSample >= 1)) throw new Error('never settled');
}

/** Writes the pixel at column `x`, row `y` of the frame's `gbuf`/`veil` (`readHit`'s words). */
export function paint(
  p: WebGpuPlayer & Record<string, any>,
  x: number,
  y: number,
  hit: { inst: number; t?: number; flags?: number; veil?: { inst: number; t: number } },
) {
  const w = p.renderW as number;
  const at = (y * w + x) * 32;
  const gv = new DataView((p.gbuf as FakeBuffer).bytes().buffer);
  gv.setFloat32(at, hit.t ?? 100, true);
  gv.setInt32(at + 16, hit.inst, true);
  gv.setUint32(at + 24, (hit.flags ?? 0) | (hit.veil ? 1 : 0), true);
  if (hit.veil) {
    const vv = new DataView((p.veilBuf as FakeBuffer).bytes().buffer);
    vv.setFloat32(at + 12, hit.veil.t, true);
    vv.setInt32(at + 28, hit.veil.inst, true);
  }
}

/** Every pixel of the frame's `gbuf` shows nothing (instance -1). */
export function clearFrame(p: WebGpuPlayer & Record<string, any>) {
  const w = p.renderW as number;
  const h = p.renderH as number;
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) paint(p, x, y, { inst: -1 });
}
