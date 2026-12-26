// How the picture spends the GPU: the qualities, `auto`'s steps among them, and the moving scale
// each sizes a moving picture by (`Renderer.adaptMovingScale`).

import { FORMULA_ROUNDS } from './layout';

/**
 * How the picture spends the GPU, cheapest first: `performance` (studio light, no cast shadows,
 * one glass layer), `standard` (cast shadows, every glass layer), `studio` (full-resolution moving
 * shadows and AO). `auto` steps among the three by measured moving frame time. Each draws the same
 * optical effects moving and at rest (stopping only sharpens).
 */
export type ResolvedQualityTier = 'performance' | 'standard' | 'studio';
export type QualityTier = 'auto' | ResolvedQualityTier;
/** The names qualities had before the three (`normalizeQualityTier`), each taken as its new one. */
export type LegacyQualityTier = 'low' | 'light' | 'medium' | 'high' | 'balanced' | 'ultra';

const LEGACY_QUALITY: Readonly<Record<LegacyQualityTier, ResolvedQualityTier>> = {
  low: 'performance',
  light: 'performance',
  medium: 'standard',
  high: 'standard',
  balanced: 'standard',
  ultra: 'studio',
};

/** A quality's name (or an old one's), else null. */
export function parseQualityTier(v: string): QualityTier | null {
  if (v === 'auto' || v === 'performance' || v === 'standard' || v === 'studio') return v;
  return Object.prototype.hasOwnProperty.call(LEGACY_QUALITY, v) ? LEGACY_QUALITY[v as LegacyQualityTier] : null;
}

/** A stored or asked-for quality as one of today's: an old name as its new, anything else `auto`. */
export function normalizeQualityTier(tier: string | null | undefined): QualityTier {
  return (typeof tier === 'string' ? parseQualityTier(tier) : null) ?? 'auto';
}

/**
 * What a quality draws, moving and at rest alike (each effect is on in both or in neither, so a
 * picture that stops only sharpens: progressive AA and native tiles), and how a moving one sizes.
 */
export interface QualitySpec {
  /** Least and most eye formula rounds a moving picture runs; between, what the scene last used. */
  rounds: [number, number];
  /** The same of the lamp's (its parts drawn from their formula shadowed while moving, too). */
  lampRounds: [number, number];
  /** movingScale's floor, and below it `emergencyFloor` while the smoothed frame takes over `emergencyMs`. */
  floor: number;
  emergencyFloor: number;
  emergencyMs: number;
  /** The frame time movingScale is fitted to, and the time past which it shrinks. */
  fitMs: number;
  slowMs: number;
  /** The most pixels of the display's TSR target (`display-out`, its history): what motion resolves to. */
  displayPixels: number;
  /** RCAS sharpening (blit.wgsl) of a picture scaled up 1.5x or more. */
  rcas: number;
  /** The lamp's cast shadows (the lamp pass), else the studio's light unshadowed (the floor keeps its contact shadow). */
  shadows: boolean;
  /** Full-resolution per-pixel cast shadows while moving (`studio`), else 2x2 quad shadows. */
  fullResShadows: boolean;
  /** Each clear body's front face alone, the nearest two (lit/sheets.wgsl `one_layer`). */
  oneLayerGlass: boolean;
  /** Ray-traced ambient occlusion (`setAo` overrides it). */
  ao: boolean;
}

export const QUALITY: Readonly<Record<ResolvedQualityTier, Readonly<QualitySpec>>> = {
  performance: {
    rounds: [1, 2], lampRounds: [0, 0], floor: 0.4, emergencyFloor: 0.3, emergencyMs: 30, fitMs: 14.8, slowMs: 15.5,
    displayPixels: 2_304_000, rcas: 0.65, shadows: false, fullResShadows: false, oneLayerGlass: true, ao: false,
  },
  // (Motion resolved to 4K's pixels, the moving scale fitted to the GPU's headroom from as low as
  // 0.45: one quality for a mid-range GPU and a strong one alike.)
  standard: {
    rounds: [2, 3], lampRounds: [2, 4], floor: 0.5, emergencyFloor: 0.45, emergencyMs: 30, fitMs: 14.8, slowMs: 15.5,
    displayPixels: 8_294_400, rcas: 0.45, shadows: true, fullResShadows: false, oneLayerGlass: false, ao: false,
  },
  studio: {
    rounds: [2, 4], lampRounds: [4, FORMULA_ROUNDS], floor: 0.65, emergencyFloor: 0.65, emergencyMs: Infinity, fitMs: 18, slowMs: 20.5,
    displayPixels: 8_294_400, rcas: 0.45, shadows: true, fullResShadows: true, oneLayerGlass: false, ao: true,
  },
};

/** Where `auto` starts: 60 frames a second on an everyday GPU at once, stepping up where there is room; no AO to compile. */
export const AUTO_START: ResolvedQualityTier = 'performance';

/**
 * `auto` below `performance`, on a GPU too weak for it (`AutoQuality.judge`): after AUTO_DOWN_FRAMES
 * moving frames at `performance`'s floor still over `ms`, the moving scale may go as low as
 * `floor` (a quarter of the pixels at its emergency floor's); once the scale climbs back to
 * SURVIVAL_EXIT_SCALE, it is `performance` again. (Fewer pixels of motion besides would not hold:
 * the passes are drawn at least that many, and a cap on them would make leaving it a jump in cost.)
 */
export const AUTO_SURVIVAL = { ms: 22, floor: 0.2 } as const;
/** Out of AUTO_SURVIVAL at this moving scale: a step past `performance`'s floor, so the frames it costs again do not drop it straight back. */
const SURVIVAL_EXIT_SCALE = 0.5;

/**
 * `auto`'s moves between qualities, from the moving frames' own cost alone (never the GPU's name):
 * up after AUTO_UP_FRAMES moving frames in a row at least `scale` and under `ms`; down after
 * AUTO_DOWN_FRAMES at most `scale` and over `ms`. After a move down, no move up for AUTO_HOLD_FRAMES.
 */
const AUTO_UP: Partial<Record<ResolvedQualityTier, { to: ResolvedQualityTier; scale: number; ms: number }>> = {
  performance: { to: 'standard', scale: 0.85, ms: 11.5 },
  standard: { to: 'studio', scale: 0.95, ms: 10 },
};
const AUTO_DOWN: Partial<Record<ResolvedQualityTier, { to: ResolvedQualityTier; scale: number; ms: number }>> = {
  studio: { to: 'standard', scale: 0.75, ms: 18 },
  standard: { to: 'performance', scale: 0.55, ms: 18 },
};
const AUTO_UP_FRAMES = 20;
const AUTO_DOWN_FRAMES = 6;
const AUTO_HOLD_FRAMES = 120;

/** `auto`'s count of moving frames asking for each move (`AUTO_UP`, `AUTO_DOWN`, AUTO_SURVIVAL). */
export class AutoQuality {
  up = 0;
  down = 0;
  hold = 0;
  /** (At `performance`: moving frames in a row at its floor and still slow; and whether it is drawn below it.) */
  survive = 0;
  survival = false;

  /** A new quality drawn: its moves counted afresh (a move down's hold kept). */
  restart(): void {
    this.up = this.down = this.survive = 0;
    this.survival = false;
  }

  /** One moving frame's say, at `tier`, by the scale `s` and smoothed time `ms` it left: the quality to move to, if any (`coarse`: none up, as only its ghosts traced coarser made room: `GhostGrain`). */
  judge(tier: ResolvedQualityTier, s: number, ms: number, coarse = false): ResolvedQualityTier | null {
    if (this.hold > 0) this.hold--;
    const up = AUTO_UP[tier];
    const down = AUTO_DOWN[tier];
    this.up = up && !coarse && this.hold === 0 && s >= up.scale - 1e-6 && ms < up.ms ? this.up + 1 : 0;
    this.down = down && s <= down.scale + 1e-6 && ms > down.ms ? this.down + 1 : 0;
    if (tier === 'performance') {
      // (Below the cheapest quality: a deeper scale and fewer pixels of motion, till the scale recovers.)
      if (this.survival) {
        if (s >= SURVIVAL_EXIT_SCALE - 1e-6) this.survival = false;
      } else {
        this.survive = s <= QUALITY.performance.floor + 1e-6 && ms > AUTO_SURVIVAL.ms ? this.survive + 1 : 0;
        if (this.survive >= AUTO_DOWN_FRAMES) {
          this.survival = true;
          this.survive = this.up = 0;
          this.hold = AUTO_HOLD_FRAMES;
        }
      }
    }
    if (down && this.down >= AUTO_DOWN_FRAMES) {
      this.hold = AUTO_HOLD_FRAMES;
      return down.to;
    }
    return up && this.up >= AUTO_UP_FRAMES ? up.to : null;
  }
}

/**
 * How much coarser than its solid parts a moving picture's ghosts are traced: a pixel in each block of 1, 2 or 4 a side,
 * the others filled in from those (lit/veil_fill.wgsl; the window's: viewer/view/pace.rs `with_ghosts`). Parts looked at
 * among ghosts cost next to nothing and the ghosts, a faint film, nearly all: 71 of 75 ms of a robot close by on an M4.
 */
export class GhostGrain {
  /** A block's side, its logarithm: a pixel each, till that has cost too much. */
  log = 0;
  private slow = 0;
  private roomy = 0;

  /** How many times less ghosts cost so than traced a pixel each (an M4: 5.5 to 7.2 at the coarsest). */
  static readonly CHEAPER: readonly number[] = [1, 2.7, 6];

  /** The most of its pixels each way such a picture may be drawn at: what is traced is put by in the veil's room past them. */
  static readonly MOST: readonly number[] = [1, 0.85, 0.95];

  /**
   * A moving picture's say, drawn at `log` and quality `q`: the moving scale `s` it left, the milliseconds `ms` it is taken
   * to cost at that and its ghosts' `part` of them. Returns the scale to go on at where the blocks get finer.
   * Coarser where the solid parts are at under GRAIN_FINE_SCALE for the ghosts' sake; finer where they would still be above it.
   */
  judge(q: QualitySpec, s: number, ms: number, part: number): number | null {
    this.slow = this.log < 2 && s < GRAIN_FINE_SCALE - 1e-6 && part > 0.5 ? this.slow + 1 : 0;
    // (Four times as many traced pixels are at most four times the ghosts' cost.)
    const fits = s * Math.sqrt((0.9 * q.fitMs) / Math.max(ms * (1 + 3 * part), 1e-3));
    this.roomy = this.log > 0 && (fits >= GRAIN_FINE_SCALE + 0.1 || part < 0.12) ? this.roomy + 1 : 0;
    if (this.slow >= AUTO_DOWN_FRAMES) {
      this.log++;
      this.slow = this.roomy = 0;
      return null;
    }
    if (this.roomy >= AUTO_UP_FRAMES) {
      this.log--;
      this.slow = this.roomy = 0;
      return Math.min(s, fits);
    }
    return null;
  }
}
const GRAIN_FINE_SCALE = 0.6;

// Moving pictures: slower than their quality's `slowMs` (60 fps) they shrink to the scale
// predicted to take its `fitMs`, in steps of MOVING_STEP, never under its `floor`.
// MOVING_FIXED_MS models the constant per-frame submit/composite overhead so scale-up
// predictions don't trap movingScale at the floor when GPU time has 4-5 ms of headroom.
const MOVING_FIXED_MS = 3.5;
const MOVING_FIXED_GPU_MS = 1.2;
const MOVING_STEP = 0.05;
/** An isolated frame spike (a GC pause, a screenshot, an IPC stall) is taken as at most this. */
const SPIKE_CAP_MS = 60;

/** A moving scale and the smoothed frame time it is fitted by (`fitMovingScale`). */
export interface MovingFit {
  scale: number;
  smoothMs: number;
  /** The last moving frame was a spike. */
  spikeHeld: boolean;
}

/**
 * A moving frame took `frameMs` at `renderedScale`, drawn at `q`: the fit after it (`at` before).
 * `isGpuTime`: `frameMs` is hardware `timestamp-query` time (pure GPU compute ms, without Dawn or
 * driver IPC latency); `survival`: drawn below `performance` (AUTO_SURVIVAL). `judged`: the
 * frame was not an isolated spike, and so has its say in the quality.
 */
export function fitMovingScale(
  q: QualitySpec,
  at: MovingFit,
  frameMs: number,
  renderedScale: number,
  isGpuTime: boolean,
  survival: boolean,
): MovingFit & { judged: boolean } {
  const fixedCap = isGpuTime ? MOVING_FIXED_GPU_MS : MOVING_FIXED_MS;
  // An isolated spike (a GC pause, a screenshot, an IPC stall) is held to SPIKE_CAP_MS, blended
  // at the slow rate, and never moves the scale by itself: a second in a row is the GPU's own.
  const spike = frameMs > Math.max(q.slowMs * 1.4, 2.5 * at.smoothMs);
  const isolated = spike && !at.spikeHeld;
  const fms = isolated ? Math.min(frameMs, SPIKE_CAP_MS) : frameMs;
  const fixed = Math.min(fixedCap, fms * 0.4);
  const pxPart = Math.max(0.5, fms - fixed);
  const ms = fixed + pxPart * (at.scale / renderedScale) ** 2;
  // Fast downward reaction on sustained slow frames so weak laptops & 5K canvases lock 60 FPS in 2-3 frames.
  const alpha = !isolated && ms > q.slowMs * 1.4 ? 0.55 : 0.3;
  let smoothMs = at.smoothMs * (1 - alpha) + ms * alpha;
  if (isolated) return { scale: at.scale, smoothMs, spikeHeld: spike, judged: false };
  const s = at.scale;
  const smoothFixed = Math.min(fixedCap, smoothMs * 0.4);
  const smoothPx = Math.max(0.5, smoothMs - smoothFixed);
  const after = (k: number) => smoothFixed + smoothPx * ((s + k * MOVING_STEP) / s) ** 2;
  let next = s;
  if (smoothMs > q.slowMs) {
    const targetPx = Math.max(0.5, q.fitMs - smoothFixed);
    next = Math.min(s - MOVING_STEP, s * Math.sqrt(targetPx / smoothPx));
    next = Math.floor(next / MOVING_STEP + 1e-6) * MOVING_STEP;
  } else if (after(2) < q.fitMs * 0.75) {
    // (Far under the fit even two steps up: recover twice as fast.)
    next = s + 2 * MOVING_STEP;
  } else if (after(1) < q.fitMs * 0.92) {
    next = s + MOVING_STEP;
  }
  const floor = survival ? AUTO_SURVIVAL.floor : smoothMs > q.emergencyMs ? q.emergencyFloor : q.floor;
  next = Math.min(1, Math.max(floor, Math.round(next / MOVING_STEP) / (1 / MOVING_STEP)));
  if (next !== s) smoothMs = smoothFixed + smoothPx * (next / s) ** 2;
  return { scale: next, smoothMs, spikeHeld: spike, judged: true };
}

/**
 * RCAS strength for a picture drawn `srcW` x `srcH` and shown on a `cw` x `ch` canvas: none where it
 * is not scaled up (a native tile, a resting picture as large as the canvas), `q`'s from 1.5x up.
 */
export function rcasOf(q: QualitySpec, cw: number, ch: number, srcW: number, srcH: number): number {
  const up = Math.min(Math.max(1, cw) / Math.max(srcW, 1), Math.max(1, ch) / Math.max(srcH, 1));
  if (up <= 1.001) return 0;
  return q.rcas * Math.min(1, (up - 1) / 0.5);
}
