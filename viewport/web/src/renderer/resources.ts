// The player's engine, its GPU state: the scene's buffers and bindings, the frame's buffers, the
// temporal guesses' texture, the quality, and what is uploaded as the scene changes. (passes.ts
// encodes a frame's passes from it, plan.ts plans a frame, draw.ts draws one: `Renderer`.)

import { LIVE_PART_WORDS, NO_TREE, SceneState, type Framing, type Pose, type V3 } from '../nav';
import { StudioEnv } from '../studio';
import { GroundShade } from '../ground';
import { DisplayTargets, type DisplaySources } from '../display';
import { AoFilters } from '../ao_filter';
import { ArrowOverlay } from '../arrows';
import { SimOverlayGpu } from '../overlay_gpu';
import { COMPILE_BATCH, FIRST_FORMULA_ROUNDS, type FrameEncoder, MAX_INTERNAL_PIXELS, STAT_BANDS, UNDRAWN_READ_BYTES } from '../frame';
import { writeGeoHi } from '../geometry';
import {
  F_WALK_ARGS,
  FORMULA_ARGS_BYTES,
  FLAY_LIVE_AT,
  FORMULA_CTL_BYTES,
  GBUF_BYTES,
  LEFT_BYTES,
  VEIL_BYTES,
  bindLimit,
  formulaScratch,
  waitsOn,
  ROUND_ALL_HERE,
} from '../layout';
import { PipelineCache } from '../pipelines';
import { AUTO_START, AutoQuality, GhostGrain, QUALITY, rcasOf, type QualityTier, type ResolvedQualityTier } from '../quality';
import { allPasses, noPasses, type Pass, type PassJob, type Passes } from '../shader_plan';
import { GpuTimer } from '../timer';
import type { SlicePlane, ZoomAnchor } from './types';

/** The GPU state of the scene a `WebGpuPlayer` holds (`Renderer`, draw.ts, draws each frame from it). */
export abstract class RendererResources {
  readonly device: GPUDevice;
  readonly context: GPUCanvasContext;
  readonly format: GPUTextureFormat;
  readonly fused: boolean;
  readonly studio: StudioEnv;

  protected canvas: HTMLCanvasElement;
  protected state: SceneState | null = null;
  /** The scene and camera pose most recently traced into `gbuf` (so `pick()` stays exact across deltas). */
  protected gbufState: SceneState | null = null;
  protected gbufPose: Pose | null = null;
  protected hasFormulas = false;
  protected roots: [number, number] = [NO_TREE, NO_TREE];
  protected irecAt = 0;
  protected looksAt = 0;
  protected pipes: PipelineCache;

  // Scene GPU buffers
  protected camBuf: GPUBuffer;
  protected layBuf: GPUBuffer;
  protected litBuf: GPUBuffer;
  protected roundBuf: GPUBuffer;
  protected flayBuf: GPUBuffer;
  protected geoBuf: GPUBuffer | null = null;
  protected geoHiTex: GPUTexture | null = null;
  protected geoHiView: GPUTextureView | null = null;
  protected geoSplit = 0;
  protected geoHiWords: Uint32Array | null = null;
  protected tablesBuf: GPUBuffer | null = null;
  protected tablesCapBytes = 0;
  protected instBuf: GPUBuffer | null = null;
  protected selectedBuf: GPUBuffer | null = null;
  protected selectedWords = new Uint32Array(1);
  protected selectedCount = 0;
  protected selectedSet = new Set<number>();
  protected overridesDirty = false;
  protected motionDirty = false;
  /** The timeline moved the moving instances since the tables were last refit (`setTime`). */
  protected timeMotionDirty = false;
  /** Bumped whenever an override's `transform`/`offset` alone changes (the history is carried across it). */
  protected overrideTransformVersion = 0;
  /** Instances whose override placement changed since the tables were last refit. */
  protected dirtyOverrideInsts = new Set<number>();
  protected pendingMoments: Uint32Array<ArrayBuffer> | null = null;
  protected pendingComposite = false;

  // Frame GPU buffers
  protected gbuf: GPUBuffer | null = null;
  protected veilBuf: GPUBuffer | null = null;
  protected imageBuf: GPUBuffer | null = null;
  protected todoBuf: GPUBuffer | null = null;
  protected leftBuf: GPUBuffer | null = null;
  protected fmemBuf: GPUBuffer | null = null;
  protected fatomBuf: GPUBuffer | null = null;
  protected fargsBuf: GPUBuffer;
  protected roomPixels = 0;
  protected fcap = 0;

  protected passes: Passes = noPasses();
  /** The formulas' groups the walk bins its boxes by (`FormulaPasses.directBin`), written at the end of `fmem`. */
  protected directLut: { groups: number; count: number; words: Uint32Array<ArrayBuffer> } | null = null;
  /** Whether the scene's formula marches bin boxes by group (`directBin` or `fbin_*`, so `fmem` needs `fbin`). */
  protected hasFormulaBin = false;
  /** Where in `fmem` (words) the group bytes begin: the two words after them say how many and where. */
  private fmemLutAt = 0;
  /** `SceneState.live`: its parts in the windows shown (binding 55), how many words `fmem` has for its cells and where. */
  protected liveBuf: GPUBuffer | null = null;
  protected liveRoom = 0;
  private fmemLiveAt = 0;
  /** The moment's cells are not asked yet (`encodeLive`): another moment, another window, another `fmem`. */
  protected liveDirty = true;
  /** The eye's passes are made with LOD proxies (common.wgsl `USE_LOD`): `setLod` away from 'auto' wants them. */
  protected eyeLod = false;
  /** The floor's ambient shade (ground.ts): its map, and whether a part has moved since it was made. */
  protected ground: GroundShade;
  protected groundDirty = true;
  protected floorZ = 0;
  /** AO's passes and filters, made the first time AO is on for a scene (`ensureAo`): the generation they are made for. */
  private aoLoadingGen = -1;
  protected aoJobs: { ao: PassJob; aoFast: PassJob; shade: PassJob; shadePaint: PassJob | null } | null = null;
  protected aoFilters: AoFilters;

  // Temporal body and blocker guesses from the picture before (lit/pre.rs `Pre`), a moving picture's
  // and a big model's resting samples': written by `seedPipe` into `seedTex` (`r32uint`), read by
  // the eye and the lamp (binding 32, 0 storage slots).
  protected seedPipe: GPUComputePipeline;
  protected seedCamBuf: GPUBuffer;
  protected seedTex: { size: [number, number]; tex: GPUTexture; view: GPUTextureView } | null = null;
  protected seedGroup: GPUBindGroup | null = null;
  // The picture before, whose eye's answers seed the next moving or resting picture (null: none to use).
  protected seedFrom: { eye: V3; f0: V3; cam: ArrayBuffer; root: number; time: number; preset: number } | null = null;
  // The last frame planned read guesses from `seedTex` (written then, or kept from the one before).
  protected seedsLive = false;

  // Display composite + Temporal Super-Resolution (TAA) + blit (0 storage writes in fragment!)
  protected display: DisplayTargets;
  protected nativeHiRes = true;
  protected lowPowerMode: 'auto' | boolean = 'auto';
  protected quality: QualityTier = 'auto';
  protected resolvedQuality: ResolvedQualityTier = AUTO_START;
  protected onQualityChange: ((info: { tier: QualityTier; resolved: ResolvedQualityTier }) => void) | null = null;
  protected auto = new AutoQuality();
  protected grain = new GhostGrain();
  protected spikeHeld = false; // the last moving frame was a spike
  protected hiResTiles: Array<{ x0: number; y0: number; w: number; h: number }> = [];
  protected hiResTileIdx = 0;
  protected hiResValid = false;
  protected hiResGbufDirty = false;
  /** Per instance, how it moved since the history (nav.ts `rigidMotion`): written only when parts moved. */
  protected motionBuf: GPUBuffer;
  protected motionWords = new Float32Array(0);
  /** Where the instances were in the history's frame (a model whose parts move); null: not known. */
  protected prevXf: Float32Array | null = null;
  protected arrows: ArrowOverlay;
  protected simOverlay: SimOverlayGpu;
  protected slicePlane: SlicePlane | null = null;

  // Camera & interaction state
  pose: Pose = { eye: [0, -500, 300], yaw: -55, pitch: 30 };
  center: V3 = [0, 0, 0];
  radius = 200;
  presetIndex = 0;
  selectedInst = -1;
  playing = false;
  autoLoop = true;
  /** Wake a sleeping viewport for any new picture, including late lighting or a tiled selection. */
  requestFrame?: () => void;
  time = 0;

  protected dirty = true;
  protected dirtyEpoch = 0;
  /** A stationary hit survives changes to lighting alone. */
  protected pickEpoch = 0;
  protected lastMoveAt = -Infinity;
  /** When the scene's first picture was drawn, or a delta last added to it (`allIn`). */
  protected lastAddedAt = -Infinity;
  private lastNonDragAt = -Infinity;
  /** When `setTime` last moved the picture: a page that plays a motion by its own clock does so every frame. */
  protected lastTimedAt = -Infinity;
  protected restSample = 0;
  protected movingScale = 0.75;
  /** AO as `setAo` asked (null: as the quality draws it, `QUALITY[..].ao`). */
  protected aoOverride: boolean | null = null;
  protected lodMode: number | 'auto' = 'auto';
  protected lastLodRad = 0;
  protected renderW = 0;
  protected renderH = 0;
  protected dispW = 0;
  protected dispH = 0;
  protected movingFrame = 0;
  protected lastJitter: [number, number] = [0, 0];
  protected orthographic = false;
  protected lastOrthoDistance = 0;
  protected lastRenderPose: Pose | null = null;
  protected lastRenderSlice: SlicePlane | null = null;
  protected lastRenderAspect = 1;
  protected histIdx = 0;
  protected histValid = false;
  protected prevCam: {
    eye: V3;
    r: V3;
    u: V3;
    f0: V3;
    scale: number;
    aspect: number;
    dstW: number;
    dstH: number;
    time: number;
    startedAt: number;
    preset: number;
    xfVersion: number;
  } | null = null;
  protected shaderCompileMs = 0;
  protected uploadMs = 0;
  protected lastFrameMs = 0;
  /** Latest pipelined resting sample's measured duration (ms; GPU timestamp when available), cleared on move. */
  protected lastRestMs: number | null = null;
  /** The resting picture's samples timed so far, and the least any took: one is slow once for a shader's first use or a busy machine. */
  protected restPace = { timed: 0, least: Infinity };
  protected inFlight = false;
  /** Number of callers awaiting `idle()` (e.g. background shader swap); pauses new frames so swaps never starve. */
  protected idlePending = 0;
  private inFlightWaiters: (() => void)[] = [];
  private idleDoneWaiters: (() => void)[] = [];
  protected bgCompileActive = 0;
  /** Begins the scene's background compiles, which wait for its first picture (`loadBundle`); null once begun. */
  protected afterFirstPicture: (() => void) | null = null;
  /** The `pickEpoch` the scene's last resting picture (or its first of any kind) was drawn for; -1: none yet (`step`). */
  protected previewEpoch = -1;
  /** The interpreter's picture stays as shown while the compiled passes are made (`loadBundle`), for `PREVIEW_HELD_MS` at most: `step` draws what `markDirty` asks alone. */
  protected previewHeld = false;
  /** Passes the first picture was drawn without are still being made (`lateJobs`), and whether the one that finishes the clear walls (`sheetsPaint`) is missing. */
  protected passesLate = false;
  protected sheetsLate = false;
  /** Each kind put to use; refused where one could not be made. */
  protected lates: { sheets: Promise<unknown>; lamps: Promise<unknown> } = { sheets: Promise.resolve(), lamps: Promise.resolve() };

  /** `ROUND_ALL_HERE` where the clear walls are drawn (`encodeSheets`) with no pass after them to finish them yet. */
  protected allHere(moving: boolean): number {
    const { sheetsFast, sheetsOverride } = this.passes;
    return this.sheetsLate && !(moving && sheetsFast) && !(sheetsOverride && this.state?.hasAppearanceOverrides()) ? ROUND_ALL_HERE : 0;
  }

  /** The lamp's passes are here to cast shadows with. */
  protected lampMade(): boolean {
    return this.passes.lamp !== null && this.passes.formula?.lampAgain !== null;
  }
  private bgCompileWaiters: (() => void)[] = [];
  // Moving and fast resting frames still on the GPU, oldest first (at most MOVING_IN_FLIGHT): a
  // pipelined frame returns right after `queue.submit()`, and the next waits only when the budget
  // is full, so the GPU is never left idle while the browser reports completion (Dawn's wakeup).
  protected pendingWork: Promise<void>[] = [];
  protected restStatPending: Promise<void>[] = [];
  protected lastGpuDoneAt = 0;
  protected pickPending = false;
  protected smoothMs = 8;
  protected generation = 0;
  protected destroyed = false;
  protected bgUpgrading = false;
  protected usingInterp = false;
  protected rowsPerBand = 0; // the last frame's band rows, 0 when as tall as fcap allows
  protected pacedBands = false; // a band ran near BAND_MS last frame: wait for each band before the next
  protected bandPxMs = 0; // the slowest band's time per pixel, last frame (0: none yet)
  /** How many times `bandPxMs` it had been, its ghosts traced a pixel each (`GhostGrain`): what a rest may cost is told by that. */
  protected eachDearer = 1;
  /** The last moving picture's time per pixel: its ghosts' as if traced a pixel each (`GhostGrain`), and all else's. */
  protected moved = { rest: 0, ghosts: 0 };
  /** The same two of the last resting frame, which a moving one, however light, says little of; `px` 0: none yet, -1: its parts are shown otherwise since. */
  protected restBands = { px: 0, paced: false };
  /** The frame drawn is wanted as it is (a capture): it does not give way to a move. */
  protected holdFrame = false;
  protected watchdogBand = false; // a band passed WATCHDOG_BAND_MS last frame
  protected eyeRounds = FIRST_FORMULA_ROUNDS; // formula rounds a rest picture's eye (lamp) runs
  protected lampRounds = FIRST_FORMULA_ROUNDS;
  /** The resting picture's first sample has pixels no more rounds would answer (`drawFrame`): what stands for them is what lies behind. */
  protected restStuck = false;
  protected movingEyeRounds = FIRST_FORMULA_ROUNDS;
  // (The lamp's: start at FIRST_FORMULA_ROUNDS so formula-part shadows never drop on fresh scenes.)
  protected movingLampRounds = FIRST_FORMULA_ROUNDS;
  /** The rounds of the last picture read back (moving or at rest) that had boxes to march: a moving one's past them are one pass each (`formulaRounds`). */
  protected eyeBusy = FIRST_FORMULA_ROUNDS;
  protected lampBusy = FIRST_FORMULA_ROUNDS;
  /** Moving frames' GPU time (`timestamp-query`), and each pass's when profiling. */
  protected timer: GpuTimer;
  protected lastGpuFrameMs: number | null = null;
  /**
   * Moving frames left in which the eye may run up to FORMULA_ROUNDS: set where a moving frame's
   * eye left pixels unfinished or overflowed its boxes' room (read back unawaited, `movingStatRead`),
   * counted down by clean ones. (Flying inside a belt every pixel waits on its formula.)
   */
  protected movingOverflowHold = 0;
  /**
   * The rounds a moving picture's eye and lamp run while the pass that asks which boxes hold any of a part in windows
   * is being made (0: not known yet, the last resting picture's); null else. Till it is made, a ray waits on every box it
   * passes, and cut at FORMULA_ROUNDS up to 4 pixels in 10 near a cable were guesses: slow and whole, for less than a second.
   */
  protected unasked: { eye: number; lamp: number } | null = null;
  /** A moving frame's counts, read back without a wait: none copied in while one is mapped. */
  protected movingStatRead: GPUBuffer;
  protected movingStatBusy = false;
  /** 2-slot ring for unawaited unfinished-pixel checks on pipelined resting samples (2..16). */
  protected restStatRead: [GPUBuffer, GPUBuffer];
  protected restStatBusy: [boolean, boolean] = [false, false];
  protected restStatSlot = 0;
  protected overflowBandRows = 0; // band height cap held across rest samples after fbox overflow
  /** Per-view minimum formula rounds held across a restarted settle after async rest unfinished-pixel recovery. */
  protected restEyeFloor = 0;
  protected restLampFloor = 0;
  // Each band's unfinished pixels (left[13]) after the eye's rounds and after the lamp's.
  protected statBuf: GPUBuffer;
  protected statRead: GPUBuffer;
  protected zoomLeft = 0;
  /** What the zoom under way keeps still; null: the target. */
  protected zoomAt: ZoomAnchor | null = null;
  protected fly: { from: Framing; to: Framing; t: number } | null = null;

  protected constructor(
    canvas: HTMLCanvasElement,
    device: GPUDevice,
    context: GPUCanvasContext,
    format: GPUTextureFormat,
    fused: boolean,
    studio: StudioEnv,
    composite: GPUComputePipeline | Promise<GPUComputePipeline>,
    blitPipe: GPURenderPipeline,
    seedPipe: GPUComputePipeline,
    pipes: PipelineCache | Map<string, GPUShaderModule>,
  ) {
    this.canvas = canvas;
    this.device = device;
    this.context = context;
    this.format = format;
    this.fused = fused;
    this.studio = studio;
    this.seedPipe = seedPipe;
    this.pipes = pipes instanceof PipelineCache ? pipes : new PipelineCache(device, pipes);
    const uniform = (label: string, size: number) => device.createBuffer({ label, size, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
    this.camBuf = uniform('cam', 80);
    this.seedCamBuf = uniform('seed-cam', 80);
    this.layBuf = uniform('lay', 48);
    this.litBuf = uniform('lit', 96);
    this.roundBuf = uniform('round', 64);
    this.flayBuf = uniform('flay', 48);
    this.fargsBuf = device.createBuffer({ label: 'fargs', size: FORMULA_ARGS_BYTES, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.INDIRECT | GPUBufferUsage.COPY_DST });
    // Match native: changing band sizes and retries must leave the ray's sampling grid fixed.
    device.queue.writeBuffer(this.fargsBuf, F_WALK_ARGS + 12, new Uint32Array([1]));
    this.statBuf = device.createBuffer({ label: 'stat', size: STAT_BANDS * 16, usage: GPUBufferUsage.COPY_SRC | GPUBufferUsage.COPY_DST });
    this.statRead = device.createBuffer({ label: 'stat-read', size: STAT_BANDS * 16, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST });
    this.movingStatRead = device.createBuffer({ label: 'moving-stat-read', size: STAT_BANDS * 16, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST });
    this.restStatRead = [
      device.createBuffer({ label: 'rest-stat-read-0', size: 16, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST }),
      device.createBuffer({ label: 'rest-stat-read-1', size: 16, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST }),
    ];
    this.timer = new GpuTimer(device);
    this.ground = new GroundShade(device);
    this.aoFilters = new AoFilters(device);
    const retire = (res: { destroy(): void } | null | undefined) => this.retire(res);
    this.display = new DisplayTargets(device, context, composite, blitPipe, retire);
    this.selectedBuf = this.storageBuf('selected-bits', 16);
    this.motionBuf = this.storageBuf('rigid-motion', 48);
    this.arrows = new ArrowOverlay(device, this.pipes, retire);
    this.simOverlay = new SimOverlayGpu(device);
  }

  /** Clears `inFlight` and wakes any microtask waiters immediately (zero setTimeout polling lag). */
  protected endInFlight(): void {
    this.inFlight = false;
    const waiters = this.inFlightWaiters;
    if (waiters && waiters.length > 0) {
      this.inFlightWaiters = [];
      for (const wake of waiters) wake();
    }
  }

  /** Wakes any callers waiting on `idlePending === 0` (e.g. `capturePng` or `destroy`). */
  protected wakeIdleDone(): void {
    const waiters = this.idleDoneWaiters;
    if (waiters && waiters.length > 0) {
      this.idleDoneWaiters = [];
      for (const wake of waiters) wake();
    }
  }

  /** Waits until no `idle()` drain is pending so explicit renders like `capturePng` don't get skipped. */
  protected async waitNoIdlePending(): Promise<void> {
    while (!this.destroyed && (this.idlePending ?? 0) > 0) {
      await new Promise<void>((r) => {
        (this.idleDoneWaiters ??= []).push(r);
      });
    }
  }

  /** The scene's first picture is on the screen (once `drawn`, where it is still on the GPU), or none is waited for: its background compiles begin. */
  protected firstPictureShown(drawn?: Promise<unknown>): void {
    const begin = this.afterFirstPicture;
    this.afterFirstPicture = null;
    if (!begin) return;
    if (drawn) void drawn.finally(begin);
    else begin();
  }

  /** Caps concurrent background pipeline compiles at `COMPILE_BATCH` even across superseding `loadBundle` calls. */
  protected async runInCompileBatch<T>(fn: () => Promise<T>): Promise<T> {
    while ((this.bgCompileActive ?? 0) >= COMPILE_BATCH) {
      await new Promise<void>((r) => {
        (this.bgCompileWaiters ??= []).push(r);
      });
    }
    this.bgCompileActive = (this.bgCompileActive ?? 0) + 1;
    try {
      return await fn();
    } finally {
      this.bgCompileActive = Math.max(0, (this.bgCompileActive ?? 1) - 1);
      const next = this.bgCompileWaiters?.shift();
      if (next) next();
    }
  }

  /** Drains all in-flight GPU work and holds the frame gate (`idlePending`) until `fn` finishes. */
  protected async runIdle<T>(fn: () => Promise<T> | T): Promise<T> {
    const isBusy = () => this.inFlight || this.pendingWork.length > 0 || (this.restStatPending?.length ?? 0) > 0;
    this.idlePending = (this.idlePending ?? 0) + 1;
    try {
      do {
        await this.notInFlight();
        await this.flushPendingWork();
      } while (!this.destroyed && isBusy());
      return await fn();
    } finally {
      this.idlePending = Math.max(0, (this.idlePending ?? 1) - 1);
      if (this.idlePending === 0) this.wakeIdleDone();
    }
  }

  /** Waits till no frame is being made and all in-flight GPU work has drained (pausing new frames so swaps never starve). */
  protected async idle(): Promise<void> {
    await this.runIdle(() => undefined);
  }

  /** The player was destroyed, or moved on from generation `gen` (another scene loaded). */
  protected stale(gen: number): boolean {
    return this.destroyed || this.generation !== gen;
  }

  /** Waits till no frame is being made (event-driven microtask wakeup, no timer polling). */
  protected async notInFlight(): Promise<void> {
    while (this.inFlight) {
      await new Promise<void>((r) => {
        (this.inFlightWaiters ??= []).push(r);
      });
    }
  }

  /** A storage buffer the CPU writes (`extra`: more usages). */
  protected storageBuf(label: string, size: number, extra = 0): GPUBuffer {
    return this.device.createBuffer({ label, size, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST | extra });
  }

  /** The history and the temporal guesses forgotten (another scene, or its geometry changed). */
  protected forgetHistory(): void {
    // Keep the zoom gesture moving, but its former surface cannot anchor a new orbit.
    if (this.zoomAt) delete this.zoomAt.surface;
    this.histValid = false;
    this.prevCam = null;
    this.prevXf = null;
    this.seedFrom = null;
    this.lastRenderPose = null;
    this.lastRenderSlice = null;
    this.movingFrame = 0;
    this.lastRestMs = null;
  }

  /**
   * AO's passes for the scene shown (the shade's with AO, the AO rays at rest and moving) and its
   * filters, made the first time AO is on for it: until then, and until they are made, no AO is drawn.
   */
  protected ensureAo(): void {
    const gen = this.generation;
    const passes = this.passes;
    if (!this.aoEnabled || this.destroyed || !this.state || !passes.shade || !this.aoJobs || this.aoLoadingGen === gen) return;
    if (passes.shade[1] && (!passes.shadePaint || passes.shadePaint[1]) && passes.ao && passes.aoFast && this.aoFilters.made) return;
    this.aoLoadingGen = gen;
    const { ao, aoFast, shade, shadePaint } = this.aoJobs;
    const make = (j: PassJob) => this.pipes.compute(j.label, j.entry, j.code);
    const filters = () => this.aoFilters.make(this.pipes, () => this.aoFilters.bind(this.gbuf, this.todoBuf));
    Promise.all([make(shade), shadePaint ? make(shadePaint) : null, make(ao), make(aoFast), filters()])
      .then(([shadePipe, shadePaintPipe, aoPipe, aoFastPipe]) => {
        if (this.aoLoadingGen === gen) this.aoLoadingGen = -1;
        const p = this.passes;
        if (this.stale(gen) || !p.shade) return;
        const made = (j: PassJob, pipeline: GPUComputePipeline): Pass => {
          const pass: Pass = { label: j.label, pipeline, bindings: j.bindings, group: null };
          this.bindPass(pass);
          return pass;
        };
        p.shade[1] = made(shade, shadePipe);
        if (p.shadePaint && shadePaint && shadePaintPipe) p.shadePaint[1] = made(shadePaint, shadePaintPipe);
        p.ao = made(ao, aoPipe);
        p.aoFast = made(aoFast, aoFastPipe);
        this.invalidateShading();
      })
      .catch(() => {
        if (this.aoLoadingGen === gen) this.aoLoadingGen = -1;
      });
  }

  /** Maximum internal render pixels that fit every storage buffer within device limits. */
  protected maxRenderPixels(): number {
    // Largest per-pixel storage buffers are gbuf and veilBuf (32 B/px).
    const byLimit = Math.max(64, Math.floor(bindLimit(this.device) / Math.max(GBUF_BYTES, VEIL_BYTES)) - 64);
    return Math.min(byLimit, MAX_INTERNAL_PIXELS);
  }

  protected ensureFrameBuffers(pixels: number): void {
    if (!this.state) return;
    const limit = this.maxRenderPixels();
    const peak = Math.max(64, this.roomPixels, Math.min(pixels, limit));
    const liveRoom = this.state.live.room;
    if (peak === this.roomPixels && liveRoom <= this.liveRoom) return;

    // Keep every rendering decision at the actual high-water mark, including the formula
    // walk's box budget, the room for ghosts and which picture can seed the next.
    this.gbufState = this.seedFrom = null;
    this.histValid = false;
    const lut = this.directLut;
    const plan = (n: number) => this.hasFormulas ? formulaScratch(n, bindLimit(this.device), lut, liveRoom, this.hasFormulaBin) : null;
    const scratch = plan(peak);
    const capacity = this.roomPixels ? this.gbuf!.size / GBUF_BYTES : 0;
    if (peak <= capacity && liveRoom <= this.liveRoom) {
      this.roomPixels = peak;
      this.liveRoom = liveRoom;
      if (scratch) {
        this.fcap = scratch.cap;
        // The live cells and lookup table stay at the end of the physical buffer.
        this.device.queue.writeBuffer(this.flayBuf, 0, scratch.flay.subarray(0, FLAY_LIVE_AT));
      }
      return;
    }

    // Leave room for small steps of a window drag, never at the expense of a band or box.
    let alloc = peak;
    let storage = scratch;
    const growing = peak > this.roomPixels;
    const spare = Math.min(limit, capacity + Math.floor(capacity / 16));
    if (growing && peak > capacity && peak < spare) {
      const larger = plan(spare);
      if (!larger?.limited) {
        alloc = spare;
        storage = larger;
      }
    }
    for (const b of [this.fmemBuf, this.fatomBuf]) b?.destroy();
    // Growing the live formula table alone needn't restore a small pane to its former peak.
    if (growing || capacity > peak) this.allocatePixels(alloc, alloc);

    const rw = GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC | GPUBufferUsage.COPY_DST;
    if (scratch && storage) {
      this.fmemLiveAt = storage.layout.liveAt;
      this.fcap = scratch.cap;
      this.fmemBuf = this.device.createBuffer({ label: 'fmem', size: storage.layout.bytes, usage: rw });
      this.fatomBuf = this.device.createBuffer({ label: 'fatom', size: storage.fatomBytes, usage: rw });
      this.device.queue.writeBuffer(this.flayBuf, 0, scratch.flay);
      if (lut) {
        this.fmemLutAt = storage.layout.lutAt;
        this.device.queue.writeBuffer(this.fmemBuf, storage.layout.lutAt * 4, lut.words);
        this.writeLutCount();
      }
    } else {
      this.fcap = 0;
      this.fmemBuf = this.device.createBuffer({ label: 'fmem-empty', size: 16, usage: rw });
      this.fatomBuf = this.device.createBuffer({ label: 'fatom-empty', size: FORMULA_CTL_BYTES, usage: rw });
    }

    this.roomPixels = peak;
    this.liveRoom = liveRoom;
    this.tellLive();
    this.rebindAll();
  }

  /** Frame storage, after the previous picture has supplied any guesses the next one needs. */
  protected allocatePixels(alloc: number, peak: number): void {
    this.gbufState = this.seedFrom = null;
    for (const b of [this.gbuf, this.imageBuf, this.veilBuf, this.todoBuf, this.leftBuf]) b?.destroy();
    const rw = GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC | GPUBufferUsage.COPY_DST;
    this.gbuf = this.device.createBuffer({ label: 'gbuf', size: alloc * GBUF_BYTES, usage: rw });
    this.veilBuf = this.device.createBuffer({ label: 'veil', size: alloc * VEIL_BYTES, usage: rw });
    // imageBuf packs image (4 B/px) and sum (16 B/px) starting at the logical peak.
    this.imageBuf = this.device.createBuffer({ label: 'image+sum', size: peak * 4 + alloc * 16, usage: rw });
    this.todoBuf = this.device.createBuffer({ label: 'todo', size: alloc * 4, usage: rw });
    // (A word a pixel left, up from LEFT_BYTES, and one a tile of 8 x 8 pixels the eye's pass lists for
    // the clear walls', down from the end: lit/mod.rs `left_words`.)
    this.leftBuf = this.device.createBuffer({ label: 'left', size: LEFT_BYTES + (alloc + Math.ceil(alloc / 8)) * 4, usage: rw });
  }

  /**
   * The two words that end `fmem` (lit/formula_walk.wgsl `f_direct_bin`): how many formulas its group bytes
   * tell, 0 till their groups' shaders march (`directBin`: the interpreter's one shader is offered every box),
   * and where the bytes begin.
   */
  protected writeLutCount(): void {
    const lut = this.directLut;
    const formula = this.passes.formula;
    if (!lut || !this.fmemBuf || !formula || this.fcap === 0) return;
    const at = this.fmemLutAt + lut.words.length;
    this.device.queue.writeBuffer(this.fmemBuf, at * 4, new Uint32Array([formula.directBin ? lut.count : 0, this.fmemLutAt]));
  }

  /** Another scene, another `fmem` or the pass just made: every cell is held (`flay`'s `live_at` 0) till the next frame asks. */
  protected tellLive(): void {
    this.liveDirty = true;
    const n = this.state!.live.parts.length;
    if (n > 0) this.device.queue.writeBuffer(this.flayBuf, FLAY_LIVE_AT * 4, new Uint32Array(3));
    const bytes = Math.max(n, 1) * 4 * LIVE_PART_WORDS;
    if (this.liveBuf?.size === bytes) return;
    this.liveBuf?.destroy();
    this.liveBuf = this.storageBuf('live-parts', bytes);
  }

  /** The cells of the parts in windows asked again which hold any of them, where the moment is another (lit/formula_live.wgsl). */
  protected encodeLive(fe: FrameEncoder, enc: GPUCommandEncoder): void {
    const live = this.passes.formula?.live;
    const { parts, places, cells } = this.state!.live;
    if (!this.liveDirty || !live || parts.length === 0) return;
    this.liveDirty = false;
    const { words, tops } = this.state!.liveNow();
    const at = this.fmemLiveAt;
    this.device.queue.writeBuffer(this.flayBuf, FLAY_LIVE_AT * 4, new Uint32Array([at, at + 2 * places, at + 2 * places + cells]));
    this.device.queue.writeBuffer(this.liveBuf!, 0, words);
    fe.live(enc, live, tops);
  }

  private bufferEntry(binding: number): GPUBindingResource {
    switch (binding) {
      case 0: return { buffer: this.camBuf };
      case 1: return { buffer: this.tablesBuf! };
      case 2: return { buffer: this.instBuf! };
      case 4: return { buffer: this.geoBuf! };
      case 5: return this.geoHiView!;
      case 7: return { buffer: this.layBuf };
      case 20: return { buffer: this.litBuf };
      case 21: return { buffer: this.gbuf! };
      case 25: return { buffer: this.veilBuf! };
      case 26: return { buffer: this.imageBuf! };
      case 28: return this.studio.view;
      case 29: return this.studio.sampler;
      case 30: return this.ground.mapView;
      case 31: return this.ground.mapView;
      case 33: return { buffer: this.ground.placeBuf };
      case 34: return { buffer: this.ground.stationaryHits(Boolean(this.state?.motionSpan)) };
      case 32: return this.seedView();
      case 40: return { buffer: this.roundBuf };
      case 41: return { buffer: this.todoBuf! };
      case 42: return { buffer: this.leftBuf! };
      case 49: return { buffer: this.flayBuf };
      case 50: return { buffer: this.fmemBuf! };
      case 52: return { buffer: this.fatomBuf! };
      case 54: return { buffer: this.fargsBuf };
      case 55: return { buffer: this.liveBuf! };
      default: throw new Error(`Unknown binding ${binding}`);
    }
  }

  /** Per band (4 u32): [eyeUnfin, lampUnfin, eyeUsed|overflow, lampUsed|overflow]. */
  protected async readStats(bands: number): Promise<Uint32Array> {
    const enc = this.device.createCommandEncoder({ label: 'stat-read' });
    enc.copyBufferToBuffer(this.statBuf, 0, this.statRead, 0, bands * 16);
    this.device.queue.submit([enc.finish()]);
    return this.mapWords(this.statRead, bands * 16);
  }

  /** The parts that kept a resting picture from being drawn whole: none, once one is (`WebGpuPlayer.create`'s `onUndrawn`). */
  protected setUndrawn(_instances: number[]): void {}

  /**
   * Which parts the pixels of `bands` (a resting picture's, `w` wide, given up on) wait on, read back once per such view
   * and not awaited by a frame; left be where the view has changed since `epoch`, as its own picture asks again.
   */
  protected async findUndrawn(bands: [number, number][], w: number, epoch: number): Promise<void> {
    const found = new Set<number>();
    const gen = this.generation;
    const gbuf = this.gbuf!;
    const same = () => !this.stale(gen) && this.dirtyEpoch === epoch && this.gbuf === gbuf;
    const most = Math.max(1, Math.floor(UNDRAWN_READ_BYTES / (w * GBUF_BYTES)));
    const bytes = w * GBUF_BYTES * Math.min(most, Math.max(0, ...bands.map((b) => b[1])));
    const read = bytes > 0 ? this.device.createBuffer({ label: 'undrawn-read', size: bytes, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST }) : null;
    try {
      for (const [y0, rows] of read ? bands : []) {
        for (let y = y0; y < y0 + rows; y += most) {
          if (!same()) return;
          const size = w * GBUF_BYTES * Math.min(most, y0 + rows - y);
          const enc = this.device.createCommandEncoder({ label: 'undrawn-read' });
          enc.copyBufferToBuffer(gbuf, y * w * GBUF_BYTES, read!, 0, size);
          this.device.queue.submit([enc.finish()]);
          waitsOn(await this.mapWords(read!, size), found);
        }
      }
      if (same()) this.setUndrawn([...found].sort((a, b) => a - b));
    } catch {
      // (The device lost, or the player gone: there is no picture to say it of.)
    } finally {
      read?.destroy();
    }
  }

  /** The first `bytes` of `buf` (MAP_READ), once the GPU is done with them. */
  protected async mapWords(buf: GPUBuffer, bytes: number): Promise<Uint32Array> {
    await buf.mapAsync(GPUMapMode.READ, 0, bytes);
    try {
      return new Uint32Array(buf.getMappedRange(0, bytes).slice(0));
    } finally {
      buf.unmap();
    }
  }

  protected bindPass(p: Pass): void {
    p.group = this.device.createBindGroup({
      ...(p.label ? { label: p.label } : {}),
      layout: p.pipeline.getBindGroupLayout(0),
      entries: p.bindings.map((b) => ({ binding: b, resource: this.bufferEntry(b) })),
    });
  }

  protected rebindAll(keepHistory = false): void {
    for (const p of allPasses(this.passes)) {
      this.bindPass(p);
    }
    this.aoFilters.bind(this.gbuf, this.todoBuf);
    this.seedGroup = null;
    this.display.unbind();
    this.arrows.unbind();
    if (!keepHistory) this.histValid = false;
  }

  /** Where the tables' trees, instance records and looks begin. */
  protected useTables(tables: { roots: [number, number]; irecAt: number; looksAt: number }): void {
    this.roots = tables.roots;
    this.irecAt = tables.irecAt;
    this.looksAt = tables.looksAt;
  }

  protected uploadTables(tables: { words: Uint32Array<ArrayBuffer>; roots: [number, number]; irecAt: number; looksAt: number }): void {
    this.useTables(tables);
    // (Other trees: no guess from a picture of the ones before.)
    this.seedFrom = null;
    if (!this.tablesBuf || tables.words.byteLength > this.tablesCapBytes) {
      this.tablesCapBytes = Math.max(tables.words.byteLength * 2, 1024);
      this.tablesBuf?.destroy();
      this.tablesBuf = this.storageBuf('tables', this.tablesCapBytes);
      this.device.queue.writeBuffer(this.tablesBuf, 0, tables.words);
      this.rebindAll();
    } else {
      this.device.queue.writeBuffer(this.tablesBuf, 0, tables.words);
    }
  }

  /** The temporal body guesses texture (binding 32), grown to `w` x `h`: whether made again. */
  protected ensureSeedTexture(w: number, h: number): boolean {
    const [hw, hh] = this.seedTex?.size ?? [0, 0];
    if (this.seedTex && w <= hw && h <= hh) return false;
    this.seedTex?.tex.destroy();
    const size: [number, number] = [Math.max(hw, w, 1), Math.max(hh, h, 1)];
    const tex = this.device.createTexture({
      label: 'seeds',
      size,
      format: 'r32uint',
      usage: GPUTextureUsage.STORAGE_BINDING | GPUTextureUsage.TEXTURE_BINDING,
    });
    this.seedTex = { size, tex, view: tex.createView() };
    this.seedGroup = null;
    return true;
  }

  private seedView(): GPUTextureView {
    this.ensureSeedTexture(1, 1);
    return this.seedTex!.view;
  }

  /** The frame's buffers the composite reads. */
  protected displaySources(): DisplaySources {
    return { imageBuf: this.imageBuf, gbuf: this.gbuf, veilBuf: this.veilBuf, selectedBuf: this.selectedBuf, motionBuf: this.motionBuf };
  }

  /** The canvas's aspect. */
  protected aspect(): number {
    return Math.max(this.canvas.width, 1) / Math.max(this.canvas.height, 1);
  }

  /** Start again at a whole frame, even if only its overlays changed. */
  protected restartSamples(): void {
    this.dirty = true;
    this.restSample = 0;
    this.hiResTiles = [];
    this.hiResTileIdx = 0;
    this.hiResValid = false;
    this.requestFrame?.();
  }

  /** Release the pointer's grace period without cutting short a scrub, zoom or resize. */
  endDrag(): void {
    this.lastMoveAt = Math.min(this.lastMoveAt, this.lastNonDragAt);
  }

  markDirty(moving: boolean | 'drag' = true): void {
    this.pickEpoch++;
    if (moving) {
      this.lastMoveAt = performance.now();
      if (moving !== 'drag') this.lastNonDragAt = this.lastMoveAt;
    }
    this.invalidateShading();
  }

  /** Redraw even if a frame is in flight. A light becoming ready cannot move a surface. */
  protected invalidateShading(): void {
    this.restartSamples();
    this.dirtyEpoch++;
    this.overflowBandRows = 0;
    this.restEyeFloor = 0;
    this.restLampFloor = 0;
  }

  /**
   * The interpreter's picture is sharpened from here, not left as it is. (All of it due again, for one that takes more than
   * half a second counts as settled, however small: `endFrame`, of this frame too if one is being drawn.)
   */
  protected endPreviewHold(): void {
    if (!this.previewHeld) return;
    this.previewHeld = false;
    this.invalidateShading();
  }

  /** Draw moving pictures at `next` from now; false where already. */
  protected resolveQuality(next: ResolvedQualityTier): boolean {
    if (next === this.resolvedQuality) return false;
    this.resolvedQuality = next;
    this.auto.restart();
    const q = QUALITY[next];
    this.movingScale = Math.min(1, Math.max(q.floor, this.movingScale));
    // (What the last quality's frames cost is not this one's: measured afresh from its fit.)
    this.smoothMs = Math.min(this.smoothMs, q.fitMs);
    // (Its effects are drawn moving and at rest alike: a picture drawn before is not this one's.)
    this.markDirty(false);
    this.ensureAo();
    this.onQualityChange?.({ tier: this.quality, resolved: next });
    return true;
  }

  /** AO is drawn: as `setAo` asked, else as the quality draws it. */
  protected get aoEnabled(): boolean {
    return this.aoOverride ?? QUALITY[this.resolvedQuality].ao;
  }

  /** RCAS strength for a picture drawn `srcW` x `srcH` and shown on the canvas (quality.ts `rcasOf`). */
  protected rcasFor(srcW: number, srcH: number): number {
    return rcasOf(QUALITY[this.resolvedQuality], this.canvas.width, this.canvas.height, srcW, srcH);
  }

  protected uploadMoments(moments: Uint32Array<ArrayBuffer> | null): void {
    this.liveDirty = true;
    if (!this.state || !moments) return;
    const m = this.state.bundle.manifest;
    if (m.moment_words <= 0) return;
    if (moments.length > m.moment_words) throw new Error('Motion exceeds the scene moment table');
    const start = m.moment_at;
    const end = start + moments.length;
    const split = this.geoSplit;
    if (start < split) {
      const loLen = Math.min(end, split) - start;
      this.device.queue.writeBuffer(this.geoBuf!, start * 4, moments.subarray(0, loLen));
    }
    if (end > split && this.geoHiTex && this.geoHiWords) {
      writeGeoHi(this.device, this.geoHiTex, this.geoHiWords, Math.max(0, start - split), moments.subarray(Math.max(0, split - start)));
    }
  }

  setTime(t: number): void {
    if (!this.state) {
      // Preserve playhead updates that arrive while a `preserveCamera` reload awaits decompression/compile.
      if (Number.isFinite(t)) this.time = t;
      return;
    }
    this.time = t;
    const { moments, moved } = this.state.setTime(t);
    // Keep CPU transforms/bounds current for focusPart() immediately, while deferring
    // GPU moment/TLAS uploads until step() so between-frame GPU buffers stay consistent
    // with the displayed frame for exact pick() retraces.
    if (moments) this.pendingMoments = moments;
    if (moved) {
      this.motionDirty = true;
      this.timeMotionDirty = true;
      // (Where every instance's motion is rigid or known to deform, the history is carried across moments.)
      if (!this.state.bundle.manifest.motion || !this.state.deformingInstances()) this.histValid = false;
    }
    // Playback itself keeps frames moving. Only scrubbing needs a grace period between events.
    if (moved || moments) {
      this.lastTimedAt = performance.now();
      this.markDirty(!this.playing);
    }
  }


  /** Waits for the in-flight frames on the GPU till at most `keep` remain (and async rest checks when draining to 0). */
  protected async flushPendingWork(keep = 0): Promise<void> {
    while (this.pendingWork.length > keep) await this.pendingWork[0];
    if (keep === 0 && this.restStatPending) {
      while (this.restStatPending.length > 0) await this.restStatPending[0];
    }
  }

  /** Destroys `res` once the moving frames on the GPU are done with it. */
  protected retire(res: { destroy(): void } | null | undefined): void {
    if (!res) return;
    const last = this.pendingWork[this.pendingWork.length - 1];
    if (last) {
      void last.finally(() => res.destroy());
    } else {
      res.destroy();
    }
  }

}
