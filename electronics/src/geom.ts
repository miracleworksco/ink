// Shared 2D/3D geometry, numeric, and naming helpers used across this plugin.

export type Vec3 = [number, number, number];
export interface Pt2 { x: number; y: number }

export const r6 = (v: number): number => Math.round(v * 1e6) / 1e6;
/** A number as .ink text: rounded to 6 decimals, never "-0". */
export const inkNum = (v: number): string => { const s = String(r6(v)); return s === "-0" ? "0" : s; };
/** `base`, else `base<sep>2`, `base<sep>3`... : the first that is not taken. */
export function uniqueName(base: string, taken: (s: string) => boolean, sep: string): string {
  let s = base;
  for (let k = 2; taken(s); k++) s = `${base}${sep}${k}`;
  return s;
}
export const clamp = (v: number, lo: number, hi: number): number => Math.min(Math.max(v, lo), hi);

/** 3D vector math. */
export const add = (a: Vec3, b: Vec3): Vec3 => [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
export const sub = (a: Vec3, b: Vec3): Vec3 => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
export const mul = (a: Vec3, k: number): Vec3 => [a[0] * k, a[1] * k, a[2] * k];
export const dot = (a: Vec3, b: Vec3): number => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
export const cross = (a: Vec3, b: Vec3): Vec3 => [
  a[1] * b[2] - a[2] * b[1],
  a[2] * b[0] - a[0] * b[2],
  a[0] * b[1] - a[1] * b[0],
];
export const len = (a: Vec3): number => Math.hypot(a[0], a[1], a[2]);
export const dist = (a: Vec3, b: Vec3): number => len(sub(a, b));
export const unit = (a: Vec3): Vec3 => mul(a, 1 / len(a));
export const centroid = (pts: Vec3[]): Vec3 => [0, 1, 2].map((ax) => pts.reduce((s, p) => s + p[ax], 0) / pts.length) as Vec3;

/** 2D point, segment, and polygon helpers. */
export const dist2 = (a: Pt2, b: Pt2): number => Math.hypot(b.x - a.x, b.y - a.y);

export function pointInPoly(p: Pt2, ring: Pt2[]): boolean {
  let inside = false;
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i++) {
    const a = ring[i], b = ring[j];
    if ((a.y > p.y) !== (b.y > p.y) && p.x < ((b.x - a.x) * (p.y - a.y)) / (b.y - a.y) + a.x) inside = !inside;
  }
  return inside;
}

export function distPointToSeg(p: Pt2, a: Pt2, b: Pt2): number {
  const dx = b.x - a.x, dy = b.y - a.y, l2 = dx * dx + dy * dy;
  if (l2 <= 1e-18) return dist2(p, a);
  const t = clamp(((p.x - a.x) * dx + (p.y - a.y) * dy) / l2, 0, 1);
  return Math.hypot(p.x - (a.x + t * dx), p.y - (a.y + t * dy));
}

function distPointToPolyEdges(p: Pt2, ring: Pt2[]): number {
  let best = Infinity;
  for (let i = 0; i < ring.length; i++) best = Math.min(best, distPointToSeg(p, ring[i], ring[(i + 1) % ring.length]));
  return best;
}

/** Signed distance to a closed polygon ring: positive outside, negative inside (1-Lipschitz). */
export function signedPolyDist(p: Pt2, ring: Pt2[]): number {
  const d = distPointToPolyEdges(p, ring);
  return pointInPoly(p, ring) ? -d : d;
}

/** Signed distance to a centred rounded rectangle: negative inside, positive outside (1-Lipschitz). */
export function signedRoundedRectDist(p: Pt2, hw: number, hh: number, cr: number): number {
  const r = Math.max(0, Math.min(cr, hw, hh));
  const qx = Math.abs(p.x) - (hw - r);
  const qy = Math.abs(p.y) - (hh - r);
  return Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) + Math.min(Math.max(qx, qy), 0) - r;
}

export function signedArea2(pts: Pt2[]): number {
  let a = 0;
  for (let i = 0; i < pts.length; i++) {
    const p = pts[i], q = pts[(i + 1) % pts.length];
    a += p.x * q.y - q.x * p.y;
  }
  return a;
}

/** True iff two closed segments ab and cd intersect (including touching). */
export function segmentsIntersect(a: Pt2, b: Pt2, c: Pt2, d: Pt2): boolean {
  const orient = (p: Pt2, q: Pt2, r: Pt2) => (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x);
  const onSeg = (p: Pt2, q: Pt2, r: Pt2) =>
    r.x >= Math.min(p.x, q.x) - 1e-9 && r.x <= Math.max(p.x, q.x) + 1e-9
    && r.y >= Math.min(p.y, q.y) - 1e-9 && r.y <= Math.max(p.y, q.y) + 1e-9;
  const o1 = orient(a, b, c), o2 = orient(a, b, d), o3 = orient(c, d, a), o4 = orient(c, d, b);
  if (((o1 > 1e-9 && o2 < -1e-9) || (o1 < -1e-9 && o2 > 1e-9))
    && ((o3 > 1e-9 && o4 < -1e-9) || (o3 < -1e-9 && o4 > 1e-9))) return true;
  if (Math.abs(o1) <= 1e-9 && onSeg(a, b, c)) return true;
  if (Math.abs(o2) <= 1e-9 && onSeg(a, b, d)) return true;
  if (Math.abs(o3) <= 1e-9 && onSeg(c, d, a)) return true;
  if (Math.abs(o4) <= 1e-9 && onSeg(c, d, b)) return true;
  return false;
}

function segCrossParam(a: Pt2, b: Pt2, c: Pt2, d: Pt2): number | null {
  const rx = b.x - a.x, ry = b.y - a.y;
  const sx = d.x - c.x, sy = d.y - c.y;
  const denom = rx * sy - ry * sx;
  if (Math.abs(denom) <= 1e-12) return null;
  const qpx = c.x - a.x, qpy = c.y - a.y;
  const t = (qpx * sy - qpy * sx) / denom;
  const u = (qpx * ry - qpy * rx) / denom;
  return t > 1e-9 && t < 1 - 1e-9 && u >= -1e-9 && u <= 1 + 1e-9 ? t : null;
}

export function segToSegDist(a: Pt2, b: Pt2, c: Pt2, d: Pt2): { dist: number; at: Pt2 } {
  if (segmentsIntersect(a, b, c, d)) {
    const t = segCrossParam(a, b, c, d) ?? 0.5;
    return { dist: 0, at: { x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t } };
  }
  const cands: { dist: number; at: Pt2 }[] = [
    { dist: distPointToSeg(a, c, d), at: a },
    { dist: distPointToSeg(b, c, d), at: b },
    { dist: distPointToSeg(c, a, b), at: c },
    { dist: distPointToSeg(d, a, b), at: d },
  ];
  return cands.reduce((best, cur) => (cur.dist < best.dist ? cur : best));
}

/** Exact branch-and-bound maximum of any 1-Lipschitz function f along closed segment [a, b] (to 1e-3 mm). */
export function maxOnSegment(a: Pt2, b: Pt2, f: (p: Pt2) => number): { val: number; at: Pt2 } {
  const segLen = dist2(a, b);
  let best = f(a), at = a;
  if (segLen <= 1e-9) return { val: best, at };
  const fb = f(b);
  if (fb > best) { best = fb; at = b; }
  const stack: [number, number][] = [[0, 1]];
  let iters = 0;
  while (stack.length && iters++ < 2048) {
    const [t0, t1] = stack.pop()!;
    const tm = 0.5 * (t0 + t1);
    const m: Pt2 = { x: a.x + (b.x - a.x) * tm, y: a.y + (b.y - a.y) * tm };
    const fm = f(m);
    if (fm > best) { best = fm; at = m; }
    const halfLen = 0.5 * segLen * (t1 - t0);
    if (fm + halfLen <= best + 1e-3 || halfLen <= 1e-3) continue;
    stack.push([t0, tm], [tm, t1]);
  }
  return { val: best, at };
}

interface GridEntry<T> {
  item: T;
  idx: number;
  x0: number;
  y0: number;
  x1: number;
  y1: number;
  seen: number;
}

const GRID_OFFSET = 0x100000;
const GRID_STRIDE = 0x200000;
const GRID_MAX_COORD = 0x80000;
const GRID_MAX_SPAN = 16;

/**
 * Uniform 2D bounding-box index shared by geometry and fab checks.
 * Oversized or non-finite boxes stay in `large` so full-board pours never flood buckets.
 * Queries expand by `margin + 1e-9` and return candidates sorted by insertion order `idx`,
 * preserving exact iteration order and tie-breaking of the unindexed scan.
 */
export class BoxGrid<T> {
  private readonly cells = new Map<number, GridEntry<T>[]>();
  private readonly large: GridEntry<T>[] = [];
  private readonly all: GridEntry<T>[] = [];
  private stamp = 0;

  constructor(private readonly cellSize = 2) {}

  add(item: T, x0: number, y0: number, x1: number, y1: number, idx = this.all.length): void {
    const loX = x0 <= x1 ? x0 : x1;
    const hiX = x0 <= x1 ? x1 : x0;
    const loY = y0 <= y1 ? y0 : y1;
    const hiY = y0 <= y1 ? y1 : y0;
    const entry: GridEntry<T> = { item, idx, x0: loX, y0: loY, x1: hiX, y1: hiY, seen: 0 };
    this.all.push(entry);
    if (!Number.isFinite(loX) || !Number.isFinite(loY) || !Number.isFinite(hiX) || !Number.isFinite(hiY)) {
      this.large.push(entry);
      return;
    }
    const c = this.cellSize;
    const gx0 = Math.floor(loX / c);
    const gx1 = Math.floor(hiX / c);
    const gy0 = Math.floor(loY / c);
    const gy1 = Math.floor(hiY / c);
    if (
      gx1 - gx0 > GRID_MAX_SPAN ||
      gy1 - gy0 > GRID_MAX_SPAN ||
      Math.abs(gx0) > GRID_MAX_COORD ||
      Math.abs(gx1) > GRID_MAX_COORD ||
      Math.abs(gy0) > GRID_MAX_COORD ||
      Math.abs(gy1) > GRID_MAX_COORD
    ) {
      this.large.push(entry);
      return;
    }
    for (let gx = gx0; gx <= gx1; gx++) {
      const row = (gx + GRID_OFFSET) * GRID_STRIDE;
      for (let gy = gy0; gy <= gy1; gy++) {
        const key = row + (gy + GRID_OFFSET);
        let bucket = this.cells.get(key);
        if (!bucket) this.cells.set(key, (bucket = []));
        bucket.push(entry);
      }
    }
  }

  /** Items whose bounding box lies within `margin` of [x0, y0, x1, y1], in ascending `idx` order. */
  query(x0: number, y0: number, x1: number, y1: number, margin = 0): T[] {
    const loX = x0 <= x1 ? x0 : x1;
    const hiX = x0 <= x1 ? x1 : x0;
    const loY = y0 <= y1 ? y0 : y1;
    const hiY = y0 <= y1 ? y1 : y0;
    if (
      !Number.isFinite(loX) || !Number.isFinite(loY) ||
      !Number.isFinite(hiX) || !Number.isFinite(hiY) ||
      !Number.isFinite(margin)
    ) {
      return this.all.map((e) => e.item);
    }
    const m = Math.max(0, margin) + 1e-9;
    const qx0 = loX - m, qy0 = loY - m, qx1 = hiX + m, qy1 = hiY + m;
    const c = this.cellSize;
    const gx0 = Math.floor(qx0 / c);
    const gx1 = Math.floor(qx1 / c);
    const gy0 = Math.floor(qy0 / c);
    const gy1 = Math.floor(qy1 / c);
    const hits: GridEntry<T>[] = [];
    if (
      (gx1 - gx0 + 1) * (gy1 - gy0 + 1) > this.all.length ||
      Math.abs(gx0) > GRID_MAX_COORD ||
      Math.abs(gx1) > GRID_MAX_COORD ||
      Math.abs(gy0) > GRID_MAX_COORD ||
      Math.abs(gy1) > GRID_MAX_COORD
    ) {
      for (const e of this.all) {
        if (
          !Number.isFinite(e.x0) || !Number.isFinite(e.y0) || !Number.isFinite(e.x1) || !Number.isFinite(e.y1) ||
          (e.x1 >= qx0 && qx1 >= e.x0 && e.y1 >= qy0 && qy1 >= e.y0)
        ) {
          hits.push(e);
        }
      }
      return hits.map((e) => e.item);
    }
    const s = ++this.stamp;
    for (const e of this.large) {
      if (
        !Number.isFinite(e.x0) || !Number.isFinite(e.y0) || !Number.isFinite(e.x1) || !Number.isFinite(e.y1) ||
        (e.x1 >= qx0 && qx1 >= e.x0 && e.y1 >= qy0 && qy1 >= e.y0)
      ) {
        e.seen = s;
        hits.push(e);
      }
    }
    for (let gx = gx0; gx <= gx1; gx++) {
      const row = (gx + GRID_OFFSET) * GRID_STRIDE;
      for (let gy = gy0; gy <= gy1; gy++) {
        const bucket = this.cells.get(row + (gy + GRID_OFFSET));
        if (!bucket) continue;
        for (const e of bucket) {
          if (e.seen === s) continue;
          if (e.x1 >= qx0 && qx1 >= e.x0 && e.y1 >= qy0 && qy1 >= e.y0) {
            e.seen = s;
            hits.push(e);
          }
        }
      }
    }
    if (hits.length > 1) hits.sort((a, b) => a.idx - b.idx);
    return hits.map((e) => e.item);
  }
}
