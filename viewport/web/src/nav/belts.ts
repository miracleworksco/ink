// Belts and chains drawn as what they are made of (bundle.rs `belts`): teeth, links and stretches of band, still bodies
// each, placed for every picture along the path they ride. Mirrors viewport/src/train.rs.

import type { BeltMeta, InstanceMeta, SceneManifest } from '../bundle';
import { Strand, type Taken } from './strands';
import { composeXfInto } from './xf';

interface Path {
  first: number;
  n: number;
  closed: boolean;
  /** A wrap's radius, mm of path a radian and way round (0: a run). */
  segs: Array<{ r: number; rho: number; way: number }>;
  stretch: number[];
  /** Each path piece's length, mm, or its turn, radians, now; and the material before it. */
  sizes: Float64Array;
  before: Float64Array;
}

interface Belt {
  /** Its pieces: the drawn instances from `at` on. */
  at: number;
  where: number[][];
  path: Path | null;
}

const TAU = 2 * Math.PI;

/** `x` in `[0, whole)`. */
const wrapped = (x: number, whole: number): number => (whole > 0 ? ((x % whole) + whole) % whole : 0);

/** `f`'s frame at `at` about its own z by `th`, then moved (`x`, `y`) in the turned axes, into `out[o..+12]`. */
function turned(f: Float64Array, at: number, th: number, x: number, y: number, out: Float32Array, o: number): void {
  const s = Math.sin(th), c = Math.cos(th);
  for (let r = 0; r < 12; r += 4) {
    const ax = f[at + r], ay = f[at + r + 1];
    const bx = ax * c + ay * s, by = ay * c - ax * s;
    out[o + r] = bx;
    out[o + r + 1] = by;
    out[o + r + 2] = f[at + r + 2];
    out[o + r + 3] = f[at + r + 3] + bx * x + by * y;
  }
}

/** Every instance of a scene: those its manifest lists, a belt once, then the pieces drawn in place of each. */
export function withPieces(m: SceneManifest): InstanceMeta[] {
  const all = m.instances.slice();
  for (const { stands_for, path, strand, members } of m.belts?.belts ?? []) {
    const whole = m.instances[stands_for];
    for (const [body, ...where] of members) all.push({ path: whole.path, body, look: whole.look, clear: whole.clear, xf: path || strand ? whole.xf : where });
  }
  return all;
}

/** The pieces of a scene's belts, placed. */
export class Belts {
  /** `withPieces`. */
  readonly instances: InstanceMeta[];
  private readonly listed: number;
  /** The listed instance each piece is part of. */
  private readonly of: number[] = [];
  private readonly pieces = new Map<number, number[]>();
  private readonly belts: Belt[];
  readonly strands: Strand[] = [];
  /** By how much each piece of a strand turns from end to end (shader.wgsl `bent`); none where there is no strand. */
  readonly turns: Float32Array | null;
  /** The paths' frames now, 12 words each; and each as given, and the rigid group it rides (-1: none). */
  private readonly frames: Float64Array;
  private readonly given: Array<{ xf: number[]; group: number }>;

  /** `lines`: each belt's centre lines, of one that is a strand. */
  constructor(m: SceneManifest, lines: ReadonlyArray<Float32Array | null> = []) {
    this.listed = m.instances.length;
    this.instances = withPieces(m);
    this.belts = (m.belts?.belts ?? []).map((b, k) => {
      const belt = this.belt(b);
      const line = lines[k];
      if (b.strand && line) this.strands.push(new Strand(belt.at, b.members.length, b.strand, line));
      return belt;
    });
    this.turns = this.strands.length > 0 ? new Float32Array(this.instances.length) : null;
    this.given = (m.belts?.frames ?? []).map((f) => ({ xf: f.xf, group: f.group ?? -1 }));
    this.frames = new Float64Array(this.given.length * 12);
    this.given.forEach((f, i) => this.frames.set(f.xf, i * 12));
  }

  private belt(b: BeltMeta): Belt {
    const at = this.listed + this.of.length;
    for (const _ of b.members) this.of.push(b.stands_for);
    this.pieces.set(b.stands_for, b.members.map((_, k) => at + k));
    const n = b.path?.segs.length ?? 0;
    const path = b.path && {
      first: b.path.first,
      n,
      closed: b.path.closed,
      segs: b.path.segs.map(([r = 0, rho = 0, way = 0]) => ({ r, rho, way })),
      stretch: b.path.stretch,
      sizes: new Float64Array(n),
      before: new Float64Array(n + 1),
    };
    return { at, where: b.members.map(([, ...where]) => where), path: path ?? null };
  }

  /** The instance listed for drawn instance `i`: its own, or its belt's. */
  partOf(i: number): number {
    return i < this.listed ? i : this.of[i - this.listed];
  }

  /** What listed instance `i` is drawn as: its pieces, or itself. */
  drawnAs(i: number): readonly number[] {
    return this.pieces.get(i) ?? [i];
  }

  /** Whether instance `i` is only listed, for the pieces drawn in its place. */
  isStandIn(i: number): boolean {
    return this.pieces.has(i);
  }

  /** The pieces that ride a path, or move as a strand does. */
  *riders(): Generator<number> {
    for (const b of this.belts) if (b.path) for (let k = 0; k < b.where.length; k++) yield b.at + k;
    for (const s of this.strands) if (s.moves) for (let k = 0; k < s.rods; k++) yield s.at + k;
  }

  /** The strands at moment `t`, into `out`; whether there are any. `by`: what was done by hand to the parts one is on. */
  hang(t: number, out: Float32Array, by?: (s: Strand) => Taken | undefined): boolean {
    if (this.turns) for (const s of this.strands) s.place(t, out, this.turns, by?.(s));
    return this.turns !== null;
  }

  /** Each rider's placement into `out` (12 words an instance), the rigid groups' leaders at `leads` (12 words each). */
  place(leads: Float32Array, out: Float32Array): void {
    this.given.forEach((f, i) => {
      if (f.group >= 0) composeXfInto(leads, f.group * 12, f.xf, 0, this.frames, i * 12);
    });
    for (const b of this.belts) if (b.path) this.placeBelt(b, b.path, out);
  }

  private placeBelt(b: Belt, p: Path, out: Float32Array): void {
    const f = this.frames;
    const { n, segs, stretch, sizes, before } = p;
    const shift = f[(p.first + n + (p.closed ? 0 : 1)) * 12 + 3];
    for (let k = 0; k < n; k++) {
      const o = (p.first + k) * 12;
      // Where the next begins (a run at its frame's origin, a wrap at its first point), from this one's origin.
      const next = k + 1 < n || !p.closed ? k + 1 : 0;
      const q = (p.first + next) * 12;
      const r = next < n ? segs[next].r : 0;
      let x = 0, y = 0;
      for (let a = 0; a < 12; a += 4) {
        const to = f[q + a + 3] + f[q + a] * r - f[o + a + 3];
        x += to * f[o + a];
        y += to * f[o + a + 1];
      }
      const { rho, way } = segs[k];
      let size = x;
      if (way !== 0) {
        size = wrapped(way * Math.atan2(y, x), TAU);
        // (A wheel the belt only touches: no turn, not a whole one.)
        if (size > TAU - 1e-4) size = 0;
      }
      sizes[k] = size;
      before[k + 1] = before[k] + (way !== 0 ? size * rho : size) / stretch[k];
    }
    const whole = before[n];
    for (let i = 0; i < b.where.length; i++) {
      const where = b.where[i];
      const to = (b.at + i) * 12;
      if (where.length === 4) {
        const [seg, k, of, size] = where;
        const step = of > 1 ? (k * (sizes[seg] - size)) / (of - 1) : 0;
        const { way } = segs[seg];
        turned(f, (p.first + seg) * 12, way * step, way === 0 ? step : 0, 0, out, to);
        continue;
      }
      const u = p.closed ? wrapped(where[0] + shift, whole) : where[0] + shift;
      let k = 0;
      for (let end = n - 1; k < end; ) {
        const mid = (k + end) >> 1;
        if (before[mid + 1] <= u) k = mid + 1;
        else end = mid;
      }
      const s = (u - before[k]) * stretch[k];
      const { r, rho, way } = segs[k];
      const at = (p.first + k) * 12;
      if (way === 0) {
        turned(f, at, 0, s, 0, out, to);
      } else {
        // At the wrap's point, x along travel: a quarter turn on from the radius. A link's middle sags inside it.
        const sag = where.length > 1 ? r * (1 - Math.cos((where[1] * stretch[k]) / rho)) : 0;
        turned(f, at, way * (s / rho + Math.PI / 2), 0, way * (sag - r), out, to);
      }
    }
  }
}
