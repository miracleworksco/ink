// The player's scenes: a bundle loaded (its buffers written, its passes compiled, the compiled
// formulas swapped in later), and a delta applied in place.

import { checkGeometry, type PendingBundle, type SceneBundle, type SceneDelta, type SceneManifest } from '../bundle';
import { NO_TREE, SceneState, fitPose, type V3 } from '../nav';
import { CLEAR_WGSL, liveWgsl } from '../shaders';
import { COMPILE_BATCH, FIRST_FORMULA_ROUNDS } from '../frame';
import { buildOpsReg64, rewritePatchOpsReg64 } from '../ops_reg64';
import { bank0Words, geoRoom, geoSplitOf, makeGeoHi } from '../geometry';
import {
  formulaPassesOf,
  noPasses,
  passFlagsOf,
  sameFlags,
  shaderPlan,
  upgradeFormula,
  upgradeJobs,
  type Pass,
  type PassJob,
  type PlanFlags,
  type ShaderPlan,
} from '../shader_plan';
import { PlayerParts } from './parts';

export interface LoadBundleOptions {
  /** Preserve the current camera pose, center, and radius (ideal for progressive preview -> exact swaps). */
  preserveCamera?: boolean;
  /** The bundle's revision (ink-engine `x-ink-bundle-revision`): a delta from it may follow (`applyDelta`). */
  revision?: number;
}

/** Bundles and deltas loaded into the player. */
export abstract class PlayerScene extends PlayerParts {
  /** `geoBuf`'s size: room past the scene's words for a delta's (`applyDelta`). */
  private geoCapBytes = 0;
  private opsReg64 = false;
  /** What the passes were made for that a delta may change (`passFlagsOf`): another, and a delta is refused. */
  private passFlags = '';
  private revision: number | null = null;
  private hasLoadedOnce = false;
  protected rootGpuError: string | null = null;
  private bgCompile: Promise<void> = Promise.resolve();

  /**
   * The scene's background passes made and put to use (a moving picture's own, the compiled
   * formulas'). They wait for the scene's first picture (`afterFirstPicture`); a caller that asks
   * for them may draw none, so asking begins them.
   */
  get compileReady(): Promise<void> {
    this.firstPictureShown();
    return this.bgCompile;
  }

  /**
   * Show a bundle; one still inflating (`readBundleAsync`) has its passes compiled from its
   * manifest meanwhile (`prewarm`), its payload awaited where its buffers are written.
   */
  async loadBundle(source: SceneBundle | PendingBundle, options?: LoadBundleOptions): Promise<void> {
    const gen = ++this.generation;
    const tUpload0 = performance.now();
    // Pause speculative base-library shader warmup while this scene loads, compiles its own
    // passes, renders its first picture, and finishes any deferred formula shader upgrades.
    this.pipes.pauseWarm();
    let warmHeld = true;
    let handedOff = false;
    const releaseWarm = () => {
      if (!warmHeld) return;
      warmHeld = false;
      this.pipes.resumeWarm();
    };
    try {
    const warm = 'buffer' in source ? null : this.prewarm(source.manifest);
    const preserveCamera = Boolean(options?.preserveCamera && (this.state || this.hasLoadedOnce));
    if (preserveCamera) {
      if (this.state) {
        this.lastSelectedPaths = this.selectedPaths();
        this.pendingSelectedQuery = null;
        this.pendingSelectedIndices = null;
      }
    } else {
      // A fresh open invalidates the previous model's identity immediately so a superseding
      // preserveCamera reload before commit never inherits the old model's pose or playhead.
      this.hasLoadedOnce = false;
      this.lastSelectedPaths = [];
      this.pendingSelectedQuery = null;
      this.pendingSelectedIndices = null;
      this.lastOverrideEntries = null;
      this.slicePlane = null;
      this.playing = false;
      this.stopGlide();
    }

    // Immediately detach active passes & bind groups so requestAnimationFrame / step()
    // cannot submit against old buffers while we wait to destroy and replace them.
    this.rootGpuError = null;
    this.bgUpgrading = false;
    this.previewHeld = false;
    // (A load this one supersedes: its background passes wait for no picture of it.)
    this.firstPictureShown();
    this.state = null;
    this.gbufState = null;
    this.gbufPose = null;
    this.passes = noPasses();
    this.directLut = null;
    this.sheetsOverrideJob = null;
    this.sheetsOverrideLoading = false;
    this.groundDirty = true;
    this.ground.clear();
    this.display.unbind(true);
    this.arrows.unbind();
    this.aoFilters.unbind();
    this.forgetHistory();

    // Wait for any in-flight GPU frame to finish before destroying old buffers.
    const hadGpuScene = Boolean(this.geoBuf || this.tablesBuf || this.instBuf || this.geoHiTex);
    await this.idle();
    if (hadGpuScene) await this.device.queue.onSubmittedWorkDone();
    if (this.stale(gen)) return;
    const bundle = 'buffer' in source ? source : await source.bundle;
    if (this.stale(gen)) return;

    if (!Number.isSafeInteger(bundle.binOffset) || bundle.binOffset < 0 || bundle.binOffset % 4 !== 0) {
      throw new Error('Invalid geometry payload offset');
    }
    checkGeometry(bundle.manifest, bundle.buffer.byteLength - bundle.binOffset);
    const state = new SceneState(bundle);
    this.state = state;
    this.hasLoadedOnce = true;
    const m = bundle.manifest;
    this.hasFormulas = m.has_moving && m.marched > 0;
    this.selectedInst = -1;
    this.selectedSet.clear();
    this.selectedCount = 0;
    this.overridesDirty = false;
    this.motionDirty = false;
    this.timeMotionDirty = false;
    this.dirtyOverrideInsts.clear();
    this.pendingComposite = false;
    this.hiResTiles = [];
    this.hiResTileIdx = 0;
    this.hiResValid = false;
    this.hiResGbufDirty = false;
    // Drop previous model's display, TAA history, and 5K snap-back textures so stale
    // frames from an earlier model can never bleed into the newly opened scene.
    if (!preserveCamera) this.display.drop();
    this.time = preserveCamera
      ? (m.time_span ? Math.min(Math.max(this.time, m.time_span[0]), m.time_span[1]) : 0)
      : (m.time_span ? m.time_span[0] : 0);
    if (!m.time_span) this.playing = false;
    const savedMoments = preserveCamera && m.time_span ? state.setTime(this.time).moments : null;
    if (preserveCamera && this.lastOverrideEntries) {
      this.restoreOverrides(this.lastOverrideEntries);
    }

    if (!preserveCamera) {
      this.lastOverrideEntries = null;
      this.lastSelectedPaths = [];
      this.pendingSelectedQuery = null;
      this.pendingSelectedIndices = null;
      this.arrows.explicit = [];
      this.arrows.all = [];
      this.simOverlay.setOverlays([], () => {});
      this.onScalarOverlayChange?.(null);
    }
    this.simOverlay.setPartPaths(m.instances.map((i) => i.path));
    this.simOverlay.invalidateScene();
    const pendingQuery = preserveCamera ? this.pendingSelectedQuery : null;
    const pendingIndices = preserveCamera ? this.pendingSelectedIndices : null;
    this.pendingSelectedQuery = null;
    this.pendingSelectedIndices = null;
    if (pendingIndices !== null) {
      this.selectPaths(m.instances, null, pendingIndices);
    } else {
      const resolvedPaths = pendingQuery
        ? this.matchParts(pendingQuery).map((i) => m.instances[i].path)
        : preserveCamera && this.lastSelectedPaths.length > 0
          ? this.lastSelectedPaths
          : null;
      this.selectPaths(m.instances, resolvedPaths);
    }

    const tables = state.buildTables(state.rebuildInstances());
    this.useTables(tables);

    // Upload static packed geometry [prg | tree | surf] across Bank 0 and `geo_hi` (geometry.ts).
    const totalGeoWords = m.geo_bytes / 4;
    const { geoSplit, limitWords } = geoSplitOf(this.device, m.geo_bytes);
    this.geoSplit = geoSplit;
    const bank0Bytes = geoSplit * 4;
    const geoAt = bundle.binOffset + m.geo_offset;
    // Stage a rewritten copy of the ops section (64-register boolean DAGs) for GPU upload
    // without mutating the caller's bundle buffer, so `inside()` needs zero local-memory stack.
    const opsStaged = buildOpsReg64(new Uint8Array(bundle.buffer, geoAt, m.geo_bytes), m.meta_ops, m.tree_at, bank0Bytes, m.patch_ops_offsets);
    const opsReg64 = opsStaged.ok;
    this.opsReg64 = opsReg64;
    const hiWords = totalGeoWords - geoSplit;
    const useGeoHi = hiWords > 0;
    // (Room past the words for a delta's, `applyDelta`, where they are all in Bank 0.)
    this.geoCapBytes = useGeoHi ? Math.max(bank0Bytes, 16) : geoRoom(bank0Bytes, limitWords * 4);
    this.geoBuf?.destroy();
    this.geoBuf = this.storageBuf('geo', this.geoCapBytes, GPUBufferUsage.COPY_SRC);
    if (bank0Bytes > 0) {
      this.device.queue.writeBuffer(this.geoBuf, 0, bundle.buffer, geoAt, bank0Bytes);
      for (const w of opsStaged.writes) {
        this.device.queue.writeBuffer(this.geoBuf, w.at, w.bytes);
      }
    }
    this.geoHiTex?.destroy();
    const hi = useGeoHi ? new Uint32Array(bundle.buffer, geoAt + bank0Bytes, hiWords) : null;
    this.geoHiTex = makeGeoHi(this.device, hi);
    this.geoHiView = this.geoHiTex.createView({ dimension: '2d-array' });
    this.geoHiWords = hi;
    if (savedMoments) {
      this.uploadMoments(savedMoments);
    }

    // Upload tables [tlas | irec | looks] (with bounded headroom for dynamic motion TLAS & override rebuilds)
    const tablesCapBytes = Math.max(tables.words.byteLength + Math.min(tables.words.byteLength, 4 * 1024 * 1024), 1024);
    this.tablesCapBytes = tablesCapBytes;
    this.tablesBuf?.destroy();
    this.tablesBuf = this.storageBuf('tables', tablesCapBytes);
    this.device.queue.writeBuffer(this.tablesBuf, 0, tables.words);

    this.instBuf?.destroy();
    this.instBuf = this.storageBuf('insts', Math.max(state.instWords.byteLength, 16));
    this.device.queue.writeBuffer(this.instBuf, 0, state.instWords);

    // Fit home camera on a fresh model; preserveCamera keeps the live pose/glide across awaits.
    if (!preserveCamera) {
      const [lo, hi] = state.sweptBounds();
      const fitted = fitPose(lo, hi, this.aspect(), -55, 30, this.fitInsets);
      this.pose = fitted.pose;
      this.center = fitted.center;
      this.radius = fitted.radius;
    }
    this.lastLodRad = 0;
    this.pendingMoments = null;
    this.uploadMs = performance.now() - tUpload0;

    // Compile compute pipelines; when a model has many compiled formula groups
    // (e.g. CoreXY's belts), boot immediately on the fast interpreter (~170 ms)
    // and hot-swap the compiled formula passes in the background.
    const tComp0 = performance.now();
    const hasClear = this.roots[1] !== NO_TREE;
    const flags = { useGeoHi, opsReg64, hasClear };
    const plan = warm && sameFlags(warm.flags, flags) ? warm.plan : this.planShaders(m, flags);
    state.allowClearOverrides = plan.sheetsSupportsFormulas;
    if (!plan.sheetsSupportsFormulas && state.overrides.size > 0) {
      this.uploadTables(state.buildTables(state.rebuildInstances()));
      this.device.queue.writeBuffer(this.instBuf!, 0, state.instWords);
    }
    this.usingInterp = plan.usingInterp;
    // Heavy interpreter scenes (e.g. >80k refused boxes) start banded (rowsPerBand > 0: a
    // preview first, fewer rounds while moving), kept after a hybrid upgrade while any formula
    // is still interpreted; step() sizes the bands from then on by their measured cost.
    const bandRows = (interpreted: boolean) => (interpreted && m.marched > 80_000 ? 64 : 0);
    this.rowsPerBand = bandRows(this.usingInterp || Boolean(plan.hybridCode));
    this.pacedBands = true;
    this.bandPxMs = 0;
    this.watchdogBand = false;
    this.eyeRounds = FIRST_FORMULA_ROUNDS;
    this.lampRounds = FIRST_FORMULA_ROUNDS;
    this.movingEyeRounds = FIRST_FORMULA_ROUNDS;
    this.movingLampRounds = FIRST_FORMULA_ROUNDS;
    this.movingOverflowHold = 0;
    this.overflowBandRows = 0;
    this.movingScale = this.rowsPerBand > 0 ? 0.5 : 0.75;
    this.auto.survival = false;

    const makePass = async (j: PassJob): Promise<Pass> => ({ label: j.label, pipeline: await this.pipes.compute(j.label, j.entry, j.code), bindings: j.bindings, group: null });
    this.aoJobs = plan.aoJobs;
    this.sheetsOverrideJob = plan.sheetsOverrideJob;
    const jobs = plan.jobs.map(makePass);
    this.passFlags = passFlagsOf(m, hasClear, state.allowClearOverrides);
    this.revision = options?.revision ?? null;

    // A frame's clears as dispatches (its one compute pass: `step`); the painted pixels' count where there is paint.
    const clearJob = (entry: string, bindings: number[]) => makePass({ label: entry, entry, code: liveWgsl(CLEAR_WGSL, entry), bindings });
    const clearJobs = Promise.all([
      clearJob('clear_frame', [42, 52]),
      clearJob('clear_left', [42]),
      clearJob('clear_fatom', [52]),
      ...(plan.paintAt === null ? [] : [clearJob('clear_painted', [42])]),
    ]);
    const [compiled, clears] = await Promise.all([Promise.all(jobs), clearJobs]);
    if (this.stale(gen)) return;
    // (A first picture's passes alone: moving ones draw with these until theirs are made, AO's when it is on.)
    const p = this.passes;
    [p.eye, p.sheets, p.lamp, p.shade, p.planSheets] = [compiled[0], compiled[1], compiled[2], [compiled[3], null], compiled[4]];
    this.eyeLod = plan.eyeLod;
    [p.shadePaint, p.planPaint] = plan.paintAt === null ? [null, null] : [[compiled[plan.paintAt], null], compiled[plan.paintAt + 1]];
    p.sheetsPaint = plan.sheetsPaintAt === null ? null : compiled[plan.sheetsPaintAt];
    if (state.hasAppearanceOverrides()) this.ensureSheetsOverride();
    p.clears = { frame: clears[0], left: clears[1], fatom: clears[2], painted: clears[3] ?? null };
    p.formula = formulaPassesOf(plan, compiled);
    // (Its groups' bytes go in `fmem` with it, told only once their shaders march: `directBin`.)
    this.directLut = p.formula ? plan.directLut : null;

    this.shaderCompileMs = performance.now() - tComp0;
    this.roomPixels = 0; // force frame buffer alloc + bind
    this.ensureFrameBuffers(Math.max(this.canvas.width, 1) * Math.max(this.canvas.height, 1));

    this.ensureAo();

    // A moving picture's own passes and compiled-formula upgrades, overlapped through a bounded
    // worker pool (COMPILE_BATCH) so heavy fnormal/fmarch shaders start as soon as slots open
    // instead of waiting behind moving()'s `await this.idle()` or batch stragglers.
    const { eyeFast, lampFast, sheetsFast, sheetsFastPaint, eyeAgainFast, lampAgainFast } = plan.moving;
    const movingList = [eyeFast, lampFast, sheetsFast, sheetsFastPaint, eyeAgainFast, lampAgainFast];
    const upgrade = upgradeJobs(plan, this.fused);
    // The floor's map, made with the first picture after its rays' pass is (till then the floor has no shade of it).
    Promise.all([makePass(plan.groundJob), this.ground.whenReady])
      .then(([pass]) => {
        if (this.stale(gen)) return;
        this.bindPass(pass);
        p.ground = pass;
        this.groundDirty = true;
        this.invalidateShading();
      })
      .catch((e) => console.warn('[ground shade]', e));
    // On a warm reload install already compiled passes before the caller can step into
    // an interpreter preview. Never wait behind a superseded load's compile workers.
    const cached = !this.bgCompileActive && upgrade !== null &&
      [...movingList, ...upgrade].every((j) => !j || this.pipes.ready(j.entry, j.code));
    this.markDirty(this.rowsPerBand > 0 && (!cached || Boolean(plan.hybridCode)));
    this.previewEpoch = -1;
    this.bgUpgrading = Boolean(plan.deferCompiled && plan.fastTexts);
    this.previewHeld = this.bgUpgrading;
    // Compiled only once the first picture is on the screen (`step`), unless every one is made
    // already: a 1,155-body robot's sixteen, begun with its first picture, held that picture back.
    const background = [...movingList, ...(upgrade ?? [])].filter((j): j is PassJob => j !== null);
    const firstPicture = background.every((j) => this.pipes.ready(j.entry, j.code))
      ? Promise.resolve()
      : new Promise<void>((shown) => (this.afterFirstPicture = shown));
    this.bgCompile = firstPicture.then(async () => {
      type BgTask = { kind: 'moving'; idx: number; job: PassJob } | { kind: 'upgrade'; idx: number; job: PassJob };
      const tasks: BgTask[] = [];
      let upgradeRemaining = 0;
      if (upgrade) {
        // Queue critical-path compiled formula upgrades (largest first) ahead of moving passes
        // so the crisp settled frame is never queued behind optional camera-drag shaders.
        const order = upgrade.map((job, idx) => ({ job, idx })).sort((a, b) => b.job.code.length - a.job.code.length);
        for (const { job, idx } of order) tasks.push({ kind: 'upgrade', idx, job });
        upgradeRemaining = upgrade.length;
      }
      let movingRemaining = 0;
      movingList.forEach((job, idx) => {
        if (job) {
          tasks.push({ kind: 'moving', idx, job });
          movingRemaining++;
        }
      });
      const movingMade: (Pass | null)[] = new Array(movingList.length).fill(null);
      let movingFailed = false;
      let movingInstalled: Promise<void> = Promise.resolve();
      const installMoving = () => {
        movingInstalled = (async () => {
          if (movingFailed) return;
          // Yield once so callers immediately stepping after `loadBundle` don't race synchronous cache hits.
          await Promise.resolve();
          await this.idle();
          if (this.stale(gen)) return;
          for (const pass of movingMade) if (pass) this.bindPass(pass);
          [p.eyeFast, p.lampFast, p.sheetsFast, p.sheetsFastPaint, p.eyeAgainFast, p.lampAgainFast] = movingMade;
        })();
      };
      const fast: Pass[] = upgrade ? new Array(upgrade.length) : [];
      let upgradeFailed = false;
      let upgradeInstalled: Promise<void> = Promise.resolve();
      const installUpgrade = () => {
        upgradeInstalled = (async () => {
          if (!upgrade || upgradeFailed || this.stale(gen)) return;
          await this.idle();
          if (this.stale(gen) || !p.formula) return;
          upgradeFormula(p.formula, plan, fast);
          this.writeLutCount();
          this.bgUpgrading = false;
          this.previewHeld = false;
          this.usingInterp = false;
          this.rowsPerBand = bandRows(Boolean(plan.hybridCode));
          this.bandPxMs = 0; // (the interpreter's cost per pixel is not the compiled passes')
          // (Bands waited on one by one only where the scene is still banded: else the first frames
          // after the upgrade queue their bands back to back and measure them.)
          this.pacedBands = this.rowsPerBand > 0;
          this.rebindAll();
          this.markDirty(false);
        })();
      };
      if (movingRemaining === 0) installMoving();
      let cursor = 0;
      const worker = async () => {
        while (cursor < tasks.length && !this.stale(gen)) {
          const task = tasks[cursor++];
          if (task.kind === 'upgrade' && upgradeFailed) continue;
          await this.runInCompileBatch(async () => {
            if (this.stale(gen)) return;
            if (task.kind === 'moving') {
              try {
                movingMade[task.idx] = await makePass(task.job);
              } catch (e) {
                if (!movingFailed) console.warn('[moving passes]', e);
                movingFailed = true;
              }
              if (--movingRemaining === 0) installMoving();
            } else {
              if (!upgradeFailed) {
                try {
                  fast[task.idx] = await makePass(task.job);
                } catch (e) {
                  if (!upgradeFailed) console.warn('[background compile]', e);
                  // The last pair only accelerates motion. The original hybrid group
                  // still covers these boxes if either optional shader fails.
                  if (!(plan.movingHybrid && task.idx >= fast.length - 2)) {
                    upgradeFailed = true;
                  }
                }
              }
              if (--upgradeRemaining === 0) installUpgrade();
            }
          });
        }
      };
      await Promise.all(Array.from({ length: Math.min(COMPILE_BATCH, tasks.length) }, () => worker()));
      await Promise.all([movingInstalled, upgradeInstalled]);
    })
      .catch((e) => console.warn('[background compile]', e))
      // (Made or not: where no compiled passes' picture comes, the interpreter's is drawn as it was.)
      .finally(() => {
        if (!this.stale(gen)) this.previewHeld = false;
        releaseWarm();
      });
    // Hand off warm-pause ownership to `bgCompile.finally(...)` now that it is scheduled.
    handedOff = true;
    if (cached) await this.bgCompile;
    } finally {
      if (!handedOff) releaseWarm();
    }
  }

  private planShaders(m: SceneManifest, flags: PlanFlags): ShaderPlan {
    return shaderPlan(m, flags, this.fused, this.lodMode !== 'auto', this.device.adapterInfo?.vendor === 'amd');
  }

  /**
   * Begin compiling the passes a manifest's scene likely takes (`shaderPlan`) before its payload
   * is read: its ops in 64 registers where they are in Bank 0, its clear instances the manifest's.
   */
  private prewarm(m: SceneManifest): { flags: PlanFlags; plan: ShaderPlan } {
    const geoSplit = geoSplitOf(this.device, m.geo_bytes).geoSplit;
    const flags = {
      useGeoHi: geoSplit < m.geo_bytes / 4,
      opsReg64: m.tree_at <= geoSplit,
      hasClear: m.instances.some((i) => i.clear),
    };
    const plan = this.planShaders(m, flags);
    for (const j of plan.jobs) {
      this.pipes.compute(j.label, j.entry, j.code).catch(() => {});
    }
    return { flags, plan };
  }

  /** The revision of the scene shown (`LoadBundleOptions.revision`, or a delta's), if known. */
  get bundleRevision(): number | null {
    return this.revision;
  }

  /** Snapshot of the currently loaded bundle and revision (for temporary target-isolated captures). */
  getLoadedBundle(): { bundle: SceneBundle; revision: number | null } | null {
    if (!this.state) return null;
    return { bundle: this.state.bundle, revision: this.revision };
  }

  getInstanceCount(): number {
    return this.state ? this.state.bundle.manifest.instances.length : 0;
  }

  getInstancePaths(): string[] {
    return this.state ? this.state.bundle.manifest.instances.map((i) => i.path) : [];
  }

  /**
   * Apply a delta (`parseDelta`) from the scene shown, keeping every pipeline, the camera, the
   * selection and the overrides: its words written after the geometry's, its instances, looks and
   * motion in place of theirs. False, the scene as it was, where the delta is not from the
   * revision shown, or needs other passes or more room than Bank 0 has: then load the bundle.
   */
  async applyDelta(delta: SceneDelta): Promise<boolean> {
    const gen = this.generation;
    const tUpload0 = performance.now();
    const old = this.state;
    const d = { ...delta.manifest };
    if (!old || !this.passes.eye || !this.geoBuf || this.revision === null || d.base_revision !== this.revision) return false;
    const was = old.bundle.manifest;
    const limitBytes = bank0Words(this.device) * 4;
    const baseBytes = was.geo_bytes;
    if (!Number.isSafeInteger(d.base_geo_words) || d.base_geo_words * 4 !== baseBytes ||
        this.geoSplit * 4 < baseBytes || d.geo_bytes > limitBytes ||
        delta.patch.byteLength !== d.patch_geo_bytes || d.patch_geo_bytes % 4 !== 0 ||
        baseBytes + d.patch_geo_bytes !== d.geo_bytes) return false;
    // Snapshot the appended bytes before waiting for the GPU. The upload and a later
    // snapshot restore must agree even if the caller reuses the delta's backing store.
    let mergedGeo: ArrayBuffer | null = null;
    let patch = delta.patch;
    if (patch.byteLength > 0) {
      const out = new Uint8Array(d.geo_bytes);
      out.set(new Uint8Array(old.bundle.buffer, old.bundle.binOffset + was.geo_offset, baseBytes));
      out.set(patch, baseBytes);
      mergedGeo = out.buffer;
      patch = out.subarray(baseBytes);
    }
    if (this.opsReg64 && d.patch_ops_offsets.length > 0) {
      patch = patch.slice();
      if (!rewritePatchOpsReg64(patch, baseBytes, was.meta_ops * 4, d.patch_ops_offsets)) return false;
    }
    const manifest: SceneManifest = {
      ...was,
      name: d.name,
      lo: d.lo,
      hi: d.hi,
      cell: d.cell,
      clear_needs_formulas: d.clear_needs_formulas,
      clear_has_formulas: d.clear_has_formulas,
      bodies: d.bodies,
      shown: d.shown,
      instances: d.instances,
      looks: d.looks,
      moving_parts: d.moving_parts,
      deforming_bodies: d.deforming_bodies,
      time_span: d.time_span,
      motion: d.motion,
      geo_offset: mergedGeo ? 0 : was.geo_offset,
      geo_bytes: d.geo_bytes,
      patch_ops_offsets: [...(was.patch_ops_offsets ?? []), ...d.patch_ops_offsets],
    };
    const motion = d.motion_kept ? old.bundle : delta;
    const bundle: SceneBundle = {
      manifest,
      buffer: mergedGeo ?? old.bundle.buffer,
      binOffset: mergedGeo ? 0 : old.bundle.binOffset,
      motionXf: motion.motionXf,
      motionGroupXf: motion.motionGroupXf,
      motionMemberRel: motion.motionMemberRel,
      motionMoments: motion.motionMoments,
    };
    const state = new SceneState(bundle);
    state.allowClearOverrides = old.allowClearOverrides;
    // Hold idlePending through both onSubmittedWorkDone() and the GPU buffer swap so step()
    // cannot begin a frame against old resources while the delta waits to commit.
    return this.runIdle(async () => {
      await this.device.queue.onSubmittedWorkDone();
      if (this.stale(gen) || this.state !== old) return false;
      // Read live playhead, overrides, and selection AFTER draining the GPU so active drags,
      // joint scrubs, or clicks that arrived during the await are never overwritten.
      const nextTime = manifest.time_span
        ? Math.min(Math.max(this.time, manifest.time_span[0]), manifest.time_span[1])
        : 0;
      const moments = manifest.time_span ? state.setTime(nextTime).moments : null;
      const overrides = this.lastOverrideEntries ? this.lastOverrideEntries.map((e) => ({ ...e })) : null;
      const selected = this.selectedPaths();
      this.state = state;
      if (overrides) this.restoreOverrides(overrides);
      const tables = state.buildTables(state.rebuildInstances());
      if (passFlagsOf(manifest, tables.roots[1] !== NO_TREE, state.allowClearOverrides) !== this.passFlags) {
        this.state = old;
        if (overrides) this.lastOverrideEntries = overrides;
        return false;
      }
      this.time = nextTime;
      if (!manifest.time_span) this.playing = false;
      this.pendingMoments = null;
      this.motionDirty = false;
      this.timeMotionDirty = false;
      this.overridesDirty = false;
      this.forgetHistory();
      this.dirtyOverrideInsts.clear();
      this.pendingComposite = false;
      this.lastLodRad = 0;
      if (d.geo_bytes > this.geoCapBytes) {
        const cap = geoRoom(d.geo_bytes, limitBytes);
        const grown = this.storageBuf('geo', cap, GPUBufferUsage.COPY_SRC);
        const enc = this.device.createCommandEncoder();
        enc.copyBufferToBuffer(this.geoBuf!, 0, grown, 0, baseBytes);
        this.device.queue.submit([enc.finish()]);
        this.geoBuf!.destroy();
        this.geoBuf = grown;
        this.geoCapBytes = cap;
      }
      if (d.patch_geo_bytes > 0) {
        this.device.queue.writeBuffer(this.geoBuf!, baseBytes, patch);
      }
      this.geoSplit = d.geo_bytes / 4;
      this.simOverlay?.setPartPaths(manifest.instances.map((i) => i.path));
      this.simOverlay?.invalidateScene();
      this.selectPaths(manifest.instances, selected);
      this.uploadTables(tables);
      if (!this.instBuf || this.instBuf.size < state.instWords.byteLength) {
        this.instBuf?.destroy();
        this.instBuf = this.storageBuf('insts', Math.max(state.instWords.byteLength, 16));
      }
      this.device.queue.writeBuffer(this.instBuf, 0, state.instWords);
      this.uploadMoments(moments);
      this.revision = d.revision;
      this.uploadMs = performance.now() - tUpload0;
      this.shaderCompileMs = 0;
      this.rebindAll();
      this.groundDirty = true;
      this.markDirty(false);
      return true;
    });
  }
}
