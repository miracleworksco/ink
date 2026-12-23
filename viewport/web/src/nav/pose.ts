// Double-precision camera poses: the eye's axes, fitting a box, orbit/pan/zoom, flights and rays.
// Mirrors viewport/src/viewer/nav.rs.

export type V3 = [number, number, number];

const STEEPEST = 89.5;
const TURN_DEG_PER_PX = 0.3;
const LENS_SCALE = Math.tan((15 * Math.PI) / 180);
/** The nearest a zoom brings the eye to the point it zooms on, mm (nav.rs `NEAR`). */
export const NEAR = 2;
/** The furthest a zoom takes the eye from the scene's middle, in its radii (a fit beside wide insets needs most of it). */
export const FAR_RADII = 16;

export interface Pose {
  eye: V3;
  yaw: number;   // degrees
  pitch: number; // degrees
}

export function poseAxes(p: Pose): [V3, V3, V3] {
  const y = (p.yaw * Math.PI) / 180;
  const pt = (p.pitch * Math.PI) / 180;
  const cp = Math.cos(pt);
  const f: V3 = [-cp * Math.cos(y), -cp * Math.sin(y), -Math.sin(pt)];
  const n = Math.hypot(f[0], f[1]);
  const r: V3 = [f[1] / n, -f[0] / n, 0];
  const u: V3 = [r[1] * f[2], -r[0] * f[2], r[0] * f[1] - r[1] * f[0]];
  return [r, u, f];
}

export interface FitInsets {
  /** Normalized top inset in [0..0.45] reserved for host HUD chrome. */
  readonly top?: number;
  /** Normalized bottom inset in [0..0.45] reserved for host HUD chrome. */
  readonly bottom?: number;
  /** Normalized left inset in [0..0.45] reserved for host HUD chrome. */
  readonly left?: number;
  /** Normalized right inset in [0..0.45] reserved for host HUD chrome. */
  readonly right?: number;
}

export function fitPose(
  lo: V3,
  hi: V3,
  aspect: number,
  yaw = -55,
  pitch = 30,
  insets?: FitInsets,
): { pose: Pose; center: V3; radius: number } {
  const center: V3 = [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1]), 0.5 * (lo[2] + hi[2])];
  const radius = Math.max(0.5 * Math.hypot(hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]), 1.0);
  const clampInset = (v: number | undefined) => Math.max(0, Math.min(0.45, v ?? 0));
  const top = clampInset(insets?.top);
  const bottom = clampInset(insets?.bottom);
  const left = clampInset(insets?.left);
  const right = clampInset(insets?.right);
  const hx = Math.max(1 - left - right, 0.25);
  const hy = Math.max(1 - top - bottom, 0.25);
  const cx = left - right;
  const cy = bottom - top;
  const scaleX = LENS_SCALE * Math.max(aspect, 0.2);
  const fill = 0.88;
  const pose: Pose = { eye: [0, 0, 0], yaw, pitch };
  const [r, u, f] = poseAxes(pose);

  // Project all 8 box corners onto the camera basis so tall or asymmetric assemblies
  // (including swept motion envelopes) fit strictly inside the inset safe region.
  let dist = radius / Math.max(LENS_SCALE * Math.min(hx, hy), 1e-4) * 0.25;
  for (let corner = 0; corner < 8; corner++) {
    const dx = (corner & 1 ? hi[0] : lo[0]) - center[0];
    const dy = (corner & 2 ? hi[1] : lo[1]) - center[1];
    const dz = (corner & 4 ? hi[2] : lo[2]) - center[2];
    const rx = dx * r[0] + dy * r[1] + dz * r[2];
    const uy = dx * u[0] + dy * u[1] + dz * u[2];
    const fz = dx * f[0] + dy * f[1] + dz * f[2];
    const dX = Math.abs(rx - cx * fz * scaleX) / (scaleX * hx * fill) - fz;
    const dY = Math.abs(uy - cy * fz * LENS_SCALE) / (LENS_SCALE * hy * fill) - fz;
    const minFront = -fz + radius * 0.1;
    if (dX > dist) dist = dX;
    if (dY > dist) dist = dY;
    if (minFront > dist) dist = minFront;
  }

  pose.eye = [
    center[0] - f[0] * dist - r[0] * (cx * dist * scaleX) - u[0] * (cy * dist * LENS_SCALE),
    center[1] - f[1] * dist - r[1] * (cx * dist * scaleX) - u[1] * (cy * dist * LENS_SCALE),
    center[2] - f[2] * dist - r[2] * (cx * dist * scaleX) - u[2] * (cy * dist * LENS_SCALE),
  ];
  return { pose, center, radius };
}

export function turnedPose(p: Pose, pivot: V3, dyaw: number, dpitch: number): Pose {
  const [r, u, f] = poseAxes(p);
  const vx = pivot[0] - p.eye[0];
  const vy = pivot[1] - p.eye[1];
  const vz = pivot[2] - p.eye[2];
  const cr = vx * r[0] + vy * r[1] + vz * r[2];
  const cu = vx * u[0] + vy * u[1] + vz * u[2];
  const cf = vx * f[0] + vy * f[1] + vz * f[2];
  const yaw = ((p.yaw + dyaw + 180) % 360 + 360) % 360 - 180;
  const pitch = Math.max(-STEEPEST, Math.min(STEEPEST, p.pitch + dpitch));
  const next: Pose = { eye: [0, 0, 0], yaw, pitch };
  const [nr, nu, nf] = poseAxes(next);
  next.eye = [
    pivot[0] - (nr[0] * cr + nu[0] * cu + nf[0] * cf),
    pivot[1] - (nr[1] * cr + nu[1] * cu + nf[1] * cf),
    pivot[2] - (nr[2] * cr + nu[2] * cu + nf[2] * cf),
  ];
  return next;
}

export function orbitPose(p: Pose, pivot: V3, dx: number, dy: number): Pose {
  return turnedPose(p, pivot, -dx * TURN_DEG_PER_PX, dy * TURN_DEG_PER_PX);
}

export function panPose(p: Pose, depth: number, h: number, dx: number, dy: number): Pose {
  const [r, u] = poseAxes(p);
  const perPx = (2 * LENS_SCALE * depth) / Math.max(h, 1);
  return {
    ...p,
    eye: [
      p.eye[0] + (-dx * r[0] + dy * u[0]) * perPx,
      p.eye[1] + (-dx * r[1] + dy * u[1]) * perPx,
      p.eye[2] + (-dx * r[2] + dy * u[2]) * perPx,
    ],
  };
}

/**
 * How much of a zoom by `k` about `point` is allowed: in, no nearer it than `NEAR`; out, no further
 * than `far` from `middle` (nav.rs `Pose::zoomed`). An eye already past a bound is left there, never pulled back.
 */
function zoomWithin(eye: V3, point: V3, k: number, middle: V3, far: number): number {
  const v = eye.map((e, i) => e - point[i]);
  const m = point.map((q, i) => q - middle[i]);
  const a = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
  if (!(k > 0 && k < Infinity && a > 0 && a < Infinity)) return 1;
  if (k < 1) return Math.max(k, Math.min(NEAR / Math.sqrt(a), 1));
  const b = v[0] * m[0] + v[1] * m[1] + v[2] * m[2];
  const c = m[0] * m[0] + m[1] * m[1] + m[2] * m[2] - far * far;
  const disc = b * b - a * c;
  return Math.min(k, Math.max(disc > 0 ? (Math.sqrt(disc) - b) / a : 1, 1));
}

/**
 * The eye and its target both scaled by `k` about `point`, which keeps its place in the picture,
 * in perspective and in parallel, as the target does its own.
 */
export function zoomAbout(p: Pose, center: V3, point: V3, k: number, middle: V3, far: number): { pose: Pose; center: V3 } {
  const s = zoomWithin(p.eye, point, k, middle, far);
  if (s === 1) return { pose: p, center };
  const scaled = (q: V3): V3 => [
    point[0] + (q[0] - point[0]) * s,
    point[1] + (q[1] - point[1]) * s,
    point[2] + (q[2] - point[2]) * s,
  ];
  return { pose: { ...p, eye: scaled(p.eye) }, center: scaled(center) };
}

/** How far ahead of the eye `point` is, along the view. */
export function depthOf(p: Pose, point: V3): number {
  const f = poseAxes(p)[2];
  return (point[0] - p.eye[0]) * f[0] + (point[1] - p.eye[1]) * f[1] + (point[2] - p.eye[2]) * f[2];
}

/** The point `depth` ahead of the eye shown at `u`, `v` of the picture (0..1 from its top left). */
export function pointAtDepth(p: Pose, u: number, v: number, aspect: number, depth: number, orthoDistance = 0): V3 {
  if (orthoDistance) return pixelHit(p, u, v, 1, 1, aspect, depth, orthoDistance);
  const d = pixelRay(p, u, v, 1, 1, aspect);
  const f = poseAxes(p)[2];
  return pixelHit(p, u, v, 1, 1, aspect, depth / (d[0] * f[0] + d[1] * f[1] + d[2] * f[2]), 0);
}

export interface Framing extends Pose {
  center: V3;
  radius: number;
}

export function towardPose(from: Framing, to: Framing, s: number): Framing {
  if (s <= 0) return from;
  if (s >= 1) return to;
  const mix = (u: V3, v: V3): V3 => [u[0] + (v[0] - u[0]) * s, u[1] + (v[1] - u[1]) * s, u[2] + (v[2] - u[2]) * s];
  const turn = ((to.yaw - from.yaw + 180) % 360 + 360) % 360 - 180;
  const tilt = to.pitch - from.pitch;
  // Rotate both endpoint views to the same heading before blending. This keeps a
  // half-turn outside the model and preserves the lateral offsets of inset fits.
  const a = turnedPose(from, from.center, turn * s, tilt * s);
  const b = turnedPose(to, to.center, turn * (s - 1), tilt * (s - 1));
  return {
    eye: mix(a.eye, b.eye),
    yaw: a.yaw,
    pitch: a.pitch,
    center: mix(from.center, to.center),
    radius: from.radius + (to.radius - from.radius) * s,
  };
}

export function viewPoseAt(p: Pose, pivot: V3, yaw: number, pitch: number): Pose {
  const d = Math.hypot(pivot[0] - p.eye[0], pivot[1] - p.eye[1], pivot[2] - p.eye[2]);
  const next: Pose = { eye: [0, 0, 0], yaw, pitch: Math.max(-90, Math.min(90, pitch)) };
  const [, , f] = poseAxes(next);
  next.eye = [pivot[0] - f[0] * d, pivot[1] - f[1] * d, pivot[2] - f[2] * d];
  return next;
}

export function pixelRay(p: Pose, x: number, y: number, w: number, h: number, aspect = w / h): V3 {
  const [r, u, f] = poseAxes(p);
  const px = ((2 * x) / w - 1) * aspect * LENS_SCALE;
  const py = (1 - (2 * y) / h) * LENS_SCALE;
  const dx = f[0] + r[0] * px + u[0] * py;
  const dy = f[1] + r[1] * px + u[1] * py;
  const dz = f[2] + r[2] * px + u[2] * py;
  const len = Math.hypot(dx, dy, dz);
  return [dx / len, dy / len, dz / len];
}

/** Reconstruct the point at a G-buffer depth, including the sample jitter in x/y. */
export function pixelHit(p: Pose, x: number, y: number, w: number, h: number, aspect: number, t: number, orthoDistance: number): V3 {
  if (!orthoDistance) {
    const d = pixelRay(p, x, y, w, h, aspect);
    return [p.eye[0] + d[0] * t, p.eye[1] + d[1] * t, p.eye[2] + d[2] * t];
  }
  const [r, u, f] = poseAxes(p);
  const px = ((2 * x) / w - 1) * aspect * LENS_SCALE * orthoDistance;
  const py = (1 - (2 * y) / h) * LENS_SCALE * orthoDistance;
  return p.eye.map((v, i) => v + r[i] * px + u[i] * py + f[i] * t) as V3;
}

export function getLensScale(): number {
  return LENS_SCALE;
}
