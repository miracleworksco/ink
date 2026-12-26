// The player's scenes: a bundle loaded (its buffers written, its passes compiled, the compiled
// formulas swapped in later), and a delta applied in place.

import { checkGeometry, withoutGeometry, type ArrivingPayload, type PendingBundle, type SceneBundle, type SceneDelta, type SceneManifest } from '../bundle';
import { NO_TREE, SceneState, fitPose } from '../nav';
import { CLEAR_WGSL, liveWgsl } from '../shaders';
import { AT_REST_MS, BANDED_BOXES, COMPILE_BATCH, FIRST_FORMULA_ROUNDS, LEFT_OLD_MS, PREVIEW_HELD_MS, READ_BESIDE_MS, READ_FREE_MS } from '../frame';
import { buildOpsReg64, rewritePatchOpsReg64, writesOver } from '../ops_reg64';
import { sharesPaint } from '../device';
import { bank0Words, geoRoom, geoSplitOf, makeGeoHi, readGeo, writeGeo } from '../geometry';
import { GhostGrain, QUALITY } from '../quality';
import {
  formulaPassesOf,
  noPasses,
  hasFormulasOf,
  passFlagsOf,
  sameFlags,
  shaderPlan,
  upgradeFormula,
  normalJobs,
  firstJobs,
  lateJobs,
  movingJobs,
  upgradeJobs,
  upgradeNormals,
  type Pass,
  type PassJob,
  type PlanFlags,
  type ShaderPlan,
} from '../shader_plan';
import type { CameraState } from './camera';
import { occurrences, PlayerParts } from './parts';

export interface LoadBundleOptions {
  /** Preserve the current camera pose, center, and radius (ideal for progressive preview -> exact swaps). */
  preserveCamera?: boolean;
  /** Where the camera starts, instead of at a fit of the whole model, when there is none to preserve: a lost device's view. */
  camera?: CameraState;
  /** The bundle's revision (ink-engine `x-ink-bundle-revision`): a delta from it may follow (`applyDelta`). */
  revision?: number;
}

/** Done when all but `n` of `work` are. */
function allBut(n: number, work: Promise<unknown>[]): Promise<void> {
  let left = work.length - n;
  return new Promise((done, failed) => {
    if (left <= 0) done();
    for (const w of work) w.then(() => --left === 0 && done(), failed);
  });
}

/** Whether anything may be drawn clear: now (someone may see through a solid part), or once a clear part named already has its shape. */
function drawsClear(m: SceneManifest, roots: readonly number[]): boolean {
  return roots[1] !== NO_TREE || m.instances.some((i) => i.clear);
}

/** Bundles and deltas loaded into the player. */
export abstract class PlayerScene extends PlayerParts {
  /** `geoBuf`'s size: room past the scene's words for a delta's (`applyDelta`). */
  private geoCapBytes = 0;
  private opsReg64 = false;
  /** What the passes were made for that a delta may change (`passFlagsOf`): another, and a delta is refused. */
  private passFlags = '';
  private revision: number | null = null;
  /** The scene's moment words as it was loaded: the GPU's are those of the moment shown. */
  private firstMoments = new Uint32Array(0);
  protected hasLoadedOnce = false;
  protected rootGpuError: string | null = null;
  private bgCompile: Promise<void> = Promise.resolve();
  /** Begins the library's other shaders, for scenes to come: once the first scene has all its own, whose first picture they held up. */
  protected warmLibrary: (() => void) | null = null;

  /**
   * The scene's background passes made and put to use (a moving picture's own, the compiled
   * formulas'). They wait for the scene's first picture (`afterFirstPicture`); a caller that asks
   * for them may draw none, so asking begins them.
   */
  get compileReady(): Promise<void> {
    this.firstPictureShown();
    return this.bgCompile;
  }

  abstract handleUncapturedGpuError(msg: string): void;

  /** The late passes this quality's picture uses, in use (begun by the asking); refused where one could not be made. */
  protected async latesUsed(): Promise<void> {
    // (Again where another scene took this one's place meanwhile: its own.)
    for (let seen; seen !== this.lates; ) {
      seen = this.lates;
      if (this.passesLate) this.firstPictureShown();
      const unlessGone = (why: unknown) => {
        if (seen === this.lates) throw why;
      };
      if (this.sheetsLate) await seen.sheets.catch(unlessGone);
      if (QUALITY[this.resolvedQuality].shadows && !this.lampMade()) await seen.lamps.catch(unlessGone);
    }
  }

  /**
   * Show a bundle; one still inflating (`readBundleAsync`) has its passes compiled from its
   * manifest meanwhile (`prewarm`), its payload awaited where its buffers are written.
   */
  async loadBundle(source: SceneBundle | PendingBundle, options?: LoadBundleOptions): Promise<void> {
    let gen = ++this.generation;
    const tUpload0 = performance.now();
    // Pause speculative base-library shader warmup while this scene loads, compiles its own
    // passes, renders its first picture, and finishes any deferred formula shader upgrades.
    this.pipes.pauseWarm();
    this.pipes.readGap = this.readGap;
    let warmHeld = true;
    let handedOff = false;
    const releaseWarm = () => {
      if (!warmHeld) return;
      warmHeld = false;
      this.pipes.resumeWarm();
    };
    try {
    // A scene that takes the place of one shown: that is drawn, and moved, till this one is here with its first passes made.
    const beside = Boolean(options?.preserveCamera && this.state && this.passes.eye);
    const warm = beside || !('buffer' in source) ? this.prewarm(source.manifest, !beside) : null;
    if (beside) {
      this.previewHeld = false;
      this.firstPictureShown();
      const { jobs } = warm!.plan;
      const later = [...(upgradeJobs(warm!.plan, this.fused) ?? []), ...movingJobs(warm!.plan)];
      const ready = [...jobs, ...later].every((j) => !j || this.pipes.ready(j.entry, j.code));
      const makePasses = async () => {
        // Turned by hand, it is turned on till it is let go of: making passes would hold it up (`atRest`). Not for good:
        // what is shown is the old one. And a motion that plays, which the page may do itself (`setTime`), may never end.
        const from = performance.now();
        const goesOn = () => this.playing || performance.now() - this.lastTimedAt < AT_REST_MS || performance.now() - from > LEFT_OLD_MS;
        if (!ready) await this.atRest(() => this.stale(gen) || goesOn());
        if (this.stale(gen)) return;
        await Promise.all(jobs.map((j) => this.pipes.compute(j.label, j.entry, j.code).catch(() => {})));
        // One that plays, plays on till this one can be drawn as fast.
        if (this.playing) await Promise.all(later.map((j) => j && this.runInCompileBatch(() => this.pipes.computeInTurn(j.label, j.entry, j.code)).catch(() => {})));
      };
      await Promise.all([makePasses(), 'buffer' in source ? source : source.bundle]);
      if (this.stale(gen)) return;
      // (What was begun for that one meanwhile, a frame between its bands, is no more this one's than what was before.)
      gen = ++this.generation;
    } else if (this.state && 'arriving' in source) {
      // (One shown stays till all of the next is here: its sending may yet fail.)
      await source.bundle;
      if (this.stale(gen)) return;
    }
    const preserveCamera = Boolean(options?.preserveCamera && (this.state || this.hasLoadedOnce));
    if (preserveCamera) {
      if (this.state) {
        this.savedSelection = occurrences(this.state, this.getSelectedInstances());
        this.pendingSelectedQuery = null;
        this.pendingSelectedIndices = null;
      }
    } else {
      // A fresh open invalidates the previous model's identity immediately so a superseding
      // preserveCamera reload before commit never inherits the old model's pose or playhead.
      this.hasLoadedOnce = false;
      this.savedSelection = [];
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
    this.setUndrawn([]);
    this.state = null;
    this.gbufState = null;
    this.gbufPose = null;
    this.passes = noPasses();
    this.passesLate = this.sheetsLate = false;
    this.lates = { sheets: Promise.resolve(), lamps: Promise.resolve() };
    this.directLut = null;
    this.hasFormulaBin = false;
    this.sheetsOverrideJobs = null;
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
    // (One still being sent goes to the GPU as it comes.)
    const m = source.manifest;
    let payload = 'buffer' in source ? undefined : source.arriving;
    if (!payload) {
      const { buffer, binOffset } = 'buffer' in source ? source : await source.bundle;
      payload = { buffer, binOffset, binLen: buffer.byteLength - binOffset };
      if (this.stale(gen)) return;
    }
    const sent = await this.sendGeometry(m, payload, gen);
    if (!sent) return;
    const bundle = 'buffer' in source ? source : await source.bundle;
    if (this.stale(gen)) return;
    const { opsReg64, geoSplit } = this;
    const { geoAt } = sent;
    const useGeoHi = geoSplit < m.geo_bytes / 4;
    const hi = useGeoHi ? new Uint32Array(bundle.buffer, geoAt + geoSplit * 4, m.geo_bytes / 4 - geoSplit) : null;
    // (Beside all below, which reads none of it: its passes' code takes the page as long to write.)
    const uploaded = sent.low.then((all) => (all ? makeGeoHi(this.device, hi, () => this.stale(gen)) : null));
    uploaded.catch(() => {});
    // (Kept only where a moment's words are among them: `writeGeoHi` writes those beside them again.)
    this.geoHiWords = hi && m.moment_words > 0 && m.moment_at + m.moment_words > geoSplit ? hi.slice() : null;
    this.firstMoments = new Uint32Array(bundle.buffer.slice(geoAt + m.moment_at * 4, geoAt + (m.moment_at + m.moment_words) * 4));

    const state = new SceneState(withoutGeometry(bundle));
    this.state = state;
    this.hasLoadedOnce = true;
    this.floorZ = m.lo[2];
    this.hasFormulas = hasFormulasOf(m);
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
      this.savedSelection = [];
      this.pendingSelectedQuery = null;
      this.pendingSelectedIndices = null;
      this.arrows.explicit = [];
      this.arrows.all = [];
      this.simOverlay.setOverlays([], () => {});
      this.onScalarOverlayChange?.(null);
    }
    this.simOverlay.setPartPaths(state.instances.map((i) => i.path));
    this.simOverlay.invalidateScene();
    const pendingQuery = preserveCamera ? this.pendingSelectedQuery : null;
    const pendingIndices = preserveCamera ? this.pendingSelectedIndices : null;
    this.pendingSelectedQuery = null;
    this.pendingSelectedIndices = null;
    this.initSelection(pendingIndices ?? (pendingQuery ? this.matchParts(pendingQuery) : this.resolveOccurrences(this.savedSelection)));
    this.savedSelection = [];

    const tables = state.buildTables(state.rebuildInstances());
    this.useTables(tables);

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
      const { pose, center, radius } = fitPose(lo, hi, this.aspect(), -55, 30, this.fitInsets);
      this.placeCamera(options?.camera ?? { ...pose, center, radius, time: this.time, whole: true });
    }
    this.lastLodRad = 0;
    this.pendingMoments = null;
    this.uploadMs = performance.now() - tUpload0;

    // Compile compute pipelines; when a model has many compiled formula groups
    // (e.g. CoreXY's belts), boot immediately on the fast interpreter (~170 ms)
    // and hot-swap the compiled formula passes in the background.
    const tComp0 = performance.now();
    const hasClear = drawsClear(m, this.roots);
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
    const bandRows = (interpreted: boolean) => (interpreted && m.marched > BANDED_BOXES ? 64 : 0);
    this.rowsPerBand = bandRows(this.usingInterp || Boolean(plan.hybridCode));
    this.pacedBands = true;
    this.bandPxMs = 0;
    this.restBands = { px: 0, paced: false };
    this.watchdogBand = false;
    this.eyeRounds = FIRST_FORMULA_ROUNDS;
    this.lampRounds = FIRST_FORMULA_ROUNDS;
    this.movingEyeRounds = FIRST_FORMULA_ROUNDS;
    this.movingLampRounds = FIRST_FORMULA_ROUNDS;
    this.eyeBusy = this.lampBusy = FIRST_FORMULA_ROUNDS;
    this.movingOverflowHold = 0;
    this.overflowBandRows = 0;
    this.movingScale = this.firstMovingScale();
    this.auto.survival = false;
    this.grain = new GhostGrain();
    this.moved = { rest: 0, ghosts: 0 };

    const makePass = async (j: PassJob): Promise<Pass> => ({ label: j.label, pipeline: await this.pipes.compute(j.label, j.entry, j.code), bindings: j.bindings, group: null });
    const makeLater = async (j: PassJob): Promise<Pass> => ({ label: j.label, pipeline: await this.pipes.computeInTurn(j.label, j.entry, j.code), bindings: j.bindings, group: null });
    this.aoJobs = plan.aoJobs;
    this.sheetsOverrideJobs = plan.sheetsOverrideJobs;
    // (What the first picture is right without waits for it, but where it is made already.)
    const late = this.latesOf(plan).filter((i) => !this.pipes.ready(plan.jobs[i].entry, plan.jobs[i].code));
    const jobs = plan.jobs.map((j, i) => (late.includes(i) ? null : makePass(j)));
    const begun = jobs.filter((j) => j !== null);
    const upgrade = upgradeJobs(plan, this.fused);
    // (Begun when all but the slowest of the first picture's are made: beside them all, that one came 0.2 s later.)
    const firsts = upgrade?.every((j) => this.pipes.ready(j.entry, j.code)) ? [] : firstJobs(plan, this.fused);
    const soon = (made: readonly PassJob[]): Promise<Pass[]> | null => {
      const passes = made.length > 0 ? allBut(1, begun).then(() => (this.stale(gen) ? [] : Promise.all(made.map(makeLater)))) : null;
      passes?.catch(() => {});
      return passes;
    };
    // (Which boxes hold any of a part in windows: a cable's rays pass thirty that hold none, a round of the march each.)
    const liveMade = soon(state.live.parts.length > 0 ? (plan.liveJobs ?? []) : []);
    const firstMade = soon(firsts);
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
    const [compiled, clears, geoHiTex] = await Promise.all([Promise.all(jobs), clearJobs, uploaded, this.display.made]);
    if (!geoHiTex || this.stale(gen)) {
      geoHiTex?.destroy();
      return;
    }
    this.geoHiTex = geoHiTex;
    this.geoHiView = geoHiTex.createView({ dimension: '2d-array' });
    if (savedMoments) this.uploadMoments(savedMoments);
    // (A first picture's passes alone: moving ones draw with these until theirs are made, AO's when it is on.)
    const p = this.passes;
    [p.eye, p.sheets, p.lamp, p.shade, p.planSheets] = [compiled[0], compiled[1], compiled[2], [compiled[3]!, null], compiled[4]];
    this.eyeLod = plan.eyeLod;
    p.shadePaint = plan.paintAt === null ? null : [compiled[plan.paintAt]!, null];
    p.planPaint = plan.planPaintAt === null ? null : compiled[plan.planPaintAt];
    p.sheetsPaint = plan.sheetsPaintAt === null ? null : compiled[plan.sheetsPaintAt];
    this.sheetsLate = plan.sheetsPaintAt !== null && p.sheetsPaint === null;
    this.passesLate = late.length > 0;
    const lateMade = new Map(late.map((idx) => {
      let used!: () => void, refused!: (why: unknown) => void;
      const made = new Promise<void>((yes, no) => ([used, refused] = [yes, no]));
      made.catch(() => {});
      return [idx, { made, used, refused }];
    }));
    this.lates = {
      sheets: Promise.all(late.filter((i) => i === plan.sheetsPaintAt).map((i) => lateMade.get(i)!.made)),
      lamps: Promise.all(late.filter((i) => i !== plan.sheetsPaintAt).map((i) => lateMade.get(i)!.made)),
    };
    for (const made of Object.values(this.lates)) made.catch(() => {});
    if (state.hasAppearanceOverrides()) this.ensureSheetsOverride();
    p.clears = { frame: clears[0], left: clears[1], fatom: clears[2], painted: clears[3] ?? null };
    p.formula = formulaPassesOf(plan, compiled);
    // (Its groups' bytes go in `fmem` with it, told only once their shaders march: `directBin`.)
    this.directLut = p.formula ? plan.directLut : null;
    this.hasFormulaBin = Boolean(p.formula && plan.fastBins);

    this.shaderCompileMs = performance.now() - tComp0;
    this.roomPixels = 0; // force frame buffer alloc + bind
    this.ensureFrameBuffers(Math.max(this.canvas.width, 1) * Math.max(this.canvas.height, 1));

    this.ensureAo();
    this.prepareEye(state);

    // A moving picture's own passes and compiled-formula upgrades, overlapped through a bounded
    // worker pool (COMPILE_BATCH) so heavy fnormal/fmarch shaders start as soon as slots open
    // instead of waiting behind moving()'s `await this.idle()` or batch stragglers.
    const movingList = movingJobs(plan);
    // (The bending parts' own, in the interpreter's place among them.)
    const bending = firstMade?.then((made) => {
      const f = p.formula;
      if (this.stale(gen) || !this.usingInterp || !f) return;
      for (const pass of made) this.bindPass(pass);
      f.marches = made;
    }).catch((e) => console.warn('[bending parts]', e));
    // The floor's map, made with the first picture after its rays' pass is (till then the floor has no shade of it).
    Promise.all([bending ? bending.then(() => makeLater(plan.groundJob)) : makeLater(plan.groundJob), this.ground.whenReady])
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
    const cached = !this.bgCompileActive && upgrade !== null && late.length === 0 &&
      [...movingList, ...upgrade].every((j) => !j || this.pipes.ready(j.entry, j.code));
    this.markDirty(this.rowsPerBand > 0 && (!cached || Boolean(plan.hybridCode)));
    this.previewEpoch = -1;
    this.bgUpgrading = Boolean(plan.deferCompiled && plan.fastTexts);
    this.previewHeld = this.bgUpgrading;
    // Compiled only once the first picture is on the screen (`step`), unless every one is made
    // already: a 1,155-body robot's sixteen, begun with its first picture, held that picture back.
    const background = [...late.map((i) => plan.jobs[i]), ...movingList, ...(upgrade ?? [])].filter((j): j is PassJob => j !== null);
    const firstPicture = background.every((j) => this.pipes.ready(j.entry, j.code))
      ? Promise.resolve()
      : new Promise<void>((shown) => (this.afterFirstPicture = shown));
    // Which boxes hold any of a part in windows now: not known, the walks wait on them all.
    this.unasked = liveMade && { eye: 0, lamp: 0 };
    liveMade?.then(async (made) => {
      await this.notInFlight();
      if (this.stale(gen) || !p.formula) return;
      p.formula.live = { ask: made.slice(0, -1), next: made.at(-1)! };
      this.tellLive();
      for (const pass of made) this.bindPass(pass);
    }).catch((e) => console.warn('[formula cells]', e)).finally(() => {
      if (!this.stale(gen)) this.unasked = null;
    });
    this.bgCompile = firstPicture.then(async () => {
      if (upgrade) {
        setTimeout(() => {
          if (!this.stale(gen)) this.endPreviewHold();
        }, PREVIEW_HELD_MS);
      }
      type BgTask = { kind: 'late'; idx: number; job: PassJob } | { kind: 'moving'; idx: number; job: PassJob } | { kind: 'upgrade'; idx: number; job: PassJob };
      const lateTasks = (which: (idx: number) => boolean) => late.filter(which).map((idx): BgTask => ({ kind: 'late', idx, job: plan.jobs[idx] }));
      const tasks = lateTasks((idx) => idx === plan.sheetsPaintAt);
      // (Another load begun leaves this scene shown till its own is ready, or for good where it fails.)
      const shown = () => !this.destroyed && this.passes === p;
      const wanted = (task: BgTask) => (task.kind === 'late' ? shown() : !this.stale(gen));
      const install = async (idx: number, pass: Pass) => {
        await this.notInFlight();
        if (!shown()) throw new Error('Its scene is gone.');
        this.bindPass(pass);
        if (idx === plan.sheetsPaintAt) {
          p.sheetsPaint = pass;
          this.sheetsLate = false;
        } else if (idx > plan.formulaBase) {
          p.formula!.lampAgain = pass;
        } else {
          p.lamp = pass;
        }
        // (The picture shown is drawn again with it, where it draws anything of it.)
        if (idx === plan.sheetsPaintAt || QUALITY[this.resolvedQuality].shadows) this.markDirty(false);
      };
      let lateRemaining = late.length;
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
      // (The lamp's last: nothing drawn waits for them, and a browser that reads them holds up a picture being turned.)
      tasks.push(...lateTasks((idx) => idx !== plan.sheetsPaintAt));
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
          if (this.moved.rest === 0) this.movingScale = this.firstMovingScale();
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
        while (cursor < tasks.length) {
          const task = tasks[cursor++];
          if (!wanted(task)) continue;
          if (task.kind === 'upgrade' && upgradeFailed) continue;
          await this.runInCompileBatch(async () => {
            if (!wanted(task)) return;
            if (task.kind === 'late') {
              const { used, refused } = lateMade.get(task.idx)!;
              await makeLater(task.job).then((pass) => install(task.idx, pass)).then(used, (e) => {
                // (The picture stays as the first was, no shadow or the clear walls plain: said, as a first pass's failure is.)
                refused(e);
                if (shown()) this.handleUncapturedGpuError(`${task.job.label}: ${e instanceof Error ? e.message : e}`);
              });
              if (--lateRemaining === 0 && shown()) this.passesLate = false;
            } else if (task.kind === 'moving') {
              try {
                movingMade[task.idx] = await makeLater(task.job);
              } catch (e) {
                if (!movingFailed) console.warn('[moving passes]', e);
                movingFailed = true;
              }
              if (--movingRemaining === 0) installMoving();
            } else {
              if (!upgradeFailed) {
                try {
                  fast[task.idx] = await makeLater(task.job);
                } catch (e) {
                  if (!upgradeFailed) console.warn('[background compile]', e);
                  // The last only accelerates motion. The original hybrid group
                  // still covers these boxes if it fails.
                  if (!(plan.movingHybrid && task.idx === fast.length - 1)) {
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
      if (upgrade && !upgradeFailed && !this.stale(gen)) void this.makeNormals(gen, plan, makeLater).catch((e) => console.warn('[normals]', e));
    })
      .catch((e) => console.warn('[background compile]', e))
      // (Made or not: where no compiled passes' picture comes, the interpreter's is drawn as it was.)
      .finally(() => {
        // (Left by a load that took this one's place, or by a failure before their turn.)
        for (const { refused } of lateMade.values()) refused(new Error('Not made.'));
        if (this.passes === p) this.passesLate = false;
        if (!this.stale(gen)) {
          this.endPreviewHold();
          this.pipes.made();
          this.warmLibrary?.();
          this.warmLibrary = null;
        }
        releaseWarm();
      });
    // Hand off warm-pause ownership to `bgCompile.finally(...)` now that it is scheduled.
    handedOff = true;
    if (cached) await this.bgCompile;
    } finally {
      if (!handedOff) releaseWarm();
    }
  }

  /**
   * A scene's packed geometry [prg | tree | surf], at `geo_offset` of its payload, begun on its way to the GPU: Bank 0's words
   * (geometry.ts), all there once `low` says so. Before there is a scene to draw or move. Null once another load is begun.
   */
  private async sendGeometry(m: SceneManifest, { buffer, binOffset, binLen, upTo }: ArrivingPayload, gen: number) {
    if (!Number.isSafeInteger(binOffset) || binOffset < 0 || binOffset % 4 !== 0) {
      throw new Error('Invalid geometry payload offset');
    }
    checkGeometry(m, binLen);
    const { geoSplit, limitWords } = geoSplitOf(this.device, m.geo_bytes);
    const bank0Bytes = geoSplit * 4;
    const geoAt = binOffset + m.geo_offset;
    // (Those a patch appended may be anywhere in it.)
    await upTo?.(m.patch_ops_offsets?.length ? buffer.byteLength : Math.min(geoAt + Math.max(m.tree_at * 4, 0), buffer.byteLength));
    if (this.stale(gen)) return null;
    // Stage a rewritten copy of the ops section (64-register boolean DAGs) for GPU upload
    // without mutating the caller's bundle buffer, so `inside()` needs zero local-memory stack.
    const opsStaged = buildOpsReg64(new Uint8Array(buffer, geoAt, m.geo_bytes), m.meta_ops, m.tree_at, bank0Bytes, m.patch_ops_offsets);
    // (Room past the words for a delta's, `applyDelta`, where they are all in Bank 0.)
    const geoCapBytes = geoSplit < m.geo_bytes / 4 ? Math.max(bank0Bytes, 16) : geoRoom(bank0Bytes, limitWords * 4);
    this.geoBuf?.destroy();
    this.geoHiTex?.destroy();
    this.geoHiTex = null;
    this.geoBuf = this.storageBuf('geo', geoCapBytes, GPUBufferUsage.COPY_SRC);
    this.geoSplit = geoSplit;
    this.geoCapBytes = geoCapBytes;
    this.opsReg64 = opsStaged.ok;
    const here = upTo && ((piece: Uint8Array) => (piece.buffer === buffer ? upTo(piece.byteOffset + piece.byteLength) : null));
    const low = writeGeo(this.device, this.geoBuf, writesOver(new Uint8Array(buffer, geoAt, bank0Bytes), opsStaged.writes), () => this.stale(gen), here);
    low.catch(() => {});
    return { geoAt, low };
  }

  /**
   * The compiled formulas' normals made and put to use, each read while the picture is at rest: most of a model's
   * shaders' text, and nothing is drawn while a browser reads one.
   */
  private async makeNormals(gen: number, plan: ShaderPlan, make: (j: PassJob) => Promise<Pass>): Promise<void> {
    const made: Pass[] = [];
    const jobs = normalJobs(plan, this.fused);
    while (await this.allIn(() => this.stale(gen))) {
      const job = jobs.next().value;
      if (!job) break;
      try {
        made.push(await make(job));
      } finally {
        if (!this.stale(gen)) this.pipes.made();
      }
    }
    await this.idle();
    const { formula } = this.passes;
    if (this.stale(gen) || !formula) return;
    for (const pass of made) this.bindPass(pass);
    upgradeNormals(formula, plan, made);
  }

  /** `PipelineCache.readGap`, by the GPU's own time: a picture's from its submit holds what the reading kept it waiting. (No load's: it would keep that one's shaders' text.) */
  private readonly readGap = (tookMs: number) => (this.inMotion() && (this.lastGpuFrameMs ?? 0) < READ_BESIDE_MS ? 3 * Math.max(0, tookMs - READ_FREE_MS) : 0);

  /** A scene's moving scale till a picture of it has told what it costs. */
  private firstMovingScale(): number {
    return this.rowsPerBand > 0 ? 0.5 : 0.75;
  }

  private planShaders(m: SceneManifest, flags: PlanFlags): ShaderPlan {
    return shaderPlan(m, flags, this.fused, this.lodMode !== 'auto', sharesPaint(this.device), (j) => this.pipes.ready(j.entry, j.code));
  }

  private latesOf(plan: ShaderPlan): number[] {
    return lateJobs(plan, QUALITY[this.resolvedQuality].shadows);
  }

  /**
   * The passes a manifest's scene likely takes (`shaderPlan`), and (`begin`) a start on compiling the first picture's, before its
   * payload is read: its ops in 64 registers where they are in Bank 0, its clear instances the manifest's.
   */
  private prewarm(m: SceneManifest, begin = true): { flags: PlanFlags; plan: ShaderPlan } {
    const geoSplit = geoSplitOf(this.device, m.geo_bytes).geoSplit;
    const flags = {
      useGeoHi: geoSplit < m.geo_bytes / 4,
      opsReg64: m.tree_at <= geoSplit,
      hasClear: m.instances.some((i) => i.clear),
    };
    const plan = this.planShaders(m, flags);
    if (begin) for (const j of plan.jobs.filter((_, i) => !this.latesOf(plan).includes(i))) this.pipes.compute(j.label, j.entry, j.code).catch(() => {});
    return { flags, plan };
  }

  /** The revision of the scene shown (`LoadBundleOptions.revision`, or a delta's), if known. */
  get bundleRevision(): number | null {
    return this.revision;
  }

  /**
   * The scene shown as a bundle that loads it again (after a capture of another, or for other passes), with its revision:
   * its geometry read back from the GPU, which alone holds it.
   */
  async readLoadedBundle(): Promise<{ bundle: SceneBundle; revision: number | null } | null> {
    const { state, revision, geoBuf, firstMoments } = this;
    if (!state || !geoBuf) return null;
    const m = state.bundle.manifest;
    const geo = await readGeo(this.device, geoBuf, this.geoHiTex, this.geoSplit, m.geo_bytes, () => this.state !== state);
    if (!geo) throw new Error('The scene changed while it was read.');
    new Uint32Array(geo.buffer).set(firstMoments, m.moment_at);
    return { bundle: { ...state.bundle, manifest: { ...m, geo_offset: 0 }, buffer: geo.buffer }, revision };
  }

  /** What the scene shown says of its parts. */
  getManifest(): SceneManifest | null {
    return this.state?.bundle.manifest ?? null;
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
    // (Copied before waiting for the GPU: the caller may use the delta's backing store again.)
    const patch = delta.patch.slice();
    if (this.opsReg64 && d.patch_ops_offsets.length > 0) {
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
      belts: d.belts,
      geo_offset: was.geo_offset,
      geo_bytes: d.geo_bytes,
      patch_ops_offsets: [...(was.patch_ops_offsets ?? []), ...d.patch_ops_offsets],
    };
    const motion = d.motion_kept ? old.bundle : delta;
    const bundle: SceneBundle = withoutGeometry({
      manifest,
      buffer: old.bundle.buffer,
      binOffset: 0,
      motionXf: motion.motionXf,
      motionGroupXf: motion.motionGroupXf,
      motionMemberRel: motion.motionMemberRel,
      motionMoments: motion.motionMoments,
      strands: delta.strands,
    });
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
      const selected = occurrences(old, this.getSelectedInstances());
      this.state = state;
      if (overrides) this.restoreOverrides(overrides);
      const tables = state.buildTables(state.rebuildInstances());
      if (passFlagsOf(manifest, drawsClear(manifest, tables.roots), state.allowClearOverrides) !== this.passFlags) {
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
      this.simOverlay?.setPartPaths(state.instances.map((i) => i.path));
      this.simOverlay?.invalidateScene();
      this.initSelection(this.resolveOccurrences(selected));
      this.uploadTables(tables);
      if (!this.instBuf || this.instBuf.size < state.instWords.byteLength) {
        this.instBuf?.destroy();
        this.instBuf = this.storageBuf('insts', Math.max(state.instWords.byteLength, 16));
      }
      this.device.queue.writeBuffer(this.instBuf, 0, state.instWords);
      this.prepareEye(state);
      this.uploadMoments(moments);
      if (state.live.room > this.liveRoom) this.ensureFrameBuffers(this.roomPixels);
      this.tellLive();
      this.revision = d.revision;
      this.lastAddedAt = performance.now();
      this.uploadMs = performance.now() - tUpload0;
      this.shaderCompileMs = 0;
      this.rebindAll();
      this.groundDirty = true;
      this.markDirty(false);
      return true;
    });
  }
}
