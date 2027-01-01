// 2D Ink SDF emission for board holes, cutouts, routed slots, polygons, and boxes.

import { dist2, segmentsIntersect, signedArea2, type Pt2 } from "../geom.ts";
import { finitePos, num, type BoardInfo, type Box, type El } from "./types.ts";

/** Recover @tscircuit/core's getRoundedRectOutline only when every vertex matches.
 * One chord per corner is indistinguishable from a chamfer. Keep that polygon,
 * the compiler's square corners below 0.01 mm, and any other sampling. */
export function boardOutline(b: BoardInfo): string {
  const { width, height, center, outline } = b;
  if (!outline) return `(move (rect-2d ${num(width)} ${num(height)}) ${num(center.x)} ${num(center.y)} 0)`;
  if (center.x !== 0 || center.y !== 0) return polygon(outline);

  // The first point is where the lower left corner meets the bottom edge.
  // Remove subtraction noise without leaving a sliver of straight edge on a pill.
  const half = Math.min(width, height) / 2;
  const radius = outline[0].x + width / 2;
  const r = Math.abs(radius - half) <= 1e-9 ? half : Number(radius.toFixed(9));
  const n = Math.ceil(Math.PI / 2 * r / 0.1); // one chord per 0.1 mm of arc, rounded up
  if (n < 2 || outline.length !== 4 * (n + 1) + 1) return polygon(outline);
  const x = width / 2 - r, y = height / 2 - r;
  // Compare before rounding to Ink text: a floating-point step at a rounding tie
  // can otherwise move a vertex by one last digit.
  const matches = (p: Pt2, u: number, v: number) => Math.hypot(p.x - u, p.y - v) <= 1e-9;
  if (!matches(outline[0], -x, -height / 2)) return polygon(outline);
  for (let q = 0; q < 4; q++) {
    const cx = q < 2 ? x : -x, cy = q === 0 || q === 3 ? -y : y;
    for (let i = 0; i <= n; i++) {
      const a = (q - 1) * Math.PI / 2 + i * (Math.PI / 2 / n);
      if (!matches(outline[1 + q * (n + 1) + i], cx + r * Math.cos(a), cy + r * Math.sin(a))) return polygon(outline);
    }
  }
  return x === 0 && y === 0 ? `(circle-2d ${r})` : `(rounded-rect-2d ${width} ${height} ${r})`;
}

/** 2D points as (vec (vec x y) ...). */
const ptsVec = (ps: Pt2[]) => `(vec ${ps.map((q) => `(vec ${num(q.x)} ${num(q.y)})`).join(" ")})`;

/** A hole as a 2D ink field, or null when its shape is not one we read. */
export function hole2d(h: El): string | null {
  const x = h.x + (h.hole_offset_x ?? 0), y = h.y + (h.hole_offset_y ?? 0);
  const rot = h.hole_ccw_rotation ?? h.ccw_rotation ?? 0;
  const shape = h.hole_shape ?? h.shape;
  let g: string;
  if (typeof h.hole_diameter === "number") {
    g = shape === "square" ? `(rect-2d ${num(h.hole_diameter)} ${num(h.hole_diameter)})` : `(circle-2d ${num(h.hole_diameter / 2)})`;
  } else if (typeof h.hole_width === "number" && typeof h.hole_height === "number") {
    const [w, ht] = [h.hole_width, h.hole_height];
    g = shape === "rect" ? `(rect-2d ${num(w)} ${num(ht)})`
      : shape === "oval" ? `(warp (circle-2d 1) (/ x ${num(w / 2)}) (/ y ${num(ht / 2)}) z)`
      : `(rounded-rect-2d ${num(w)} ${num(ht)} ${num(Math.min(w, ht) / 2)})`;
  } else return null;
  if (rot) g = `(rotate-z ${g} ${num(rot)})`;
  return `(move ${g} ${num(x)} ${num(y)} 0)`;
}

function place2d(g: string, x: number, y: number, deg = 0): string {
  const rot = Math.abs(deg) > 1e-9 ? `(rotate-z ${g} ${num(deg)})` : g;
  return Math.abs(x) > 1e-9 || Math.abs(y) > 1e-9 ? `(move ${rot} ${num(x)} ${num(y)} 0)` : rot;
}

function rectSlot2d(mx: number, my: number, len: number, w: number, deg: number, r: number): string {
  const rEff = Math.max(0, Math.min(r, len / 2, w / 2));
  const g = rEff <= 1e-9 ? `(rect-2d ${num(len)} ${num(w)})` : `(rounded-rect-2d ${num(len)} ${num(w)} ${num(rEff)})`;
  return place2d(g, mx, my, deg);
}

function cleanSimplePoly(raw: Pt2[]): Pt2[] | null {
  const pts: Pt2[] = [];
  for (const p of raw) if (!pts.length || dist2(pts[pts.length - 1], p) > 1e-9) pts.push(p);
  while (pts.length > 1 && dist2(pts[0], pts[pts.length - 1]) <= 1e-9) pts.pop();
  if (pts.length < 3 || Math.abs(signedArea2(pts)) <= 1e-10) return null;
  const n = pts.length;
  for (let i = 0; i < n; i++) {
    const a = pts[i], b = pts[(i + 1) % n];
    for (let j = i + 2; j < n; j++) {
      if (i === 0 && j === n - 1) continue;
      if (segmentsIntersect(a, b, pts[j], pts[(j + 1) % n])) return null;
    }
  }
  return signedArea2(pts) < 0 ? pts.reverse() : pts;
}

/** Validate and deduplicate consecutive coincident vertices of a route. */
export function cleanRoute(raw: unknown): Pt2[] | null {
  if (!Array.isArray(raw) || raw.length < 2) return null;
  const pts: Pt2[] = [];
  for (const p of raw) {
    if (!p || typeof p !== "object" || typeof (p as El).x !== "number" || typeof (p as El).y !== "number"
      || !Number.isFinite((p as El).x) || !Number.isFinite((p as El).y)) return null;
    const q = { x: (p as El).x, y: (p as El).y };
    if (!pts.length || dist2(pts[pts.length - 1], q) > 1e-9) pts.push(q);
  }
  return pts.length >= 2 ? pts : null;
}

function simplifyCollinear(pts: Pt2[], closed: boolean): Pt2[] {
  const isCollinear = (a: Pt2, b: Pt2, c: Pt2) => {
    const l1 = dist2(a, b), l2 = dist2(b, c);
    if (l1 <= 1e-9 || l2 <= 1e-9) return true;
    const t1x = (b.x - a.x) / l1, t1y = (b.y - a.y) / l1;
    const t2x = (c.x - b.x) / l2, t2y = (c.y - b.y) / l2;
    return Math.abs(t1x * t2y - t1y * t2x) < 1e-9 && t1x * t2x + t1y * t2y > 0;
  };
  if (!closed) {
    const out: Pt2[] = [pts[0]];
    for (let i = 1; i < pts.length - 1; i++) {
      if (!isCollinear(out[out.length - 1], pts[i], pts[i + 1])) out.push(pts[i]);
    }
    out.push(pts[pts.length - 1]);
    return out;
  }
  const ring = pts.slice(0, -1);
  let changed = true;
  while (changed && ring.length > 3) {
    changed = false;
    for (let i = 0; i < ring.length; i++) {
      const prev = ring[(i - 1 + ring.length) % ring.length];
      const cur = ring[i];
      const next = ring[(i + 1) % ring.length];
      if (isCollinear(prev, cur, next)) {
        ring.splice(i, 1);
        changed = true;
        break;
      }
    }
  }
  return [...ring, ring[0]];
}

/** Extract the sub-polyline between arc-lengths s0 and s1 along pts (with cumulative lengths cum). */
export function slicePolyline(pts: Pt2[], cum: number[], s0: number, s1: number): Pt2[] {
  const out: Pt2[] = [];
  const push = (p: Pt2) => { if (!out.length || dist2(out[out.length - 1], p) > 1e-9) out.push(p); };
  for (let i = 0; i < pts.length - 1; i++) {
    const a = cum[i], b = cum[i + 1];
    if (b <= s0 + 1e-12) continue;
    if (a >= s1 - 1e-12) break;
    const segLen = b - a;
    if (segLen <= 1e-12) continue;
    const t0 = Math.max(0, (s0 - a) / segLen);
    const t1 = Math.min(1, (s1 - a) / segLen);
    push({ x: pts[i].x + (pts[i + 1].x - pts[i].x) * t0, y: pts[i].y + (pts[i + 1].y - pts[i].y) * t0 });
    push({ x: pts[i].x + (pts[i + 1].x - pts[i].x) * t1, y: pts[i].y + (pts[i + 1].y - pts[i].y) * t1 });
  }
  return out;
}

export function cumulativeLengths(pts: Pt2[]): number[] {
  const cum = [0];
  for (let i = 1; i < pts.length; i++) cum.push(cum[i - 1] + dist2(pts[i - 1], pts[i]));
  return cum;
}

function offsetRail(pts: Pt2[], tangents: Pt2[], closed: boolean, h: number, side: 1 | -1, uStart = 0, uEnd = 0): Pt2[] | null {
  const nSeg = tangents.length;
  const norm = (t: Pt2): Pt2 => ({ x: -side * t.y, y: side * t.x });
  const miter = (pk: Pt2, t1: Pt2, t2: Pt2): Pt2 | null => {
    const d = t1.x * t2.x + t1.y * t2.y;
    if (1 + d <= 1e-12) return null;
    const n1 = norm(t1), n2 = norm(t2);
    const scale = h / (1 + d);
    return { x: pk.x + scale * (n1.x + n2.x), y: pk.y + scale * (n1.y + n2.y) };
  };
  const out: Pt2[] = [];
  if (closed) {
    for (let k = 0; k < nSeg; k++) {
      const m = miter(pts[k], tangents[(k - 1 + nSeg) % nSeg], tangents[k]);
      if (!m) return null;
      out.push(m);
    }
    return out;
  }
  const n0 = norm(tangents[0]);
  out.push({ x: pts[0].x + uStart * tangents[0].x + h * n0.x, y: pts[0].y + uStart * tangents[0].y + h * n0.y });
  for (let k = 1; k < nSeg; k++) {
    const m = miter(pts[k], tangents[k - 1], tangents[k]);
    if (!m) return null;
    out.push(m);
  }
  const nL = norm(tangents[nSeg - 1]);
  out.push({ x: pts[nSeg].x + uEnd * tangents[nSeg - 1].x + h * nL.x, y: pts[nSeg].y + uEnd * tangents[nSeg - 1].y + h * nL.y });
  return out;
}

function clipHalfPlane(poly: Pt2[], pt: Pt2, normal: Pt2): Pt2[] {
  const out: Pt2[] = [];
  const val = (p: Pt2) => (p.x - pt.x) * normal.x + (p.y - pt.y) * normal.y;
  for (let i = 0; i < poly.length; i++) {
    const a = poly[i], b = poly[(i + 1) % poly.length];
    const da = val(a), db = val(b);
    if (da >= -1e-9) out.push(a);
    if ((da > 1e-9 && db < -1e-9) || (da < -1e-9 && db > 1e-9)) {
      const t = da / (da - db);
      out.push({ x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t });
    }
  }
  return out;
}

function convexInwardOffset(ring: Pt2[], tangents: Pt2[], d: number): Pt2[] {
  let poly = [...ring];
  for (let i = 0; i < ring.length && poly.length >= 3; i++) {
    const n = { x: -tangents[i].y, y: tangents[i].x };
    const shifted = { x: ring[i].x + d * n.x, y: ring[i].y + d * n.y };
    poly = clipHalfPlane(poly, shifted, n);
  }
  return cleanSimplePoly(poly) ?? [];
}

function endCapMask2d(origin: Pt2, inwardDir: Pt2, turnSign: number, capR: number, halfW: number): string {
  const deg = (Math.atan2(inwardDir.y, inwardDir.x) * 180) / Math.PI;
  const profile = capR <= 1e-9
    ? `(neg x)`
    : `(min (move (rounded-rect-2d ${num(2 * capR)} ${num(2 * halfW)} ${num(capR)}) ${num(capR)} 0 0) (- ${num(capR)} x))`;
  const innerClear = turnSign === 0
    ? profile
    : `(min ${profile} (- ${num(halfW)} ${turnSign > 0 ? "y" : "(neg y)"}))`;
  return place2d(innerClear, origin.x, origin.y, deg);
}

function continuousPath2d(rawPts: Pt2[], w: number, r: number, extendEnds: boolean): string | null {
  const halfW = w / 2;
  const closed = rawPts.length >= 4 && dist2(rawPts[0], rawPts[rawPts.length - 1]) < 1e-9;
  let pts = simplifyCollinear(rawPts, closed);
  const nSeg = pts.length - 1;
  if (nSeg < 1) return null;
  if (closed && signedArea2(pts.slice(0, -1)) < 0) pts = [...pts].reverse();

  if (nSeg === 1 && !closed) {
    const a = pts[0], b = pts[1];
    const segLen = dist2(a, b) + (extendEnds ? w : 0);
    const deg = (Math.atan2(b.y - a.y, b.x - a.x) * 180) / Math.PI;
    return rectSlot2d((a.x + b.x) / 2, (a.y + b.y) / 2, segLen, w, deg, r);
  }

  const tangents: Pt2[] = [];
  const lengths: number[] = [];
  for (let i = 0; i < nSeg; i++) {
    const dx = pts[i + 1].x - pts[i].x, dy = pts[i + 1].y - pts[i].y;
    const segLen = Math.hypot(dx, dy);
    if (segLen <= 1e-9) return null;
    lengths.push(segLen);
    tangents.push({ x: dx / segLen, y: dy / segLen });
  }

  // End caps for a short first or last segment (nSeg >= 2 wherever these are used).
  const startMask = () => endCapMask2d(pts[0], tangents[0], Math.sign(tangents[0].x * tangents[1].y - tangents[0].y * tangents[1].x), Math.min(r, lengths[0]), halfW);
  const endMask = () => {
    const invLast = { x: -tangents[nSeg - 1].x, y: -tangents[nSeg - 1].y };
    const invPrev = { x: -tangents[nSeg - 2].x, y: -tangents[nSeg - 2].y };
    return endCapMask2d(pts[nSeg], invLast, Math.sign(invLast.x * invPrev.y - invLast.y * invPrev.x), Math.min(r, lengths[nSeg - 1]), halfW);
  };

  if (r < halfW - 1e-9) {
    const bends = closed ? nSeg : nSeg - 1;
    for (let i = 0; i < bends; i++) {
      const t1 = tangents[i], t2 = tangents[(i + 1) % nSeg];
      if (1 + t1.x * t2.x + t1.y * t2.y <= 1e-12) return null;
    }
  }

  if (r >= halfW - 1e-9) {
    const polyExpr = (ps: Pt2[]) => `(- (polyline-distance-2d ${ptsVec(ps)}) ${num(halfW)})`;
    if (extendEnds || closed) return polyExpr(pts);
    const cum = cumulativeLengths(pts);
    const totalLen = cum[nSeg];
    const sTrim = lengths[0] >= halfW - 1e-9 ? halfW : 0;
    const eTrim = lengths[nSeg - 1] >= halfW - 1e-9 ? halfW : 0;
    if (totalLen - sTrim - eTrim <= 1e-9) {
      const mid = slicePolyline(pts, cum, totalLen / 2, totalLen / 2);
      const p = mid[0] ?? pts[0];
      return place2d(`(circle-2d ${num(Math.min(halfW, totalLen / 2))})`, p.x, p.y);
    }
    const shortStart = sTrim === 0, shortEnd = eTrim === 0;
    const splitStart = shortStart && nSeg >= 3, splitEnd = shortEnd && nSeg >= 3;
    if (splitStart || splitEnd) {
      const pieces: string[] = [];
      const bodyStart = splitStart ? Math.min(cum[1] + halfW, cum[2]) : sTrim;
      const bodyEnd = splitEnd ? Math.max(cum[nSeg - 1] - halfW, cum[nSeg - 2]) : totalLen - eTrim;
      if (splitStart) pieces.push(`(max ${polyExpr(pts.slice(0, 3))} ${startMask()})`);
      if (splitEnd) pieces.push(`(max ${polyExpr(pts.slice(nSeg - 2))} ${endMask()})`);
      if (bodyEnd - bodyStart > 1e-9) {
        const mid = polyExpr(slicePolyline(pts, cum, bodyStart, bodyEnd));
        const midMasks: string[] = [];
        if (shortStart && !splitStart) midMasks.push(startMask());
        if (shortEnd && !splitEnd) midMasks.push(endMask());
        pieces.push(midMasks.length ? `(max ${mid} ${midMasks.join(" ")})` : mid);
      }
      return pieces.length === 1 ? pieces[0] : `(min ${pieces.join(" ")})`;
    }
    const field = polyExpr(slicePolyline(pts, cum, sTrim, totalLen - eTrim));
    const masks: string[] = [];
    if (shortStart) masks.push(startMask());
    if (shortEnd) masks.push(endMask());
    return masks.length ? `(max ${field} ${masks.join(" ")})` : field;
  }

  const h = halfW - r;
  const offsetField = (poly: Pt2[]) => (r <= 1e-9 ? `(polygon ${ptsVec(poly)})` : `(- (polygon-distance ${ptsVec(poly)}) ${num(r)})`);

  if (closed) {
    const outerRaw = offsetRail(pts, tangents, true, h, -1);
    const outer = outerRaw && cleanSimplePoly(outerRaw);
    if (!outer) return null;
    const outerExpr = offsetField(outer);
    const ring = pts.slice(0, -1);
    const isConvex = tangents.every((t, i) => {
      const next = tangents[(i + 1) % nSeg];
      return t.x * next.y - t.y * next.x >= -1e-9;
    });
    if (isConvex) {
      const island = convexInwardOffset(ring, tangents, halfW);
      return island.length >= 3 ? `(subtract ${outerExpr} (polygon ${ptsVec(island)}))` : outerExpr;
    }
    const innerRaw = offsetRail(pts, tangents, true, halfW, 1);
    if (!innerRaw) return null;
    const fwd = innerRaw.map((p, i) => {
      const q = innerRaw[(i + 1) % innerRaw.length];
      return (q.x - p.x) * tangents[i].x + (q.y - p.y) * tangents[i].y > 1e-9;
    });
    if (fwd.every(Boolean)) {
      const island = cleanSimplePoly(innerRaw);
      if (!island) return null;
      return `(subtract ${outerExpr} (polygon ${ptsVec(island)}))`;
    }
    if (fwd.every((ok) => !ok)) return outerExpr;
    return null;
  }

  const tryOpenPoly = (uStart: number, uEnd: number): Pt2[] | null => {
    const left = offsetRail(pts, tangents, false, h, 1, uStart, uEnd);
    const right = offsetRail(pts, tangents, false, h, -1, uStart, uEnd);
    if (!left || !right) return null;
    return cleanSimplePoly([...right, ...left.slice().reverse()]);
  };

  const uStart = extendEnds ? -h : r;
  const uEnd = extendEnds ? h : -r;
  const direct = tryOpenPoly(uStart, uEnd);
  if (direct) return offsetField(direct);

  if (!extendEnds) {
    const shortStart = lengths[0] < r + 1e-9;
    const shortEnd = lengths[nSeg - 1] < r + 1e-9;
    if (shortStart || shortEnd) {
      const ext = tryOpenPoly(shortStart ? -h : uStart, shortEnd ? h : uEnd);
      if (ext) {
        const masks = [...(shortStart ? [startMask()] : []), ...(shortEnd ? [endMask()] : [])];
        return `(max ${offsetField(ext)} ${masks.join(" ")})`;
      }
    }
  }
  return null;
}

function pathCutout2d(c: El): string | null {
  const pts = cleanRoute(c.route);
  if (!pts) return null;
  if (!finitePos(c.slot_width)) return null;
  const w = c.slot_width, halfW = w / 2;
  if (c.slot_corner_radius !== undefined && !(Number.isFinite(c.slot_corner_radius) && c.slot_corner_radius >= 0)) return null;
  const r = c.slot_corner_radius === undefined ? halfW : Math.min(c.slot_corner_radius, halfW);
  if (c.slot_length === undefined) return continuousPath2d(pts, w, r, true);
  if (!finitePos(c.slot_length)) return null;
  if (c.space_between_slots !== undefined && !(Number.isFinite(c.space_between_slots) && c.space_between_slots >= 0)) return null;
  const dashLen = c.slot_length;
  const gapLen = c.space_between_slots ?? dashLen;
  if (gapLen <= 1e-9) return continuousPath2d(pts, w, r, true);
  const cum = cumulativeLengths(pts);
  const totalLen = cum[cum.length - 1];
  if (totalLen <= 1e-9) return null;
  const period = dashLen + gapLen;
  const dashes: string[] = [];
  for (let s0 = 0; s0 < totalLen - 1e-9; s0 += period) {
    const s1 = Math.min(s0 + dashLen, totalLen);
    if (s1 - s0 <= 1e-9) break;
    const sub = slicePolyline(pts, cum, s0, s1);
    if (sub.length >= 2) {
      const d = continuousPath2d(sub, w, r, false);
      if (!d) return null;
      dashes.push(d);
    }
  }
  return dashes.length === 0 ? null : dashes.length === 1 ? dashes[0] : `(min ${dashes.join(" ")})`;
}

export function cutout2d(c: El): string | null {
  if (c.shape === "rect") {
    let g = c.corner_radius ? `(rounded-rect-2d ${num(c.width)} ${num(c.height)} ${num(c.corner_radius)})` : `(rect-2d ${num(c.width)} ${num(c.height)})`;
    if (c.rotation) g = `(rotate-z ${g} ${num(c.rotation)})`;
    return `(move ${g} ${num(c.center.x)} ${num(c.center.y)} 0)`;
  }
  if (c.shape === "circle") return `(move (circle-2d ${num(c.radius)}) ${num(c.center.x)} ${num(c.center.y)} 0)`;
  if (c.shape === "polygon" && c.points?.length >= 3) return polygon(c.points);
  if (c.shape === "path") return pathCutout2d(c);
  return null;
}

export function polygon(pts: { x: number; y: number }[]): string {
  const p = [...pts];
  while (p.length > 3 && Math.hypot(p[0].x - p[p.length - 1].x, p[0].y - p[p.length - 1].y) < 1e-9) p.pop();
  return `(polygon ${ptsVec(p)})`;
}

export function boxField(b: Box): string {
  return `(emax (slab-x ${num(b.x0)} ${num(b.x1)}) (slab-y ${num(b.y0)} ${num(b.y1)}) (slab-z ${num(b.z0)} ${num(b.z1)}))`;
}

export const boxVec = (b: Box): string => `(vec ${[b.x0, b.x1, b.y0, b.y1, b.z0, b.z1].map(num).join(" ")})`;
