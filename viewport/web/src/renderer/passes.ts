// The player's engine, a frame's passes: the temporal guesses, each band traced, the post passes
// and the composite, the overlays, presenting, and what a moving frame's counts and time tell the
// next (its rounds, its scale).

import { FAR_RADII, NO_TREE, SceneState, getLensScale, poseAxes, towardPose, zoomAbout, type Framing, type V3 } from '../nav';
import { STUDIO_PRESETS } from '../studio';
import { type ArrowView } from '../arrows';
import { MOVING_OVERFLOW_HOLD, type FrameEncoder, moreRounds } from '../frame';
import { FORMULA_ROUNDS, FORMULA_USED, GBUF_BYTES, LEFT_UNFINISHED, MOST_FORMULA_ROUNDS, blocksOf, packRound } from '../layout';
import { QUALITY, fitMovingScale, type ResolvedQualityTier } from '../quality';
import type { VeilFill } from '../shader_plan';
import { RendererResources } from './resources';
import type { Frame } from './types';

/** The passes a frame is encoded with, from the GPU state (`RendererResources`). */
export abstract class RendererPasses extends RendererResources {
  /** The display composited again now, or after the frame being made. */
  protected recomposite(): void {
    if (this.inFlight) {
      this.pendingComposite = true;
    } else {
      this.redrawCompositeOnly();
    }
  }

  /** The display's camera-dependent overlays over its first `tw` x `th`: a sim overlay's, and the arrows. */
  private drawOverlays(enc: GPUCommandEncoder, tw: number, th: number, v: ArrowView): void {
    const { dispTex, dispTexSize } = this.display;
    if (!dispTex || !this.gbuf || !this.veilBuf) return;
    if (this.simOverlay.hasPostOverlay()) {
      this.simOverlay.encode(
        enc, dispTex, dispTexSize, tw, th, this.camBuf, this.litBuf, this.gbuf, this.veilBuf, v.eye, v.r, v.u, v.f0, v.lensScale, v.aspect,
        v.srcW, v.srcH, v.jx, v.jy, STUDIO_PRESETS[this.presetIndex].dark, performance.now() * 1e-3, this.lastOrthoDistance,
      );
    }
    if (this.arrows.all.length > 0) this.arrows.encode(enc, dispTex, dispTexSize, this.gbuf, tw, th, v, this.lastOrthoDistance);
  }

  /** The last picture composited again (a selection, arrows or an overlay changed), and shown. */
  protected redrawCompositeOnly(): void {
    // A native tile reused the full frame's hit buffers at a different stride. Keep the
    // last picture on screen until a whole frame can draw the new outline or overlays.
    if (this.hiResGbufDirty) {
      this.restartSamples();
      return;
    }
    // An interrupted band left a partial picture, possibly over the previous stride.
    if (!this.gbufState) return;
    const d = this.display;
    const [texW, texH] = d.dispTexSize;
    if (this.inFlight || this.pendingWork.length > 0 || !texW || !texH || !this.renderW || !this.renderH || !this.dispW || !this.dispH || !d.dispGroups || !d.blitGroup) {
      if (this.pendingWork.length > 0 && !this.inFlight) this.pendingComposite = true;
      return;
    }
    const tw = Math.min(this.dispW, texW);
    const th = Math.min(this.dispH, texH);
    const camPose = this.lastRenderPose ?? this.pose;
    const [r, u, f0] = poseAxes(camPose);
    const lensScale = getLensScale();
    const aspect = this.lastRenderAspect > 0 ? this.lastRenderAspect : this.aspect();
    const [jx, jy] = this.lastJitter;
    d.writeDisplay({
      srcW: this.renderW,
      srcH: this.renderH,
      dstW: tw,
      dstH: th,
      // FLAG_REDISPLAY reads latest clean history without mutating it; FLAG_WRITE_OUT: drawn to `display-out`, shown from it.
      // Retain FLAG_TAA for a moving picture's jittered outline on redisplay.
      flags: (this.histValid ? 8 | (this.movingFrame ? 1 : 0) : 0) | 128,
      selectedInst: this.selectedInst,
      selectedCount: this.selectedCount,
      cam: { eye: camPose.eye, r, u, f0, scale: lensScale, aspect },
      prev: this.prevCam,
      floorZ: this.floorZ,
      sceneEps: 2e-5 * this.radius,
      jx,
      jy,
      texW,
      texH,
      sumAt: this.roomPixels,
    });
    d.writeBlit(tw, th, texW, texH, this.rcasFor(this.renderW, this.renderH));
    const enc = this.device.createCommandEncoder();
    const cp = enc.beginComputePass();
    cp.setPipeline(d.dispPipe);
    cp.setBindGroup(0, d.dispGroups[this.histIdx]);
    cp.dispatchWorkgroups(Math.ceil(tw / 8), Math.ceil(th / 8), 1);
    cp.end();
    this.drawOverlays(enc, tw, th, { eye: camPose.eye, r, u, f0, lensScale, aspect, srcW: this.renderW, srcH: this.renderH, jx, jy });
    d.present(enc, d.blitGroup);
    this.device.queue.submit([enc.finish()]);
    d.shownTex = d.dispTex;
  }
  /**
   * A moving frame's counts, copied to `movingStatRead` (each band's [eyeUnfin, lampUnfin, eyeUsed, lampUsed];
   * `bands` null: a frame in one submission, both counts of unfinished pixels in the first), read once the GPU is done and never awaited by a frame, which `ran` so many rounds. None is copied in again till this one is read (`movingStatBusy`).
   */
  protected readMovingStats(bands: number | null, gen: number, ran: { eyeRounds: number; lampRounds: number }): void {
    const bytes = (bands ?? 1) * 16;
    const buf = this.movingStatRead;
    this.movingStatBusy = true;
    this.mapWords(buf, bytes)
      .then((v) => {
        if (this.stale(gen)) return;
        let unfinished = 0;
        let overflowed = false;
        if (bands === null) {
          unfinished = v[0] ?? 0;
        } else {
          for (let b = 0; b < bands; b++) {
            unfinished += v[4 * b] ?? 0;
            overflowed ||= ((v[4 * b + 2] ?? 0) & 0x80000000) !== 0;
          }
        }
        // (The first round is its groups' whatever the last picture had: formulas may come into view.)
        const used = (at: number) => v.reduce((most, x, i) => (i % 4 === at ? Math.max(most, x & 0xff) : most), 1);
        this.eyeBusy = used(2);
        this.lampBusy = used(3);
        if (this.unasked) {
          // (More only for rays still on their way: what a refused march or a box with no room left, no round finishes.)
          const next = (took: number, rounds: number) => (took > rounds ? moreRounds(rounds) : Math.min(MOST_FORMULA_ROUNDS, took + 1));
          this.unasked = { eye: next(used(2), ran.eyeRounds), lamp: ran.lampRounds > 0 ? next(used(3), ran.lampRounds) : 0 };
        }
        this.noteMovingStats(unfinished, overflowed);
      })
      .catch(() => {})
      .finally(() => {
        this.movingStatBusy = false;
      });
  }

  /** Next free ring slot for a pipelined resting sample's unfinished-pixel readback, or -1 if both are busy. */
  protected takeRestStatSlot(): number {
    for (let i = 0; i < 2; i++) {
      const slot = (this.restStatSlot + i) & 1;
      if (!this.restStatBusy[slot]) {
        this.restStatSlot = 1 - slot;
        return slot;
      }
    }
    return -1;
  }

  /**
   * Unawaited unfinished-pixel check for a pipelined resting sample (2..16): in the rare event a
   * sub-pixel jitter hits an extra formula round or overflows `fbox`, bumps rounds / caps band rows
   * and restarts the settle cleanly (`shade.wgsl` never adds unfinished pixels into `sum`).
   */
  protected readRestStats(slot: number, gen: number, startEpoch: number, eyeRounds: number, lampRounds: number, rows: number): void {
    const eyeShort = eyeRounds < MOST_FORMULA_ROUNDS;
    const lampShort = lampRounds < MOST_FORMULA_ROUNDS;
    const buf = this.restStatRead[slot];
    this.restStatBusy[slot] = true;
    const job = this.mapWords(buf, 4)
      .then((v) => {
        if (this.stale(gen)) return;
        const unfinished = v[0] ?? 0;
        // (Pixels the first sample gave up on: this one has no more to say of them.)
        if (unfinished === 0 || this.restStuck) return;
        const nextEyeFloor = eyeShort ? moreRounds(eyeRounds) : this.restEyeFloor;
        const nextLampFloor = lampShort ? moreRounds(lampRounds) : this.restLampFloor;
        const nextOverflowRows =
          !eyeShort && !lampShort && rows >= 16 && this.dirtyEpoch === startEpoch
            ? Math.min(this.overflowBandRows || rows, (rows + 1) >> 1)
            : this.overflowBandRows;
        if (eyeShort) this.eyeRounds = nextEyeFloor;
        if (lampShort) this.lampRounds = nextLampFloor;
        if (this.dirtyEpoch === startEpoch) {
          this.markDirty(false);
          this.restEyeFloor = nextEyeFloor;
          this.restLampFloor = nextLampFloor;
          this.overflowBandRows = nextOverflowRows;
        }
      })
      .catch(() => {})
      .finally(() => {
        this.restStatBusy[slot] = false;
        const at = this.restStatPending.indexOf(job);
        if (at >= 0) this.restStatPending.splice(at, 1);
      });
    this.restStatPending.push(job);
  }

  /**
   * What a moving frame's eye left: a real tear or box-pool overflow (at least 0.02% of pixels,
   * clamped to [64, 256] px, e.g. flying inside a belt where pixels wait on its formula) holds
   * eye rounds up to FORMULA_ROUNDS for MOVING_OVERFLOW_HOLD moving frames, whatever the quality's
   * cap; isolated grazing edge pixels (< 64 px) are filled cleanly by TSR without paying 8-round
   * dispatch overhead. Clean frames count down and restore the scene's settled round count.
   */
  private noteMovingStats(unfinished: number, overflowed: boolean): void {
    const tearThreshold = Math.min(256, Math.max(64, Math.floor(this.renderW * this.renderH * 0.0002)));
    if (unfinished >= tearThreshold || overflowed) {
      this.movingOverflowHold = MOVING_OVERFLOW_HOLD;
      this.movingEyeRounds = FORMULA_ROUNDS;
    } else if (this.movingOverflowHold > 0) {
      this.movingOverflowHold--;
      if (this.movingOverflowHold === 0) {
        this.movingEyeRounds = Math.min(this.movingEyeRounds, this.eyeRounds);
      }
    }
  }

  /**
   * A moving frame took `frameMs` at `renderedScale`, drawn at quality `tier`: the next moving
   * frame's scale (quality.ts `fitMovingScale`), and (`judge`, `auto`) its say in the quality.
   * `isGpuTime`: `frameMs` comes from hardware `timestamp-query`. `ghostLog`: the blocks its ghosts were traced in (null: no
   * say in them), `ghostPart` their part of its time: not measured (no `timestamp-query`), they stay as they are, a pixel each.
   */
  protected adaptMovingScale(
    frameMs: number,
    renderedScale: number,
    tier: ResolvedQualityTier = this.resolvedQuality,
    judge = true,
    isGpuTime = false,
    ghostLog: number | null = null,
    ghostPart: number | null = null,
  ): void {
    const current = tier === this.resolvedQuality;
    const at = { scale: this.movingScale, smoothMs: this.smoothMs, spikeHeld: this.spikeHeld };
    const fit = fitMovingScale(QUALITY[tier], at, frameMs, renderedScale, isGpuTime, this.auto.survival && current);
    this.movingScale = fit.scale;
    this.smoothMs = fit.smoothMs;
    this.spikeHeld = fit.spikeHeld;
    if (fit.judged && judge && this.quality === 'auto' && current) {
      const to = this.auto.judge(this.resolvedQuality, this.movingScale, this.smoothMs, Boolean(ghostLog));
      if (to) {
        this.resolveQuality(to);
        return;
      }
    }
    if (fit.judged && judge && current && ghostPart !== null && ghostLog === this.grain.log) {
      const s = this.grain.judge(QUALITY[tier], this.movingScale, this.smoothMs, ghostPart);
      if (s !== null) this.movingScale = Math.max(QUALITY[tier].floor, Math.floor(s * 20 + 1e-6) / 20);
    }
  }

  /** Waits (under `step()`'s `inFlight` lock) till at most `keep` frames are on the GPU: false if the player changed or `idle()` is waiting. */
  protected async waitFrames(keep: number): Promise<boolean> {
    if (this.pendingWork.length <= keep) return !(this.idlePending > 0);
    const gen0 = this.generation;
    await this.flushPendingWork(keep);
    return !(this.stale(gen0) || !this.state || !this.passes.eye || !this.passes.shade || this.pickPending || this.idlePending > 0);
  }

  protected applyFraming({ eye, yaw, pitch, center, radius }: Framing): void {
    this.pose = { eye, yaw, pitch };
    this.center = center;
    this.radius = radius;
  }

  /** The camera zoomed by `k` about `point`, its target with it. */
  protected zoomBy(point: V3, k: number): void {
    // (Out as far as shows the whole scene, however small the part last focused.)
    const m = this.state?.bundle.manifest;
    const span = m ? Math.hypot(m.hi[0] - m.lo[0], m.hi[1] - m.lo[1], m.hi[2] - m.lo[2]) : NaN;
    const known = Number.isFinite(span);
    const middle: V3 = known ? [0.5 * (m!.lo[0] + m!.hi[0]), 0.5 * (m!.lo[1] + m!.hi[1]), 0.5 * (m!.lo[2] + m!.hi[2])] : this.center;
    const far = FAR_RADII * Math.max(this.radius, known ? 0.5 * span : 0);
    const to = zoomAbout(this.pose, this.center, point, k, middle, far);
    this.pose = to.pose;
    this.center = to.center;
  }

  /** Looks up the surface under `zoomAt` in the picture drawn (`WebGpuPlayer`). */
  protected findZoomSurface(): void {}

  /** Smooth wheel zoom and view flights, `dtSec` on: whether the camera moved. */
  protected glide(dtSec: number): boolean {
    let gliding = false;
    if (this.zoomLeft !== 0 && dtSec > 0) {
      let take = this.zoomLeft * (1 - Math.exp(-dtSec / 0.045));
      let rest = this.zoomLeft - take;
      if (Math.abs(rest) < 0.002) {
        take = this.zoomLeft;
        rest = 0;
      }
      this.findZoomSurface();
      this.zoomBy(this.zoomAt?.point ?? this.center, Math.exp(take));
      this.zoomLeft = rest;
      this.markDirty(true);
      gliding = true;
    }
    if (this.fly && dtSec > 0) {
      this.fly.t += dtSec;
      const s = Math.min(this.fly.t / 0.25, 1);
      this.applyFraming(towardPose(this.fly.from, this.fly.to, s * s * (3 - 2 * s)));
      if (s >= 1) this.fly = null;
      this.markDirty(false);
      gliding ||= s < 1;
    }
    return gliding;
  }

  /** The moments, tables and instances on the GPU brought up to the scene's (a time set, overrides changed). */
  protected syncScene(state: SceneState): void {
    // Only the timeline may advance without changing the stationary floor hits.
    if (this.groundDirty || this.overridesDirty || this.dirtyOverrideInsts.size) this.ground.forgetHits();
    if (this.timeMotionDirty) this.liveDirty = true;
    if (this.pendingMoments) {
      const moments = this.pendingMoments;
      this.pendingMoments = null;
      this.uploadMoments(moments);
      this.groundDirty = true;
    }
    if (this.overridesDirty) {
      this.overridesDirty = false;
      this.motionDirty = false;
      this.timeMotionDirty = false;
      this.dirtyOverrideInsts.clear();
      this.uploadTables(state.buildTables(state.rebuildInstances()));
      this.seedFrom = null;
      this.groundDirty = true;
    } else if (this.motionDirty) {
      this.motionDirty = false;
      const extra = this.dirtyOverrideInsts.size > 0 ? Array.from(this.dirtyOverrideInsts) : undefined;
      const tables = state.refitTables(extra, { includeMoving: this.timeMotionDirty || !extra });
      this.timeMotionDirty = false;
      this.dirtyOverrideInsts.clear();
      if (tables.full || !this.tablesBuf || tables.words.byteLength > this.tablesCapBytes) {
        this.uploadTables(tables);
      } else {
        this.useTables(tables);
        this.device.queue.writeBuffer(this.tablesBuf, 0, tables.words, 0, tables.tlasWordLen);
      }
      this.groundDirty = true;
    }
  }

  /** Release pixel storage at a quarter of its area. Size for the canvas, independent of
   * moving scale, and any extra entries for ghost blocks in a narrow view. */
  protected fitPixelBuffers(f: Frame): void {
    if (f.tile || f.sample > 1) return; // Keep the whole frame's storage through refinement.
    const held = this.gbuf!.size / GBUF_BYTES;
    const traced = f.w * f.h + (f.ghostLog ? blocksOf(f.ghostLog, f.w, f.h) : 0);
    const need = Math.min(this.roomPixels, Math.max(64, f.cw * f.ch, traced));
    if (need <= held && 4 * need > held) return;
    // Submit the previous hits' last read before releasing them, even when growing back.
    if (f.seed) {
      const enc = this.device.createCommandEncoder();
      this.encodeSeed(f, enc);
      this.device.queue.submit([f.fe.finish(enc)]);
    }
    // Growing back, double within the existing budget so a drag rarely needs to do this.
    const alloc = need <= held ? need : Math.min(this.roomPixels, Math.max(need, 2 * held));
    this.allocatePixels(alloc, this.roomPixels);
    this.rebindAll(true);
    this.display.ensure(f.tw, f.th, QUALITY[f.tier].displayPixels, this.displaySources());
    f.dispGroup = this.display.dispGroups![this.histIdx];
  }

  /** Temporal guesses (reproj_seed.wgsl), encoded once before the first band's eye overwrites `gbuf`. */
  private encodeSeed(f: Frame, enc: GPUCommandEncoder): void {
    f.seed = false;
    this.seedGroup ??= this.device.createBindGroup({
      layout: this.seedPipe.getBindGroupLayout(0),
      entries: [
        { binding: 0, resource: { buffer: this.camBuf } },
        { binding: 1, resource: { buffer: this.seedCamBuf } },
        { binding: 2, resource: { buffer: this.gbuf! } },
        { binding: 3, resource: this.seedTex!.view },
        { binding: 4, resource: { buffer: this.imageBuf! } },
      ],
    });
    const cp = f.fe.begin(enc, 'seed');
    cp.setPipeline(this.seedPipe);
    cp.setBindGroup(0, this.seedGroup);
    cp.dispatchWorkgroups(f.w8, f.h8, 1);
    f.fe.done(cp);
  }

  /** `left`'s unfinished count and, with formulas, the rounds used, copied into `stat` at byte `at` (and `at` + 8). */
  private copyStat(f: Frame, enc: GPUCommandEncoder, at: number): void {
    f.fe.end();
    enc.copyBufferToBuffer(this.leftBuf!, LEFT_UNFINISHED * 4, this.statBuf, at, 4);
    if (this.passes.formula) enc.copyBufferToBuffer(this.fatomBuf!, FORMULA_USED * 4, this.statBuf, at + 8, 4);
  }

  /** One band's `rows` traced: the eye, the clear walls, the lamp (`stat`: its 16-byte slot for the counts, or none; `told`: the eye's rounds used alone, for `readMovingStats`). */
  protected traceBand(f: Frame, enc: GPUCommandEncoder, rows: number, stat: number | null, told = false): void {
    const { fe } = f;
    const p = this.passes;
    const gy = Math.ceil(rows / 8);
    if (f.seed) this.encodeSeed(f, enc);
    fe.clear(enc, p, 'frame', this.leftBuf!, this.fatomBuf);
    this.encodeLive(fe, enc);
    // Pass 1: Eye
    fe.pass(enc, f.movingEye ? p.eyeFast! : p.eye!, f.w8, gy, 'eye');
    if (f.eyeRounds > 0) fe.formulaRounds(enc, p, false, f.eyeRounds, f.movingEye, f.moving ? this.eyeBusy : f.eyeRounds);
    if (stat !== null) this.copyStat(f, enc, stat * 16);
    if (told) {
      fe.end();
      enc.copyBufferToBuffer(this.fatomBuf!, FORMULA_USED * 4, this.movingStatRead, 8, 4);
    }
    // Pass 2: Sheets (clear / glass walls, every pixel of the tiles the eye listed; in singles while moving)
    this.encodeSheets(fe, enc, f.moving, f.ghostLog ? p.veilFill : null);
    // Pass 3: Lamp (shadows; `studio` keeps full-res per-pixel shadows while moving, `standard` uses
    // 2x2 coherent quad shadows with parked formula boxes; without shadows, shade.wgsl lights each
    // surface by its normal alone)
    if (f.shadows && f.moving && !f.fullResShadows && p.lampFast) {
      const parkedQuads = p.formula !== null && f.lampRounds > 0;
      if (parkedQuads) fe.clear(enc, p, 'fatom', this.leftBuf!, this.fatomBuf);
      fe.pass(enc, p.lampFast, Math.ceil(Math.ceil(f.w / 2) / 8), Math.ceil(Math.ceil(rows / 2) / 8), 'lamp');
      if (parkedQuads) fe.formulaRounds(enc, p, true, f.lampRounds, f.moving, this.lampBusy);
    } else if (f.shadows) {
      if (p.formula) fe.clear(enc, p, 'fatom', this.leftBuf!, this.fatomBuf);
      fe.pass(enc, p.lamp!, f.w8, gy, 'lamp');
      if (f.lampRounds > 0) fe.formulaRounds(enc, p, true, f.lampRounds, f.moving, f.moving ? this.lampBusy : f.lampRounds);
    }
    if (stat !== null) this.copyStat(f, enc, stat * 16 + 4);
  }

  /** The clear walls' pass, where there are any: overrides' looks (`blocks`: a pixel a block of those traced), else the moving or resting sheets. */
  protected encodeSheets(fe: FrameEncoder, enc: GPUCommandEncoder, moving: boolean, blocks: VeilFill | null = null): void {
    const p = this.passes;
    if (this.roots[1] === NO_TREE) return;
    if (this.state!.hasAppearanceOverrides() && p.sheetsOverride !== null) {
      const fast = moving && p.sheetsOverrideFast !== null;
      fe.sheets(enc, p.planSheets, fast ? p.sheetsOverrideFast! : p.sheetsOverride, p.planOverrideLeft, fast ? p.sheetsOverrideLeftFast : p.sheetsOverrideLeft, blocks);
    } else if (moving && p.sheetsFast) {
      fe.sheets(enc, p.planSheets, p.sheetsFast, p.planPaint, p.sheetsFastPaint);
    } else if (p.sheets) {
      fe.sheets(enc, p.planSheets, p.sheets, p.planPaint, p.sheetsPaint);
    }
  }

  /** The display composited again, if asked for while generation `gen`'s frame was being made. */
  protected compositeIfPending(gen: number): void {
    if (this.pendingComposite && !this.inFlight && !this.stale(gen)) {
      this.pendingComposite = false;
      this.redrawCompositeOnly();
    }
  }

  /** After the bands: AO, the shade, a scalar overlay, the composite (into the TSR target, or a native tile), and the overlays. */
  protected post(f: Frame, enc: GPUCommandEncoder): void {
    const { fe } = f;
    const p = this.passes;
    const w16 = Math.ceil(f.w / 16);
    if (f.doAo && f.moving && p.aoFast) {
      // Pass 4, moving: a short ray a 2x2 quad, smoothed over 3x3 in a single shared-memory tiled pass.
      fe.pass(enc, p.aoFast, Math.ceil(Math.ceil(f.w / 2) / 8), Math.ceil(Math.ceil(f.h / 2) / 8), 'ao');
      this.aoFilters.encode(fe, enc, true, w16, f.h8);
    } else if (f.doAo && p.ao) {
      // Pass 4: Short-range AO + 2-pass tiled separable A-Trous bilateral filter (smooth & grain-free)
      fe.pass(enc, p.ao, f.w8, f.h8, 'ao');
      this.aoFilters.encode(fe, enc, false, w16, f.h8);
    }
    // Pass 5: Shade (PBR + Studio Softbox IBL + progressive sum)
    const withAo = f.doAo ? 1 : 0;
    // (The sheets' painted pixels counted, `sheets_paint` drew them: the shade counts its own from naught.)
    if (p.shadePaint) fe.clear(enc, p, 'painted', this.leftBuf!, this.fatomBuf);
    fe.pass(enc, p.shade![withAo]!, f.w8, f.h8, 'shade');
    // Pass 5b: the painted pixels the shade left, with their paint (`plan_paint`: their groups).
    if (p.shadePaint && p.planPaint) fe.shadePaint(enc, p.planPaint, p.shadePaint[withAo]!);
    // Pass 5c: Per-sample scalar field overlay (runs before composite so multi-sample AA & TAA preserve clean silhouettes)
    if (this.simOverlay.hasScalar() && this.imageBuf && this.gbuf && this.veilBuf) {
      fe.end();
      this.simOverlay.encodeScalar(enc, this.camBuf, this.litBuf, this.gbuf, this.veilBuf, this.imageBuf, this.roomPixels, f.w, f.h);
    }
    // Pass 6: Compute composite + TAA (or native 5K tile copy into hiResTex)
    const cp = fe.begin(enc, 'composite');
    cp.setPipeline(this.display.dispPipe);
    cp.setBindGroup(0, f.dispGroup);
    cp.dispatchWorkgroups(Math.ceil((f.tile ? f.tile.w : f.tw) / 8), Math.ceil((f.tile ? f.tile.h : f.th) / 8), 1);
    fe.done(cp);
    fe.end();
    if (!f.tile) this.drawOverlays(enc, f.tw, f.th, f.view);
  }

  /**
   * Pass 7: the picture blitted to the canvas (`endTs`: the frame's timed span ends with it). False,
   * nothing drawn, for a native tile but the last: the settled picture stays shown, then the whole
   * native one is swapped in at once.
   */
  protected present(f: Frame, enc: GPUCommandEncoder, endTs?: GPURenderPassTimestampWrites): boolean {
    f.fe.end();
    if (f.tile && (!f.tile.last || this.pendingComposite)) return false;
    const d = this.display;
    // (The history this frame writes is `histIdx`'s other: display.wgsl.)
    const other = 1 - this.histIdx;
    d.present(enc, f.tile ? d.hiResBlitGroup! : f.writeOut ? d.blitGroup! : d.histBlitGroups![other], 'blit', endTs);
    d.shownTex = f.tile ? d.hiResTex : f.writeOut ? d.dispTex : d.histTex![other];
    // A snapshot can still read the old tiled picture until its replacement is shown.
    if (d.hiResTex && !f.tile && 4 * f.cw * f.ch <= d.hiResTexSize[0] * d.hiResTexSize[1]) d.dropHiRes();
    return true;
  }


  /** `round` (`packRound`) for `rows` rows from `y0` of `frame`. */
  protected writeRound(frame: Frame, y0: number, rows: number): void {
    this.device.queue.writeBuffer(this.roundBuf, 0, packRound(y0, rows, frame));
  }

}
