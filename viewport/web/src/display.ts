// The display: the composite's TSR target (`display-out`) and its ping-pong history (display.wgsl),
// a settled picture's native-resolution tiles (`hi-res-out`), and the blit of either to the canvas
// (blit.wgsl), with their uniforms.

import type { V3 } from './nav';
import type { PipelineCache } from './pipelines';
import displayWgsl from './display.wgsl?raw';
import blitWgsl from './blit.wgsl?raw';

const DISP_UNIFORM_BYTES = 176;
/** blit.wgsl's `Blit`: the active sub-rect's UV scale and safe edge, a texel, the RCAS strength. */
export const BLIT_UNIFORM_BYTES = 32;
/** Each native tile's border drawn past it (so its edge pixels filter as the picture's), and its most pixels. */
const HI_RES_GUTTER = 2;
const HI_RES_TILE_MAX_PX = 2_048_000;

/** The composite's pipeline (display.wgsl) and the blit's to a `format` canvas (blit.wgsl), each begun when called. */
export function displayPipelines(device: GPUDevice, cache: PipelineCache, format: GPUTextureFormat) {
  const blitMod = cache.module('blit', blitWgsl);
  return {
    composite: () =>
      device.createComputePipelineAsync({
        label: 'display-composite',
        layout: 'auto',
        compute: { module: cache.module('display', displayWgsl), entryPoint: 'composite' },
      }),
    blit: () =>
      device.createRenderPipelineAsync({
        label: 'display-blit',
        layout: 'auto',
        vertex: { module: blitMod, entryPoint: 'vs' },
        fragment: { module: blitMod, entryPoint: 'fs', targets: [{ format }] },
        primitive: { topology: 'triangle-list' },
      }),
  };
}

/** A native tile: its pixels of the canvas, and the rect drawn for them (`ox`, `oy`, `tw` x `th`, with its gutter). */
export interface HiResTile {
  x0: number;
  y0: number;
  w: number;
  h: number;
  ox: number;
  oy: number;
  tw: number;
  th: number;
  last: boolean;
}

/** A `cw` x `ch` canvas cut into tiles of at most `maxRenderPx` pixels with their gutters, in rows. */
export function planHiResTiles(cw: number, ch: number, maxRenderPx: number): Array<{ x0: number; y0: number; w: number; h: number }> {
  const maxTilePx = Math.min(HI_RES_TILE_MAX_PX, maxRenderPx);
  let cols = 1;
  let rows = 1;
  while (
    (Math.ceil(cw / cols) + 2 * HI_RES_GUTTER) * (Math.ceil(ch / rows) + 2 * HI_RES_GUTTER) > maxTilePx
  ) {
    if (cw / cols >= ch / rows) cols++;
    else rows++;
  }
  const tiles: Array<{ x0: number; y0: number; w: number; h: number }> = [];
  for (let r = 0; r < rows; r++) {
    const y0 = Math.floor((r * ch) / rows);
    const y1 = Math.floor(((r + 1) * ch) / rows);
    for (let c = 0; c < cols; c++) {
      const x0 = Math.floor((c * cw) / cols);
      const x1 = Math.floor(((c + 1) * cw) / cols);
      tiles.push({ x0, y0, w: x1 - x0, h: y1 - y0 });
    }
  }
  return tiles;
}

/** Tile `t` of a `cw` x `ch` canvas with its gutter (`last`: the picture's last). */
export function hiResTileOf(t: { x0: number; y0: number; w: number; h: number }, cw: number, ch: number, last: boolean): HiResTile {
  const ox = Math.max(0, t.x0 - HI_RES_GUTTER);
  const oy = Math.max(0, t.y0 - HI_RES_GUTTER);
  const ex = Math.min(cw, t.x0 + t.w + HI_RES_GUTTER);
  const ey = Math.min(ch, t.y0 + t.h + HI_RES_GUTTER);
  return { x0: t.x0, y0: t.y0, w: t.w, h: t.h, ox, oy, tw: ex - ox, th: ey - oy, last };
}

/** The frame's buffers the composite reads (`display.wgsl`): null till made. */
export interface DisplaySources {
  imageBuf: GPUBuffer | null;
  gbuf: GPUBuffer | null;
  veilBuf: GPUBuffer | null;
  selectedBuf: GPUBuffer | null;
  motionBuf: GPUBuffer;
}

/** A camera as the composite reprojects by: its eye, axes and lens. */
export interface DisplayCam {
  eye: V3;
  r: V3;
  u: V3;
  f0: V3;
  scale: number;
  aspect: number;
}

/** What one composite draws (`DisplayTargets.writeDisplay`): display.wgsl's `Disp`. */
export interface DisplayFrame {
  /** The picture drawn, and the target's rect it is composited into. */
  srcW: number;
  srcH: number;
  dstW: number;
  dstH: number;
  /** display.wgsl's `FLAG_*`. */
  flags: number;
  selectedInst: number;
  selectedCount: number;
  cam: DisplayCam;
  /** The history's camera (null: none, the frame's own). */
  prev: DisplayCam | null;
  floorZ: number;
  sceneEps: number;
  jx: number;
  jy: number;
  /** The target texture's size. */
  texW: number;
  texH: number;
  /** `sum`'s offset in `image` (lit/shade.wgsl `//W:`). */
  sumAt: number;
  /** A native tile's origin and gutter, packed 16 + 16 bits. */
  tile0?: number;
  tile1?: number;
}

export class DisplayTargets {
  dispTex: GPUTexture | null = null;
  histTex: [GPUTexture, GPUTexture] | null = null;
  /** What surface each history texel holds (display.wgsl `pack_meta`): `r32uint`, 4 B/px, read and written in turn. */
  histMeta: [GPUTexture, GPUTexture] | null = null;
  dispTexSize: [number, number] = [0, 0];
  /** The composite reading history 0 (writing 1), and the reverse. */
  dispGroups: [GPUBindGroup, GPUBindGroup] | null = null;
  blitGroup: GPUBindGroup | null = null;
  /** The blit of each history texture (display.wgsl): a picture with nothing over it is shown from its history. */
  histBlitGroups: [GPUBindGroup, GPUBindGroup] | null = null;
  /** The texture the canvas was last drawn from (a snapshot reads it back). */
  shownTex: GPUTexture | null = null;
  // Lazy native HiDPI / 5K progressive tiled crisp snap-back target (allocated only when canvas > maxRenderPixels).
  hiResTex: GPUTexture | null = null;
  hiResTexSize: [number, number] = [0, 0];
  hiResBlitGroup: GPUBindGroup | null = null;
  hiResDispGroup: GPUBindGroup | null = null;
  readonly dispUniform: GPUBuffer;
  readonly blitUniform: GPUBuffer;
  private blitSamp: GPUSampler;
  /** display.wgsl's `composite` (compute, 0 storage writes in a fragment), here once `made` is. */
  dispPipe!: GPUComputePipeline;
  readonly made: Promise<void>;

  constructor(
    private device: GPUDevice,
    private context: GPUCanvasContext,
    composite: GPUComputePipeline | Promise<GPUComputePipeline>,
    /** blit.wgsl's. */
    readonly blitPipe: GPURenderPipeline,
    /** Destroys a resource once the frames on the GPU are done with it. */
    private retire: (res: { destroy(): void } | null | undefined) => void,
  ) {
    this.made = Promise.resolve(composite).then((pipe) => void (this.dispPipe = pipe));
    this.made.catch(() => {});
    this.dispUniform = device.createBuffer({ label: 'disp', size: DISP_UNIFORM_BYTES, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
    this.blitUniform = device.createBuffer({ label: 'blit-uv', size: BLIT_UNIFORM_BYTES, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
    this.blitSamp = device.createSampler({ magFilter: 'linear', minFilter: 'linear' });
  }

  /** The composite's groups on the frame's buffers are made again at the next frame (`all`: and the blit's, nothing shown). */
  unbind(all = false): void {
    this.dispGroups = null;
    this.hiResDispGroup = null;
    if (all) {
      this.blitGroup = null;
      this.histBlitGroups = null;
      this.shownTex = null;
    }
  }

  /** The native tiles' target, dropped (`retire`). */
  dropHiRes(): void {
    this.retire(this.hiResTex);
    this.hiResTex = null;
    this.hiResTexSize = [0, 0];
    this.hiResBlitGroup = null;
    this.hiResDispGroup = null;
  }

  /** Every target dropped, so no picture of a scene before bleeds into the next. */
  drop(): void {
    this.retire(this.dispTex);
    this.retire(this.hiResTex);
    this.retire(this.histTex?.[0]);
    this.retire(this.histTex?.[1]);
    this.retire(this.histMeta?.[0]);
    this.retire(this.histMeta?.[1]);
    this.dispTex = null;
    this.dispTexSize = [0, 0];
    this.histTex = null;
    this.histMeta = null;
    this.hiResTex = null;
    this.hiResTexSize = [0, 0];
    this.hiResBlitGroup = null;
    this.hiResDispGroup = null;
    this.unbind(true);
  }

  /**
   * The TSR target and its history, grown (never shrunk, within `capPx` pixels) to hold `w` x `h`,
   * its groups on `src`: the rect drawn, within `maxTextureDimension2D`. `resized`: made again, the history lost.
   */
  ensure(w: number, h: number, capPx: number, src: DisplaySources): { size: [number, number]; resized: boolean } {
    const maxDim = this.device.limits.maxTextureDimension2D;
    const needW = Math.max(1, Math.min(w, maxDim));
    const needH = Math.max(1, Math.min(h, maxDim));
    // Grow-only fixed-capacity display + ping-pong TAA history textures:
    // avoids destroying/recreating textures on movingScale transitions.
    if (this.dispTex && this.histTex && this.histMeta && needW <= this.dispTexSize[0] && needH <= this.dispTexSize[1] && this.dispGroups && this.blitGroup) {
      return { size: [needW, needH], resized: false };
    }
    const needResize = !this.dispTex || !this.histTex || !this.histMeta || needW > this.dispTexSize[0] || needH > this.dispTexSize[1];
    let tw = Math.min(maxDim, Math.max(needW, this.dispTexSize[0]));
    let th = Math.min(maxDim, Math.max(needH, this.dispTexSize[1]));
    // Prevent independent max(w) x max(h) growth on extreme aspect swaps (e.g. portrait <-> landscape)
    // from exceeding the quality's display pixels.
    if (tw * th > Math.max(capPx, needW * needH)) {
      tw = needW;
      th = needH;
    }
    if (needResize) {
      this.retire(this.dispTex);
      this.retire(this.hiResTex);
      this.hiResTex = null;
      this.hiResTexSize = [0, 0];
      this.hiResBlitGroup = null;
      this.hiResDispGroup = null;
      this.retire(this.histTex?.[0]);
      this.retire(this.histTex?.[1]);
      this.retire(this.histMeta?.[0]);
      this.retire(this.histMeta?.[1]);
      this.dispTex = this.device.createTexture({
        label: 'display-out',
        size: [tw, th, 1],
        format: 'rgba8unorm',
        usage:
          GPUTextureUsage.STORAGE_BINDING |
          GPUTextureUsage.TEXTURE_BINDING |
          GPUTextureUsage.COPY_SRC |
          GPUTextureUsage.RENDER_ATTACHMENT,
      });
      // (rgba8unorm, as `display-out`: shown and read back as it is when nothing is drawn over it.)
      const histUsage = GPUTextureUsage.STORAGE_BINDING | GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_SRC;
      this.histTex = [
        this.device.createTexture({ label: 'taa-hist-0', size: [tw, th, 1], format: 'rgba8unorm', usage: histUsage }),
        this.device.createTexture({ label: 'taa-hist-1', size: [tw, th, 1], format: 'rgba8unorm', usage: histUsage }),
      ];
      this.shownTex = null;
      // (4 B/px, a texture's tiled layout: a history footprint's 2x2 texels close in memory.)
      const metaUsage = GPUTextureUsage.STORAGE_BINDING | GPUTextureUsage.TEXTURE_BINDING;
      this.histMeta = [
        this.device.createTexture({ label: 'taa-meta-0', size: [tw, th, 1], format: 'r32uint', usage: metaUsage }),
        this.device.createTexture({ label: 'taa-meta-1', size: [tw, th, 1], format: 'r32uint', usage: metaUsage }),
      ];
      this.dispTexSize = [tw, th];
    }
    const outView = this.dispTex!.createView();
    const histViews: [GPUTextureView, GPUTextureView] = [this.histTex![0].createView(), this.histTex![1].createView()];
    const metaViews: [GPUTextureView, GPUTextureView] = [this.histMeta![0].createView(), this.histMeta![1].createView()];
    this.dispGroups = [
      this.dispGroupOf(outView, metaViews[0], metaViews[1], histViews[0], histViews[1], src),
      this.dispGroupOf(outView, metaViews[1], metaViews[0], histViews[1], histViews[0], src),
    ];
    this.blitGroup = this.blitGroupOf(outView);
    this.histBlitGroups = [this.blitGroupOf(histViews[0]), this.blitGroupOf(histViews[1])];
    return { size: [needW, needH], resized: needResize };
  }

  /** The native tiles' `cw` x `ch` target and its groups: false where it cannot be made (yet). */
  ensureHiRes(cw: number, ch: number, src: DisplaySources): boolean {
    const maxDim = this.device.limits.maxTextureDimension2D;
    if (cw > maxDim || ch > maxDim || !src.imageBuf || !src.gbuf || !src.veilBuf || !this.histTex || !this.histMeta || !src.selectedBuf) {
      return false;
    }
    const needResize = !this.hiResTex || this.hiResTexSize[0] !== cw || this.hiResTexSize[1] !== ch;
    if (needResize) {
      this.retire(this.hiResTex);
      this.hiResTex = this.device.createTexture({
        label: 'hi-res-out',
        size: [cw, ch, 1],
        format: 'rgba8unorm',
        usage: GPUTextureUsage.STORAGE_BINDING | GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_SRC,
      });
      this.hiResTexSize = [cw, ch];
      this.hiResBlitGroup = null;
      this.hiResDispGroup = null;
    }
    const view = this.hiResTex!.createView();
    this.hiResBlitGroup ??= this.blitGroupOf(view);
    if (!this.hiResDispGroup) {
      const [m0, m1, h0, h1] = [this.histMeta[0].createView(), this.histMeta[1].createView(), this.histTex[0].createView(), this.histTex[1].createView()];
      this.hiResDispGroup = this.dispGroupOf(view, m0, m1, h0, h1, src);
    }
    return true;
  }

  /** The composite (display.wgsl) into `out`, reading the history `histRead` and its meta, writing the others. */
  private dispGroupOf(
    out: GPUTextureView,
    metaRead: GPUTextureView,
    metaWrite: GPUTextureView,
    histRead: GPUTextureView,
    histWrite: GPUTextureView,
    src: DisplaySources,
  ): GPUBindGroup {
    return this.device.createBindGroup({
      layout: this.dispPipe.getBindGroupLayout(0),
      entries: [
        { binding: 0, resource: { buffer: this.dispUniform } },
        { binding: 1, resource: { buffer: src.imageBuf! } },
        { binding: 2, resource: { buffer: src.gbuf! } },
        { binding: 3, resource: { buffer: src.veilBuf! } },
        { binding: 4, resource: metaRead },
        { binding: 5, resource: metaWrite },
        { binding: 6, resource: histRead },
        { binding: 7, resource: histWrite },
        { binding: 8, resource: out },
        { binding: 9, resource: { buffer: src.selectedBuf! } },
        { binding: 10, resource: { buffer: src.motionBuf } },
        { binding: 11, resource: this.blitSamp },
      ],
    });
  }

  blitGroupOf(view: GPUTextureView): GPUBindGroup {
    return this.device.createBindGroup({
      layout: this.blitPipe.getBindGroupLayout(0),
      entries: [
        { binding: 0, resource: view },
        { binding: 1, resource: this.blitSamp },
        { binding: 2, resource: { buffer: this.blitUniform } },
      ],
    });
  }

  /**
   * The blit's uniform (blit.wgsl `Blit`): `bw` x `bh` of a `texW` x `texH` texture to the canvas,
   * RCAS-sharpened by `rcas`.
   */
  writeBlit(bw: number, bh: number, texW: number, texH: number, rcas: number): void {
    this.device.queue.writeBuffer(
      this.blitUniform,
      0,
      new Float32Array([
        bw / texW,
        bh / texH,
        Math.max(0, (bw - 0.5) / texW),
        Math.max(0, (bh - 0.5) / texH),
        1 / texW,
        1 / texH,
        rcas,
        0,
      ]),
    );
  }

  /** The composite's uniform (display.wgsl `Disp`) for `d`. */
  writeDisplay(d: DisplayFrame): void {
    const { eye, r, u, f0, scale: lensScale, aspect } = d.cam;
    const pCam = d.prev ?? d.cam;
    const buf = new ArrayBuffer(DISP_UNIFORM_BYTES);
    const du = new Uint32Array(buf);
    const di = new Int32Array(buf);
    const df = new Float32Array(buf);
    du[0] = d.srcW;
    du[1] = d.srcH;
    du[2] = d.dstW;
    du[3] = d.dstH;
    di[4] = d.selectedInst | 0;
    du[5] = d.flags | (d.selectedCount > 0 ? 16 : 0);
    du[6] = d.dstW;
    du[7] = d.dstH;
    df.set([r[0], r[1], r[2], aspect * lensScale], 8);
    df.set([u[0], u[1], u[2], lensScale], 12);
    df.set([f0[0], f0[1], f0[2], d.floorZ], 16);
    df.set([eye[0] - pCam.eye[0], eye[1] - pCam.eye[1], eye[2] - pCam.eye[2], d.sceneEps], 20);
    df.set([pCam.r[0], pCam.r[1], pCam.r[2], pCam.aspect * pCam.scale], 24);
    df.set([pCam.u[0], pCam.u[1], pCam.u[2], pCam.scale], 28);
    df.set([pCam.f0[0], pCam.f0[1], pCam.f0[2], eye[2]], 32);
    df.set([d.jx, d.jy, d.dstW / Math.max(d.texW, 1), d.dstH / Math.max(d.texH, 1)], 36);
    du[40] = d.sumAt; // sum_at: lit/shade.wgsl `//W:`
    du[41] = (d.tile0 ?? 0) >>> 0;
    du[42] = (d.tile1 ?? 0) >>> 0;
    this.device.queue.writeBuffer(this.dispUniform, 0, buf);
  }

  /** The blit to the canvas from `group`'s texture (`label`, `timestampWrites`: as the frame's pass is timed). */
  present(enc: GPUCommandEncoder, group: GPUBindGroup, label?: string, timestampWrites?: GPURenderPassTimestampWrites): void {
    const rp = enc.beginRenderPass({
      ...(label ? { label } : {}),
      ...(timestampWrites ? { timestampWrites } : {}),
      colorAttachments: [{
        view: this.context.getCurrentTexture().createView(),
        loadOp: 'clear',
        storeOp: 'store',
        clearValue: { r: 0, g: 0, b: 0, a: 1 },
      }],
    });
    rp.setPipeline(this.blitPipe);
    rp.setBindGroup(0, group);
    rp.draw(3);
    rp.end();
  }

  /**
   * The picture last shown (`shownTex`, else `display-out`), its first `srcW` x `srcH`, as a PNG:
   * Each requested side is clamped to 64–2048 px. With one side specified, preserve
   * the aspect ratio down to a single pixel on the other side.
   */
  async snapshot(srcW: number, srcH: number, options?: { width?: number; height?: number }): Promise<{ pngBase64: string; width: number; height: number }> {
    const bytesPerRow = Math.ceil((srcW * 4) / 256) * 256;
    const staging = this.device.createBuffer({
      label: 'snapshot-readback',
      size: bytesPerRow * srcH,
      usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ,
    });
    try {
      const enc = this.device.createCommandEncoder({ label: 'snapshot-copy' });
      enc.copyTextureToBuffer(
        { texture: this.shownTex ?? this.dispTex!, origin: { x: 0, y: 0, z: 0 } },
        { buffer: staging, bytesPerRow, rowsPerImage: srcH },
        { width: srcW, height: srcH, depthOrArrayLayers: 1 },
      );
      this.device.queue.submit([enc.finish()]);
      await staging.mapAsync(GPUMapMode.READ);
      const mapped = new Uint8Array(staging.getMappedRange());
      const rgba = new Uint8ClampedArray(srcW * srcH * 4);
      for (let y = 0; y < srcH; y++) {
        rgba.set(mapped.subarray(y * bytesPerRow, y * bytesPerRow + srcW * 4), y * srcW * 4);
      }
      // (The history's alpha is its TSR weight, display.wgsl: the picture itself is opaque.)
      for (let k = 3; k < rgba.length; k += 4) rgba[k] = 255;
      staging.unmap();
      return encodePng(rgba, srcW, srcH, options);
    } finally {
      staging.destroy();
    }
  }

  destroy(): void {
    this.dispUniform.destroy();
    this.blitUniform.destroy();
    this.dispTex?.destroy();
    this.hiResTex?.destroy();
    this.hiResTex = null;
    this.hiResTexSize = [0, 0];
    this.hiResBlitGroup = null;
    this.hiResDispGroup = null;
    this.histTex?.[0].destroy();
    this.histTex?.[1].destroy();
    this.histMeta?.[0].destroy();
    this.histMeta?.[1].destroy();
  }
}

export function snapshotSize(srcW: number, srcH: number, options?: { width?: number; height?: number }) {
  const side = (v: number) => Math.max(64, Math.min(2048, Math.round(v)));
  const width = options?.width ? side(options.width) : srcW;
  const height = options?.height ? side(options.height) : srcH;
  if (options?.width && !options.height) return { width, height: Math.max(1, Math.round((width * srcH) / srcW)) };
  if (options?.height && !options.width) return { width: Math.max(1, Math.round((height * srcW) / srcH)), height };
  return { width, height };
}

/** `rgba` (`srcW` x `srcH`) as a PNG, scaled as `DisplayTargets.snapshot` says. */
function encodePng(rgba: Uint8ClampedArray<ArrayBuffer>, srcW: number, srcH: number, options?: { width?: number; height?: number }) {
  const canvasOf = (w: number, h: number) => {
    const c = document.createElement('canvas');
    c.width = w;
    c.height = h;
    return c;
  };
  const srcCanvas = canvasOf(srcW, srcH);
  const srcCtx = srcCanvas.getContext('2d');
  if (!srcCtx) throw new Error('2D canvas context unavailable for snapshot encoding.');
  srcCtx.putImageData(new ImageData(rgba, srcW, srcH), 0, 0);

  const { width: outW, height: outH } = snapshotSize(srcW, srcH, options);
  let targetCanvas = srcCanvas;
  if (outW !== srcW || outH !== srcH) {
    targetCanvas = canvasOf(outW, outH);
    const outCtx = targetCanvas.getContext('2d');
    if (!outCtx) throw new Error('2D canvas context unavailable for snapshot resize.');
    outCtx.drawImage(srcCanvas, 0, 0, outW, outH);
  }
  const dataUrl = targetCanvas.toDataURL('image/png');
  const prefix = 'data:image/png;base64,';
  const pngBase64 = dataUrl.startsWith(prefix) ? dataUrl.slice(prefix.length) : dataUrl;
  return { pngBase64, width: outW, height: outH };
}
