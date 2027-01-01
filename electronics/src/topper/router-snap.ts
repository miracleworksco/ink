// Kit-length snapping and smooth detour (3-point apex, C-bow, tent wave, U-trombone, edge-shift) solver.

import { buildFilletedPath, epKey, samplePath, simplifyPolyline } from "./geometry.ts";
import { makeWireSpec, pathClearOfWiresAndObs, type CommittedEntry, type RoutedWireGeom, type RouterEnv, type Task } from "./router-grid.ts";
import type { GridEndpoint, JumperKit, PathPiece } from "./types.ts";

interface SnappedRoute {
  polyline: [number, number][];
  fillet: number;
  pieces: PathPiece[];
  usedDetour: boolean;
}

/** What snapping needs of the router's environment. */
type SnapEnv = Pick<RouterEnv, "kit" | "board" | "obstacles" | "channelHW" | "skirtWall" | "wireSep">;

/** One wire from `from` to `to`, snapped to a kit length, with its routed length. */
export interface DirectRoute extends SnappedRoute { from: GridEndpoint; to: GridEndpoint; totalLen: number }

// Rip-up retries the same paths against different wires. Keep the lazy
// sequence of bend/length fits per routing run, never a clearance verdict.
const fits = new WeakMap<SnapEnv, Map<string, { ready: SnappedRoute[]; rest: Generator<SnappedRoute> }>>();

/** `poly` (from `from` to `to`) snapped to a kit length clear of `routed`, or null. */
export function snapBetween(from: GridEndpoint, to: GridEndpoint, poly: [number, number][], env: SnapEnv, routed: RoutedWireGeom[]): DirectRoute | null {
  let paths = fits.get(env);
  if (!paths) fits.set(env, paths = new Map());
  const key = JSON.stringify(poly);
  let choices = paths.get(key);
  if (!choices) {
    choices = { ready: [], rest: snapCandidates(poly, env.kit) };
    paths.set(key, choices);
  }
  const { obstacles, board, channelHW, skirtWall, wireSep } = env;
  for (let i = 0; ; i++) {
    if (i === choices.ready.length) {
      const next = choices.rest.next();
      if (next.done) return null;
      choices.ready.push(next.value);
    }
    const s = choices.ready[i];
    if (pathClearOfWiresAndObs(s.pieces, routed, obstacles, board, channelHW, skirtWall, wireSep))
      return { from, to, ...s, totalLen: s.pieces.reduce((acc, p) => acc + p.len, 0) };
  }
}

/** A task routed as one wire, ready to commit. */
export const directEntry = (task: Task, d: DirectRoute, layer?: 1 | 2): CommittedEntry => ({
  task,
  wires: [makeWireSpec(task.id, task.net, task.role, d.from, d.to, d.polyline, d.fillet, layer)],
  geoms: [{ name: task.id, samples: samplePath(d.pieces, 0.35) }],
  endpoints: [epKey(d.from), epKey(d.to)],
  detours: d.usedDetour ? 1 : 0,
});

export function kitTargetLengths(kit: JumperKit): number[] {
  if (kit.kind === "continuous" || !kit.lengths?.length) return [];
  return [...new Set(kit.lengths.map((l) => l.length_mm))].sort((a, b) => a - b);
}

/** All kit-length and bend fits, in preference order, before clearance checks. */
function* snapCandidates(poly: [number, number][], kit: JumperKit): Generator<SnappedRoute> {
  const filletR = Math.max(kit.min_bend_radius_mm, 2.6);
  const basePath = buildFilletedPath(poly, filletR);
  const bendOkOf = (minR: number | null) => minR === null || minR + 1e-3 >= kit.min_bend_radius_mm;

  if (kit.kind === "continuous" || !kit.lengths?.length) {
    const minL = kit.min_length_mm ?? 4.0, maxL = kit.max_length_mm ?? 200.0;
    if (basePath.totalLength >= minL && basePath.totalLength <= maxL && bendOkOf(basePath.minRadius)) {
      yield { polyline: poly, fillet: filletR, pieces: basePath.pieces, usedDetour: false };
    }
    if (poly.length === 2) {
      const [ax, ay] = poly[0], [bx, by] = poly[1];
      const segLen = Math.hypot(bx - ax, by - ay);
      if (segLen >= 6.0) {
        const ux = (bx - ax) / segLen, uy = (by - ay) / segLen, nx = -uy, ny = ux;
        const inset = Math.min(3.5, segLen * 0.2), bowR = Math.max(kit.min_bend_radius_mm, 2.4);
        for (const d of [0.8, 1.2, 1.8, 2.5, 3.2]) {
          for (const sign of [1, -1]) {
            const testPoly: [number, number][] = [
              [ax, ay],
              [ax + ux * inset + nx * sign * d, ay + uy * inset + ny * sign * d],
              [bx - ux * inset + nx * sign * d, by - uy * inset + ny * sign * d],
              [bx, by],
            ];
            const res = buildFilletedPath(testPoly, bowR);
            if (res.totalLength >= minL && res.totalLength <= maxL && bendOkOf(res.minRadius)) {
              yield { polyline: testPoly, fillet: bowR, pieces: res.pieces, usedDetour: true };
            }
          }
        }
      }
    }
    return;
  }

  const tol = kit.length_tolerance_mm ?? 0.6;
  const lengths = kitTargetLengths(kit);

  for (const K of lengths) {
    if (Math.abs(basePath.totalLength - K) <= tol && bendOkOf(basePath.minRadius)) {
      yield { polyline: poly, fillet: filletR, pieces: basePath.pieces, usedDetour: false };
    }
  }

  const bisectFit = (
    makePoly: (d: number) => [number, number][],
    r: number,
    loInit: number,
    hiInit: number,
    K: number,
    iters: number,
    checkUpper = true,
  ): SnappedRoute | null => {
    if (checkUpper && buildFilletedPath(makePoly(hiInit), r).totalLength < K - tol) return null;
    let lo = loInit, hi = hiInit;
    for (let it = 0; it < iters; it++) {
      const mid = 0.5 * (lo + hi);
      if (buildFilletedPath(makePoly(mid), r).totalLength < K) lo = mid;
      else hi = mid;
    }
    const testPoly = makePoly(0.5 * (lo + hi));
    const res = buildFilletedPath(testPoly, r);
    if (Math.abs(res.totalLength - K) <= tol * 0.85 && bendOkOf(res.minRadius)) {
      return { polyline: testPoly, fillet: r, pieces: res.pieces, usedDetour: true };
    }
    return null;
  };

  const candidates = lengths.filter((K) => K >= basePath.totalLength - tol && K <= basePath.totalLength + 20.0);
  const tCenters = [0.5, 0.35, 0.65, 0.22, 0.78];

  for (const K of candidates) {
    // 2a. Straight 2-point runs: gentle 3-point apex curve first, then 4-point C-bow.
    if (poly.length === 2) {
      const [ax, ay] = poly[0], [bx, by] = poly[1];
      const segLen = Math.hypot(bx - ax, by - ay);
      if (segLen >= 5.5) {
        const ux = (bx - ax) / segLen, uy = (by - ay) / segLen, nx = -uy, ny = ux;
        const mx = 0.5 * (ax + bx), my = 0.5 * (ay + by);
        if (K - segLen <= 8.0) {
          const maxD = Math.min(8.5, Math.sqrt(Math.max(1, (K * 0.5) ** 2 - (segLen * 0.5) ** 2)) + 3.0);
          for (const sign of [1, -1]) {
            for (const apexR of [Math.max(kit.min_bend_radius_mm, 3.0), kit.min_bend_radius_mm]) {
              const hit = bisectFit((d) => [[ax, ay], [mx + nx * sign * d, my + ny * sign * d], [bx, by]], apexR, 0.1, maxD, K, 32);
              if (hit) yield hit;
            }
          }
        }
        const inset = Math.min(4.5, segLen * 0.16);
        const hi = Math.min(11.0, (K - segLen) * 0.75 + 4.0);
        for (const sign of [1, -1]) {
          for (const bowR of [3.5, 2.8, kit.min_bend_radius_mm]) {
            const hit = bisectFit(
              (d) => [[ax, ay], [ax + ux * inset + nx * sign * d, ay + uy * inset + ny * sign * d], [bx - ux * inset + nx * sign * d, by - uy * inset + ny * sign * d], [bx, by]],
              bowR, 0.2, hi, K, 36, false,
            );
            if (hit) yield hit;
          }
        }
      }
    }

    // 2b. C-bow, 3-point tent wave, or compact U-trombone on every long straight segment (>= 10 mm).
    const segOrder = Array.from({ length: poly.length - 1 }, (_, i) => i).sort(
      (a, b) => Math.hypot(poly[b + 1][0] - poly[b][0], poly[b + 1][1] - poly[b][1]) - Math.hypot(poly[a + 1][0] - poly[a][0], poly[a + 1][1] - poly[a][1]),
    );
    for (const si of segOrder) {
      const [ax, ay] = poly[si], [bx, by] = poly[si + 1];
      const segLen = Math.hypot(bx - ax, by - ay);
      if (segLen < 10.0) continue;
      const ux = (bx - ax) / segLen, uy = (by - ay) / segLen, nx = -uy, ny = ux;
      const inset = Math.min(4.0, segLen * 0.22);
      const maxBowD = Math.min(10.0, (K - basePath.totalLength) * 0.8 + 4.0);
      for (const sign of [1, -1]) {
        for (const bowR of [3.2, kit.min_bend_radius_mm]) {
          const hit = bisectFit(
            (d) => simplifyPolyline([...poly.slice(0, si + 1), [ax + ux * inset + nx * sign * d, ay + uy * inset + ny * sign * d], [bx - ux * inset + nx * sign * d, by - uy * inset + ny * sign * d], ...poly.slice(si + 1)]),
            bowR, 0.2, maxBowD, K, 32,
          );
          if (hit) yield hit;
        }
      }
      if (segLen < 12.0) continue;

      const tentSpan = Math.min(18.0, Math.max(10.0, segLen - 4.0));
      if (segLen >= tentSpan + 3.0 && K - basePath.totalLength <= 12.0) {
        for (const tc of tCenters) {
          const s0 = Math.max(1.5, segLen * tc - tentSpan * 0.5);
          const s1 = Math.min(segLen - 1.5, s0 + tentSpan);
          if (s1 - s0 < 9.5) continue;
          const sm = 0.5 * (s0 + s1);
          const maxD = Math.min(10.5, Math.sqrt(Math.max(1, ((s1 - s0 + K - basePath.totalLength) * 0.5) ** 2 - ((s1 - s0) * 0.5) ** 2)) + 3.0);
          for (const sign of [1, -1]) {
            for (const trR of [3.0, kit.min_bend_radius_mm]) {
              const hit = bisectFit(
                (d) => simplifyPolyline([...poly.slice(0, si + 1), [ax + ux * s0, ay + uy * s0], [ax + ux * sm + nx * sign * d, ay + uy * sm + ny * sign * d], [ax + ux * s1, ay + uy * s1], ...poly.slice(si + 1)]),
                trR, 0.3, maxD, K, 32,
              );
              if (hit) yield hit;
            }
          }
        }
      }

      const bumpSpan = Math.min(7.6, Math.max(5.8, segLen - 6.0));
      const maxDepth = Math.min(11.0, (K - basePath.totalLength) * 0.65 + 4.5);
      for (const tc of tCenters) {
        const s0 = Math.max(3.0, segLen * tc - bumpSpan * 0.5);
        const s1 = Math.min(segLen - 3.0, s0 + bumpSpan);
        if (s1 - s0 < 5.4) continue;
        for (const sign of [1, -1]) {
          for (const trR of [2.6, kit.min_bend_radius_mm]) {
            const hit = bisectFit(
              (d) => simplifyPolyline([
                ...poly.slice(0, si + 1),
                [ax + ux * s0, ay + uy * s0],
                [ax + ux * s0 + nx * sign * d, ay + uy * s0 + ny * sign * d],
                [ax + ux * s1 + nx * sign * d, ay + uy * s1 + ny * sign * d],
                [ax + ux * s1, ay + uy * s1],
                ...poly.slice(si + 1),
              ]),
              trR, 1.2, maxDepth, K, 36,
            );
            if (hit) yield hit;
          }
        }
      }
    }

    // 2c. Slide an interior horizontal/vertical edge outward to grow length cleanly.
    if (poly.length >= 3) {
      for (let si = 1; si < poly.length - 2; si++) {
        const [ax, ay] = poly[si], [bx, by] = poly[si + 1];
        if (Math.hypot(bx - ax, by - ay) < 5.5) continue;
        const horiz = Math.abs(by - ay) < 0.5, vert = Math.abs(bx - ax) < 0.5;
        if (!horiz && !vert) continue;
        for (const sign of [1, -1]) {
          const hit = bisectFit(
            (d) => {
              const copy = poly.map((p) => [p[0], p[1]] as [number, number]);
              if (horiz) { copy[si][1] += sign * d; copy[si + 1][1] += sign * d; }
              else { copy[si][0] += sign * d; copy[si + 1][0] += sign * d; }
              return copy;
            },
            filletR, 0, 16.0, K, 36,
          );
          if (hit) yield hit;
        }
      }
    }
  }
}
