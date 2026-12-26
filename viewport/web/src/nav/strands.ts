// A wire that hangs, drawn as short straight rods along its centre line (bundle.rs `belts`' `strand`): one still body,
// stretched and placed for each. Mirrors `rods` of viewport/src/strands.rs, its shapes settled there.

import type { BeltMeta } from '../bundle';

/** strands.rs `ROD`: the still rod's length along x, and its radius, mm. */
const ROD = 16;

/** How the parts at a strand's two ends were moved by hand (3x4 each), none where one was not. */
export type Taken = readonly [ArrayLike<number> | null, ArrayLike<number> | null];

export class Strand {
  /** Its centre line now, a place more than it has rods. */
  private readonly line: Float64Array;
  private readonly chords: Float64Array;

  /** `at`: its rods are the drawn instances from there on. `given`: its centre line at each of its moments. */
  constructor(readonly at: number, readonly rods: number, private readonly meta: NonNullable<BeltMeta['strand']>, private readonly given: Float32Array) {
    this.line = new Float64Array((rods + 1) * 3);
    this.chords = new Float64Array(rods * 3);
  }

  /** The centre line at moment `t`, between the two it is given at. */
  private settle(t: number): void {
    const { times } = this.meta;
    const n = this.line.length;
    let k = 0;
    for (let end = times.length - 1; k < end; ) {
      const mid = (k + end + 1) >> 1;
      if (times[mid] <= t) k = mid;
      else end = mid - 1;
    }
    const next = Math.min(k + 1, Math.max(times.length - 1, 0));
    const s = next > k ? Math.min(1, Math.max(0, (t - times[k]) / (times[next] - times[k]))) : 0;
    for (let i = 0; i < n; i++) this.line[i] = this.given[k * n + i] * (1 - s) + this.given[next * n + i] * s;
  }

  /** Taken along by what was done by hand to the parts its ends are on (3x4, none: nothing): each place with both, by how
   * near either end it is. So it keeps its shape where both were moved as one. */
  private carry(by: Taken): void {
    const p = this.line;
    const step = (o: number): number => (o + 3 < p.length ? Math.hypot(p[o + 3] - p[o], p[o + 4] - p[o + 1], p[o + 5] - p[o + 2]) : 0);
    let whole = 0;
    for (let o = 0; o < p.length; o += 3) whole += step(o);
    for (let o = 0, far = 0; o < p.length; o += 3) {
      const at = [p[o], p[o + 1], p[o + 2]];
      const f = whole > 0 ? far / whole : 0;
      far += step(o);
      for (let k = 0; k < 3; k++) {
        const [a, b] = by.map((m) => (m ? m[4 * k] * at[0] + m[4 * k + 1] * at[1] + m[4 * k + 2] * at[2] + m[4 * k + 3] : at[k]));
        p[o + k] = a * (1 - f) + b * f;
      }
    }
  }

  /** Each rod at moment `t` into `out` (12 words an instance), and by how much it turns from end to end into `turns`. */
  place(t: number, out: Float32Array, turns: Float32Array, by: Taken = [null, null]): void {
    this.settle(t);
    if (by[0] || by[1]) this.carry(by);
    const { line: p, chords: c, rods } = this;
    const { radius } = this.meta;
    for (let i = 0; i < rods; i++) {
      const o = i * 3;
      const dx = p[o + 3] - p[o], dy = p[o + 4] - p[o + 1], dz = p[o + 5] - p[o + 2];
      const l = Math.hypot(dx, dy, dz);
      // (Two places in one: it goes on as the rod before.)
      if (l > 1e-9) c.set([dx / l, dy / l, dz / l], o);
      else if (i > 0) c.copyWithin(o, o - 3, o);
      else c.set([1, 0, 0], o);
    }
    const dot = (a: number, b: number): number => c[a] * c[b] + c[a + 1] * c[b + 1] + c[a + 2] * c[b + 2];
    // How far two that meet at an angle run on, for their outer sides to meet.
    const past = (a: number, b: number): number => {
      const d = Math.min(1, Math.max(-0.5, dot(a, b)));
      return radius * Math.sqrt((1 - d) / (1 + d));
    };
    // The way the line goes at place `i`: between the two rods that meet there.
    const way = (i: number): [number, number, number] => {
      const a = Math.max(i - 1, 0) * 3, b = Math.min(i, rods - 1) * 3;
      const x = c[a] + c[b], y = c[a + 1] + c[b + 1], z = c[a + 2] + c[b + 2];
      const l = Math.hypot(x, y, z);
      return l > 1e-9 ? [x / l, y / l, z / l] : [c[b], c[b + 1], c[b + 2]];
    };
    for (let i = 0; i < rods; i++) {
      const o = i * 3;
      const x0 = c[o], x1 = c[o + 1], x2 = c[o + 2];
      const long = Math.max(Math.hypot(p[o + 3] - p[o], p[o + 4] - p[o + 1], p[o + 5] - p[o + 2]), 1e-6);
      const before = i > 0 ? past(o - 3, o) : 0;
      const after = i + 1 < rods ? past(o, o + 3) : 0;
      const whole = long + before + after;
      const from = way(i), to = way(i + 1);
      let u0 = from[0] - to[0], u1 = from[1] - to[1], u2 = from[2] - to[2];
      const along = u0 * x0 + u1 * x1 + u2 * x2;
      u0 -= along * x0; u1 -= along * x1; u2 -= along * x2;
      let l = Math.hypot(u0, u1, u2);
      const turn = Math.min((l * whole) / long, 1);
      if (l <= 1e-9) {
        // Any way across it: from the axis it is least along.
        const least = Math.abs(x0) <= Math.abs(x1) && Math.abs(x0) <= Math.abs(x2) ? 0 : Math.abs(x1) <= Math.abs(x2) ? 1 : 2;
        const e0 = least === 0 ? 1 : 0, e1 = least === 1 ? 1 : 0, e2 = least === 2 ? 1 : 0;
        u0 = x1 * e2 - x2 * e1; u1 = x2 * e0 - x0 * e2; u2 = x0 * e1 - x1 * e0;
        l = Math.hypot(u0, u1, u2);
      }
      const y0 = u0 / l, y1 = u1 / l, y2 = u2 / l;
      const z0 = x1 * y2 - x2 * y1, z1 = x2 * y0 - x0 * y2, z2 = x0 * y1 - x1 * y0;
      const sx = whole / ROD, sr = radius / ROD, shift = 0.5 * (after - before);
      const w = (this.at + i) * 12;
      out[w] = x0 * sx; out[w + 1] = y0 * sr; out[w + 2] = z0 * sr; out[w + 3] = 0.5 * (p[o] + p[o + 3]) + x0 * shift;
      out[w + 4] = x1 * sx; out[w + 5] = y1 * sr; out[w + 6] = z1 * sr; out[w + 7] = 0.5 * (p[o + 1] + p[o + 4]) + x1 * shift;
      out[w + 8] = x2 * sx; out[w + 9] = y2 * sr; out[w + 10] = z2 * sr; out[w + 11] = 0.5 * (p[o + 2] + p[o + 5]) + x2 * shift;
      turns[this.at + i] = turn;
    }
  }

  /** The parts its two ends are on, by path. */
  get on(): readonly [string, string] | null {
    return this.meta.on ?? null;
  }

  /** Whether it moves along the timeline. */
  get moves(): boolean {
    return this.meta.times.length > 1;
  }
}
