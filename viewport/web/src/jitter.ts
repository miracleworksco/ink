// Sub-pixel jitter and the studio light's soft penumbra, sample by sample: the R2 sequence
// (Roberts 2018), whose steps are 1/g and 1/g^2 of the plastic number g.

import type { V3 } from './nav';

const R2_G = 1.324717957244746;
const R2_A1 = 1 / R2_G;
const R2_A2 = 1 / (R2_G * R2_G);

// 2x2 quadrant-stratified R2 jitter for moving TSR (display.wgsl): every 4 frames visit all 4
// quadrants of the pixel (the cycle `lamp_half`'s quad phase is kept orthogonal to), so even/odd
// rows and columns are sampled alike (no 1-px comb). Within its quadrant each frame takes an R2
// offset of its own: quadrant q's phase runs 17 apart from the others' over 64, so no two frames
// of a cycle hug a pixel's edge together, and +-0.22 inside the quadrant keeps every sample
// within +-0.47 of the centre, clear of the +-0.5 seam where neighbouring pixels tie.
const MOVING_QUADS: readonly [number, number][] = [
  [-0.25, -0.25],
  [0.25, 0.25],
  [0.25, -0.25],
  [-0.25, 0.25],
];
const MOVING_JITTER_PHASES = 64;
const MOVING_JITTER_SPAN = 0.44;
export function movingJitter(frame: number): [number, number] {
  const q = frame & 3;
  const k = ((frame >> 2) + q * 17) % MOVING_JITTER_PHASES;
  const rx = (((0.5 + k * R2_A1) % 1) - 0.5) * MOVING_JITTER_SPAN;
  const ry = (((0.5 + k * R2_A2) % 1) - 0.5) * MOVING_JITTER_SPAN;
  return [MOVING_QUADS[q][0] + rx, MOVING_QUADS[q][1] + ry];
}

/** A resting picture's sub-pixel jitter, sample by sample (matches viewer/draw.rs). */
export function restJitter(sample: number): [number, number] {
  if (sample <= 1) return [0, 0];
  const n = sample - 1;
  return [(n * R2_A1) % 1 - 0.5, (n * R2_A2) % 1 - 0.5];
}

/**
 * Subtle, grain-free studio area-light penumbra jitter across resting samples. Sample 1 uses the
 * exact key-light direction so frame 1 at rest matches moving frames with zero pop, then samples
 * 2..N softly feather shadow edges without speckle.
 */
export function softLightDir(base: V3, sample: number, coneRad = 0.024): V3 {
  if (sample <= 1) return base;
  const n = sample - 1;
  const u = (n / R2_G) % 1;
  const v = (n / (R2_G * R2_G)) % 1;
  const ramp = Math.min(1, n / 6);
  const r = Math.sqrt(u) * Math.tan(coneRad * ramp);
  const phi = 2 * Math.PI * v;
  const up: V3 = Math.abs(base[2]) > 0.99 ? [1, 0, 0] : [0, 0, 1];
  const tx = up[1] * base[2] - up[2] * base[1];
  const ty = up[2] * base[0] - up[0] * base[2];
  const tz = up[0] * base[1] - up[1] * base[0];
  const tl = Math.hypot(tx, ty, tz);
  const t: V3 = [tx / tl, ty / tl, tz / tl];
  const b: V3 = [
    base[1] * t[2] - base[2] * t[1],
    base[2] * t[0] - base[0] * t[2],
    base[0] * t[1] - base[1] * t[0],
  ];
  const dx = base[0] + r * (Math.cos(phi) * t[0] + Math.sin(phi) * b[0]);
  const dy = base[1] + r * (Math.cos(phi) * t[1] + Math.sin(phi) * b[1]);
  const dz = base[2] + r * (Math.cos(phi) * t[2] + Math.sin(phi) * b[2]);
  const dl = Math.hypot(dx, dy, dz);
  return [dx / dl, dy / dl, dz / dl];
}
