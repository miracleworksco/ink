import { describe, expect, test } from 'bun:test';
import { colormapSrgb, niceTicks, normalizeScalar, parseInkvAsync, parseSlice } from '../src/overlay';
import { SimOverlayGpu } from '../src/overlay_gpu';

function buildInkv(header: object, floats: Float32Array): ArrayBuffer {
  const jsonGz = Bun.gzipSync(new TextEncoder().encode(JSON.stringify(header)));
  const binGz = Bun.gzipSync(new Uint8Array(floats.buffer, floats.byteOffset, floats.byteLength));
  const binStart = (16 + jsonGz.length + 15) & ~15;
  const out = new Uint8Array(binStart + binGz.length);
  out.set(new TextEncoder().encode('INKV'), 0);
  const view = new DataView(out.buffer);
  view.setUint32(4, 1, true);
  view.setUint32(8, jsonGz.length, true);
  view.setUint32(12, binGz.length, true);
  out.set(jsonGz, 16);
  out.set(binGz, binStart);
  return out.buffer;
}

describe('SimOverlay web codec & utilities', () => {
  test('parseSlice reads the native --slice text and refuses what is not a plane', () => {
    expect(parseSlice('0,0,0:0,0,-1')).toEqual({ origin: [0, 0, 0], normal: [0, 0, -1] });
    expect(parseSlice(' 1.5, -2,3e1 : 0,1,0 ')).toEqual({ origin: [1.5, -2, 30], normal: [0, 1, 0] });
    for (const bad of [null, '', '0,0,0', '0,0:0,0,1', '0,0,0:0,0,0', '0,0,x:0,0,1', '0,0,:0,0,1', '0,0,0:0,0,1:2']) expect(parseSlice(bad)).toBeNull();
  });

  test('truncated overlay ranges are refused before upload', async () => {
    for (const header of [{ polylines: [{ point_count: 2 }] }, { polylines: [{ values_offset: -1, value_count: 1 }] },
      { scalar: { volume: { float_offset: 2, float_len: 2 } } }]) {
      await expect(parseInkvAsync(buildInkv(header, new Float32Array(3)))).rejects.toThrow(/float range/);
    }
  });

  test('parseInkvAsync decodes binary INKV volume, polylines, and witnesses', async () => {
    const floats = new Float32Array([25.0, NaN, 42.5, 60.0, 0, 0, 0, 10, 0, 5, 0.2, 0.8]);
    const buf = buildInkv(
      {
        id: 'heat',
        title: 'Temperature',
        visible: true,
        scalar: {
          units: '°C',
          min: 25,
          max: 60,
          center: null,
          colormap: 'inferno',
          opacity: 1,
          volume: { origin_mm: [-10, -10, 0], step_mm: [10, 10, 10], dims: [2, 2, 1], float_offset: 0, float_len: 4 },
          part_values: {},
          part_filter: [],
        },
        vectors: [],
        polylines: [
          {
            points_offset: 4,
            point_count: 2,
            values_offset: 10,
            value_count: 2,
            colormap: 'viridis',
            min: 0,
            max: 1,
            color: [0.1, 0.5, 0.6],
            radius_mm: 0.4,
            directed: true,
            animated: false,
          },
        ],
        witnesses: [
          {
            id: 'w1',
            label: 'Peak 60.0 °C',
            detail: 'Chip center',
            severity: 'warning',
            geometry: { kind: 'point', at_mm: [0, 0, 1] },
            radius_mm: 3.5,
            parts: ['root/heatsink'],
            camera_focus: { target_mm: [0, 0, 1], radius_mm: 8 },
          },
        ],
      },
      floats,
    );
    const ov = await parseInkvAsync(buf);
    expect(ov.id).toBe('heat');
    expect(ov.scalar?.colormap).toBe('inferno');
    const vals = ov.scalar?.volume?.values as Float32Array;
    expect(vals.length).toBe(4);
    expect(Number.isNaN(vals[1])).toBe(true);
    expect(vals[3]).toBeCloseTo(60, 4);
    expect(ov.polylines?.length).toBe(1);
    expect(ov.polylines?.[0].points_mm[1]).toEqual([10, 0, 5]);
    expect(ov.witnesses?.[0].severity).toBe('warning');
  });

  test('niceTicks formats rounded ticks with true minus sign and coolwarm center', () => {
    const ticks = niceTicks(-12.3, 24.7, 'coolwarm', 0, 5);
    expect(ticks.some((t) => Math.abs(t.t - 0.5) < 1e-4 && t.label === '0')).toBe(true);
    expect(ticks[0].label.startsWith('\u2212')).toBe(true);
    expect(normalizeScalar(0, -10, 30, 'coolwarm', 0)).toBeCloseTo(0.5, 6);
    expect(colormapSrgb('viridis', 0)[0]).toBeCloseTo(0.267, 3);
  });

  test('SimOverlayGpu splits scalar pre-composite compute pass from witness post-overlay pass', async () => {
    (globalThis as Record<string, unknown>).GPUShaderStage = { VERTEX: 1, FRAGMENT: 2, COMPUTE: 4 };
    (globalThis as Record<string, unknown>).GPUBufferUsage = { UNIFORM: 64, STORAGE: 128, COPY_DST: 8 };
    const createdPipelines: string[] = [];
    const dispatches: Array<[number, number, number]> = [];
    const fakeBuf = () => ({ destroy: () => {} });
    const device = {
      createBindGroupLayout: () => ({}),
      createBuffer: fakeBuf,
      createShaderModule: ({ label }: { label: string }) => ({ label }),
      createPipelineLayout: () => ({}),
      createComputePipelineAsync: async ({ label }: { label: string }) => {
        createdPipelines.push(label);
        return { label };
      },
      createRenderPipelineAsync: async ({ label }: { label: string }) => {
        createdPipelines.push(label);
        return { label };
      },
      createBindGroup: () => ({}),
      queue: { writeBuffer: () => {} },
    } as unknown as GPUDevice;

    const gpu = new SimOverlayGpu(device);
    gpu.setPartPaths(['root/heatsink']);
    let readyCount = 0;
    gpu.setOverlays(
      [
        {
          id: 'study:cooling',
          title: 'Temperature',
          visible: true,
          scalar: {
            units: '°C',
            min: 47,
            max: 52,
            colormap: 'inferno',
            opacity: 1,
            part_values: { 'root/heatsink': 50 },
          },
          witnesses: [],
        },
      ],
      () => {
        readyCount++;
      },
    );
    await new Promise((r) => setTimeout(r, 0));
    expect(readyCount).toBe(1);
    expect(createdPipelines).toContain('sim-scalar');
    expect(gpu.hasScalar()).toBe(true);
    expect(gpu.hasPostOverlay()).toBe(false);

    const enc = {
      beginComputePass: () => ({
        setPipeline: () => {},
        setBindGroup: () => {},
        dispatchWorkgroups: (x: number, y: number, z: number) => dispatches.push([x, y, z]),
        end: () => {},
      }),
    } as unknown as GPUCommandEncoder;
    const b = fakeBuf() as unknown as GPUBuffer;
    gpu.encodeScalar(enc, b, b, b, b, b, 64, 16, 16);
    expect(dispatches).toEqual([[2, 2, 1]]);
    gpu.destroy();
  });

  test("a part named for an object's built-in (constructor, toString) still takes its overlay value", async () => {
    (globalThis as Record<string, unknown>).GPUShaderStage = { VERTEX: 1, FRAGMENT: 2, COMPUTE: 4 };
    (globalThis as Record<string, unknown>).GPUBufferUsage = { UNIFORM: 64, STORAGE: 128, COPY_DST: 8 };
    const written = new Map<string, Float32Array>();
    const device = {
      createBindGroupLayout: () => ({}),
      createBuffer: ({ label }: { label: string }) => ({ label, destroy: () => {} }),
      createShaderModule: ({ label }: { label: string }) => ({ label }),
      createPipelineLayout: () => ({}),
      createComputePipelineAsync: async ({ label }: { label: string }) => ({ label }),
      createRenderPipelineAsync: async ({ label }: { label: string }) => ({ label }),
      createBindGroup: () => ({}),
      queue: {
        writeBuffer: (b: { label: string }, _at: number, data: ArrayBuffer, offset: number, size: number) =>
          written.set(b.label, new Float32Array(data.slice(offset, offset + size))),
      },
    } as unknown as GPUDevice;
    const gpu = new SimOverlayGpu(device);
    gpu.setPartPaths(['constructor', 'toString', 'arm']);
    gpu.setOverlays(
      [{ id: 'heat', title: 'T', scalar: { units: 'K', min: 0, max: 10, colormap: 'viridis', part_values: { 'constructor/': 7, toString: 3, arm: 1 } } }],
      () => {},
    );
    await new Promise((r) => setTimeout(r, 0));
    gpu.encodeScalar({ beginComputePass: () => ({ setPipeline() {}, setBindGroup() {}, dispatchWorkgroups() {}, end() {} }) } as unknown as GPUCommandEncoder,
      ...(Array(5).fill({}) as [GPUBuffer, GPUBuffer, GPUBuffer, GPUBuffer, GPUBuffer]), 64, 8, 8);
    expect(Array.from(written.get('sim-pvals')!)).toEqual([7, 3, 1]);
    gpu.destroy();
  });
});
