// Lightweight 4x MSAA depth-tested 3D arrows drawn over the display (`display-out`), depth-tested
// against the frame's `gbuf`: the caller's (`WebGpuPlayer.setArrows`) and a sim overlay's vectors.

import type { V3 } from './nav';
import type { PipelineCache } from './pipelines';
import arrowsWgsl from './arrows.wgsl?raw';

export interface OverlayArrow {
  /** World-space tail position in mm. */
  from: V3;
  /** World-space tip position in mm. */
  to: V3;
  /** Optional sRGB color in [0..1] (default amber [1.0, 0.55, 0.12]). */
  color?: [number, number, number];
  /** Optional shaft radius in mm (auto-scaled if omitted). */
  radius?: number;
  /** Optional head length in mm (auto-scaled if omitted). */
  headLength?: number;
  /** Optional head radius in mm (auto-scaled if omitted). */
  headRadius?: number;
}

/** The camera the arrows are drawn from: the picture's (`srcW` x `srcH`, jittered by `jx`, `jy`) into `display-out`. */
export interface ArrowView {
  eye: V3;
  r: V3;
  u: V3;
  f0: V3;
  lensScale: number;
  aspect: number;
  srcW: number;
  srcH: number;
  jx: number;
  jy: number;
}

const ARROW_VIEW_BYTES = 80;
const ARROW_INST_BYTES = 64;
const ARROW_NEAR = 1e-3;
const ARROW_SEGMENTS = 16;
const ARROW_VERTEX_COUNT = ARROW_SEGMENTS * 15;

/** The arrows asked for that can be drawn: finite, longer than 0.1 µm, their colours clamped to [0, 1]. */
export function cleanArrows(arrows: readonly OverlayArrow[]): OverlayArrow[] {
  const clean: OverlayArrow[] = [];
  for (const a of arrows) {
    if (
      !a.from.every(Number.isFinite) ||
      !a.to.every(Number.isFinite) ||
      (a.color && !a.color.every(Number.isFinite))
    ) {
      continue;
    }
    const len = Math.hypot(a.to[0] - a.from[0], a.to[1] - a.from[1], a.to[2] - a.from[2]);
    if (!Number.isFinite(len) || len <= 1e-4) continue;
    clean.push({
      from: [a.from[0], a.from[1], a.from[2]],
      to: [a.to[0], a.to[1], a.to[2]],
      color: a.color
        ? [
            Math.max(0, Math.min(1, a.color[0])),
            Math.max(0, Math.min(1, a.color[1])),
            Math.max(0, Math.min(1, a.color[2])),
          ]
        : undefined,
      radius: a.radius,
      headLength: a.headLength,
      headRadius: a.headRadius,
    });
  }
  return clean;
}

function buildArrowMesh(): Float32Array<ArrayBuffer> {
  const out = new Float32Array(ARROW_VERTEX_COUNT * 4);
  let k = 0;
  const push = (x: number, y: number, ring: number) => {
    out[k++] = x;
    out[k++] = y;
    out[k++] = ring;
    out[k++] = 0;
  };
  for (let i = 0; i < ARROW_SEGMENTS; i++) {
    const a0 = (2 * Math.PI * i) / ARROW_SEGMENTS;
    const a1 = (2 * Math.PI * (i + 1)) / ARROW_SEGMENTS;
    const am = (2 * Math.PI * (i + 0.5)) / ARROW_SEGMENTS;
    const ax = Math.cos(a0), ay = Math.sin(a0);
    const bx = Math.cos(a1), by = Math.sin(a1);
    const mx = Math.cos(am), my = Math.sin(am);
    // Shaft quad (two triangles)
    push(ax, ay, 0); push(bx, by, 0); push(ax, ay, 1);
    push(bx, by, 0); push(bx, by, 1); push(ax, ay, 1);
    // Tail cap
    push(0, 0, 2); push(bx, by, 2); push(ax, ay, 2);
    // Head base cap
    push(0, 0, 3); push(bx, by, 3); push(ax, ay, 3);
    // Head cone
    push(ax, ay, 4); push(bx, by, 4); push(mx, my, 5);
  }
  return out;
}

export class ArrowOverlay {
  /** The caller's arrows (`cleanArrows`), and those drawn: theirs and a sim overlay's vectors (`combine`). */
  explicit: OverlayArrow[] = [];
  all: OverlayArrow[] = [];
  private pipes: [GPURenderPipeline, GPURenderPipeline, GPURenderPipeline] | null = null;
  private loading = false;
  private destroyed = false;
  private layout: GPUBindGroupLayout;
  private compLayout: GPUBindGroupLayout | null = null;
  private compGroup: GPUBindGroup | null = null;
  private viewBuf: GPUBuffer;
  private meshBuf: GPUBuffer;
  private instBuf: GPUBuffer | null = null;
  private instCap = 0;
  /** On the frame's `gbuf`: made again after it is (`unbind`). */
  private group: GPUBindGroup | null = null;
  private depthTex: GPUTexture | null = null;
  private msaaTex: GPUTexture | null = null;
  private resolveTex: GPUTexture | null = null;
  private size: [number, number] = [0, 0];

  constructor(
    private device: GPUDevice,
    private cache: PipelineCache,
    /** Destroys a resource once the frames on the GPU are done with it. */
    private retire: (res: { destroy(): void } | null | undefined) => void,
  ) {
    this.layout = device.createBindGroupLayout({
      label: 'arrows',
      entries: [
        { binding: 0, visibility: GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, buffer: { type: 'uniform' } },
        { binding: 1, visibility: GPUShaderStage.FRAGMENT, buffer: { type: 'read-only-storage' } },
      ],
    });
    this.viewBuf = device.createBuffer({ label: 'arrow-view', size: ARROW_VIEW_BYTES, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
    const meshData = buildArrowMesh();
    this.meshBuf = device.createBuffer({
      label: 'arrow-mesh',
      size: meshData.byteLength,
      usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST,
    });
    device.queue.writeBuffer(this.meshBuf, 0, meshData);
  }

  /** The arrows drawn: the caller's and `vectors`; their pipelines begun where there are any (`onReady` once made). */
  combine(vectors: readonly OverlayArrow[], onReady: () => void): void {
    this.all = [...this.explicit, ...vectors];
    if (this.all.length > 0) this.ensurePipes(onReady);
  }

  /** The `gbuf` was made again: its bind group is, at the next draw. */
  unbind(): void {
    this.group = null;
  }

  /** The arrows' 4x MSAA depth, colour, and composite pipelines (arrows.wgsl), made with the first arrows shown. */
  private ensurePipes(onReady: () => void): void {
    if (this.pipes || this.loading || this.destroyed) return;
    this.loading = true;
    const module = this.cache.module('arrows', arrowsWgsl);
    const compModule = this.cache.module(
      'arrows-comp',
      `@group(0) @binding(0) var arrow_tex: texture_2d<f32>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  let x = select(-1.0, 3.0, i == 1u);
  let y = select(-1.0, 3.0, i == 2u);
  return vec4f(x, y, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  return textureLoad(arrow_tex, vec2i(pos.xy), 0);
}`,
    );
    const layout = this.device.createPipelineLayout({ label: 'arrows', bindGroupLayouts: [this.layout] });
    const compLayout = this.device.createBindGroupLayout({
      label: 'arrows-comp',
      entries: [{ binding: 0, visibility: GPUShaderStage.FRAGMENT, texture: { sampleType: 'float' } }],
    });
    this.compLayout = compLayout;
    const compPipeLayout = this.device.createPipelineLayout({ label: 'arrows-comp', bindGroupLayouts: [compLayout] });
    const buffers: GPUVertexBufferLayout[] = [
      { arrayStride: 16, stepMode: 'vertex', attributes: [{ format: 'float32x4', offset: 0, shaderLocation: 0 }] },
      {
        arrayStride: ARROW_INST_BYTES,
        stepMode: 'instance',
        attributes: [
          { format: 'float32x4', offset: 0, shaderLocation: 1 },
          { format: 'float32x4', offset: 16, shaderLocation: 2 },
          { format: 'float32x4', offset: 32, shaderLocation: 3 },
          { format: 'float32x4', offset: 48, shaderLocation: 4 },
        ],
      },
    ];
    Promise.all([
      this.device.createRenderPipelineAsync({
        label: 'arrows-depth',
        layout,
        vertex: { module, entryPoint: 'vs', buffers },
        fragment: { module, entryPoint: 'fs', targets: [{ format: 'rgba8unorm', writeMask: 0 }] },
        primitive: { topology: 'triangle-list', cullMode: 'back' },
        multisample: { count: 4 },
        depthStencil: { format: 'depth32float', depthWriteEnabled: true, depthCompare: 'greater' },
      }),
      this.device.createRenderPipelineAsync({
        label: 'arrows-color',
        layout,
        vertex: { module, entryPoint: 'vs', buffers },
        fragment: { module, entryPoint: 'fs', targets: [{ format: 'rgba8unorm' }] },
        primitive: { topology: 'triangle-list', cullMode: 'back' },
        multisample: { count: 4 },
        depthStencil: { format: 'depth32float', depthWriteEnabled: false, depthCompare: 'equal' },
      }),
      this.device.createRenderPipelineAsync({
        label: 'arrows-comp',
        layout: compPipeLayout,
        vertex: { module: compModule, entryPoint: 'vs' },
        fragment: {
          module: compModule,
          entryPoint: 'fs',
          targets: [{
            format: 'rgba8unorm',
            blend: {
              color: { srcFactor: 'one', dstFactor: 'one-minus-src-alpha', operation: 'add' },
              alpha: { srcFactor: 'one', dstFactor: 'one-minus-src-alpha', operation: 'add' },
            },
          }],
        },
        primitive: { topology: 'triangle-list' },
      }),
    ])
      .then((pipes) => {
        this.loading = false;
        if (this.destroyed) return;
        this.pipes = pipes;
        if (this.all.length > 0) onReady();
      })
      .catch(() => {
        this.loading = false;
      });
  }

  /** The arrows drawn into the first `tw` x `th` of `dispTex` (`dispTexSize` its texture's) from `v`, depth-tested against `gbuf`. */
  encode(enc: GPUCommandEncoder, dispTex: GPUTexture, dispTexSize: [number, number], gbuf: GPUBuffer, tw: number, th: number, v: ArrowView, orthoDistance = 0): void {
    const { eye, r, u, f0, lensScale, aspect, srcW, srcH, jx, jy } = v;
    const n = this.all.length;
    if (n === 0 || !this.pipes) return;
    const [texW, texH] = dispTexSize;
    if (
      !this.depthTex ||
      !this.msaaTex ||
      !this.resolveTex ||
      this.size[0] !== texW ||
      this.size[1] !== texH
    ) {
      this.retire(this.depthTex);
      this.retire(this.msaaTex);
      this.retire(this.resolveTex);
      this.depthTex = this.device.createTexture({
        label: 'arrow-depth',
        size: [texW, texH, 1],
        sampleCount: 4,
        format: 'depth32float',
        usage: GPUTextureUsage.RENDER_ATTACHMENT,
      });
      this.msaaTex = this.device.createTexture({
        label: 'arrow-msaa',
        size: [texW, texH, 1],
        sampleCount: 4,
        format: 'rgba8unorm',
        usage: GPUTextureUsage.RENDER_ATTACHMENT,
      });
      this.resolveTex = this.device.createTexture({
        label: 'arrow-resolve',
        size: [texW, texH, 1],
        format: 'rgba8unorm',
        usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING,
      });
      this.compGroup = null;
      this.size = [texW, texH];
    }
    if (!this.compGroup && this.compLayout && this.resolveTex) {
      this.compGroup = this.device.createBindGroup({
        label: 'arrows-comp',
        layout: this.compLayout,
        entries: [{ binding: 0, resource: this.resolveTex.createView() }],
      });
    }
    if (!this.group) {
      this.group = this.device.createBindGroup({
        label: 'arrows',
        layout: this.layout,
        entries: [
          { binding: 0, resource: { buffer: this.viewBuf } },
          { binding: 1, resource: { buffer: gbuf } },
        ],
      });
    }
    const needBytes = n * ARROW_INST_BYTES;
    if (!this.instBuf || needBytes > this.instCap) {
      this.instCap = Math.max(needBytes * 2, 1024);
      this.retire(this.instBuf);
      this.instBuf = this.device.createBuffer({
        label: 'arrow-insts',
        size: this.instCap,
        usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST,
      });
    }

    let longest = 0;
    for (const a of this.all) {
      const len = Math.hypot(a.to[0] - a.from[0], a.to[1] - a.from[1], a.to[2] - a.from[2]);
      if (len > longest) longest = len;
    }
    const instData = new Float32Array(n * 16);
    for (let i = 0; i < n; i++) {
      const a = this.all[i];
      const vx = a.to[0] - a.from[0];
      const vy = a.to[1] - a.from[1];
      const vz = a.to[2] - a.from[2];
      const len = Math.hypot(vx, vy, vz);
      const dx = vx / len;
      const dy = vy / len;
      const dz = vz / len;
      const defaultR = Math.min(0.25 * len, Math.max(0.01 * longest, Math.min(0.022 * longest, 0.035 * len)));
      const shaftR = a.radius !== undefined && Number.isFinite(a.radius) && a.radius > 0 ? a.radius : defaultR;
      const headLen =
        a.headLength !== undefined && Number.isFinite(a.headLength) && a.headLength > 0
          ? Math.min(a.headLength, len * 0.9)
          : Math.min(4.5 * shaftR, 0.5 * len);
      const headR =
        a.headRadius !== undefined && Number.isFinite(a.headRadius) && a.headRadius > 0
          ? a.headRadius
          : 2.2 * shaftR;
      const ax = Math.abs(dx), ay = Math.abs(dy), az = Math.abs(dz);
      let ux = 0, uy = 0, uz = 0;
      if (ax <= ay && ax <= az) ux = 1;
      else if (ay <= az) uy = 1;
      else uz = 1;
      const cx = dy * uz - dz * uy;
      const cy = dz * ux - dx * uz;
      const cz = dx * uy - dy * ux;
      const clen = Math.hypot(cx, cy, cz) || 1;
      const col = a.color ?? [1.0, 0.55, 0.12];
      const o = i * 16;
      instData[o + 0] = a.from[0] - eye[0];
      instData[o + 1] = a.from[1] - eye[1];
      instData[o + 2] = a.from[2] - eye[2];
      instData[o + 3] = len;
      instData[o + 4] = dx;
      instData[o + 5] = dy;
      instData[o + 6] = dz;
      instData[o + 7] = shaftR;
      instData[o + 8] = cx / clen;
      instData[o + 9] = cy / clen;
      instData[o + 10] = cz / clen;
      instData[o + 11] = headLen;
      instData[o + 12] = col[0];
      instData[o + 13] = col[1];
      instData[o + 14] = col[2];
      instData[o + 15] = headR;
    }
    this.device.queue.writeBuffer(this.instBuf, 0, instData);

    const viewData = new Float32Array(20);
    viewData.set([tw, th, orthoDistance, ARROW_NEAR], 0);
    viewData.set([r[0], r[1], r[2], aspect * lensScale], 4);
    viewData.set([u[0], u[1], u[2], lensScale], 8);
    viewData.set([f0[0], f0[1], f0[2], 0], 12);
    viewData.set([jx, jy, srcW, srcH], 16);
    this.device.queue.writeBuffer(this.viewBuf, 0, viewData);

    const rp = enc.beginRenderPass({
      label: 'arrows',
      colorAttachments: [{
        view: this.msaaTex!.createView(),
        resolveTarget: this.resolveTex!.createView(),
        loadOp: 'clear',
        clearValue: { r: 0, g: 0, b: 0, a: 0 },
        storeOp: 'discard',
      }],
      depthStencilAttachment: {
        view: this.depthTex.createView(),
        depthLoadOp: 'clear',
        depthStoreOp: 'discard',
        depthClearValue: 0.0,
      },
    });
    rp.setViewport(0, 0, tw, th, 0, 1);
    rp.setScissorRect(0, 0, tw, th);
    rp.setBindGroup(0, this.group);
    rp.setVertexBuffer(0, this.meshBuf);
    rp.setVertexBuffer(1, this.instBuf);
    rp.setPipeline(this.pipes[0]);
    rp.draw(ARROW_VERTEX_COUNT, n);
    rp.setPipeline(this.pipes[1]);
    rp.draw(ARROW_VERTEX_COUNT, n);
    rp.end();

    if (this.compGroup) {
      const comp = enc.beginRenderPass({
        label: 'arrows-comp',
        colorAttachments: [{
          view: dispTex.createView(),
          loadOp: 'load',
          storeOp: 'store',
        }],
      });
      comp.setViewport(0, 0, tw, th, 0, 1);
      comp.setScissorRect(0, 0, tw, th);
      comp.setPipeline(this.pipes[2]);
      comp.setBindGroup(0, this.compGroup);
      comp.draw(3);
      comp.end();
    }
  }

  destroy(): void {
    this.destroyed = true;
    this.viewBuf.destroy();
    this.meshBuf.destroy();
    this.instBuf?.destroy();
    this.depthTex?.destroy();
    this.msaaTex?.destroy();
    this.resolveTex?.destroy();
  }
}
