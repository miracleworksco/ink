// Routed copper (traces and vias) validation against board outline polygons and pcb_cutout openings.

import { BoxGrid, dist2, distPointToSeg, maxOnSegment, pointInPoly, segToSegDist, signedPolyDist, signedRoundedRectDist, type Pt2 } from "../geom.ts";
import { cleanRoute, cumulativeLengths, slicePolyline } from "./cutouts.ts";
import { boardOf, boardRect, byType, finitePos, num, r3, type CircuitJson, type DrcError, type El } from "./types.ts";

const OUTLINE_COPPER_TOL = 0.05;
const CUTOUT_COPPER_TOL = 0.02;

function cleanRing(raw: Pt2[]): Pt2[] | null {
  const pts: Pt2[] = [];
  for (const p of raw) {
    if (!Number.isFinite(p?.x) || !Number.isFinite(p?.y)) continue;
    if (!pts.length || dist2(pts[pts.length - 1], p) > 1e-9) pts.push({ x: p.x, y: p.y });
  }
  while (pts.length > 1 && dist2(pts[0], pts[pts.length - 1]) <= 1e-9) pts.pop();
  return pts.length >= 3 ? pts : null;
}

type CutoutObstacle =
  | { id: string; kind: "circle"; cx: number; cy: number; r: number }
  | { id: string; kind: "rect"; cx: number; cy: number; hw: number; hh: number; cr: number; cos: number; sin: number }
  | { id: string; kind: "polygon"; ring: Pt2[] }
  | { id: string; kind: "path"; segs: [Pt2, Pt2][]; hw: number; dashed: boolean; cr: number };

function cutoutObstacles(cj: CircuitJson): CutoutObstacle[] {
  const out: CutoutObstacle[] = [];
  let idx = 0;
  for (const c of byType(cj, "pcb_cutout")) {
    idx++;
    const id: string = c.pcb_cutout_id ?? c.name ?? `cutout_${idx}`;
    const centred = Number.isFinite(c.center?.x) && Number.isFinite(c.center?.y);
    if (c.shape === "circle" && finitePos(c.radius) && centred) {
      out.push({ id, kind: "circle", cx: c.center.x, cy: c.center.y, r: c.radius });
    } else if (c.shape === "rect" && finitePos(c.width) && finitePos(c.height) && centred) {
      const rad = (-(c.rotation ?? 0) * Math.PI) / 180;
      const cr = finitePos(c.corner_radius) ? c.corner_radius : 0;
      out.push({ id, kind: "rect", cx: c.center.x, cy: c.center.y, hw: c.width / 2, hh: c.height / 2, cr, cos: Math.cos(rad), sin: Math.sin(rad) });
    } else if (c.shape === "polygon" && Array.isArray(c.points)) {
      const ring = cleanRing(c.points);
      if (ring) out.push({ id, kind: "polygon", ring });
    } else if (c.shape === "path" && finitePos(c.slot_width)) {
      const pts = cleanRoute(c.route);
      if (!pts) continue;
      const hw = c.slot_width / 2;
      const cr = Number.isFinite(c.slot_corner_radius) && c.slot_corner_radius >= 0 ? Math.min(c.slot_corner_radius, hw) : hw;
      const segs: [Pt2, Pt2][] = [];
      let dashed = false;
      if (c.slot_length !== undefined) {
        if (!finitePos(c.slot_length)) continue;
        if (c.space_between_slots !== undefined && !(Number.isFinite(c.space_between_slots) && c.space_between_slots >= 0)) continue;
        const gap = c.space_between_slots ?? c.slot_length;
        if (gap > 1e-9) {
          dashed = true;
          const cum = cumulativeLengths(pts);
          const total = cum[cum.length - 1];
          for (let s0 = 0; s0 < total - 1e-9; s0 += c.slot_length + gap) {
            const sub = slicePolyline(pts, cum, s0, Math.min(s0 + c.slot_length, total));
            for (let i = 0; i + 1 < sub.length; i++) segs.push([sub[i], sub[i + 1]]);
          }
        }
      }
      if (!dashed) {
        for (let i = 0; i + 1 < pts.length; i++) segs.push([pts[i], pts[i + 1]]);
      }
      if (segs.length) out.push({ id, kind: "path", segs, hw, dashed, cr });
    }
  }
  return out;
}

function signedDashDist(p: Pt2, u: Pt2, v: Pt2, hw: number, cr: number): number {
  const dx = v.x - u.x, dy = v.y - u.y, segLen = Math.hypot(dx, dy);
  if (segLen <= 1e-9) return signedRoundedRectDist({ x: p.x - u.x, y: p.y - u.y }, hw, hw, cr);
  const tx = dx / segLen, ty = dy / segLen;
  const mx = 0.5 * (u.x + v.x), my = 0.5 * (u.y + v.y);
  const rx = p.x - mx, ry = p.y - my;
  return signedRoundedRectDist({ x: rx * tx + ry * ty, y: -rx * ty + ry * tx }, segLen / 2, hw, cr);
}

function pointCutoutDepth(p: Pt2, o: CutoutObstacle): number {
  if (o.kind === "circle") return o.r - Math.hypot(p.x - o.cx, p.y - o.cy);
  if (o.kind === "rect") {
    const dx = p.x - o.cx, dy = p.y - o.cy;
    return -signedRoundedRectDist({ x: dx * o.cos - dy * o.sin, y: dx * o.sin + dy * o.cos }, o.hw, o.hh, o.cr);
  }
  if (o.kind === "polygon") return -signedPolyDist(p, o.ring);
  let best = -Infinity;
  for (const [u, v] of o.segs) {
    const depth = o.dashed ? -signedDashDist(p, u, v, o.hw, o.cr) : o.hw - distPointToSeg(p, u, v);
    if (depth > best) best = depth;
  }
  return best;
}

function segHitsCutout(a: Pt2, b: Pt2, copperR: number, o: CutoutObstacle): Pt2 | null {
  if (o.kind === "circle") {
    const c = { x: o.cx, y: o.cy };
    const d = distPointToSeg(c, a, b);
    if (o.r - d + copperR <= CUTOUT_COPPER_TOL) return null;
    const dx = b.x - a.x, dy = b.y - a.y, l2 = dx * dx + dy * dy;
    const t = l2 <= 1e-18 ? 0 : Math.max(0, Math.min(1, ((c.x - a.x) * dx + (c.y - a.y) * dy) / l2));
    return { x: a.x + t * dx, y: a.y + t * dy };
  }
  if (o.kind === "path" && !o.dashed) {
    for (const [u, v] of o.segs) {
      const d = segToSegDist(a, b, u, v);
      if (o.hw - d.dist + copperR > CUTOUT_COPPER_TOL) return d.at;
    }
    return null;
  }
  const res = maxOnSegment(a, b, (p) => pointCutoutDepth(p, o));
  return res.val + copperR > CUTOUT_COPPER_TOL ? res.at : null;
}

function cutoutBounds(o: CutoutObstacle): [number, number, number, number] {
  if (o.kind === "circle") return [o.cx - o.r, o.cy - o.r, o.cx + o.r, o.cy + o.r];
  if (o.kind === "rect") {
    const r = Math.hypot(o.hw, o.hh);
    return [o.cx - r, o.cy - r, o.cx + r, o.cy + r];
  }
  if (o.kind === "polygon") {
    let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
    for (const p of o.ring) {
      if (p.x < x0) x0 = p.x;
      if (p.x > x1) x1 = p.x;
      if (p.y < y0) y0 = p.y;
      if (p.y > y1) y1 = p.y;
    }
    return [x0, y0, x1, y1];
  }
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  for (const [u, v] of o.segs) {
    x0 = Math.min(x0, u.x, v.x);
    x1 = Math.max(x1, u.x, v.x);
    y0 = Math.min(y0, u.y, v.y);
    y1 = Math.max(y1, u.y, v.y);
  }
  return [x0 - o.hw, y0 - o.hw, x1 + o.hw, y1 + o.hw];
}

/** Validate routed copper (pcb_trace segments and pcb_via drills/rings) against board outline and cutouts. */
export function validateCopperAgainstBoardGeometry(cj: CircuitJson): DrcError[] {
  const boards = byType(cj, "pcb_board");
  if (boards.length !== 1) return [];
  const b = boardOf(cj);
  const outlineRing: Pt2[] | null = b.outline ? cleanRing(b.outline)
    : typeof b.width === "number" && typeof b.height === "number" ? boardRect(b) : null;
  const cutouts = cutoutObstacles(cj);
  if (!outlineRing && !cutouts.length) return [];

  const outlineGrid = outlineRing ? new BoxGrid<number>(4) : null;
  if (outlineRing && outlineGrid) {
    for (let i = 0; i < outlineRing.length; i++) {
      const p = outlineRing[i], q = outlineRing[(i + 1) % outlineRing.length];
      outlineGrid.add(i, p.x, p.y, q.x, q.y, i);
    }
  }
  const cutoutGrid = cutouts.length ? new BoxGrid<CutoutObstacle>(4) : null;
  if (cutoutGrid) {
    for (const [i, co] of cutouts.entries()) {
      const [x0, y0, x1, y1] = cutoutBounds(co);
      cutoutGrid.add(co, x0, y0, x1, y1, i);
    }
  }

  const errors: DrcError[] = [];
  const seen = new Set<string>();
  const pushOnce = (key: string, err: DrcError) => {
    if (seen.has(key)) return;
    seen.add(key);
    errors.push(err);
  };

  for (const t of byType(cj, "pcb_trace")) {
    const tid: string = t.pcb_trace_id ?? t.source_trace_id ?? "pcb_trace";
    const route: El[] = Array.isArray(t.route) ? t.route : [];
    for (let i = 0; i + 1 < route.length; i++) {
      const a = route[i], bPt = route[i + 1];
      let layer: string | undefined;
      let width: number | undefined;
      if (a?.route_type === "wire" && (bPt?.route_type === "wire" || bPt?.route_type === "via")) { layer = a.layer; width = a.width; }
      else if (a?.route_type === "via" && bPt?.route_type === "wire") { layer = bPt.layer; width = bPt.width; }
      else continue;
      if (!Number.isFinite(a.x) || !Number.isFinite(a.y) || !Number.isFinite(bPt.x) || !Number.isFinite(bPt.y)) continue;
      const p0: Pt2 = { x: a.x, y: a.y }, p1: Pt2 = { x: bPt.x, y: bPt.y };
      const halfW = finitePos(width) ? width / 2 : 0;
      if (outlineRing && outlineGrid) {
        // If p0 is strictly inside and no outline edge enters the segment box expanded by
        // max(0, halfW - OUTLINE_COPPER_TOL), every point on [p0, p1] stays strictly inside
        // with signedPolyDist(p) + halfW < OUTLINE_COPPER_TOL.
        const pad = Math.max(0, halfW - OUTLINE_COPPER_TOL) + 1e-6;
        const nearEdge = outlineGrid.query(p0.x, p0.y, p1.x, p1.y, pad).length > 0;
        if (nearEdge || !pointInPoly(p0, outlineRing)) {
          const out = maxOnSegment(p0, p1, (p) => signedPolyDist(p, outlineRing));
          if (out.val + halfW > OUTLINE_COPPER_TOL) {
            pushOnce(`trace-outline:${tid}`, {
              type: "pcb_trace_outside_outline_error",
              message: `trace ${tid}${layer ? ` (${layer})` : ""} routes outside the board outline near (${num(out.at.x)}, ${num(out.at.y)}) by ${num(out.val + halfW)} mm`,
              at: [r3(out.at.x), r3(out.at.y)],
              ...(layer ? { layer } : {}),
              actualClearanceMm: r3(-(out.val + halfW)),
              requiredClearanceMm: 0,
              hint: `reroute ${tid} inside the board outline near (${r3(out.at.x)}, ${r3(out.at.y)}) mm or add a keepout over the notch`,
            });
          }
        }
      }
      if (cutoutGrid) {
        const nearCutouts = cutoutGrid.query(p0.x, p0.y, p1.x, p1.y, Math.max(0, halfW - CUTOUT_COPPER_TOL) + 1e-6);
        for (const co of nearCutouts) {
          const hit = segHitsCutout(p0, p1, halfW, co);
          if (hit) {
            pushOnce(`trace-cutout:${tid}:${co.id}`, {
              type: "pcb_trace_cutout_error",
              message: `trace ${tid}${layer ? ` (${layer})` : ""} crosses cutout ${co.id} near (${num(hit.x)}, ${num(hit.y)})`,
              at: [r3(hit.x), r3(hit.y)],
              ...(layer ? { layer } : {}),
              hint: `reroute ${tid} around cutout ${co.id} near (${r3(hit.x)}, ${r3(hit.y)}) mm`,
            });
          }
        }
      }
    }
  }

  for (const v of byType(cj, "pcb_via")) {
    if (!Number.isFinite(v.x) || !Number.isFinite(v.y)) continue;
    const vid: string = v.pcb_via_id ?? "pcb_via";
    const pt: Pt2 = { x: v.x, y: v.y };
    const viaR = finitePos(v.outer_diameter) ? v.outer_diameter / 2 : finitePos(v.hole_diameter) ? v.hole_diameter / 2 : 0;
    if (outlineRing && outlineGrid) {
      const pad = Math.max(0, viaR - OUTLINE_COPPER_TOL) + 1e-6;
      if (outlineGrid.query(pt.x, pt.y, pt.x, pt.y, pad).length > 0 || !pointInPoly(pt, outlineRing)) {
        const sd = signedPolyDist(pt, outlineRing);
        if (sd + viaR > OUTLINE_COPPER_TOL) {
          pushOnce(`via-outline:${vid}`, {
            type: "pcb_via_outside_outline_error",
            message: `via ${vid} at (${num(pt.x)}, ${num(pt.y)}) extends ${num(sd + viaR)} mm outside the board outline`,
            at: [r3(pt.x), r3(pt.y)],
            actualClearanceMm: r3(-(sd + viaR)),
            requiredClearanceMm: 0,
            hint: `move via ${vid} inside the board outline away from (${r3(pt.x)}, ${r3(pt.y)}) mm`,
          });
        }
      }
    }
    if (cutoutGrid) {
      for (const co of cutoutGrid.query(pt.x, pt.y, pt.x, pt.y, Math.max(0, viaR - CUTOUT_COPPER_TOL) + 1e-6)) {
        if (pointCutoutDepth(pt, co) + viaR > CUTOUT_COPPER_TOL) {
          pushOnce(`via-cutout:${vid}:${co.id}`, {
            type: "pcb_via_cutout_error",
            message: `via ${vid} at (${num(pt.x)}, ${num(pt.y)}) intersects cutout ${co.id}`,
            at: [r3(pt.x), r3(pt.y)],
            hint: `move via ${vid} clear of cutout ${co.id} near (${r3(pt.x)}, ${r3(pt.y)}) mm`,
          });
        }
      }
    }
  }

  return errors;
}
