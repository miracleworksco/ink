// WebGPU GPU pass controller for `SimOverlay`: lazy-compiled per-sample scalar compute
// pass (pre-composite, preserving multi-sample AA & TAA), screen-space witness pass,
// and reversed-Z 3D polyline/caliper pass, zero cost when no overlay is active.

import simScalarWgsl from './sim_scalar.wgsl?raw';
import simOverlayWgsl from './sim_overlay.wgsl?raw';
import polylinesWgsl from './polylines.wgsl?raw';
import {
  colormapId,
  colormapSrgb,
  effectiveCenter,
  normalizeScalar,
  severityId,
  severitySrgb,
  type ScalarFieldOverlay,
  type SimOverlay,
} from './overlay';

const POLY_INST_BYTES = 64;
const POLY_SEGMENTS = 16;
const NO_MASK = 0xffffffff;

function pathMatches(path: string, query: string): boolean {
  // (Trailing slashes trimmed by hand: `/\/+$/` backtracks quadratically on a long run of them.)
  let end = query.length;
  while (end > 0 && query[end - 1] === '/') end--;
  const q = query.slice(0, end);
  if (!q) return true;
  if (!path.startsWith(q)) return false;
  return path.length === q.length || path[q.length] === '/';
}

function buildPolyMesh(): Float32Array<ArrayBuffer> {
  const out = new Float32Array(POLY_SEGMENTS * 6 * 4);
  let k = 0;
  for (let i = 0; i < POLY_SEGMENTS; i++) {
    const a0 = (2 * Math.PI * i) / POLY_SEGMENTS;
    const a1 = (2 * Math.PI * (i + 1)) / POLY_SEGMENTS;
    const [ax, ay] = [Math.cos(a0), Math.sin(a0)];
    const [bx, by] = [Math.cos(a1), Math.sin(a1)];
    const verts: [number, number, number][] = [
      [ax, ay, 0], [bx, by, 0], [ax, ay, 1],
      [bx, by, 0], [bx, by, 1], [ax, ay, 1],
    ];
    for (const [x, y, z] of verts) {
      out[k++] = x; out[k++] = y; out[k++] = z; out[k++] = 0;
    }
  }
  return out;
}

interface SegmentCpu {
  a: [number, number, number];
  b: [number, number, number];
  c0: [number, number, number];
  c1: [number, number, number];
  radius: number;
  s0: number;
  s1: number;
  flags: number;
}

export interface OverlayVectorArrow {
  from: [number, number, number];
  to: [number, number, number];
  color: [number, number, number];
}

export class SimOverlayGpu {
  private device: GPUDevice;
  private scalarPipe: GPUComputePipeline | null = null;
  private surfPipe: GPURenderPipeline | null = null;
  private polyPipes: [GPURenderPipeline, GPURenderPipeline, GPURenderPipeline] | null = null;
  private loading = false;
  private destroyed = false;

  private scalarLayout: GPUBindGroupLayout;
  private surfLayout: GPUBindGroupLayout;
  private polyLayout: GPUBindGroupLayout;
  private polyCompLayout: GPUBindGroupLayout;
  private scalarUniform: GPUBuffer;
  private surfUniform: GPUBuffer;
  private polyView: GPUBuffer;
  private polyMesh: GPUBuffer;
  private polyVerts = POLY_SEGMENTS * 6;

  private volBuf: GPUBuffer;
  private partValsBuf: GPUBuffer;
  private masksBuf: GPUBuffer;
  private witBuf: GPUBuffer;
  private prevSumBuf: GPUBuffer | null = null;
  private prevSumPixels = 0;
  private polyInstBuf: GPUBuffer | null = null;
  private polyInstCap = 0;
  private polyDepthTex: GPUTexture | null = null;
  private polyMsaaTex: GPUTexture | null = null;
  private polyResolveTex: GPUTexture | null = null;
  private polyCompGroup: GPUBindGroup | null = null;
  private polyDepthSize: [number, number] = [0, 0];

  private scalarGroup: GPUBindGroup | null = null;
  private surfGroup: GPUBindGroup | null = null;
  private polyGroup: GPUBindGroup | null = null;
  private boundGbuf: GPUBuffer | null = null;
  private boundVeilBuf: GPUBuffer | null = null;
  private boundImageBuf: GPUBuffer | null = null;

  overlays: SimOverlay[] = [];
  focusedWitness: [string, string] | null = null;
  activeScalar: { title: string; scalar: ScalarFieldOverlay } | null = null;
  vectors: OverlayVectorArrow[] = [];
  private segments: SegmentCpu[] = [];
  private partPaths: string[] = [];
  private scalarFlags = 0;
  private scalarOrigin: [number, number, number] = [0, 0, 0];
  private scalarStep: [number, number, number] = [1, 1, 1];
  private scalarDims: [number, number, number] = [0, 0, 0];
  private maskWords = 1;
  private partValsLen = 0;
  private witnessCount = 0;
  private dirtyGpu = false;

  constructor(device: GPUDevice) {
    this.device = device;
    const roBuf = (binding: number, type: GPUBufferBindingType, vis: number): GPUBindGroupLayoutEntry => ({
      binding,
      visibility: vis,
      buffer: { type },
    });
    this.scalarLayout = device.createBindGroupLayout({
      label: 'sim-scalar',
      entries: [
        roBuf(0, 'uniform', GPUShaderStage.COMPUTE),
        roBuf(1, 'uniform', GPUShaderStage.COMPUTE),
        roBuf(2, 'uniform', GPUShaderStage.COMPUTE),
        roBuf(3, 'read-only-storage', GPUShaderStage.COMPUTE),
        roBuf(4, 'read-only-storage', GPUShaderStage.COMPUTE),
        roBuf(5, 'read-only-storage', GPUShaderStage.COMPUTE),
        roBuf(6, 'read-only-storage', GPUShaderStage.COMPUTE),
        roBuf(7, 'storage', GPUShaderStage.COMPUTE),
        roBuf(8, 'storage', GPUShaderStage.COMPUTE),
        roBuf(9, 'read-only-storage', GPUShaderStage.COMPUTE),
      ],
    });
    this.surfLayout = device.createBindGroupLayout({
      label: 'sim-overlay',
      entries: [
        roBuf(0, 'uniform', GPUShaderStage.FRAGMENT),
        roBuf(1, 'uniform', GPUShaderStage.FRAGMENT),
        roBuf(2, 'read-only-storage', GPUShaderStage.FRAGMENT),
        roBuf(3, 'read-only-storage', GPUShaderStage.FRAGMENT),
      ],
    });
    this.polyLayout = device.createBindGroupLayout({
      label: 'polylines',
      entries: [
        roBuf(0, 'uniform', GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT),
        roBuf(1, 'read-only-storage', GPUShaderStage.FRAGMENT),
        roBuf(2, 'uniform', GPUShaderStage.FRAGMENT),
        roBuf(3, 'read-only-storage', GPUShaderStage.FRAGMENT),
      ],
    });
    this.polyCompLayout = device.createBindGroupLayout({
      label: 'polylines-comp',
      entries: [{ binding: 0, visibility: GPUShaderStage.FRAGMENT, texture: { sampleType: 'unfilterable-float' } }],
    });
    this.scalarUniform = device.createBuffer({ label: 'sim-sc-u', size: 80, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
    this.surfUniform = device.createBuffer({ label: 'sim-ov-u', size: 48, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
    this.polyView = device.createBuffer({ label: 'poly-view', size: 80, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
    const mesh = buildPolyMesh();
    this.polyMesh = device.createBuffer({ label: 'poly-mesh', size: mesh.byteLength, usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST });
    device.queue.writeBuffer(this.polyMesh, 0, mesh);

    const makeDummy = (label: string, size: number) =>
      device.createBuffer({ label, size, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
    this.volBuf = makeDummy('sim-vol', 16);
    this.partValsBuf = makeDummy('sim-pvals', 16);
    this.masksBuf = makeDummy('sim-masks', 16);
    this.witBuf = makeDummy('sim-wit', 64);
  }

  hasScalar(): boolean {
    return (this.scalarFlags & 1) !== 0;
  }

  hasWitnesses(): boolean {
    return this.witnessCount > 0;
  }

  hasPolylines(): boolean {
    return this.segments.length > 0;
  }

  hasPostOverlay(): boolean {
    return this.hasWitnesses() || this.hasPolylines();
  }

  isActive(): boolean {
    return this.hasScalar() || this.hasPostOverlay() || this.vectors.length > 0;
  }

  setPartPaths(paths: string[]): void {
    this.partPaths = paths;
    if (this.overlays.length > 0) this.dirtyGpu = true;
  }

  setOverlays(overlays: readonly SimOverlay[], onReady: () => void): void {
    this.overlays = overlays.map((o) => ({ ...o }));
    this.dirtyGpu = true;
    this.rebuildCpuAndBuffers();
    if (this.isActive()) this.ensurePipes(onReady);
  }

  setFocusedWitness(focused: [string, string] | null, onReady: () => void): void {
    this.focusedWitness = focused;
    this.dirtyGpu = true;
    this.rebuildCpuAndBuffers();
    if (this.isActive()) this.ensurePipes(onReady);
  }

  invalidateScene(): void {
    this.scalarGroup = null;
    this.surfGroup = null;
    this.polyGroup = null;
    this.boundGbuf = null;
    this.boundVeilBuf = null;
    this.boundImageBuf = null;
  }

  destroy(): void {
    this.destroyed = true;
    this.scalarUniform.destroy();
    this.surfUniform.destroy();
    this.polyView.destroy();
    this.polyMesh.destroy();
    this.volBuf.destroy();
    this.partValsBuf.destroy();
    this.masksBuf.destroy();
    this.witBuf.destroy();
    this.prevSumBuf?.destroy();
    this.polyInstBuf?.destroy();
    this.polyDepthTex?.destroy();
    this.polyMsaaTex?.destroy();
    this.polyResolveTex?.destroy();
  }

  private ensurePipes(onReady: () => void): void {
    if ((this.scalarPipe && this.surfPipe && this.polyPipes) || this.loading || this.destroyed) return;
    this.loading = true;
    const scalarMod = this.device.createShaderModule({ label: 'sim-scalar', code: simScalarWgsl });
    const surfMod = this.device.createShaderModule({ label: 'sim-overlay', code: simOverlayWgsl });
    const polyMod = this.device.createShaderModule({ label: 'polylines', code: polylinesWgsl });
    const polyCompMod = this.device.createShaderModule({
      label: 'polylines-comp',
      code: `@group(0) @binding(0) var poly_tex: texture_2d<f32>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  let x = select(-1.0, 3.0, i == 1u);
  let y = select(-1.0, 3.0, i == 2u);
  return vec4f(x, y, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  return textureLoad(poly_tex, vec2i(pos.xy), 0);
}`,
    });
    const scalarPl = this.device.createPipelineLayout({ label: 'sim-scalar', bindGroupLayouts: [this.scalarLayout] });
    const surfPl = this.device.createPipelineLayout({ label: 'sim-overlay', bindGroupLayouts: [this.surfLayout] });
    const polyPl = this.device.createPipelineLayout({ label: 'polylines', bindGroupLayouts: [this.polyLayout] });
    const polyCompPl = this.device.createPipelineLayout({ label: 'polylines-comp', bindGroupLayouts: [this.polyCompLayout] });
    const polyBufs: GPUVertexBufferLayout[] = [
      { arrayStride: 16, stepMode: 'vertex', attributes: [{ format: 'float32x4', offset: 0, shaderLocation: 0 }] },
      {
        arrayStride: POLY_INST_BYTES,
        stepMode: 'instance',
        attributes: [
          { format: 'float32x4', offset: 0, shaderLocation: 1 },
          { format: 'float32x4', offset: 16, shaderLocation: 2 },
          { format: 'float32x4', offset: 32, shaderLocation: 3 },
          { format: 'float32x4', offset: 48, shaderLocation: 4 },
        ],
      },
    ];
    const alphaBlend: GPUBlendState = {
      color: { srcFactor: 'src-alpha', dstFactor: 'one-minus-src-alpha', operation: 'add' },
      alpha: { srcFactor: 'one', dstFactor: 'one-minus-src-alpha', operation: 'add' },
    };
    const premulBlend: GPUBlendState = {
      color: { srcFactor: 'one', dstFactor: 'one-minus-src-alpha', operation: 'add' },
      alpha: { srcFactor: 'one', dstFactor: 'one-minus-src-alpha', operation: 'add' },
    };

    Promise.all([
      this.device.createComputePipelineAsync({
        label: 'sim-scalar',
        layout: scalarPl,
        compute: { module: scalarMod, entryPoint: 'cs' },
      }),
      this.device.createRenderPipelineAsync({
        label: 'sim-overlay',
        layout: surfPl,
        vertex: { module: surfMod, entryPoint: 'vs' },
        fragment: { module: surfMod, entryPoint: 'fs', targets: [{ format: 'rgba8unorm', blend: alphaBlend }] },
        primitive: { topology: 'triangle-list' },
      }),
      this.device.createRenderPipelineAsync({
        label: 'polylines-depth',
        layout: polyPl,
        vertex: { module: polyMod, entryPoint: 'vs', buffers: polyBufs },
        fragment: { module: polyMod, entryPoint: 'fs', targets: [{ format: 'rgba8unorm', writeMask: 0 }] },
        primitive: { topology: 'triangle-list', cullMode: 'back' },
        depthStencil: { format: 'depth32float', depthWriteEnabled: true, depthCompare: 'greater' },
        multisample: { count: 4 },
      }),
      this.device.createRenderPipelineAsync({
        label: 'polylines-color',
        layout: polyPl,
        vertex: { module: polyMod, entryPoint: 'vs', buffers: polyBufs },
        fragment: { module: polyMod, entryPoint: 'fs', targets: [{ format: 'rgba8unorm' }] },
        primitive: { topology: 'triangle-list', cullMode: 'back' },
        depthStencil: { format: 'depth32float', depthWriteEnabled: false, depthCompare: 'equal' },
        multisample: { count: 4 },
      }),
      this.device.createRenderPipelineAsync({
        label: 'polylines-comp',
        layout: polyCompPl,
        vertex: { module: polyCompMod, entryPoint: 'vs' },
        fragment: { module: polyCompMod, entryPoint: 'fs', targets: [{ format: 'rgba8unorm', blend: premulBlend }] },
        primitive: { topology: 'triangle-list' },
      }),
    ])
      .then(([scalar, surf, pDepth, pColor, pComp]) => {
        this.loading = false;
        if (this.destroyed) return;
        this.scalarPipe = scalar;
        this.surfPipe = surf;
        this.polyPipes = [pDepth, pColor, pComp];
        onReady();
      })
      .catch(() => {
        this.loading = false;
      });
  }

  private uploadU32(old: GPUBuffer, label: string, data: Uint32Array): GPUBuffer {
    old.destroy();
    const byteLen = Math.max(16, data.byteLength);
    const buf = this.device.createBuffer({ label, size: byteLen, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
    this.device.queue.writeBuffer(buf, 0, data.buffer, data.byteOffset, data.byteLength);
    return buf;
  }

  private rebuildCpuAndBuffers(): void {
    this.dirtyGpu = false;
    this.activeScalar = null;
    this.scalarFlags = 0;
    this.scalarOrigin = [0, 0, 0];
    this.scalarStep = [1, 1, 1];
    this.scalarDims = [0, 0, 0];
    this.segments = [];
    this.vectors = [];

    const nParts = this.partPaths.length;
    const maskWords = Math.max(1, Math.ceil(nParts / 32));
    this.maskWords = maskWords;
    this.partValsLen = nParts;

    for (const ov of this.overlays) {
      if (ov.visible === false) continue;
      if (ov.scalar) this.activeScalar = { title: ov.title, scalar: ov.scalar };
    }

    const masks: number[] = new Array(maskWords).fill(0);
    let volU32 = new Uint32Array([0x7fc00000, 0x7fc00000, 0x7fc00000, 0x7fc00000]);
    const partF32 = new Float32Array(Math.max(1, nParts));
    partF32.fill(NaN);

    if (this.activeScalar) {
      const s = this.activeScalar.scalar;
      let flags = 1;
      if (s.volume && s.volume.dims.every((d) => d > 0) && s.volume.values.length > 0) {
        flags |= 2;
        this.scalarOrigin = s.volume.origin_mm;
        this.scalarStep = s.volume.step_mm;
        this.scalarDims = s.volume.dims;
        const f32 =
          s.volume.values instanceof Float32Array && s.volume.values.buffer instanceof ArrayBuffer
            ? s.volume.values
            : new Float32Array(s.volume.values);
        volU32 = new Uint32Array(f32.buffer as ArrayBuffer, f32.byteOffset, f32.length);
      }
      if (s.part_values && Object.keys(s.part_values).length > 0 && nParts > 0) {
        flags |= 4;
        const entries = Object.entries(s.part_values);
        for (let i = 0; i < nParts; i++) {
          const path = this.partPaths[i];
          // (Its own keys alone: a part named `constructor` or `toString` is no inherited function's.)
          if (Object.hasOwn(s.part_values, path)) {
            partF32[i] = s.part_values[path];
          } else {
            const found = entries.find(([k]) => pathMatches(path, k));
            if (found) partF32[i] = found[1];
          }
        }
      }
      if (s.part_filter && s.part_filter.length > 0 && nParts > 0) {
        flags |= 8;
        for (let i = 0; i < nParts; i++) {
          if (s.part_filter.some((q) => pathMatches(this.partPaths[i], q))) {
            masks[i >>> 5] |= 1 << (i & 31);
          }
        }
      }
      if (s.fluid) {
        flags |= 16;
      }
      this.scalarFlags = flags;
    }

    const witRecords: number[] = [];
    let polyIdx = 0;
    for (const ov of this.overlays) {
      if (ov.visible === false) continue;
      const ovIsFluid = Boolean(ov.scalar?.fluid);
      for (const v of ov.vectors ?? []) {
        this.vectors.push({
          from: [v.origin_mm[0], v.origin_mm[1], v.origin_mm[2]],
          to: [v.origin_mm[0] + v.vector_mm[0], v.origin_mm[1] + v.vector_mm[1], v.origin_mm[2] + v.vector_mm[2]],
          color: v.color,
        });
      }
      for (const p of ov.polylines ?? []) {
        if (!p.points_mm || p.points_mm.length < 2) continue;
        const useVals = Boolean(p.values && p.values.length === p.points_mm.length);
        const cmap = p.colormap ?? 'viridis';
        const pMin = p.min ?? 0;
        const pMax = p.max ?? 1;
        const center = cmap === 'coolwarm' && pMin < 0 && pMax > 0 ? 0 : 0.5 * (pMin + pMax);
        const pColor = p.color ?? [0.106, 0.478, 0.620];
        const pFlags = (p.directed ? 1 : 0) | (p.animated ? 2 : 0);
        const rad = Math.max(0.05, p.radius_mm ?? 0.4);
        const pitch = Math.max(rad * 34, 4.2);
        let arc = ((polyIdx * 0.61803399) % 1) * pitch;
        polyIdx++;
        for (let i = 0; i + 1 < p.points_mm.length; i++) {
          const a = p.points_mm[i];
          const b = p.points_mm[i + 1];
          const d = Math.hypot(b[0] - a[0], b[1] - a[1], b[2] - a[2]);
          if (!(d > 1e-6 && Number.isFinite(d))) continue;
          const c0 = useVals ? colormapSrgb(cmap, normalizeScalar(p.values![i], pMin, pMax, cmap, center)) : pColor;
          const c1 = useVals ? colormapSrgb(cmap, normalizeScalar(p.values![i + 1], pMin, pMax, cmap, center)) : pColor;
          this.segments.push({ a, b, c0, c1, radius: rad, s0: arc, s1: arc + d, flags: pFlags });
          arc += d;
        }
      }
      for (const w of ov.witnesses ?? []) {
        const isSeg = w.geometry.kind === 'segment';
        const a = w.geometry.kind === 'segment' ? w.geometry.a_mm : w.geometry.at_mm;
        const b = w.geometry.kind === 'segment' ? w.geometry.b_mm : w.geometry.at_mm;
        const focused = this.focusedWitness !== null && this.focusedWitness[0] === ov.id && this.focusedWitness[1] === w.id;
        let maskOff = NO_MASK;
        if (w.parts && w.parts.length > 0 && nParts > 0) {
          maskOff = masks.length;
          const slice = new Array(maskWords).fill(0);
          for (let i = 0; i < nParts; i++) {
            if (w.parts.some((q) => pathMatches(this.partPaths[i], q))) {
              slice[i >>> 5] |= 1 << (i & 31);
            }
          }
          masks.push(...slice);
        }
        const col: [number, number, number] = ovIsFluid && w.severity === 'info' ? [0.96, 0.97, 0.99] : severitySrgb(w.severity);
        witRecords.push(
          a[0], a[1], a[2], Math.max(0.25, w.radius_mm),
          b[0], b[1], b[2], isSeg ? 1 : 0,
          col[0], col[1], col[2], focused ? 0.44 : 0.28,
          severityId(w.severity), maskOff, focused ? 1 : 0, 0,
        );
        if (isSeg) {
          const d = Math.hypot(b[0] - a[0], b[1] - a[1], b[2] - a[2]);
          if (d > 1e-4 && Number.isFinite(d)) {
            const rad = Math.min(Math.max(0.08, w.radius_mm * 0.12), Math.min(0.30, Math.max(0.08, d * 0.14)));
            this.segments.push({ a, b, c0: col, c1: col, radius: rad, s0: 0, s1: d, flags: 0 });
          }
        }
      }
    }

    this.witnessCount = witRecords.length / 16;
    const witBufData = new ArrayBuffer(Math.max(1, this.witnessCount) * 64);
    const witF = new Float32Array(witBufData);
    const witU = new Uint32Array(witBufData);
    for (let k = 0; k < this.witnessCount; k++) {
      const base = k * 16;
      for (let j = 0; j < 12; j++) witF[base + j] = witRecords[base + j];
      for (let j = 12; j < 16; j++) witU[base + j] = witRecords[base + j] >>> 0;
    }

    this.volBuf = this.uploadU32(this.volBuf, 'sim-vol', volU32);
    this.partValsBuf = this.uploadU32(this.partValsBuf, 'sim-pvals', new Uint32Array(partF32.buffer));
    this.masksBuf = this.uploadU32(this.masksBuf, 'sim-masks', new Uint32Array(masks));
    this.witBuf = this.uploadU32(this.witBuf, 'sim-wit', new Uint32Array(witBufData));
    this.scalarGroup = null;
    this.surfGroup = null;
  }

  encodeScalar(
    enc: GPUCommandEncoder,
    camBuf: GPUBuffer,
    litBuf: GPUBuffer,
    gbuf: GPUBuffer,
    veilBuf: GPUBuffer,
    imageBuf: GPUBuffer,
    roomPixels: number,
    srcW: number,
    srcH: number,
  ): void {
    if (this.dirtyGpu) this.rebuildCpuAndBuffers();
    if (!this.hasScalar() || !this.scalarPipe || !this.activeScalar) return;
    if (!this.prevSumBuf || this.prevSumPixels < roomPixels) {
      this.prevSumBuf?.destroy();
      this.prevSumPixels = Math.max(1, roomPixels);
      this.prevSumBuf = this.device.createBuffer({
        label: 'sim-prev-sum',
        size: this.prevSumPixels * 16,
        usage: GPUBufferUsage.STORAGE,
      });
      this.scalarGroup = null;
    }
    if (this.boundGbuf !== gbuf || this.boundVeilBuf !== veilBuf) {
      this.scalarGroup = null;
      this.surfGroup = null;
      this.polyGroup = null;
      this.boundGbuf = gbuf;
      this.boundVeilBuf = veilBuf;
    }
    if (this.boundImageBuf !== imageBuf) {
      this.scalarGroup = null;
      this.boundImageBuf = imageBuf;
    }
    if (!this.scalarGroup) {
      this.scalarGroup = this.device.createBindGroup({
        label: 'sim-scalar',
        layout: this.scalarLayout,
        entries: [
          { binding: 0, resource: { buffer: this.scalarUniform } },
          { binding: 1, resource: { buffer: camBuf } },
          { binding: 2, resource: { buffer: litBuf } },
          { binding: 3, resource: { buffer: gbuf } },
          { binding: 4, resource: { buffer: this.volBuf } },
          { binding: 5, resource: { buffer: this.partValsBuf } },
          { binding: 6, resource: { buffer: this.masksBuf } },
          { binding: 7, resource: { buffer: imageBuf } },
          { binding: 8, resource: { buffer: this.prevSumBuf } },
          { binding: 9, resource: { buffer: veilBuf } },
        ],
      });
    }
    const s = this.activeScalar.scalar;
    const ub = new ArrayBuffer(80);
    const uf = new Float32Array(ub);
    const uu = new Uint32Array(ub);
    uf[0] = this.scalarOrigin[0]; uf[1] = this.scalarOrigin[1]; uf[2] = this.scalarOrigin[2]; uf[3] = s.min;
    uf[4] = this.scalarStep[0]; uf[5] = this.scalarStep[1]; uf[6] = this.scalarStep[2]; uf[7] = s.max;
    uu[8] = this.scalarDims[0]; uu[9] = this.scalarDims[1]; uu[10] = this.scalarDims[2]; uu[11] = this.scalarFlags;
    uu[12] = colormapId(s.colormap); uu[13] = roomPixels; uu[14] = this.maskWords; uu[15] = this.partValsLen;
    uf[16] = Math.min(1, Math.max(0, s.opacity ?? 1)); uf[17] = effectiveCenter(s); uf[18] = 0; uf[19] = 0;
    this.device.queue.writeBuffer(this.scalarUniform, 0, ub);

    const cp = enc.beginComputePass({ label: 'sim-scalar' });
    cp.setPipeline(this.scalarPipe);
    cp.setBindGroup(0, this.scalarGroup);
    cp.dispatchWorkgroups(Math.ceil(srcW / 8), Math.ceil(srcH / 8), 1);
    cp.end();
  }

  encode(
    enc: GPUCommandEncoder,
    dispTex: GPUTexture,
    dispTexSize: [number, number],
    tw: number,
    th: number,
    camBuf: GPUBuffer,
    litBuf: GPUBuffer,
    gbuf: GPUBuffer,
    veilBuf: GPUBuffer,
    eye: [number, number, number],
    r: [number, number, number],
    u: [number, number, number],
    f0: [number, number, number],
    lensScale: number,
    aspect: number,
    srcW: number,
    srcH: number,
    jx: number,
    jy: number,
    darkStudio: boolean,
    timeS: number,
    orthoDistance = 0,
  ): void {
    if (this.dirtyGpu) this.rebuildCpuAndBuffers();
    if (!this.hasPostOverlay()) return;
    if (this.boundGbuf !== gbuf || this.boundVeilBuf !== veilBuf) {
      this.scalarGroup = null;
      this.surfGroup = null;
      this.polyGroup = null;
      this.boundGbuf = gbuf;
      this.boundVeilBuf = veilBuf;
    }

    if (this.segments.length > 0 && this.polyPipes) {
      const [texW, texH] = dispTexSize;
      if (
        !this.polyDepthTex ||
        !this.polyMsaaTex ||
        !this.polyResolveTex ||
        this.polyDepthSize[0] !== texW ||
        this.polyDepthSize[1] !== texH
      ) {
        this.polyDepthTex?.destroy();
        this.polyMsaaTex?.destroy();
        this.polyResolveTex?.destroy();
        this.polyDepthTex = this.device.createTexture({
          label: 'poly-depth',
          size: [texW, texH, 1],
          sampleCount: 4,
          format: 'depth32float',
          usage: GPUTextureUsage.RENDER_ATTACHMENT,
        });
        this.polyMsaaTex = this.device.createTexture({
          label: 'poly-msaa',
          size: [texW, texH, 1],
          sampleCount: 4,
          format: 'rgba8unorm',
          usage: GPUTextureUsage.RENDER_ATTACHMENT,
        });
        this.polyResolveTex = this.device.createTexture({
          label: 'poly-resolve',
          size: [texW, texH, 1],
          format: 'rgba8unorm',
          usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING,
        });
        this.polyCompGroup = this.device.createBindGroup({
          label: 'polylines-comp',
          layout: this.polyCompLayout,
          entries: [{ binding: 0, resource: this.polyResolveTex.createView() }],
        });
        this.polyDepthSize = [texW, texH];
      }
      if (!this.polyGroup) {
        this.polyGroup = this.device.createBindGroup({
          label: 'polylines',
          layout: this.polyLayout,
          entries: [
            { binding: 0, resource: { buffer: this.polyView } },
            { binding: 1, resource: { buffer: gbuf } },
            { binding: 2, resource: { buffer: litBuf } },
            { binding: 3, resource: { buffer: veilBuf } },
          ],
        });
      }
      const needBytes = this.segments.length * POLY_INST_BYTES;
      if (!this.polyInstBuf || needBytes > this.polyInstCap) {
        this.polyInstCap = Math.max(needBytes * 2, 1024);
        this.polyInstBuf?.destroy();
        this.polyInstBuf = this.device.createBuffer({ label: 'poly-insts', size: this.polyInstCap, usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST });
      }
      const instF = new Float32Array(this.segments.length * 16);
      for (let i = 0; i < this.segments.length; i++) {
        const s = this.segments[i];
        const b = i * 16;
        instF[b] = s.a[0] - eye[0]; instF[b + 1] = s.a[1] - eye[1]; instF[b + 2] = s.a[2] - eye[2]; instF[b + 3] = s.radius;
        instF[b + 4] = s.b[0] - eye[0]; instF[b + 5] = s.b[1] - eye[1]; instF[b + 6] = s.b[2] - eye[2]; instF[b + 7] = s.s0;
        instF[b + 8] = s.c0[0]; instF[b + 9] = s.c0[1]; instF[b + 10] = s.c0[2]; instF[b + 11] = s.s1;
        instF[b + 12] = s.c1[0]; instF[b + 13] = s.c1[1]; instF[b + 14] = s.c1[2]; instF[b + 15] = s.flags;
      }
      this.device.queue.writeBuffer(this.polyInstBuf, 0, instF);
      this.device.queue.writeBuffer(
        this.polyView,
        0,
        new Float32Array([
          tw, th, orthoDistance, 1e-3,
          r[0], r[1], r[2], aspect * lensScale,
          u[0], u[1], u[2], lensScale,
          f0[0], f0[1], f0[2], timeS,
          jx, jy, srcW, srcH,
        ]),
      );
      const rp = enc.beginRenderPass({
        label: 'polylines',
        colorAttachments: [{
          view: this.polyMsaaTex.createView(),
          resolveTarget: this.polyResolveTex.createView(),
          loadOp: 'clear',
          clearValue: { r: 0, g: 0, b: 0, a: 0 },
          storeOp: 'discard',
        }],
        depthStencilAttachment: { view: this.polyDepthTex.createView(), depthLoadOp: 'clear', depthClearValue: 0, depthStoreOp: 'discard' },
      });
      rp.setViewport(0, 0, tw, th, 0, 1);
      rp.setBindGroup(0, this.polyGroup);
      rp.setVertexBuffer(0, this.polyMesh);
      rp.setVertexBuffer(1, this.polyInstBuf, 0, needBytes);
      rp.setPipeline(this.polyPipes[0]);
      rp.draw(this.polyVerts, this.segments.length);
      rp.setPipeline(this.polyPipes[1]);
      rp.draw(this.polyVerts, this.segments.length);
      rp.end();

      if (this.polyCompGroup) {
        const comp = enc.beginRenderPass({
          label: 'polylines-comp',
          colorAttachments: [{ view: dispTex.createView(), loadOp: 'load', storeOp: 'store' }],
        });
        comp.setViewport(0, 0, tw, th, 0, 1);
        comp.setScissorRect(0, 0, tw, th);
        comp.setPipeline(this.polyPipes[2]);
        comp.setBindGroup(0, this.polyCompGroup);
        comp.draw(3);
        comp.end();
      }
    }

    // Draw screen-space witness reticles AFTER 3D polylines so streamlines never occlude reticles.
    if (this.hasWitnesses() && this.surfPipe) {
      if (!this.surfGroup) {
        this.surfGroup = this.device.createBindGroup({
          label: 'sim-overlay',
          layout: this.surfLayout,
          entries: [
            { binding: 0, resource: { buffer: this.surfUniform } },
            { binding: 1, resource: { buffer: camBuf } },
            { binding: 2, resource: { buffer: gbuf } },
            { binding: 3, resource: { buffer: this.witBuf } },
          ],
        });
      }
      const ub = new ArrayBuffer(48);
      const uf = new Float32Array(ub);
      const uu = new Uint32Array(ub);
      uf[0] = tw; uf[1] = th; uf[2] = 0; uf[3] = darkStudio ? 1 : 0;
      uf[4] = jx; uf[5] = jy; uf[6] = 0; uf[7] = 0;
      uu[8] = this.witnessCount; uu[9] = 0; uu[10] = 0; uu[11] = 0;
      this.device.queue.writeBuffer(this.surfUniform, 0, ub);

      const rp = enc.beginRenderPass({
        label: 'sim-overlay',
        colorAttachments: [{ view: dispTex.createView(), loadOp: 'load', storeOp: 'store' }],
      });
      rp.setViewport(0, 0, tw, th, 0, 1);
      rp.setPipeline(this.surfPipe);
      rp.setBindGroup(0, this.surfGroup);
      rp.draw(3);
      rp.end();
    }
  }
}
