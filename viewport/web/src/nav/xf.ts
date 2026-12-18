// Row-major 3x4 transforms in f64: inverse, compose, Arvo boxes, rigid motion and the SE(3) screw
// blend. Mirrors viewport/src/{blend.rs, viewer/shade.rs `rigid_motion`}.

import type { V3 } from './pose';

/** 3x4 row-major inverse in f64, written into `out[outOff..+12]`. */
export function invertXfInto(x: ArrayLike<number>, off: number, out: Float64Array, outOff: number): void {
  const m00 = x[off + 0], m01 = x[off + 1], m02 = x[off + 2], m03 = x[off + 3];
  const m10 = x[off + 4], m11 = x[off + 5], m12 = x[off + 6], m13 = x[off + 7];
  const m20 = x[off + 8], m21 = x[off + 9], m22 = x[off + 10], m23 = x[off + 11];
  const det =
    m00 * (m11 * m22 - m12 * m21) -
    m01 * (m10 * m22 - m12 * m20) +
    m02 * (m10 * m21 - m11 * m20);
  const inv0 = (m11 * m22 - m12 * m21) / det;
  const inv1 = (m02 * m21 - m01 * m22) / det;
  const inv2 = (m01 * m12 - m02 * m11) / det;
  const inv4 = (m12 * m20 - m10 * m22) / det;
  const inv5 = (m00 * m22 - m02 * m20) / det;
  const inv6 = (m02 * m10 - m00 * m12) / det;
  const inv8 = (m10 * m21 - m11 * m20) / det;
  const inv9 = (m01 * m20 - m00 * m21) / det;
  const inv10 = (m00 * m11 - m01 * m10) / det;
  out[outOff + 0] = inv0;
  out[outOff + 1] = inv1;
  out[outOff + 2] = inv2;
  out[outOff + 3] = -(inv0 * m03 + inv1 * m13 + inv2 * m23);
  out[outOff + 4] = inv4;
  out[outOff + 5] = inv5;
  out[outOff + 6] = inv6;
  out[outOff + 7] = -(inv4 * m03 + inv5 * m13 + inv6 * m23);
  out[outOff + 8] = inv8;
  out[outOff + 9] = inv9;
  out[outOff + 10] = inv10;
  out[outOff + 11] = -(inv8 * m03 + inv9 * m13 + inv10 * m23);
}

/**
 * `out = d * b` for row-major 3x4 rigid (or affine) transforms, in f64: `R = R_d R_b`,
 * `t = R_d t_b + t_d`. Reads `d[dOff..+12]`, `b[bOff..+12]`; `out` may alias neither.
 */
export function composeXfInto(
  d: ArrayLike<number>,
  dOff: number,
  b: ArrayLike<number>,
  bOff: number,
  out: { [k: number]: number },
  outOff: number,
): void {
  const d0 = d[dOff], d1 = d[dOff + 1], d2 = d[dOff + 2], d3 = d[dOff + 3];
  const d4 = d[dOff + 4], d5 = d[dOff + 5], d6 = d[dOff + 6], d7 = d[dOff + 7];
  const d8 = d[dOff + 8], d9 = d[dOff + 9], d10 = d[dOff + 10], d11 = d[dOff + 11];
  const b0 = b[bOff], b1 = b[bOff + 1], b2 = b[bOff + 2], b3 = b[bOff + 3];
  const b4 = b[bOff + 4], b5 = b[bOff + 5], b6 = b[bOff + 6], b7 = b[bOff + 7];
  const b8 = b[bOff + 8], b9 = b[bOff + 9], b10 = b[bOff + 10], b11 = b[bOff + 11];
  out[outOff + 0] = d0 * b0 + d1 * b4 + d2 * b8;
  out[outOff + 1] = d0 * b1 + d1 * b5 + d2 * b9;
  out[outOff + 2] = d0 * b2 + d1 * b6 + d2 * b10;
  out[outOff + 3] = d0 * b3 + d1 * b7 + d2 * b11 + d3;
  out[outOff + 4] = d4 * b0 + d5 * b4 + d6 * b8;
  out[outOff + 5] = d4 * b1 + d5 * b5 + d6 * b9;
  out[outOff + 6] = d4 * b2 + d5 * b6 + d6 * b10;
  out[outOff + 7] = d4 * b3 + d5 * b7 + d6 * b11 + d7;
  out[outOff + 8] = d8 * b0 + d9 * b4 + d10 * b8;
  out[outOff + 9] = d8 * b1 + d9 * b5 + d10 * b9;
  out[outOff + 10] = d8 * b2 + d9 * b6 + d10 * b10;
  out[outOff + 11] = d8 * b3 + d9 * b7 + d10 * b11 + d11;
}

/** `d * b` as a new 12-float array (f64): see `composeXfInto`. */
export function composeXf(d: ArrayLike<number>, b: ArrayLike<number>): Float64Array {
  const out = new Float64Array(12);
  composeXfInto(d, 0, b, 0, out, 0);
  return out;
}

/**
 * Arvo's exact AABB of the local box `[lo, hi]` under the 3x4 transform `x[off..+12]`, padded by
 * `pad`: world lo into `out[outOff..+3]`, world hi into `out[outOff+4..+7]` (a tree node's layout).
 */
export function affineBoxInto(
  x: ArrayLike<number>,
  off: number,
  lo: ArrayLike<number>,
  hi: ArrayLike<number>,
  pad: number,
  out: { [k: number]: number },
  outOff: number,
): void {
  for (let r = 0; r < 3; r++) {
    let mn = x[off + r * 4 + 3];
    let mx = mn;
    for (let c = 0; c < 3; c++) {
      const m = x[off + r * 4 + c];
      const a = m * lo[c];
      const b = m * hi[c];
      if (a < b) {
        mn += a;
        mx += b;
      } else {
        mn += b;
        mx += a;
      }
    }
    out[outOff + r] = mn - pad;
    out[outOff + 4 + r] = mx + pad;
  }
}

/** World `[lo, hi]` of the local box `[lo, hi]` under `x[off..+12]` (Arvo, exact), padded by `pad` (1e-3). */
export function affineBox(x: ArrayLike<number>, off: number, lo: ArrayLike<number>, hi: ArrayLike<number>, pad = 1e-3): [V3, V3] {
  const o = [0, 0, 0, 0, 0, 0, 0, 0];
  affineBoxInto(x, off, lo, hi, pad, o, 0);
  return [[o[0], o[1], o[2]], [o[4], o[5], o[6]]];
}

/** `rigidMotion`'s word for an instance that does not move rigidly (display.wgsl reads `|w| > 1e30` so). */
export const NOT_RIGID = 1e35;
const NOT_RIGID_ROWS = [0, 0, 0, NOT_RIGID, 0, 0, 0, NOT_RIGID, 0, 0, 0, NOT_RIGID];

/**
 * Per instance, rows `[M | t]` (12 floats) into `out`: a point it shows now relative to `eyeNow`
 * carried to where it was relative to `eyeBefore`, `M = R_before R_now^-1`,
 * `t = M (eyeNow - t_now) + (t_before - eyeBefore)`, in f64 so far eyes lose nothing (mirrors
 * shade.rs `rigid_motion`). An unmoved instance is exactly `[I | eyeNow - eyeBefore]`; one whose
 * body changes shape with time (`deforming`), or whose placement cannot be undone, is `NOT_RIGID`.
 */
export function rigidMotion(
  before: ArrayLike<number>,
  now: ArrayLike<number>,
  deforming: ArrayLike<number> | null,
  eyeBefore: V3,
  eyeNow: V3,
  out: Float32Array,
): void {
  const n = Math.floor(Math.min(before.length, now.length, out.length) / 12);
  const e0 = eyeNow[0] - eyeBefore[0], e1 = eyeNow[1] - eyeBefore[1], e2 = eyeNow[2] - eyeBefore[2];
  for (let i = 0; i < n; i++) {
    const o = i * 12;
    if (deforming?.[i]) {
      out.set(NOT_RIGID_ROWS, o);
      continue;
    }
    let same = true;
    for (let k = 0; k < 12 && same; k++) same = before[o + k] === now[o + k];
    if (same) {
      out.set([1, 0, 0, e0, 0, 1, 0, e1, 0, 0, 1, e2], o);
      continue;
    }
    const a = now[o], b = now[o + 1], c = now[o + 2];
    const d = now[o + 4], e = now[o + 5], f = now[o + 6];
    const g = now[o + 8], h = now[o + 9], k = now[o + 10];
    const det = a * (e * k - f * h) - b * (d * k - f * g) + c * (d * h - e * g);
    if (!Number.isFinite(det) || Math.abs(det) < 1e-18) {
      out.set(NOT_RIGID_ROWS, o);
      continue;
    }
    // The inverse of the rotation now: its cofactors' transpose over the determinant.
    const i0 = (e * k - f * h) / det, i1 = (c * h - b * k) / det, i2 = (b * f - c * e) / det;
    const i3 = (f * g - d * k) / det, i4 = (a * k - c * g) / det, i5 = (c * d - a * f) / det;
    const i6 = (d * h - e * g) / det, i7 = (b * g - a * h) / det, i8 = (a * e - b * d) / det;
    const q0 = eyeNow[0] - now[o + 3], q1 = eyeNow[1] - now[o + 7], q2 = eyeNow[2] - now[o + 11];
    for (let r = 0; r < 3; r++) {
      const p0 = before[o + r * 4], p1 = before[o + r * 4 + 1], p2 = before[o + r * 4 + 2];
      const m0 = p0 * i0 + p1 * i3 + p2 * i6;
      const m1 = p0 * i1 + p1 * i4 + p2 * i7;
      const m2 = p0 * i2 + p1 * i5 + p2 * i8;
      out[o + r * 4] = m0;
      out[o + r * 4 + 1] = m1;
      out[o + r * 4 + 2] = m2;
      out[o + r * 4 + 3] = m0 * q0 + m1 * q1 + m2 * q2 + (before[o + r * 4 + 3] - eyeBefore[r]);
    }
  }
}

// SE(3) rigid screw blend (mirrors blend.rs)
export function blendXf(a: ArrayLike<number>, aOff: number, b: ArrayLike<number>, bOff: number, s: number, out: Float32Array, outOff: number): void {
  let same = true;
  for (let i = 0; i < 12; i++) {
    if (a[aOff + i] !== b[bOff + i]) { same = false; break; }
  }
  if (same) {
    for (let i = 0; i < 12; i++) out[outOff + i] = a[aOff + i];
    return;
  }
  const ra00 = a[aOff + 0], ra01 = a[aOff + 1], ra02 = a[aOff + 2], ta0 = a[aOff + 3];
  const ra10 = a[aOff + 4], ra11 = a[aOff + 5], ra12 = a[aOff + 6], ta1 = a[aOff + 7];
  const ra20 = a[aOff + 8], ra21 = a[aOff + 9], ra22 = a[aOff + 10], ta2 = a[aOff + 11];
  const rb00 = b[bOff + 0], rb01 = b[bOff + 1], rb02 = b[bOff + 2], tb0 = b[bOff + 3];
  const rb10 = b[bOff + 4], rb11 = b[bOff + 5], rb12 = b[bOff + 6], tb1 = b[bOff + 7];
  const rb20 = b[bOff + 8], rb21 = b[bOff + 9], rb22 = b[bOff + 10], tb2 = b[bOff + 11];

  const detA = ra00 * (ra11 * ra22 - ra12 * ra21) - ra01 * (ra10 * ra22 - ra12 * ra20) + ra02 * (ra10 * ra21 - ra11 * ra20);
  if (Math.abs(detA) < 1e-12) {
    for (let i = 0; i < 12; i++) out[outOff + i] = a[aOff + i] + (b[bOff + i] - a[aOff + i]) * s;
    return;
  }
  // inv(ra)
  const ia00 = (ra11 * ra22 - ra12 * ra21) / detA, ia01 = (ra02 * ra21 - ra01 * ra22) / detA, ia02 = (ra01 * ra12 - ra02 * ra11) / detA;
  const ia10 = (ra12 * ra20 - ra10 * ra22) / detA, ia11 = (ra00 * ra22 - ra02 * ra20) / detA, ia12 = (ra02 * ra10 - ra00 * ra12) / detA;
  const ia20 = (ra10 * ra21 - ra11 * ra20) / detA, ia21 = (ra01 * ra20 - ra00 * ra21) / detA, ia22 = (ra00 * ra11 - ra01 * ra10) / detA;

  // q = rb * ia
  const q00 = rb00 * ia00 + rb01 * ia10 + rb02 * ia20, q01 = rb00 * ia01 + rb01 * ia11 + rb02 * ia21, q02 = rb00 * ia02 + rb01 * ia12 + rb02 * ia22;
  const q10 = rb10 * ia00 + rb11 * ia10 + rb12 * ia20, q11 = rb10 * ia01 + rb11 * ia11 + rb12 * ia21, q12 = rb10 * ia02 + rb11 * ia12 + rb12 * ia22;
  const q20 = rb20 * ia00 + rb21 * ia10 + rb22 * ia20, q21 = rb20 * ia01 + rb21 * ia11 + rb22 * ia21, q22 = rb20 * ia02 + rb21 * ia12 + rb22 * ia22;

  const tr = q00 + q11 + q22;
  let qw: number, qx: number, qy: number, qz: number;
  if (tr >= Math.max(q00, q11, q22)) {
    qw = Math.sqrt(Math.max(0, 1 + tr)) * 0.5;
    qx = (q21 - q12) / (4 * qw);
    qy = (q02 - q20) / (4 * qw);
    qz = (q10 - q01) / (4 * qw);
  } else if (q00 >= q11 && q00 >= q22) {
    qx = Math.sqrt(Math.max(0, 1 + q00 - q11 - q22)) * 0.5;
    qy = (q10 + q01) / (4 * qx);
    qz = (q20 + q02) / (4 * qx);
    qw = (q21 - q12) / (4 * qx);
  } else if (q11 >= q22) {
    qy = Math.sqrt(Math.max(0, 1 + q11 - q00 - q22)) * 0.5;
    qz = (q21 + q12) / (4 * qy);
    qx = (q01 + q10) / (4 * qy);
    qw = (q02 - q20) / (4 * qy);
  } else {
    qz = Math.sqrt(Math.max(0, 1 + q22 - q00 - q11)) * 0.5;
    qx = (q02 + q20) / (4 * qz);
    qy = (q12 + q21) / (4 * qz);
    qw = (q10 - q01) / (4 * qz);
  }
  const qn = Math.hypot(qw, qx, qy, qz);
  const sign = qw < 0 ? -1 / qn : 1 / qn;
  qw *= sign; qx *= sign; qy *= sign; qz *= sign;

  const vlen = Math.hypot(qx, qy, qz);
  const half = Math.atan2(vlen, qw);
  const theta = 2 * half;
  const d0 = tb0 - (q00 * ta0 + q01 * ta1 + q02 * ta2);
  const d1 = tb1 - (q10 * ta0 + q11 * ta1 + q12 * ta2);
  const d2 = tb2 - (q20 * ta0 + q21 * ta1 + q22 * ta2);

  if (theta < 1e-9) {
    out[outOff + 0] = ra00; out[outOff + 1] = ra01; out[outOff + 2] = ra02; out[outOff + 3] = ta0 + d0 * s;
    out[outOff + 4] = ra10; out[outOff + 5] = ra11; out[outOff + 6] = ra12; out[outOff + 7] = ta1 + d1 * s;
    out[outOff + 8] = ra20; out[outOff + 9] = ra21; out[outOff + 10] = ra22; out[outOff + 11] = ta2 + d2 * s;
    return;
  }

  const invSin = 1 / Math.sin(half);
  const ax = qx * invSin, ay = qy * invSin, az = qz * invSin;
  const ad = ax * d0 + ay * d1 + az * d2;
  const along0 = ax * ad, along1 = ay * ad, along2 = az * ad;
  const acr0 = d0 - along0, acr1 = d1 - along1, acr2 = d2 - along2;
  const cotHalf = 1 / Math.tan(theta * 0.5);
  const cx = 0.5 * (acr0 + (ay * acr2 - az * acr1) * cotHalf);
  const cy = 0.5 * (acr1 + (az * acr0 - ax * acr2) * cotHalf);
  const cz = 0.5 * (acr2 + (ax * acr1 - ay * acr0) * cotHalf);

  const ang = s * theta;
  const sa = Math.sin(ang), ca = Math.cos(ang), t = 1 - ca;
  const r00 = ca + ax * ax * t, r01 = ax * ay * t - az * sa, r02 = ax * az * t + ay * sa;
  const r10 = ay * ax * t + az * sa, r11 = ca + ay * ay * t, r12 = ay * az * t - ax * sa;
  const r20 = az * ax * t - ay * sa, r21 = az * ay * t + ax * sa, r22 = ca + az * az * t;

  // rs = qs * ra
  out[outOff + 0] = r00 * ra00 + r01 * ra10 + r02 * ra20;
  out[outOff + 1] = r00 * ra01 + r01 * ra11 + r02 * ra21;
  out[outOff + 2] = r00 * ra02 + r01 * ra12 + r02 * ra22;
  out[outOff + 4] = r10 * ra00 + r11 * ra10 + r12 * ra20;
  out[outOff + 5] = r10 * ra01 + r11 * ra11 + r12 * ra21;
  out[outOff + 6] = r10 * ra02 + r11 * ra12 + r12 * ra22;
  out[outOff + 8] = r20 * ra00 + r21 * ra10 + r22 * ra20;
  out[outOff + 9] = r20 * ra01 + r21 * ra11 + r22 * ra21;
  out[outOff + 10] = r20 * ra02 + r21 * ra12 + r22 * ra22;

  const px = ta0 - cx, py = ta1 - cy, pz = ta2 - cz;
  out[outOff + 3] = (r00 * px + r01 * py + r02 * pz) + cx + along0 * s;
  out[outOff + 7] = (r10 * px + r11 * py + r12 * pz) + cy + along1 * s;
  out[outOff + 11] = (r20 * px + r21 * py + r22 * pz) + cz + along2 * s;
}
