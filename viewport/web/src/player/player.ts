// Direct TypeScript WebGPU SDF viewport player: loads a scene (load.ts), keeps what the user asks of
// it (camera.ts, parts.ts, quality, overlays) and draws it a frame at a time (`step`, renderer/).
// Drives our shared WGSL shaders with <= 8 storage buffers per stage and 0 fragment storage writes.

import { depthOf, getLensScale, pixelHit, poseAxes, type Pose, type SceneState, type V3 } from '../nav';
import { CLEAR_WGSL, REPROJ_SEED_WGSL, liveWgsl } from '../shaders';
import { STUDIO_PRESETS, StudioEnv } from '../studio';
import { openDevice, probeFma } from '../device';
import { displayPipelines } from '../display';
import { FrameEncoder, SETTLE_DELAY_MS } from '../frame';
import {
  FORMULA_CTL_BYTES,
  FORMULA_ROUNDS,
  GBUF_BYTES,
  LEFT_BYTES,
  VEIL_BYTES,
  packCam,
  packRound,
  readHit,
  rowRuns,
} from '../layout';
import { baseShaders } from '../shader_plan';
import { PipelineCache } from '../pipelines';
import { PlayerScene } from './load';
import {
  AUTO_START,
  AutoQuality,
  parseQualityTier,
  type LegacyQualityTier,
  type QualityTier,
  type ResolvedQualityTier,
} from '../quality';

export interface PickResult {
  instance: number;
  path: string;
  point: V3;
  /** The path still exists after an edit, but the point belongs to the previous picture. */
  fromPreviousScene?: true;
}

/** Visible intervals on the canvas, measured in CSS pixels to each pixel center. */
export interface VisibleRows {
  /** One picture pixel's width and height in CSS pixels: the precision of every x and y here. */
  readonly pixel: readonly [number, number];
  /**
   * Each row read, top to bottom: its centre `y`; the `runs` of pixels showing the instance
   * there, each its first and last pixel's centre `x`; and the first and last pixels showing any
   * part (`scene`), or null. In CSS pixels from the canvas's top left.
   */
  readonly rows: ReadonlyArray<{
    readonly y: number;
    /** False if any ray is unfinished. Only a complete empty row proves absence. */
    readonly complete: boolean;
    readonly runs: ReadonlyArray<readonly [number, number]>;
    readonly scene: readonly [number, number] | null;
  }>;
}

const MAX_VISIBLE_ROWS = 64;

/** A WebGPU viewport of an Ink scene: loads bundles and deltas, and does what the user asks of the picture. */
export class WebGpuPlayer extends PlayerScene {
  /** This player moves parts by `PartOverride.transform` (SE(3) deltas), refitting rather than rebuilding. */
  readonly supportsTransformOverrides = true as const;
  private onErrorCb?: (message: string) => void;

  static async create(
    canvas: HTMLCanvasElement,
    options?: { onError?: (message: string) => void },
  ): Promise<WebGpuPlayer> {
    const { device, context, format } = await openDevice(canvas);
    // (Everything a first picture needs at once; AO's filters and the arrows' pipelines when first asked for.)
    const modules = new Map<string, GPUShaderModule>();
    const cache = new PipelineCache(device, modules);
    const display = displayPipelines(device, cache, format);
    const [fused, studio, seedPipe, dispPipe, blitPipe] = await Promise.all([
      probeFma(device),
      StudioEnv.create(device, 0),
      device.createComputePipelineAsync({
        label: 'reproj-seed',
        layout: 'auto',
        compute: { module: cache.module('reproj-seed', REPROJ_SEED_WGSL), entryPoint: 'seed' },
      }),
      display.composite(),
      display.blit(),
      // Scene-independent clear passes overlap with StudioEnv + probeFma so first loadBundle hits cache.
      ...(['clear_frame', 'clear_left', 'clear_fatom', 'clear_painted'] as const).map((entry) =>
        cache.compute(entry, entry, liveWgsl(CLEAR_WGSL, entry)).catch(() => null),
      ),
    ]);

    // Defer speculative base-library warmup briefly so an immediate warm-cache `loadBundle`
    // doesn't race 4 already-launched warmup shader compiles on the GPU driver. Once triggered,
    // `warmBase` respects `pauseWarm()`/`resumeWarm()` during active scene loads and upgrades.
    const player = new WebGpuPlayer(canvas, device, context, format, fused, studio, dispPipe, blitPipe, seedPipe, cache);
    player.warmTimer = setTimeout(() => {
      player.warmTimer = null;
      if (!player.destroyed) void cache.warmBase(baseShaders(fused).jobs);
    }, 400);
    player.onErrorCb = options?.onError;
    device.addEventListener('uncapturederror', (ev) => {
      const msg = ev.error?.message || String(ev.error);
      player.handleUncapturedGpuError(msg);
    });
    device.lost.then((info) => {
      if (!player.destroyed) {
        const msg = `WebGPU device lost (${info.reason}): ${info.message}`;
        console.error(msg);
        options?.onError?.(msg);
      }
    });
    return player;
  }

  /**
   * Surfaces the first root WebGPU error for the current scene without letting cascading
   * secondary `"is invalid due to a previous error"` messages overwrite it.
   */
  handleUncapturedGpuError(msg: string): void {
    console.error('[WebGPU uncaptured error]', msg);
    const isCascading = msg.includes('is invalid due to a previous error');
    if (isCascading && this.rootGpuError !== null) {
      return;
    }
    if (!isCascading && this.rootGpuError === null) {
      this.rootGpuError = msg;
    }
    this.onErrorCb?.(msg);
  }

  /** Enable or disable progressive native-resolution (e.g. 5K) tiled crisp snap-back when settled. */
  setNativeHiRes(enabled: boolean): void {
    const next = Boolean(enabled);
    if (this.nativeHiRes === next) return;
    this.nativeHiRes = next;
    if (!next) this.display.dropHiRes();
    this.markDirty(false);
  }

  getNativeHiRes(): boolean {
    return this.nativeHiRes;
  }

  /** Configure weak-GPU / low-power interactive shading budget ('auto' | true | false). */
  setLowPowerMode(mode: 'auto' | boolean): void {
    const next = mode === 'auto' ? 'auto' : Boolean(mode);
    if (this.lowPowerMode === next) return;
    this.lowPowerMode = next;
    this.markDirty(false);
  }

  getLowPowerMode(): 'auto' | boolean {
    return this.lowPowerMode;
  }

  /**
   * How the picture spends the GPU (`QUALITY`): `auto` (from AUTO_START) steps among
   * `performance`, `standard` and `studio` by measured moving frame time (and below `performance`
   * where even that is slow: AUTO_SURVIVAL); any other is held. An old name (`low`, `light`,
   * `medium`, `high`, `balanced`, `ultra`) is taken as its new one; an unknown one throws.
   */
  setQuality(asked: QualityTier | LegacyQualityTier): void {
    const tier = typeof asked === 'string' ? parseQualityTier(asked) : null;
    if (tier === null) throw new Error(`unknown quality: ${String(asked)}`);
    if (tier === this.quality) return;
    this.quality = tier;
    this.auto = new AutoQuality();
    if (!this.resolveQuality(tier === 'auto' ? AUTO_START : tier)) {
      this.onQualityChange?.({ tier: this.quality, resolved: this.resolvedQuality });
    }
    this.markDirty(false);
  }

  getQuality(): QualityTier {
    return this.quality;
  }

  getResolvedQuality(): ResolvedQualityTier {
    return this.resolvedQuality;
  }

  /** Told of each change of quality, asked for or `auto`'s own. */
  setOnQualityChange(cb: ((info: { tier: QualityTier; resolved: ResolvedQualityTier }) => void) | null): void {
    this.onQualityChange = cb;
  }

  /** Re-present the retained picture and copy it before WebGPU releases the
   * canvas texture. This includes the final sharpening at full device size,
   * without stopping playback or changing the camera for an inspection. */
  async captureCanvasPng(): Promise<Blob> {
    if (this.inFlight) await this.notInFlight();
    // A queued inspection may just have restored the live camera. Never
    // export its temporary texture while that redraw is still due.
    if (this.dirty && !(await this.step(0))) throw new Error('Picture is not ready.');
    const d = this.display;
    if (this.destroyed || !this.state || !d.shownTex) throw new Error('No displayed picture.');
    const enc = this.device.createCommandEncoder({ label: 'snapshot-present' });
    d.present(enc, d.blitGroupOf(d.shownTex.createView()));
    this.device.queue.submit([enc.finish()]);
    return new Promise((resolve, reject) => {
      this.canvas.toBlob(blob => blob ? resolve(blob) : reject(new Error('PNG encoding failed.')), 'image/png');
    });
  }

  async capturePng(options?: { width?: number; height?: number }): Promise<{ pngBase64: string; width: number; height: number }> {
    if (this.destroyed || !this.state) throw new Error('No scene is currently loaded in the viewport.');
    const prevAutoLoop = this.autoLoop;
    this.autoLoop = false;
    try {
      // (The picture taken is the compiled passes': still to be made, they are waited for, and begun
      // by the asking, not drawn around: the interpreter's has no sample to take.)
      if (this.bgUpgrading) await this.compileReady;
      if (this.inFlight) await this.notInFlight();
      await this.flushPendingWork();
      await this.waitNoIdlePending();
      if (this.destroyed || !this.state) throw new Error('Viewport was destroyed before capture.');
      this.stopGlide();
      this.lastMoveAt = -Infinity;
      const d = this.display;
      for (let attempt = 0; attempt < 4 && (this.dirty || this.restSample === 0 || !d.dispTex || this.renderW === 0 || this.renderH === 0); attempt++) {
        await this.waitNoIdlePending();
        if (this.destroyed || !this.state) throw new Error('Viewport was destroyed before capture.');
        this.dirty = true;
        this.restSample = 0;
        await this.step(0);
        await this.flushPendingWork();
      }
      if (this.destroyed || !this.state) throw new Error('Viewport was destroyed before capture.');
      if (this.dirty || this.restSample === 0 || !d.dispTex || this.dispW <= 0 || this.dispH <= 0) {
        throw new Error('Viewport display texture is not ready.');
      }
      const hiRes = d.shownTex !== null && d.shownTex === d.hiResTex && d.hiResTexSize[0] > 0;
      return await d.snapshot(hiRes ? d.hiResTexSize[0] : this.dispW, hiRes ? d.hiResTexSize[1] : this.dispH, options);
    } finally {
      this.autoLoop = prevAutoLoop;
    }
  }

  /** AO on or off whatever the quality (null: as the quality draws it, only `studio`). */
  setAo(enabled: boolean | null): void {
    const next = enabled === null ? null : Boolean(enabled);
    if (this.aoOverride === next) return;
    this.aoOverride = next;
    this.ensureAo();
    this.markDirty(false);
  }

  /** Configure hierarchical LOD proxy threshold in pixels ('auto' or explicit px; 0 disables LOD). */
  setLod(mode: number | 'auto'): void {
    const next = mode === 'auto' ? 'auto' : (Number.isFinite(mode) ? Math.max(0, mode) : 'auto');
    if (this.lodMode === next) return;
    this.lodMode = next;
    this.histValid = false;
    // (The eye's passes made without LOD proxies: made again with them, the scene reloaded as it is.)
    if (next !== 'auto' && !this.eyeLod && this.state) {
      void this.loadBundle(this.state.bundle, { preserveCamera: true, revision: this.bundleRevision ?? undefined }).catch((e) => console.warn('[setLod]', e));
      return;
    }
    this.markDirty(false);
  }

  getLod(): number | 'auto' {
    return this.lodMode;
  }

  setStudio(index: number): string {
    const n = STUDIO_PRESETS.length;
    // (A fraction or a non-number names no preset: the nearest whole one, or the first.)
    const i = Number.isFinite(index) ? Math.round(index) : 0;
    this.presetIndex = ((i % n) + n) % n;
    this.studio.rebuild(this.device, this.presetIndex);
    // Studio presets change light directions, so previous shadow blocker seeds are stale.
    this.seedFrom = null;
    this.seedsLive = false;
    this.markDirty(false);
    return STUDIO_PRESETS[this.presetIndex].name;
  }

  cycleStudio(): string {
    return this.setStudio(this.presetIndex + 1);
  }

  private warmTimer: ReturnType<typeof setTimeout> | null = null;

  destroy(): void {
    this.destroyed = true;
    if (this.warmTimer !== null) {
      clearTimeout(this.warmTimer);
      this.warmTimer = null;
    }
    this.generation++;
    this.endInFlight();
    this.wakeIdleDone();
    this.pendingWork = [];
    this.restStatPending = [];
    this.pipes.clear();
    for (const b of [this.camBuf, this.layBuf, this.litBuf, this.roundBuf, this.flayBuf, this.fargsBuf, this.statBuf, this.statRead, this.movingStatRead, ...this.restStatRead]) b.destroy();
    for (const b of [this.aoFilters, this.display, this.simOverlay]) b.destroy();
    for (const b of [this.geoBuf, this.geoHiTex, this.tablesBuf, this.instBuf, this.gbuf, this.veilBuf, this.imageBuf, this.todoBuf, this.leftBuf, this.fmemBuf, this.fatomBuf]) b?.destroy();
    for (const b of [this.selectedBuf, this.motionBuf, this.arrows, this.seedTex?.tex, this.seedCamBuf, this.studio.texture, this.ground, this.timer]) b?.destroy();
    // (The device is this player's alone: its memory goes now, not when it is collected, and the
    // canvas lets it go for another context.)
    this.context.unconfigure();
    this.device.destroy();
  }

  /** Never mistake a refining picture for empty space, or wait across a move or reload. */
  private async finishRestFrame(): Promise<boolean> {
    if (this.playing || this.fly || this.zoomLeft || performance.now() - this.lastMoveAt < SETTLE_DELAY_MS) return false;
    const epoch = this.pickEpoch;
    const gen = this.generation;
    await this.notInFlight();
    return !this.stale(gen) && this.pickEpoch === epoch;
  }

  /**
   * Waits for the frame being drawn, for a click on what it shows: false where the view or the scene
   * changed meanwhile. A model playing under a still camera is clicked as any other.
   */
  private async finishClickedFrame(): Promise<boolean> {
    if (this.fly || this.zoomLeft) return false;
    const { pose, generation } = this;
    await this.notInFlight();
    return !this.stale(generation) && this.pose === pose;
  }

  /**
   * Which pixels would pick this occurrence, without changing selection. Sample up to 64
   * canvas-relative CSS rows in the resting view. A tile or proxy needs an exact row trace.
   * Null for a busy or stale picture. Only known hits contribute to the intervals.
   */
  async visibleRows(instance: number, asked: readonly number[]): Promise<VisibleRows | null> {
    if (this.inFlight && !(await this.finishRestFrame())) return null;
    const state = this.state;
    if (!state || this.destroyed || !Number.isInteger(instance) || !state.bundle.manifest.instances[instance]) return null;
    if (this.fly || this.zoomLeft || this.playing || this.inFlight || this.pickPending ||
        this.restSample < 1 || this.gbufState !== state || performance.now() - this.lastMoveAt < SETTLE_DELAY_MS) return null;
    const rect = this.canvas.getBoundingClientRect();
    const w = this.renderW;
    const h = this.renderH;
    const retrace = this.gbufInexact();
    if (!this.gbuf || !this.veilBuf || !w || !h || !(rect.width > 0 && rect.height > 0)) return null;
    if (retrace && !this.canRetrace()) return null;

    const [jx, jy] = this.lastJitter;
    const epoch = this.pickEpoch;
    // (Each row as `pick` finds a pixel's: through the picture's jitter.)
    const rows = [...new Set(
      asked
        .slice(0, MAX_VISIBLE_ROWS)
        .filter((y) => y >= 0 && y < rect.height)
        .map((y) => Math.min(h - 1, Math.max(0, Math.round((y / rect.height) * h - 0.5 - jy)))),
    )].sort((a, b) => a - b);
    const location = (read: ReturnType<typeof rowRuns>): VisibleRows => {
      const sx = rect.width / w;
      const sy = rect.height / h;
      const x = (c: number) => (c + 0.5 + jx) * sx;
      return {
        pixel: [sx, sy],
        rows: read.map((r, i) => ({
          y: (rows[i] + 0.5 + jy) * sy,
          complete: r.complete,
          runs: r.runs.map(([a, b]) => [x(a), x(b)] as const),
          scene: r.scene && [x(r.scene[0]), x(r.scene[1])],
        })),
      };
    };
    if (!rows.length) return location([]);

    const gen = this.generation;
    const rowBytes = w * (GBUF_BYTES + VEIL_BYTES);
    // Submit all copies and restores synchronously. Only the private staging buffer
    // is in use during mapAsync, so a click never has to wait for this read.
    const staging = this.device.createBuffer({ size: rows.length * rowBytes, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
    let backup: GPUBuffer | null = null;
    try {
      if (retrace) {
        if (this.hiResGbufDirty) this.writeFrameCam(this.lastRenderPose ?? this.pose, w, h, this.lastRenderAspect, jx, jy);
        backup = this.rowBackup(w, 'locate-row-backup');
      }
      // Exact traces write a different round uniform before each submission.
      let enc = this.device.createCommandEncoder();
      for (const [i, row] of rows.entries()) {
        if (backup) this.retraceRow(enc, backup, row, w);
        enc.copyBufferToBuffer(this.gbuf, row * w * GBUF_BYTES, staging, i * rowBytes, w * GBUF_BYTES);
        enc.copyBufferToBuffer(this.veilBuf, row * w * VEIL_BYTES, staging, i * rowBytes + w * GBUF_BYTES, w * VEIL_BYTES);
        if (backup) this.restoreRow(enc, backup, row, w);
        if (backup || i === rows.length - 1) {
          this.device.queue.submit([enc.finish()]);
          if (i < rows.length - 1) enc = this.device.createCommandEncoder();
        }
      }
      try {
        await staging.mapAsync(GPUMapMode.READ);
      } catch {
        return null;
      }
      if (this.stale(gen) || this.state !== state || this.pickEpoch !== epoch) return null;
      return location(rowRuns(staging.getMappedRange(), w, rows.length, instance, (i) => Boolean(state.overrides.get(i)?.ghost)));
    } finally {
      staging.destroy();
      backup?.destroy();
    }
  }

  /** The G-buffer does not hold the full frame's exact hits: LOD proxies drew it, or a native tile was drawn over it. */
  private gbufInexact(): boolean {
    return this.lastLodRad > 0 || this.hiResGbufDirty;
  }

  /** A row of the full frame can be traced again (`retraceRow`). */
  private canRetrace(): boolean {
    return this.passes.eye !== null && this.leftBuf !== null;
  }

  /** `cam` back to the full frame's (`w` x `h` through jitter `jx`, `jy`), where a native tile's sub-frustum was. */
  private writeFrameCam(pose: Pose, w: number, h: number, aspect: number, jx: number, jy: number): void {
    const [r, u, f0] = poseAxes(pose);
    const lens = getLensScale();
    const sx = (2 * jx / w) * aspect * lens;
    const sy = (-2 * jy / h) * lens;
    const f: V3 = [f0[0] + r[0] * sx + u[0] * sy, f0[1] + r[1] * sx + u[1] * sy, f0[2] + r[2] * sx + u[2] * sy];
    this.device.queue.writeBuffer(this.camBuf, 0, packCam(pose.eye, r, u, f, lens, aspect, w, h, this.lastOrthoDistance));
  }

  /** Room for one row of `w` pixels' `gbuf` and `veil` entries (`retraceRow`). */
  private rowBackup(w: number, label: string): GPUBuffer {
    return this.device.createBuffer({ label, size: w * (GBUF_BYTES + VEIL_BYTES), usage: GPUBufferUsage.COPY_SRC | GPUBufferUsage.COPY_DST });
  }

  /**
   * Encodes row `row` (of `w` pixels) traced again exactly, without LOD proxies, at the camera on
   * `cam`, into `gbuf` and `veil`, the row as drawn kept in `backup` first (`restoreRow` puts it back).
   * Submit before encoding another: it writes `round`.
   */
  private retraceRow(enc: GPUCommandEncoder, backup: GPUBuffer, row: number, w: number): void {
    const passes = this.passes;
    enc.copyBufferToBuffer(this.gbuf!, row * w * GBUF_BYTES, backup, 0, w * GBUF_BYTES);
    enc.copyBufferToBuffer(this.veilBuf!, row * w * VEIL_BYTES, backup, w * GBUF_BYTES, w * VEIL_BYTES);
    this.device.queue.writeBuffer(this.roundBuf, 0, packRound(row, 1));
    enc.clearBuffer(this.leftBuf!, 0, LEFT_BYTES);
    if (passes.formula && this.fatomBuf) enc.clearBuffer(this.fatomBuf, 0, FORMULA_CTL_BYTES);
    const fe = new FrameEncoder(this.timer, this.fargsBuf, false);
    fe.pass(enc, passes.eye!, Math.ceil(w / 8), 1);
    if (passes.formula && this.fcap >= w) fe.formulaRounds(enc, passes, false, FORMULA_ROUNDS);
    this.encodeSheets(fe, enc, false);
  }

  /** Puts back the row `retraceRow` kept in `backup`. */
  private restoreRow(enc: GPUCommandEncoder, backup: GPUBuffer, row: number, w: number): void {
    enc.copyBufferToBuffer(backup, 0, this.gbuf!, row * w * GBUF_BYTES, w * GBUF_BYTES);
    enc.copyBufferToBuffer(backup, w * GBUF_BYTES, this.veilBuf!, row * w * VEIL_BYTES, w * VEIL_BYTES);
  }

  /**
   * What the picture last drawn shows at `u`, `v` (0..1 from its top left): the instance (-1: none)
   * and the point of it, of the scene `state`; null where unfinished or the player changed.
   * `exact` traces the row again where LOD proxies drew it; one a native tile was drawn over always
   * is. All it encodes is submitted before it first waits, so frames may be drawn meanwhile.
   */
  private async readPicture(u: number, v: number, exact: boolean): Promise<{ inst: number; point: V3; state: SceneState } | null> {
    const gen = this.generation;
    const w = this.renderW;
    const h = this.renderH;
    const aspect = this.lastRenderAspect > 0 ? this.lastRenderAspect : w / Math.max(h, 1);
    const orthoDistance = this.lastOrthoDistance;
    const [jx, jy] = this.lastJitter;
    const from = this.lastRenderPose ?? this.gbufPose ?? this.pose;
    const pose: Pose = { eye: [...from.eye] as V3, yaw: from.yaw, pitch: from.pitch };
    const px = Math.min(w - 1, Math.max(0, Math.round(u * w - 0.5 - jx)));
    const py = Math.min(h - 1, Math.max(0, Math.round(v * h - 0.5 - jy)));
    const idx = py * w + px;
    const staging = this.device.createBuffer({
      size: GBUF_BYTES + VEIL_BYTES,
      usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ,
    });
    let rowBackup: GPUBuffer | null = null;
    try {
      const enc = this.device.createCommandEncoder();
      // If the displayed G-buffer used hierarchical LOD proxies or was overwritten by a native 5K tile,
      // back up row `py`, re-trace row `py` with exact full-frame camera and lodRad = 0, copy pixel `idx`,
      // and restore row `py` so picking returns exact geometry without mutating the displayed G-buffer.
      // Sampled gbuf pixels belong to `gbufState` unless `retraceRow` re-traces against live `this.state`.
      const retrace = (exact ? this.gbufInexact() : this.hiResGbufDirty) && this.canRetrace();
      const state = retrace ? this.state! : (this.gbufState ?? this.state!);
      if (retrace) {
        if (this.hiResGbufDirty) this.writeFrameCam(pose, w, h, aspect, jx, jy);
        rowBackup = this.rowBackup(w, 'pick-row-backup');
        this.retraceRow(enc, rowBackup, py, w);
      }
      enc.copyBufferToBuffer(this.gbuf!, idx * GBUF_BYTES, staging, 0, GBUF_BYTES);
      enc.copyBufferToBuffer(this.veilBuf!, idx * VEIL_BYTES, staging, GBUF_BYTES, VEIL_BYTES);
      if (rowBackup) this.restoreRow(enc, rowBackup, py, w);
      this.device.queue.submit([enc.finish()]);
      try {
        await staging.mapAsync(GPUMapMode.READ);
      } catch {
        return null;
      }
      if (this.stale(gen) || !this.state) return null;
      const hit = readHit(staging.getMappedRange(), (i) => Boolean(state.overrides.get(i)?.ghost));
      return hit && { inst: hit.inst, point: pixelHit(pose, px + 0.5 + jx, py + 0.5 + jy, w, h, aspect, hit.t, orthoDistance), state };
    } finally {
      staging.destroy();
      rowBackup?.destroy();
    }
  }

  /**
   * The part shown at a point of the page, selected: null over empty space, 'busy' where the picture
   * could not be read (it is moving, unfinished, or another pick has it), which says nothing of either.
   */
  async pick(clientX: number, clientY: number): Promise<PickResult | 'busy' | null> {
    if (this.inFlight && !(await this.finishClickedFrame())) return 'busy';
    if (!this.state || !this.gbuf || !this.veilBuf || this.renderW === 0 || this.pickPending || this.inFlight || this.destroyed) return 'busy';
    this.pickPending = true;
    try {
      const rect = this.canvas.getBoundingClientRect();
      const hit = await this.readPicture(
        (clientX - rect.left) / Math.max(rect.width, 1),
        (clientY - rect.top) / Math.max(rect.height, 1),
        true,
      );
      if (!hit || !this.state) return 'busy';
      if (hit.inst < 0) {
        this.selectInstances([]);
        return null;
      }
      const { point } = hit;
      const hitInstMeta = hit.state.bundle.manifest.instances[hit.inst];
      if (this.state !== hit.state) {
        const hitPath = hitInstMeta?.path;
        if (!hitPath) return 'busy';
        const remapped = this.state.bundle.manifest.instances.findIndex((i) => i.path === hitPath);
        if (remapped < 0) {
          this.selectInstances([]);
          return null;
        }
        this.selectInstances([remapped]);
        return { instance: remapped, path: hitPath, point, fromPreviousScene: true };
      }
      this.selectInstances([hit.inst]);
      return { instance: hit.inst, path: hitInstMeta?.path ?? `part ${hit.inst}`, point };
    } finally {
      this.pickPending = false;
    }
  }

  /**
   * Reads how far the surface under a zoom's pointer is, for the zoom to be about it. The glide does
   * not wait, nor is a frame held. (Called where no frame is being encoded: at an event, or as `step` begins.)
   */
  protected override findZoomSurface(): void {
    const at = this.zoomAt;
    // (Before the scene's first picture there is nothing to read: asked again as the next frame begins.)
    if (!at?.unread || !this.state || this.gbufState !== this.state || !this.gbuf || !this.veilBuf || this.renderW === 0) return;
    at.unread = false;
    if (this.hiResGbufDirty && !this.canRetrace()) return;
    void this.readPicture(at.u, at.v, false).then((hit) => {
      if (hit && hit.inst >= 0 && this.zoomAt === at) this.zoomOnto(at, depthOf(this.pose, hit.point));
    });
  }

  /**
   * Profile one frame's per-pass GPU compute times (ms) using WebGPU `timestamp-query`. At rest,
   * `fresh` draws its first sample; else the sample after the last one drawn (its guesses from that).
   */
  async profilePasses(moving: boolean, forcedScale = 1.0, fresh = true): Promise<Record<string, number>> {
    return this.timer.profile(() => this.flushPendingWork(), async () => {
      const savedScale = this.movingScale;
      this.movingScale = forcedScale;
      this.forceFrame(moving, fresh);
      try {
        await this.step(1 / 60);
        await this.flushPendingWork();
      } finally {
        this.movingScale = savedScale;
      }
    });
  }

  /** The next `step` draws: a moving frame (an orbit), else a resting one from its first sample (`fresh`) or the next. */
  private forceFrame(moving: boolean, fresh: boolean): void {
    if (moving) {
      this.orbit(2.5, 0);
    } else {
      this.lastMoveAt = 0;
      this.dirty = true;
      this.previewEpoch = Math.min(this.previewEpoch, this.pickEpoch - 1);
      if (fresh) this.restSample = 0;
    }
  }

  /** Benchmark helper: run N forced frames at specified scale & moving/rest mode. */
  async benchmark(frames: number, moving: boolean, forcedScale = 1.0): Promise<{
    avgMs: number;
    minMs: number;
    maxMs: number;
    p50Ms: number;
    fps: number;
    width: number;
    height: number;
    shaderCompileMs: number;
    uploadMs: number;
  }> {
    const savedScale = this.movingScale;
    const times: number[] = [];
    let w = 0, h = 0;
    for (let i = 0; i < frames; i++) {
      this.movingScale = forcedScale;
      this.forceFrame(moving, i === 0);
      await this.notInFlight();
      const st = await this.step(1 / 60);
      if (st) {
        times.push(st.ms);
        w = st.width;
        h = st.height;
      }
    }
    await this.flushPendingWork();
    this.movingScale = savedScale;
    times.sort((a, b) => a - b);
    const avgMs = times.reduce((a, b) => a + b, 0) / Math.max(times.length, 1);
    return {
      avgMs,
      minMs: times[0] ?? 0,
      maxMs: times[times.length - 1] ?? 0,
      p50Ms: times[Math.floor(times.length / 2)] ?? 0,
      fps: avgMs > 0 ? 1000 / avgMs : 0,
      width: w,
      height: h,
      shaderCompileMs: this.shaderCompileMs,
      uploadMs: this.uploadMs,
    };
  }
}
