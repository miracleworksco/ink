// The player's engine, a frame planned (`planFrame`): its sizes and targets, its camera and
// jitter, the uniforms its passes read, its formulas' rounds and its LOD.

import {
  NO_TREE,
  SceneState,
  getLensScale,
  poseAxes,
  rigidMotion as rigidMotionInto,
  type Pose,
  type V3,
} from '../nav';
import { STUDIO_PRESETS } from '../studio';
import { hiResTileOf, planHiResTiles, type HiResTile } from '../display';
import { FrameEncoder, REST_SEED_INSTANCES } from '../frame';
import {
  AO_FLAG,
  CLEAR_FLAG,
  FORMULA_ROUNDS,
  GROUND_FLAG,
  LOOKS_FLAG,
  QUICK_FLAG,
  ROUND_FAST_CROSS,
  ROUND_ONE_LAYER,
  SHADOW_FLAG,
  packCam,
  packLay,
  packLit,
} from '../layout';
import { movingJitter, restJitter, softLightDir } from '../jitter';
import { QUALITY } from '../quality';
import { RendererPasses } from './passes';
import { fitPixels, type Frame } from './types';

/** A frame planned before any of it is encoded (`Renderer`, draw.ts, draws it). */
export abstract class RendererPlan extends RendererPasses {

  /**
   * A frame's decisions, before anything of it is encoded: its sizes and targets, its camera and
   * jitter, the uniforms its passes read (written), its formulas' rounds and its LOD.
   */
  protected planFrame(state: SceneState, isMoving: boolean, stepMovingScale: number): Frame {
    const m = state.bundle.manifest;
    const startEpoch = this.dirtyEpoch;
    // (The quality this frame is drawn at: `auto` may move it once the frame is measured.)
    const tier = this.resolvedQuality;
    const tierSpec = QUALITY[tier];
    // (A frame drawn while the compiled passes are still being made says nothing of the quality.)
    const judgeTier = !this.bgUpgrading;
    const cw = Math.max(1, this.canvas.width);
    const ch = Math.max(1, this.canvas.height);
    const heavyInterp = this.usingInterp && this.rowsPerBand > 0;
    const maxPx = heavyInterp && isMoving
      ? Math.min(this.maxRenderPixels(), 480_000)
      : this.maxRenderPixels();
    // Clamp base full-res dimensions to maxPx FIRST, then apply movingScale so
    // Retina/5K canvases (e.g. 5120x2880) actually scale down while orbiting instead
    // of clamping both moving and resting frames to the exact same 2.3M-pixel size.
    // Keeping `baseW x baseH` at full clamped resolution during `bgUpgrading` also
    // avoids shrinking the display target sub-rect and double-downsampling frame 1.
    const [baseW, baseH] = fitPixels(cw, ch, maxPx);

    this.syncScene(state);
    this.ensureFrameBuffers(Math.min(cw * ch, maxPx));
    // Room for each instance's rigid motion (a model whose parts move): bound once, grown here.
    const placedByOverrides = this.overrideTransformVersion > 0 || state.hasTransformOverrides();
    const motionBytes = state.bundle.manifest.motion || placedByOverrides ? state.xf.length * 4 : 0;
    if (motionBytes > this.motionBuf.size) {
      this.retire(this.motionBuf);
      this.motionBuf = this.storageBuf('rigid-motion', motionBytes);
      this.display.unbind();
    }
    // Composite & TAA target the canvas within the quality's display pixels (never under the
    // passes' own baseW x baseH), apart from the passes' MAX_INTERNAL_PIXELS: moving frames
    // temporally upscale past what one pass draws, to a 4K or 5K display's own detail.
    const dispCap = Math.max(64, tierSpec.displayPixels);
    const [dispW, dispH] = fitPixels(cw, ch, dispCap);
    const target = this.display.ensure(Math.max(dispW, baseW), Math.max(dispH, baseH), dispCap, this.displaySources());
    if (target.resized) this.histValid = false;
    const [tw, th] = target.size;

    // The native target is (re)bound only after the frame buffers, motionBuf and display target
    // are final, so its groups can never be invalidated mid-step.
    const wantHiRes =
      !isMoving &&
      !this.bgUpgrading &&
      this.nativeHiRes &&
      cw * ch > maxPx &&
      this.arrows.all.length === 0 &&
      !this.simOverlay.hasPostOverlay() &&
      !this.dirty &&
      this.restSample >= 1 &&
      !this.hiResValid &&
      this.display.ensureHiRes(cw, ch, this.displaySources());
    let tile: HiResTile | null = null;
    if (wantHiRes) {
      if (this.hiResTiles.length === 0) {
        this.hiResTiles = planHiResTiles(cw, ch, this.maxRenderPixels());
        this.hiResTileIdx = 0;
      }
      if (this.hiResTileIdx < this.hiResTiles.length) {
        tile = hiResTileOf(this.hiResTiles[this.hiResTileIdx], cw, ch, this.hiResTileIdx + 1 >= this.hiResTiles.length);
      }
    }
    // During initial interpreter boot (`bgUpgrading`), cap trace pixels to ~640K directly
    // (never double-downsampling via both a 640K `baseW x baseH` and a 0.5x scale).
    const bgScale = Math.min(1.0, Math.sqrt(640_000 / Math.max(baseW * baseH, 1)));
    const scale = this.bgUpgrading
      ? (isMoving ? Math.min(stepMovingScale, bgScale) : bgScale)
      : (isMoving ? stepMovingScale : 1.0);
    const w = tile ? tile.tw : Math.max(64, Math.round(baseW * scale));
    const h = tile ? tile.th : Math.max(64, Math.round(baseH * scale));
    // Never accumulate progressive rest samples across a resolution/stride change.
    if (!tile && (w !== this.renderW || h !== this.renderH)) {
      this.restSample = 0;
    }
    const sample = tile ? 1 : (isMoving || this.bgUpgrading ? 0 : this.restSample + 1);
    if (!tile) {
      this.renderW = w;
      this.renderH = h;
      this.dispW = tw;
      this.dispH = th;
    }
    this.hiResGbufDirty = tile !== null;
    if (tile !== null) {
      // A native hi-res tile overwrites `gbuf` at tile coordinates/stride; never reproject it as a full frame.
      this.seedFrom = null;
      this.seedsLive = false;
    }

    // Snapshot camera/time/preset used for this frame before any GPU await so mid-frame
    // pointer events never skew history reprojection or pick() ray reconstruction.
    const frameEye: V3 = [this.pose.eye[0], this.pose.eye[1], this.pose.eye[2]];
    const framePose: Pose = { eye: frameEye, yaw: this.pose.yaw, pitch: this.pose.pitch };
    const frameTime = this.time;
    const framePreset = this.presetIndex;
    // Where the instances are this frame (a model whose parts move), for the next frame's history.
    // (Parts placed by overrides' `transform`/`offset` too: their moves are carried like a moment's.)
    const frameXf =
      (state.bundle.manifest.motion || placedByOverrides) && state.deformingInstances() ? state.xf.slice() : null;
    const frameXfVersion = this.overrideTransformVersion;
    const [r, u, f0] = poseAxes(framePose);
    // Zoom changes the scale at the pivot. Move the parallel ray plane
    // behind the scene so zooming in never cuts through the model.
    const orthoDistance = this.orthographic ? Math.hypot(...frameEye.map((v, i) => v - this.center[i])) : 0;
    if (orthoDistance) {
      for (let i = 0; i < 3; i++) frameEye[i] -= f0[i] * this.radius;
    }
    const useTaa = !orthoDistance && isMoving && !this.bgUpgrading && !tile;
    if (useTaa) {
      this.movingFrame = (this.movingFrame + 1) & 0x7fffffff;
    } else if (!isMoving) {
      this.movingFrame = 0;
    }
    const [jx, jy] = tile ? [0, 0] : (useTaa ? movingJitter(this.movingFrame) : restJitter(sample));
    const baseLensScale = getLensScale();
    const fullAspect = cw / ch;
    if (!tile) {
      this.lastJitter = [jx, jy];
      this.lastRenderPose = framePose;
      this.lastOrthoDistance = orthoDistance;
      this.lastRenderAspect = fullAspect;
    }
    let lensScale = baseLensScale;
    let aspect = fullAspect;
    // The forward axis, through the frame's jitter or (a native tile) its sub-frustum's centre.
    let sx: number;
    let sy: number;
    if (tile) {
      // Exact off-axis sub-frustum for native 5K tile [ox..ox+tw, oy..oy+th] inside cw x ch.
      lensScale = baseLensScale * (tile.th / ch);
      aspect = tile.tw / tile.th;
      sx = (2 * (tile.ox + tile.tw * 0.5) / cw - 1) * fullAspect * baseLensScale;
      sy = (1 - 2 * (tile.oy + tile.th * 0.5) / ch) * baseLensScale;
    } else {
      sx = (2 * jx / w) * aspect * lensScale;
      sy = (-2 * jy / h) * lensScale;
    }
    const f: V3 = [f0[0] + r[0] * sx + u[0] * sy, f0[1] + r[1] * sx + u[1] * sy, f0[2] + r[2] * sx + u[2] * sy];

    // Later rest samples jitter the ray direction. The eye and placements stay at sample one's.
    if (sample <= 1) {
      state.setEye(frameEye);
      this.device.queue.writeBuffer(this.instBuf!, 0, state.instWords);
    }

    // Temporal body and blocker guesses from the picture before (reproj_seed.wgsl): moving frames
    // with small camera steps or playback, and a big model's resting samples (its eye and lamp walk
    // the guessed hit and blocker first). Skips large teleports (> ~20 deg) and a native tile's capture.
    const maxDim = this.device.limits.maxTextureDimension2D;
    const seedFrom = this.seedFrom;
    const canSeed = !orthoDistance &&
      (useTaa || (!isMoving && !tile && !this.bgUpgrading && m.instances.length >= REST_SEED_INSTANCES)) &&
      w <= maxDim &&
      h <= maxDim &&
      seedFrom !== null &&
      seedFrom.root === this.roots[0] &&
      seedFrom.preset === framePreset &&
      f0[0] * seedFrom.f0[0] + f0[1] * seedFrom.f0[1] + f0[2] * seedFrom.f0[2] > 0.94;
    const seedsMade = canSeed && this.ensureSeedTexture(w, h);
    if (seedsMade) {
      for (const p of [this.passes.eye, this.passes.eyeFast, this.passes.lamp, this.passes.lampFast]) {
        if (p && p.bindings.includes(32)) this.bindPass(p);
      }
    }
    // (A still camera's later samples keep the first seeded sample's guesses, a sub-pixel jitter
    // from their own: `reproj_seed`, an M4's 0.9 ms a sample, runs at most once a settle — on
    // sample 1 when continuing from a nearby frame, or sample 2 after an unseeded sample 1 such as
    // a camera jump, studio change, load, or native tile exit. Only after a frame that read them
    // at this size, studio, and these trees: else they are another picture's.)
    const keepSeeds = canSeed && !seedsMade && !isMoving && sample >= 2 && this.seedsLive;
    this.seedsLive = canSeed;

    const camBuf = packCam(frameEye, r, u, f, lensScale, aspect, w, h, orthoDistance);
    const camF = new Float32Array(camBuf);
    // (The camera as kept for the next picture's guesses: without what this one draws with.)
    const shownCam = camBuf.slice(0);
    camF[7] = canSeed ? (m.instances.length < 65535 ? 1 : 2) : 0; // 1 = packed 16+16 eye+blocker, 2 = 32-bit eye only
    // (The moving frame, for the quad passes' turning representative pixel and AO's turning direction:
    // lit/lamp.wgsl `lamp_quad`, lit/ao.wgsl `ao_dir`. Low 2 bits advance every 4 frames so the 2x2
    // quad phase is orthogonal to movingJitter's 4-quadrant cycle, preventing 1-px shadow combs;
    // upper bits change every frame so AO's direction still turns every frame. 0 at rest.)
    camF[11] = isMoving ? (((this.movingFrame >> 2) & 3) | (((this.movingFrame & 255) + 1) << 2)) : 0;
    this.device.queue.writeBuffer(this.camBuf, 0, camBuf);
    if (canSeed) {
      // The picture before's camera, its eye from this one's; `w`: about how far the model is.
      const before = new Float32Array(seedFrom.cam.slice(0));
      for (let k = 0; k < 3; k++) before[k] = seedFrom.eye[k] - frameEye[k];
      before[3] = Math.hypot(this.center[0] - frameEye[0], this.center[1] - frameEye[1], this.center[2] - frameEye[2]);
      // (`fwd.w`: the floor's height from this picture's eye, where its blockers are found again: reproj_seed.wgsl.)
      before[15] = Number.isFinite(m.lo[2]) ? m.lo[2] - frameEye[2] : 1e30;
      this.device.queue.writeBuffer(this.seedCamBuf, 0, before);
    }
    this.device.queue.writeBuffer(this.layBuf, 0, packLay(m, this.irecAt, this.looksAt, this.roomPixels, this.presetIndex, this.geoSplit));

    const preset = STUDIO_PRESETS[this.presetIndex];
    const az = ((this.pose.yaw + preset.sunAz) * Math.PI) / 180;
    const el = (preset.sunEl * Math.PI) / 180;
    // Low-power mode asked for (`setLowPowerMode(true)`) sheds moving AO, keeping it on settle.
    // ('auto' never does: the quality, which `auto` steps by frame time, holds what it draws.)
    const lowPowerMoving = isMoving && this.lowPowerMode === true;
    // What the quality draws (`QUALITY`), moving and at rest alike: stopping only sharpens.
    const passes = this.passes;
    const doAo =
      this.aoEnabled &&
      !lowPowerMoving &&
      this.roots[0] !== NO_TREE &&
      Boolean(passes.shade?.[1] && (!passes.shadePaint || passes.shadePaint[1]) && passes.ao && this.aoFilters.bound);
    // (Without SHADOW the lamp pass is left out and the shade lights every surface facing the
    // lamp: shade.wgsl. The floor keeps its soft contact shadow, from its map.)
    const flags = LOOKS_FLAG | (tierSpec.shadows ? SHADOW_FLAG : 0) | GROUND_FLAG | QUICK_FLAG | CLEAR_FLAG | (doAo ? AO_FLAG : 0);
    const slice = this.slicePlane;
    this.device.queue.writeBuffer(this.litBuf, 0, packLit({
      sun: softLightDir([Math.cos(el) * Math.cos(az), Math.cos(el) * Math.sin(az), Math.sin(el)], sample),
      sunE: preset.sunE,
      sky: preset.skyDiffuse,
      exposure: preset.exposure,
      floorZ: m.lo[2],
      center: this.center,
      radius: this.radius,
      flags,
      roots: this.roots,
      sample,
      slice: slice && {
        normal: slice.normal,
        h: (frameEye[0] - slice.origin[0]) * slice.normal[0] + (frameEye[1] - slice.origin[1]) * slice.normal[1] + (frameEye[2] - slice.origin[2]) * slice.normal[2],
      },
    }));
    if (doAo) this.aoFilters.write(w, h);

    // The composite's TSR reprojection, and the blit's sub-rect.
    const d = this.display;
    const [texW, texH] = d.dispTexSize;
    // Parts moved since the history (a moment played): each instance's points are carried back by
    // its own rigid motion (FLAG_RIGID_MOTION), worked in f64 here; the eye's move alone writes nothing.
    const prevXf = this.prevXf;
    const sameXf = this.prevCam !== null && this.prevCam.time === frameTime && this.prevCam.xfVersion === frameXfVersion;
    const carried =
      this.prevCam !== null &&
      !sameXf &&
      frameXf !== null &&
      prevXf !== null &&
      prevXf.length === frameXf.length &&
      frameXf.length * 4 <= this.motionBuf.size;
    const canReproject =
      useTaa &&
      this.histValid &&
      this.prevCam !== null &&
      this.prevCam.dstW === tw &&
      this.prevCam.dstH === th &&
      (sameXf || carried) &&
      this.prevCam.preset === framePreset;
    const rigidMotion = canReproject && carried;
    if (rigidMotion) {
      if (this.motionWords.length !== frameXf.length) this.motionWords = new Float32Array(frameXf.length);
      rigidMotionInto(prevXf, frameXf, state.deformingInstances(), this.prevCam!.eye, frameEye, this.motionWords);
      this.device.queue.writeBuffer(this.motionBuf, 0, this.motionWords);
    }
    const writeOut = this.selectedCount > 0 || this.arrows.all.length > 0 || this.simOverlay.hasPostOverlay();
    d.writeDisplay({
      srcW: w,
      srcH: h,
      dstW: tile ? tile.w : tw,
      dstH: tile ? tile.h : th,
      // bit 2: FLAG_HAS_FLOOR, bit 5: FLAG_RIGID_MOTION, bit 6: FLAG_FAST_META (the shade's `//W:`, sample 0), bit 7: FLAG_WRITE_OUT, bit 8: FLAG_TILE_WRITE
      flags: tile
        ? (4 | 256)
        : ((useTaa ? 1 : 0) | (canReproject ? 2 : 0) | 4 | (rigidMotion ? 32 : 0) | (sample === 0 ? 64 : 0) | (writeOut ? 128 : 0)),
      selectedInst: this.selectedInst,
      selectedCount: this.selectedCount,
      cam: { eye: frameEye, r, u, f0, scale: lensScale, aspect },
      prev: this.prevCam,
      floorZ: m.lo[2],
      sceneEps: 2e-5 * this.radius,
      jx,
      jy,
      texW: tile ? cw : texW,
      texH: tile ? ch : texH,
      sumAt: this.roomPixels,
      tile0: tile ? ((tile.x0 & 0xffff) | ((tile.y0 & 0xffff) << 16)) : 0,
      tile1: tile ? (((tile.x0 - tile.ox) & 0xffff) | (((tile.y0 - tile.oy) & 0xffff) << 16)) : 0,
    });
    if (!tile) {
      // (Sharpened as much as the picture was scaled up from what the passes drew.)
      d.writeBlit(tw, th, texW, texH, this.rcasFor(w, h));
    } else if (tile.last) {
      d.writeBlit(cw, ch, cw, ch, 0);
    }

    const gen = this.generation;
    // A rest picture runs the rounds its formulas were last seen to need (and checks they
    // were enough); a moving one uses indirect dispatches (empty extra rounds cost ~0 ms)
    // and allows enough rounds for grazing rays and single-band fbox overflows to finish
    // cleanly without leaving unfinished pixels across moving frames.
    // (Moving and compiled: the rounds the scene last used, within the quality's. Each round is a
    // run of dependent dispatches and barriers even where its indirect work is empty.)
    // (Proactively grant full formula rounds on Frame 0 whenever the camera is inside or near
    // a deforming/formula body such as a timing belt, preventing first-frame tearing before
    // async movingStatRead feedback arrives; also while `movingOverflowHold` is active.)
    const eyeNearFormula = isMoving && passes.formula !== null && state.eyeNearFormulaBody(frameEye);
    const allRounds = this.movingOverflowHold > 0 || eyeNearFormula;
    const eyeRounds = !isMoving
      ? this.eyeRounds
      : this.usingInterp
        ? Math.min(FORMULA_ROUNDS, Math.max(this.movingEyeRounds, 4))
        : eyeNearFormula
          ? FORMULA_ROUNDS
          : Math.min(allRounds ? FORMULA_ROUNDS : tierSpec.rounds[1], Math.max(this.movingEyeRounds, tierSpec.rounds[0]));
    // The lamp's: none without shadows or formulas; `studio` keeps full shadow fidelity
    // (full-res lampPass + up to FORMULA_ROUNDS) so formula shadows never drop while moving.
    const lampRounds = !tierSpec.shadows || !passes.formula
      ? 0
      : !isMoving
        ? this.lampRounds
        : allRounds
          ? FORMULA_ROUNDS
          : Math.min(tierSpec.lampRounds[1], Math.max(this.movingLampRounds, tierSpec.lampRounds[0]));


    // Auto LOD: exact (0) at rest for CAD accuracy and exact picking; scale-adaptive
    // hierarchical proxy threshold while moving so medium/heavy assemblies collapse distant subtrees.
    const nInst = m.instances.length;
    const lodPx =
      this.lodMode !== 'auto'
        ? (tile ? 0 : this.lodMode)
        : !isMoving
          ? 0
          : nInst >= 40_000
            ? 4.0
            : nInst >= 4_000
              ? 2.5
              : nInst >= 128
                ? (lowPowerMoving || stepMovingScale <= 0.65 ? 1.5 : 1.0)
                : 0;
    const lodRad = !orthoDistance && lodPx > 0 ? (lodPx * 2 * lensScale) / Math.max(h, 1) : 0;
    this.lastLodRad = lodRad;
    const roundSpare = (sample === 0 ? ROUND_FAST_CROSS : 0) | (tierSpec.oneLayerGlass ? ROUND_ONE_LAYER : 0);
    return {
      gen,
      startEpoch,
      tier,
      judgeTier,
      scale,
      sample,
      cw,
      ch,
      time: frameTime,
      preset: framePreset,
      xf: frameXf,
      xfVersion: frameXfVersion,
      shownCam,
      roundSpare,
      lodRad,
      pipelined: false,
      fe: new FrameEncoder(this.timer, this.fargsBuf, !this.timer.profiling),
      w,
      h,
      w8: Math.ceil(w / 8),
      h8: Math.ceil(h / 8),
      moving: isMoving,
      movingEye: isMoving && passes.eyeFast !== null,
      shadows: tierSpec.shadows,
      fullResShadows: tierSpec.fullResShadows,
      doAo,
      eyeRounds,
      lampRounds,
      seed: canSeed && !keepSeeds,
      tile,
      tw,
      th,
      dispGroup: tile ? d.hiResDispGroup! : d.dispGroups![this.histIdx],
      writeOut,
      pose: framePose,
      view: { eye: frameEye, r, u, f0, lensScale, aspect, srcW: w, srcH: h, jx, jy },
    };
  }
}
