// What a frame of the player's engine is: its stats as told, a plane cut, and one frame's
// decisions (`planFrame`), which its passes are encoded by (`traceBand`, `post`, `present`).

import type { ArrowView } from '../arrows';
import type { HiResTile } from '../display';
import type { FrameEncoder } from '../frame';
import type { Pose, V3 } from '../nav';
import type { ResolvedQualityTier } from '../quality';

export interface SlicePlane {
  /** World-space point on the cut plane in mm. */
  origin: V3;
  /** Outward normal pointing toward the KEPT half-space. */
  normal: V3;
}

/** The surface a zoom's point is on, as the picture it was read from showed it. */
export interface ZoomSurface {
  /** The instance drawn there (a belt's tooth, not the belt), and its placement. */
  readonly inst: number;
  readonly xf: Float32Array;
  readonly time: number;
  readonly slice: SlicePlane | null;
}

/** The point of the scene a zoom at the pointer keeps under it, for as long as its gesture lasts. */
export interface ZoomAnchor {
  /** Where the pointer was as it began (CSS pixels), and when its last event came. */
  readonly clientX: number;
  readonly clientY: number;
  lastAt: number;
  /** The same place in the picture, 0..1 from its top left. */
  readonly u: number;
  readonly v: number;
  point: V3;
  /** The surface there is still to be looked up in the picture. */
  unread: boolean;
  /** What `point` was found on, once read. */
  surface?: ZoomSurface;
  inward?: boolean;
}

export interface FrameStats {
  ms: number;
  width: number;
  height: number;
  scale: number;
  sample: number;
  moving: boolean;
  shaderCompileMs: number;
  uploadMs: number;
  /** The quality the frame was drawn at (`auto` resolved). */
  resolvedQuality?: ResolvedQualityTier;
  /** The display's TSR target the frame resolved to (the canvas, for a native tile's last). */
  displayWidth?: number;
  displayHeight?: number;
}

/** One frame's decisions (`planFrame`), which its passes are encoded by (`traceBand`, `post`, `present`). */
export interface Frame {
  /** The player's generation it is drawn for, and its `dirtyEpoch` when planned. */
  gen: number;
  startEpoch: number;
  /** The quality it is drawn at, and whether it has a say in `auto`'s (not while the compiled passes are made). */
  tier: ResolvedQualityTier;
  judgeTier: boolean;
  /** Its scale of the canvas's pixels (a moving picture's `movingScale`), its sample (0 moving), and the canvas. */
  scale: number;
  sample: number;
  cw: number;
  ch: number;
  /** Its time, studio, and where the instances were (null: no part moves), as the next frame's history takes them. */
  time: number;
  preset: number;
  xf: Float32Array | null;
  xfVersion: number;
  /** `cam` as kept for the next picture's guesses. */
  shownCam: ArrayBuffer;
  /** `round.spare.x`'s switches and the LOD radius (`writeRound`). */
  roundSpare: number;
  /** Its ghosts are traced a pixel a block (`GhostGrain`): that block's logarithm, 0 a pixel each; null: it has no say in that. */
  ghostLog: number | null;
  lodRad: number;
  pipelined: boolean;
  fe: FrameEncoder;
  w: number;
  h: number;
  w8: number;
  h8: number;
  moving: boolean;
  /** Drawn with the moving eye, whose later walks are in singles too. */
  movingEye: boolean;
  shadows: boolean;
  fullResShadows: boolean;
  doAo: boolean;
  /** The formulas' rounds after the eye's pass and the lamp's (a resting frame's retries raise them). */
  eyeRounds: number;
  lampRounds: number;
  /** The temporal guesses are still to be encoded, before the first band's eye overwrites `gbuf`. */
  seed: boolean;
  tile: HiResTile | null;
  /** The display's rect drawn, and the composite's group. */
  tw: number;
  th: number;
  dispGroup: GPUBindGroup;
  /** Drawn over (a selection, arrows, a sim overlay): `display-out` is written and shown, else the history. */
  writeOut: boolean;
  pose: Pose;
  view: ArrowView;
}

/** `w` x `h` scaled down to at most `most` pixels. */
export function fitPixels(w: number, h: number, most: number): [number, number] {
  if (w * h <= most) return [w, h];
  const fit = Math.sqrt(most / (w * h));
  return [Math.max(1, Math.floor(w * fit)), Math.max(1, Math.floor(h * fit))];
}
