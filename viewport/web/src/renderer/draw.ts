// The player's engine: the scene's state on the GPU (resources.ts), and each frame drawn from it
// (`step`): planned (plan.ts), its passes encoded in bands (passes.ts), checked, and shown.
// (`WebGpuPlayer`, player/, loads scenes into it and is what the user drives.)

import {
  AT_REST_MS,
  BAND_MS,
  FIRST_FORMULA_ROUNDS,
  MOVING_IN_FLIGHT,
  REST_PIPELINE_MAX_MS,
  REST_SAMPLES,
  TOO_HEAVY_MS,
  SETTLE_DELAY_MS,
  STAT_BANDS,
  WATCHDOG_BAND_MS,
  bandRowsFor,
  checkBands,
  cutForRounds,
  moreRounds,
} from '../frame';
import { FORMULA_ROUNDS, FORMULA_USED, LEFT_UNFINISHED, MOST_FORMULA_ROUNDS, ROUND_BLOCKS, ROUND_FILM } from '../layout';
import { GhostGrain, QUALITY } from '../quality';
import { RendererPlan } from './plan';
import { fitPixels, type Frame, type FrameStats } from './types';

/** The GPU state of the scene a `WebGpuPlayer` holds, and each frame drawn from it (`step`). */
export class Renderer extends RendererPlan {
  /** The submitted picture's model time and when its draw began on the performance clock. */
  get presentedFrame(): Readonly<{ time: number; startedAt: number }> | null {
    return this.state ? this.prevCam : null;
  }

  protected animating(): boolean {
    return this.playing || this.fly !== null || this.zoomLeft !== 0;
  }

  /**
   * Waits till nothing has moved for a while, for work that would hold up a picture that moves: a browser reads a shader
   * on the thread that draws, and a driver makes it on every core it finds. False once `gone`.
   */
  async atRest(gone: () => boolean, since = () => this.lastMoveAt): Promise<boolean> {
    while (!gone() && (this.animating() || performance.now() - since() < AT_REST_MS)) {
      await new Promise((r) => setTimeout(r, AT_REST_MS / 4));
    }
    return !gone();
  }

  /**
   * `atRest`, and nothing more of the model come in for as long, nor its first picture: for shaders no picture waits for. A printer's own normals, 728,000
   * characters begun while its parts came in, held one of its pictures 340 ms on an RTX 3080.
   */
  allIn(gone: () => boolean): Promise<boolean> {
    return this.atRest(gone, () => Math.max(this.lastMoveAt, this.lastAddedAt));
  }

  /** The picture moves by itself, or the user moved it just now: the next is drawn as a moving one. */
  protected inMotion(): boolean {
    return this.animating() || performance.now() - this.lastMoveAt < SETTLE_DELAY_MS;
  }

  /** Render one frame if needed; returns stats if a frame was rendered. */
  async step(dtSec: number): Promise<FrameStats | null> {
    if (this.destroyed || !this.state || !this.passes.eye || !this.passes.shade || this.inFlight || this.pickPending || this.idlePending > 0) return null;

    // Capture movingScale before awaiting any previous pipelined frame so external callers
    // that force `movingScale` right before `step()` are never overwritten by frame N-1's callback.
    const stepMovingScale = this.movingScale;
    // (A moving frame or fast resting sample keeps up to MOVING_IN_FLIGHT - 1 on the GPU; heavy
    // resting frames, sample 1, native tiles, and profiling drain to 0 before starting.)
    const movingSoon = this.inMotion();
    // Nothing more to draw: the resting picture has its samples. While the compiled passes are made
    // (`previewHeld`, for a second at most), only what `markDirty` asked for is drawn, the first picture then each change:
    // its further samples, and a pass of its own made late (the floor's map), are the compiled
    // passes' picture's to show. (Drawn meanwhile, the interpreter's frames kept the GPU from the
    // compiles and held that picture back.)
    const nothingDue = (moving: boolean) =>
      this.previewHeld ? this.previewEpoch === this.pickEpoch && !this.animating() : !this.dirty && !moving && this.restSample >= REST_SAMPLES;
    if (nothingDue(movingSoon)) {
      return null;
    }
    const restKeep = (): number => {
      const wantHiResSoon =
        this.nativeHiRes &&
        !this.hiResValid &&
        this.canvas.width * this.canvas.height > this.maxRenderPixels();
      if (
        this.dirty ||
        this.bgUpgrading ||
        this.pacedBands ||
        this.groundDirty ||
        this.timer.profiling ||
        wantHiResSoon ||
        this.restSample < 1 ||
        this.restSample >= REST_SAMPLES
      ) {
        return 0;
      }
      return this.lastRestMs !== null && this.lastRestMs < REST_PIPELINE_MAX_MS ? MOVING_IN_FLIGHT - 1 : 0;
    };

    // Hold `inFlight` across the entire step (including waitFrames awaits) so `idle()` can never
    // slip through a microtask gap between `step()` entry and `drawFrame()`.
    let frameGen: number | null = null;
    let stats: FrameStats | null = null;
    this.inFlight = true;
    try {
      const keepBefore = movingSoon ? MOVING_IN_FLIGHT - 1 : restKeep();
      if (this.pendingWork.length > keepBefore) {
        if (!(await this.waitFrames(keepBefore)) || this.idlePending > 0) return null;
      }

      const gliding = this.glide(dtSec);
      const m = this.state.bundle.manifest;
      if (this.playing && m.time_span) {
        const [t0, t1] = m.time_span;
        const span = Math.max(t1 - t0, 1e-6);
        const next = t0 + (((this.time + dtSec - t0) % span) + span) % span;
        this.setTime(next);
      }

      let isMoving = gliding || this.inMotion();
      if (!isMoving) {
        const keepRest = restKeep();
        if (this.pendingWork.length > keepRest) {
          if (!(await this.waitFrames(keepRest)) || this.idlePending > 0) return null;
          // Re-check motion after awaiting GPU drain so a drag that arrived mid-wait draws a moving frame.
          isMoving = gliding || this.inMotion();
        }
      }

      if (nothingDue(isMoving)) {
        return null;
      }
      const asked = this.pickEpoch;
      const first = this.previewEpoch < 0;
      const frame = this.planFrame(this.state, isMoving, stepMovingScale);
      frameGen = frame.gen;
      if (!(await this.drawFrame(frame)) || this.stale(frameGen)) return null;
      // (A moving frame leaves its resting one due; the scene's first picture is whichever it was.)
      if (first || !isMoving) this.previewEpoch = asked;
      // (The interpreter's first picture tells what a moving one's pixels cost: the next is not to take a quarter of a second.)
      if (first && this.usingInterp && !frame.pipelined) {
        const { fitMs, emergencyFloor } = QUALITY[frame.tier];
        const [fullW, fullH] = fitPixels(frame.cw, frame.ch, this.mostPixels(true));
        const fits = Math.sqrt((fitMs / this.lastFrameMs) * ((frame.w * frame.h) / (fullW * fullH)));
        this.movingScale = Math.min(this.movingScale, Math.max(emergencyFloor, fits));
      }
      // (A pipelined frame is still on the GPU: its work, the last of `pendingWork`.)
      if (first) {
        this.lastAddedAt = performance.now();
        this.firstPictureShown(frame.pipelined ? this.pendingWork[this.pendingWork.length - 1] : undefined);
      }
      stats = this.endFrame(frame);
    } finally {
      this.endInFlight();
    }
    if (frameGen !== null) this.compositeIfPending(frameGen);
    return stats;
  }


  /**
   * A planned frame drawn: the floor's map where due, the bands traced (a resting frame's checked
   * and retried till nothing is left unfinished), the post passes and the blit; a moving frame
   * returned at its submit (`pendingWork`). False where the player changed meanwhile.
   */
  private async drawFrame(frame: Frame): Promise<boolean> {
    const { fe, w, h, tw, th, moving: isMoving, tile, gen, sample, scale, tier, judgeTier, startEpoch } = frame;
    const { eye: frameEye, r, u, f0, lensScale, aspect } = frame.view;
    const m = this.state!.bundle.manifest;
    const passes = this.passes;
    const writeRound = (y0: number, rows: number) => this.writeRound(frame, y0, rows);
    // Refresh before drawing the first changed frame. Camera moves reuse the map.
    if (this.groundDirty && passes.ground) {
      this.ground.place([m.lo[0], m.lo[1], this.floorZ], m.hi, frameEye, this.radius);
      writeRound(0, h);
      const enc = this.device.createCommandEncoder({ label: 'ground' });
      this.ground.bake(enc, passes.ground);
      this.device.queue.submit([enc.finish()]);
      this.groundDirty = false;
    }
    const t0 = performance.now();
    {
      // Hard safety invariant for parked formula passes: slot = y * w + x MUST stay < this.fcap
      // so fjob writes can never overflow into flist/fbox inside fmem (prevents Metal/Vulkan crashes & tearing).
      const maxBandRows = passes.formula && this.fcap > 0
        ? Math.max(8, Math.min(h, Math.floor(this.fcap / Math.max(w, 1))))
        : h;
      const capRows = !isMoving && this.overflowBandRows > 0
        ? Math.min(maxBandRows, this.overflowBandRows)
        : maxBandRows;
      // (The band floor as this frame began: a band past WATCHDOG_BAND_MS last frame lowers it.)
      const watchdog = this.watchdogBand;
      const rowsFor = (pxMs: number) => bandRowsFor(pxMs, w, capRows, watchdog);
      // (A resting frame is taken to cost what the last did, or what a moving one just has if that is more.)
      const rest = this.restBands;
      // (One whose ghosts are traced a pixel a block by what those before it cost, whatever a rest between them did: `planFrame` saw it fit.)
      const blocks = Boolean(frame.ghostLog);
      const movedPx = this.moved.rest + this.moved.ghosts / GhostGrain.CHEAPER[frame.ghostLog ?? 0];
      let bandRows = rowsFor(blocks ? movedPx : isMoving ? this.bandPxMs : rest.px < 0 ? 0 : Math.max(this.bandPxMs * this.eachDearer, rest.px));
      // What the frame's bands took tells the next frame's: their rows, and whether each is waited on.
      const noteBands = (pxMs: number, bandMs: number, frameMs: number) => {
        this.bandPxMs = pxMs;
        this.eachDearer = 1;
        this.watchdogBand = bandMs > WATCHDOG_BAND_MS;
        this.pacedBands = bandMs > BAND_MS / 2;
        if (isMoving) this.moved = { rest: pxMs, ghosts: 0 };
        else this.restBands = { px: pxMs, paced: this.pacedBands };
        const nextRows = rowsFor(pxMs);
        this.rowsPerBand = nextRows < maxBandRows ? nextRows : 0;
        this.lastFrameMs = frameMs;
      };
      // The queue runs writeBuffer and submit in order, so bands need no wait between them;
      // only when a band ran near BAND_MS (pacedBands) does each wait for the last.
      let paced = blocks ? movedPx * w * h > BAND_MS / 2 : this.pacedBands || (!isMoving && rest.paced);
      // (Each band alike: a picture this slow draws its ghosts without their formulas.)
      if (!isMoving && !tile && rest.px >= 0 && (paced || bandRows < h)) frame.roundSpare |= ROUND_FILM;
      let slowestPxMs = 0;
      let slowestBandMs = 0;
      const traceBand = async (y0: number, rows: number, stat: number | null) => {
        writeRound(y0, rows);
        const enc = this.device.createCommandEncoder({ label: `band-${y0}` });
        this.traceBand(frame, enc, rows, stat);
        const tb0 = performance.now();
        this.device.queue.submit([fe.finish(enc)]);
        if (paced) {
          await this.device.queue.onSubmittedWorkDone();
          const bandMs = performance.now() - tb0;
          slowestBandMs = Math.max(slowestBandMs, bandMs);
          slowestPxMs = Math.max(slowestPxMs, bandMs / (rows * w));
          bandRows = rowsFor(slowestPxMs);
        }
      };
      // A resting picture is given up where the user begins to move, or, an interpreter's, where the compiled passes, a delta
      // or another scene waits for it (`idle`): no pick, zoom or guess reads its rows.
      const wanted = () => !this.holdFrame && (this.inMotion() || (this.bgUpgrading && this.idlePending > 0));
      const leave = () => {
        this.gbufState = this.gbufPose = this.seedFrom = null;
        this.seedsLive = false;
        return false;
      };
      // A rest picture leaves no pixel unfinished: bands that left some jump to FORMULA_ROUNDS
      // in one retry (`checkBands`). When settled, eyeRounds/lampRounds adapt to the exact
      // round count the GPU actually used (fatom[F_USED]).
      let bands: [number, number][] = [];
      let tallest = 0;
      let check = !isMoving && passes.formula !== null && Math.ceil(h / 16) <= STAT_BANDS;
      let postDone = false;
      let blitted = false;
      const dropped: [number, number][] = [];
      let frameMaxEyeUsed = 0;
      let frameMaxLampUsed = 0;
      let firstLeft: Uint32Array | null = null;
      // A moving frame of formulas reads back what its eye left unfinished, unawaited (`readMovingStats`).
      const movingStat = isMoving && passes.formula !== null && !this.movingStatBusy;

      // Single-band unpaced fast path: fuse trace + offscreen post (+ stat copy when checking,
      // or blit directly when unchecked / pipelined) into one command buffer.
      // Sample 1 checks unfinished pixels synchronously before blitting so retries never flash stale
      // pixels; samples 2..16 (and non-formula resting samples) fuse into one submit and pipeline
      // like moving frames, with an unawaited unfinished-pixel check that restarts cleanly if needed.
      const restPipe = !isMoving && !tile && !this.bgUpgrading && !paced && bandRows >= h && fe.fuse && (!check || sample >= 2);
      if (isMoving) this.lastRestMs = null;
      if (!paced && bandRows >= h && (!check || sample <= 1 || restPipe)) {
        tallest = h;
        bands.push([0, h]);
        writeRound(0, h);
        const enc = this.device.createCommandEncoder({ label: 'frame' });
        const syncCheck = check && !restPipe;
        const restStatSlot = restPipe && check ? this.takeRestStatSlot() : -1;
        // (Timed from the frame's compute to the end of its blit, which a canvas of many pixels,
        // a Retina display's, makes no small part of the frame.)
        let tsSlot = (isMoving || restPipe) && !syncCheck && fe.fuse ? this.timer.takeFrameSlot() : -1;
        const ghostsTimed = tsSlot >= 0 && frame.ghostLog !== null;
        if (tsSlot >= 0) fe.timeFrom(this.timer.frameBegin(tsSlot));
        if (ghostsTimed) fe.timeSheets(this.timer.sheetsSpan(tsSlot));
        this.traceBand(frame, enc, h, syncCheck ? 0 : null, movingStat);
        this.post(frame, enc);
        if (movingStat) {
          // (After the frame's last compute pass: `left`'s unfinished count, and the lamp's rounds.)
          fe.end();
          enc.copyBufferToBuffer(this.leftBuf!, LEFT_UNFINISHED * 4, this.movingStatRead, 0, 4);
          enc.copyBufferToBuffer(this.fatomBuf!, FORMULA_USED * 4, this.movingStatRead, 12, 4);
        } else if (restStatSlot >= 0) {
          fe.end();
          enc.copyBufferToBuffer(this.leftBuf!, LEFT_UNFINISHED * 4, this.restStatRead[restStatSlot], 0, 4);
        }
        const timed = tsSlot >= 0 && fe.timed && !syncCheck;
        if (syncCheck) {
          fe.end();
          enc.copyBufferToBuffer(this.statBuf, 0, this.statRead, 0, 16);
        } else if (!this.present(frame, enc, timed ? this.timer.frameEnd(tsSlot) : undefined)) {
          tsSlot = -1;
        }
        if (timed && tsSlot >= 0) {
          this.timer.resolveFrame(enc, tsSlot, ghostsTimed);
        } else {
          tsSlot = -1;
        }
        const submitAt = performance.now();
        this.device.queue.submit([fe.finish(enc)]);
        if (movingStat) this.readMovingStats(null, gen, frame);
        if (restStatSlot >= 0) {
          this.readRestStats(restStatSlot, gen, startEpoch, frame.eyeRounds, frame.shadows ? frame.lampRounds : MOST_FORMULA_ROUNDS, h);
        }
        if (syncCheck) {
          firstLeft = await this.mapWords(this.statRead, 16);
          if (this.stale(gen)) return false;
          postDone = true;
        } else if (isMoving || restPipe) {
          // Pipelined: return right after queue.submit(), so requestAnimationFrame is scheduled ahead
          // of the next vsync; subsequent frames wait only when the in-flight budget is full.
          check = false;
          blitted = true;
          frame.pipelined = true;
          const workDone = Promise.resolve(this.device.queue.onSubmittedWorkDone());
          const finishWork = (gpuMs: number | null, ghostMs: number | null) => {
            const doneAt = performance.now();
            const gpuStart = Math.max(submitAt, this.lastGpuDoneAt);
            this.lastGpuDoneAt = doneAt;
            const wallMs = Math.max(0.5, doneAt - gpuStart);
            if (this.stale(gen)) return;
            const hasGpu = gpuMs !== null && Number.isFinite(gpuMs) && gpuMs >= 0.05 && gpuMs < 5000;
            const frameMs = hasGpu ? gpuMs : wallMs;
            this.lastGpuFrameMs = hasGpu ? gpuMs : null;
            const pxMs = frameMs / (w * h);
            noteBands(pxMs, pxMs * tallest * w, frameMs);
            if (isMoving) {
              // (Too short a span of its own to be told: next to none of it.)
              const part = ghostsTimed && hasGpu ? Math.min(1, (ghostMs ?? 0) / gpuMs) : null;
              if (part !== null) {
                this.moved = { rest: pxMs * (1 - part), ghosts: pxMs * part * GhostGrain.CHEAPER[frame.ghostLog!] };
                this.eachDearer = (this.moved.rest + this.moved.ghosts) / pxMs;
              }
              this.adaptMovingScale(frameMs, scale, tier, judgeTier, hasGpu, frame.ghostLog, part);
            } else {
              this.lastRestMs = frameMs;
              this.noteRest(sample, frameMs);
            }
          };
          const done = (
            tsSlot >= 0
              ? Promise.all([workDone, this.timer.readFrameMs(tsSlot, ghostsTimed)]).then(([, [gpuMs, ghostMs]]) => finishWork(gpuMs, ghostMs))
              : workDone.then(() => finishWork(null, null))
          )
            .finally(() => {
              const at = this.pendingWork.indexOf(done);
              if (at >= 0) this.pendingWork.splice(at, 1);
              this.compositeIfPending(gen);
            });
          this.pendingWork.push(done);
        } else {
          await this.device.queue.onSubmittedWorkDone();
          this.lastGpuDoneAt = performance.now();
          blitted = true;
        }
      } else {
        // (What is filled in is of the whole picture: in bands each pixel is traced.)
        frame.ghostLog = null;
        frame.roundSpare &= ~ROUND_BLOCKS;
        for (let y0 = 0; y0 < h; ) {
          if (this.stale(gen)) return false;
          // A picture that takes seconds is left where the user begins to move it: the next is a moving
          // one. (What it drew is over the rows of the last: no pick, zoom or guess reads them.) So is an interpreter's where
          // the compiled passes, a delta or another scene waits for the frame to end (`idle`).
          if (y0 > 0 && !isMoving && paced && wanted()) return leave();
          const rows = Math.min(bandRows, h - y0);
          tallest = Math.max(tallest, rows);
          await traceBand(y0, rows, check || (movingStat && bands.length < STAT_BANDS) ? bands.length : null);
          // Loading another target detaches the passes even while the final band is on the GPU.
          if (this.stale(gen)) return false;
          bands.push([y0, rows]);
          y0 += rows;
        }
      }
      let drawnAt = t0;
      while (check) {
        const left = firstLeft ?? (await this.readStats(bands.length));
        firstLeft = null;
        if (this.stale(gen)) return false;
        const rowMs = (performance.now() - drawnAt) / bands.reduce((n, b) => n + b[1], 0);
        drawnAt = performance.now();
        const c = checkBands(left, bands, frame.eyeRounds, frame.shadows ? frame.lampRounds : MOST_FORMULA_ROUNDS);
        frameMaxEyeUsed = Math.max(frameMaxEyeUsed, c.eyeUsed);
        frameMaxLampUsed = Math.max(frameMaxLampUsed, c.lampUsed);
        if (c.unfinished.length === 0) {
          if (dropped.length === 0) {
            // Keep 1 round of hysteresis (empty indirect rounds cost ~0.02 ms) so orbiting
            // from a sparse angle to a denser angle doesn't trigger a full-frame settle retry,
            // and never shrink below a per-view floor bumped by an async rest recovery.
            this.eyeRounds = Math.min(MOST_FORMULA_ROUNDS, Math.max(FIRST_FORMULA_ROUNDS, this.restEyeFloor, frameMaxEyeUsed + 1));
            this.lampRounds = Math.min(MOST_FORMULA_ROUNDS, Math.max(FIRST_FORMULA_ROUNDS, this.restLampFloor, frameMaxLampUsed + 1));
            [this.eyeBusy, this.lampBusy] = [Math.max(1, frameMaxEyeUsed), Math.max(1, frameMaxLampUsed)];
            if (frameMaxEyeUsed > 0) this.movingEyeRounds = Math.min(FORMULA_ROUNDS, Math.max(1, frameMaxEyeUsed));
            if (frameMaxLampUsed > 0) this.movingLampRounds = Math.min(FORMULA_ROUNDS, Math.max(1, frameMaxLampUsed));
          }
          break;
        }
        // (Some that no more rounds answer: what is behind them is shown, `restStuck`.)
        dropped.push(...c.dropped);
        if (c.retry.length === 0) break;
        if (c.bumpEye) {
          this.eyeRounds = frame.eyeRounds = moreRounds(frame.eyeRounds);
          // Lamp skips unfinished eye pixels, so recovering eye can expose lamp work too.
          if (frame.shadows && frame.lampRounds < frame.eyeRounds) this.lampRounds = frame.lampRounds = frame.eyeRounds;
        } else if (c.bumpLamp) {
          this.lampRounds = frame.lampRounds = moreRounds(frame.lampRounds);
        }
        if (c.halves.length > 0 && this.dirtyEpoch === startEpoch) {
          this.overflowBandRows = Math.min(this.overflowBandRows || h, ...c.halves);
        }
        postDone = false;
        bands = c.retry;
        if (frame.eyeRounds > FORMULA_ROUNDS || frame.lampRounds > FORMULA_ROUNDS) {
          paced = true;
          bands = cutForRounds(bands, rowMs);
        }
        check = bands.length <= STAT_BANDS;
        for (let b = 0; b < bands.length; b++) {
          if (this.stale(gen)) return false;
          if (wanted()) return leave();
          await traceBand(bands[b][0], bands[b][1], check ? b : null);
          if (this.stale(gen)) return false;
        }
      }
      if (!isMoving && (sample <= 1 || dropped.length > 0)) {
        this.restStuck = dropped.length > 0;
        if (!tile && !this.holdFrame) void this.findUndrawn(dropped, w, startEpoch);
      }
      if (this.restStuck) {
        // (Its other samples, and the next view's first, are not to run them all again: what this one answered stands.)
        this.eyeRounds = Math.min(this.eyeRounds, FORMULA_ROUNDS);
        this.lampRounds = Math.min(this.lampRounds, FORMULA_ROUNDS);
      }
      if (!blitted) {
        if (!postDone) writeRound(0, h);
        const enc = this.device.createCommandEncoder({ label: postDone ? 'blit' : 'post-blit' });
        if (!postDone) this.post(frame, enc);
        // (A moving frame in bands: each band's eye counts, `traceBand`'s.)
        const statBands = movingStat ? Math.min(bands.length, STAT_BANDS) : 0;
        if (statBands > 0) {
          fe.end();
          enc.copyBufferToBuffer(this.statBuf, 0, this.movingStatRead, 0, statBands * 16);
        }
        this.present(frame, enc);
        this.device.queue.submit([fe.finish(enc)]);
        if (statBands > 0) this.readMovingStats(statBands, gen, frame);
        // When postDone is true, mapAsync already waited for trace + post; the 0.02 ms blit
        // does not need a second CPU-GPU roundtrip (~2-3 ms in Chromium Dawn).
        if (!postDone) {
          await this.device.queue.onSubmittedWorkDone();
          this.lastGpuDoneAt = performance.now();
        }
      }
      if (!frame.pipelined) {
        if (!paced) {
          // (Bands queued back to back: each taken as the frame's time per pixel.)
          slowestPxMs = (performance.now() - t0) / (w * h);
          slowestBandMs = slowestPxMs * tallest * w;
        }
        const frameMs = performance.now() - t0;
        noteBands(slowestPxMs, slowestBandMs, frameMs);
        if (!isMoving && !tile) this.noteRest(sample, frameMs);
      }
      if (!this.stale(gen) && !tile) {
        this.gbufState = this.state;
        this.gbufPose = frame.pose;
        this.histIdx = 1 - this.histIdx;
        this.histValid = !this.bgUpgrading;
        this.prevCam = { eye: frameEye, r, u, f0, scale: lensScale, aspect, dstW: tw, dstH: th, time: frame.time, startedAt: t0, preset: frame.preset, xfVersion: frame.xfVersion };
        this.prevXf = frame.xf;
        this.seedFrom = { eye: frameEye, f0, cam: frame.shownCam, root: this.roots[0], time: frame.time, preset: frame.preset };
      } else if (tile) {
        this.seedFrom = null;
        this.seedsLive = false;
      }
    }
    return true;
  }

  /** Sample `sample` of the resting picture took `ms`. */
  private noteRest(sample: number, ms: number): void {
    const { timed, least } = sample <= 1 ? { timed: 0, least: Infinity } : this.restPace;
    this.restPace = { timed: timed + 1, least: Math.min(least, ms) };
  }

  /** After a frame: the moving scale fitted, or the resting picture's samples (or native tiles) moved on; its stats. */
  private endFrame(frame: Frame): FrameStats {
    const { w, h, moving: isMoving, tile, sample, scale, tier, judgeTier, startEpoch, cw, ch, tw, th, pipelined } = frame;
    // Prioritize silky 60 fps while moving across Retina/5K displays without stranding
    // movingScale at the floor when GPU time is well under the 16.67 ms budget.
    if (isMoving) {
      if (!pipelined) {
        this.adaptMovingScale(this.lastFrameMs, scale, tier, judgeTier);
      }
      this.restSample = 0;
    } else if (tile && this.dirtyEpoch === startEpoch) {
      this.hiResTileIdx++;
      if (tile.last) {
        this.hiResValid = true;
        this.restSample = REST_SAMPLES;
      }
      this.dirty = false;
    } else if (this.dirtyEpoch === startEpoch) {
      // Only advance rest accumulation if nothing invalidated/resized the viewport mid-frame.
      // Stop progressive rest accumulation early on a heavy scene, not to grind the GPU: one whose
      // every sample was slow, two at least.
      const { timed, least } = this.restPace;
      if (timed >= 2 && (least > TOO_HEAVY_MS || (least > 200 && sample >= 8))) {
        this.restSample = REST_SAMPLES;
      } else {
        this.restSample = sample;
      }
      this.dirty = false;
    }

    const whole = tile?.last;
    return {
      ms: this.lastFrameMs,
      width: whole ? cw : w,
      height: whole ? ch : h,
      scale: whole ? 1.0 : scale,
      sample,
      moving: isMoving,
      shaderCompileMs: this.shaderCompileMs,
      uploadMs: this.uploadMs,
      resolvedQuality: tier,
      displayWidth: whole ? cw : tw,
      displayHeight: whole ? ch : th,
    };
  }
}
