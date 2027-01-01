// Two-layer spillover autorouter: greedy and balanced Layer 1 / Layer 2 strategies with drop-hole protection.

import { buildFilletedPath, computeLegHoleDims, endpointToXY, epKey, isValidRailColumn, samplePath, stripCenter, stripInfo } from "./geometry.ts";
import { astarRoute, buildPinAvoidanceMap, epClearOfObs, makeWireSpec, scoreAttempt, stripCandidateEndpoints, type CommittedEntry, type RoutedWireGeom, type RouterEnv, type Task } from "./router-grid.ts";
import { directEntry, snapBetween, type DirectRoute } from "./router-snap.ts";
import type { CheckTopperOptions, GridEndpoint, RouteTopperResult } from "./types.ts";

export function routeTwoLayerSpillover(
  env: RouterEnv,
  opts: CheckTopperOptions,
  t0: number,
  initialBest: RouteTopperResult | null,
): RouteTopperResult | null {
  const { spec, kit, board, channelHW, wireSep, obstacles, baseOccupied, baseOwners, grid, baseTasks, orderings } = env;
  let bestResult = initialBest;

  const l2Strategies: { ordIdx: number; balanced: boolean }[] = [
    { ordIdx: 0, balanced: false },
    { ordIdx: 0, balanced: true },
    { ordIdx: 2, balanced: true },
    { ordIdx: 1, balanced: false },
  ];

  for (let stratIdx = 0; stratIdx < l2Strategies.length; stratIdx++) {
    const { ordIdx, balanced } = l2Strategies[stratIdx];
    const queue = [...baseTasks].sort(orderings[ordIdx]);
    const occupied = new Set(baseOccupied);
    const owners = new Map(baseOwners);
    const committedL1: CommittedEntry[] = [];
    const committedL2: CommittedEntry[] = [];
    const unroutedAll: Task[] = [];
    let ripUpsL2 = 0, l1RipsToL2 = 0;
    const maxRipUpsL2 = 10, maxL1RipsToL2 = 12;
    const ripCountsL2 = new Map<string, number>();
    const forceLayer2 = new Set<string>();
    if (balanced) {
      let sigIdx = 0;
      for (const t of queue) {
        if (t.kind === "signal") {
          if (sigIdx % 2 === 1) forceLayer2.add(t.id);
          sigIdx++;
        }
      }
    }

    const allGeomsL1 = (): RoutedWireGeom[] => committedL1.flatMap((c) => c.geoms);
    const allGeomsL2 = (): RoutedWireGeom[] => committedL2.flatMap((c) => c.geoms);
    const maxDropLenErr = kit.kind === "discrete" ? Math.min(0.6, kit.length_tolerance_mm ?? 0.6) : 0;

    const dropBoxSamples = (ep: GridEndpoint): [number, number][] => {
      const [cx, cy] = endpointToXY(ep, board);
      const [hx, hy] = computeLegHoleDims(ep, maxDropLenErr, channelHW * 2, board);
      const ex = Math.max(0, hx * 0.5 - channelHW), ey = Math.max(0, hy * 0.5 - channelHW);
      const xs = ex > 0.05 ? [cx - ex, cx, cx + ex] : [cx];
      const ys = ey > 0.05 ? [cy - ey, cy, cy + ey] : [cy];
      const pts: [number, number][] = [];
      for (const x of xs) for (const y of ys) pts.push([x, y]);
      return pts;
    };

    const l2DropPointGeoms = (): RoutedWireGeom[] =>
      committedL2.flatMap((c) => c.wires.map((w) => ({ name: `${w.name}_drops`, samples: [...dropBoxSamples(w.from), ...dropBoxSamples(w.to)] })));

    const epClearOfL1 = (ep: GridEndpoint): boolean => {
      const [cx, cy] = endpointToXY(ep, board);
      const [hx, hy] = computeLegHoleDims(ep, maxDropLenErr, channelHW * 2, board);
      const halfX = hx * 0.5, halfY = hy * 0.5, minWall2 = (channelHW + 0.46) ** 2;
      for (const g of allGeomsL1()) {
        for (const [px, py] of g.samples) {
          const dx = Math.max(Math.abs(px - cx) - halfX, 0), dy = Math.max(Math.abs(py - cy) - halfY, 0);
          if (dx * dx + dy * dy < minWall2) return false;
        }
      }
      return true;
    };

    const candidateEndpoints = (layer: 1 | 2, strip: string, targetXY: [number, number]): GridEndpoint[] =>
      stripCandidateEndpoints(strip, board, occupied, obstacles, targetXY).filter(
        (ep) => epClearOfObs(ep, board, obstacles) && (layer === 1 || epClearOfL1(ep)),
      );

    const commitOn = (layer: 1 | 2, entry: CommittedEntry) => {
      for (const ep of entry.endpoints) occupied.add(ep);
      if (entry.hopStrip) owners.set(entry.hopStrip, entry.task.net);
      (layer === 1 ? committedL1 : committedL2).push(entry);
    };

    const ripUpFrom = (layer: 1 | 2, idx: number): Task => {
      const [removed] = (layer === 1 ? committedL1 : committedL2).splice(idx, 1);
      for (const ep of removed.endpoints) occupied.delete(ep);
      if (removed.hopStrip) owners.delete(removed.hopStrip);
      return removed.task;
    };

    const tryDirectOnLayer = (
      layer: 1 | 2,
      stripA: string,
      stripB: string,
      taskKind: Task["kind"],
      extraSoft?: Float32Array,
      extraBlocked?: Uint8Array,
    ): DirectRoute | null => {
      const geoms = layer === 1 ? [...allGeomsL1(), ...l2DropPointGeoms()] : allGeomsL2();
      const centerA = stripCenter(stripA, board), centerB = stripCenter(stripB, board);
      const starts = candidateEndpoints(layer, stripA, centerB);
      const goals = candidateEndpoints(layer, stripB, centerA);
      if (!starts.length || !goals.length) return null;

      const infoA = stripInfo(stripA), infoB = stripInfo(stripB);

      if (taskKind === "rail_drop" && infoA.kind === "main" && infoB.kind === "rail") {
        const railCols = [infoA.col, infoA.col - 1, infoA.col + 1, infoA.col - 2, infoA.col + 2].filter((c) => isValidRailColumn(c, board));
        for (const s of starts) {
          for (const rc of railCols) {
            const toEp: GridEndpoint = { col: rc, rail: infoB.rail };
            if (occupied.has(epKey(toEp)) || !epClearOfObs(toEp, board, obstacles) || (layer === 2 && !epClearOfL1(toEp))) continue;
            const p0 = endpointToXY(s, board), p1 = endpointToXY(toEp, board);
            const d = snapBetween(s, toEp, [p0, p1], env, geoms);
            if (d && (!d.usedDetour || d.totalLen <= Math.hypot(p1[0] - p0[0], p1[1] - p0[1]) + 3.5)) return d;
          }
        }
      }

      if (taskKind === "rail_bridge" && infoA.kind === "rail" && infoB.kind === "rail") {
        const edgeCols = [2, 1, 3, 4, board.columns - 1, board.columns - 2].filter((c) => isValidRailColumn(c, board));
        for (const c of edgeCols) {
          const fromEp: GridEndpoint = { col: c, rail: infoA.rail }, toEp: GridEndpoint = { col: c, rail: infoB.rail };
          if (occupied.has(epKey(fromEp)) || occupied.has(epKey(toEp)) || !epClearOfObs(fromEp, board, obstacles) || !epClearOfObs(toEp, board, obstacles)) continue;
          if (layer === 2 && (!epClearOfL1(fromEp) || !epClearOfL1(toEp))) continue;
          const d = snapBetween(fromEp, toEp, [endpointToXY(fromEp, board), endpointToXY(toEp, board)], env, geoms);
          if (d) return d;
        }
      }

      if (infoA.kind === "main" && infoB.kind === "main" && infoA.half === infoB.half) {
        const hitsHardBlock = (p0: [number, number], p1: [number, number]): boolean => {
          if (!extraBlocked) return false;
          let bestIy = 0, bestDy = Infinity;
          for (let iy = 0; iy < grid.ny; iy++) {
            const dy = Math.abs(grid.ys[iy] - p0[1]);
            if (dy < bestDy) { bestDy = dy; bestIy = iy; }
          }
          const xLo = Math.min(p0[0], p1[0]) + 1.0, xHi = Math.max(p0[0], p1[0]) - 1.0, off = bestIy * grid.nx;
          for (let ix = 0; ix < grid.nx; ix++) if (grid.xs[ix] >= xLo && grid.xs[ix] <= xHi && extraBlocked[off + ix]) return true;
          return false;
        };
        for (const s of starts) {
          const g = goals.find((x) => x.row === s.row);
          if (!g) continue;
          const p0 = endpointToXY(s, board), p1 = endpointToXY(g, board);
          if (hitsHardBlock(p0, p1)) continue;
          const d = snapBetween(s, g, [p0, p1], env, geoms);
          if (d && !d.usedDetour) return d;
        }
      }

      const found = astarRoute(grid, starts, goals, geoms, wireSep, extraSoft, extraBlocked);
      if (!found) return null;
      const snapped = snapBetween(found.from, found.to, found.polyline, env, geoms);
      if (snapped) return snapped;
      for (const s of starts.slice(0, 2)) {
        for (const g of goals.slice(0, 2)) {
          if (epKey(s) === epKey(found.from) && epKey(g) === epKey(found.to)) continue;
          const alt = astarRoute(grid, [s], [g], geoms, wireSep, extraSoft, extraBlocked);
          if (!alt) continue;
          const altSnap = snapBetween(alt.from, alt.to, alt.polyline, env, geoms);
          if (altSnap) return altSnap;
        }
      }
      return null;
    };

    const tryHopSplitOnLayer = (layer: 1 | 2, task: Task, extraSoft?: Float32Array, extraBlocked?: Uint8Array): CommittedEntry | null => {
      const pA = stripCenter(task.stripA, board), pB = stripCenter(task.stripB, board);
      const midX = 0.5 * (pA[0] + pB[0]), midY = 0.5 * (pA[1] + pB[1]);
      const freeHops: { strip: string; score: number }[] = [];
      for (let c = 1; c <= board.columns; c++) {
        for (const half of ["a-e", "f-j"] as const) {
          const hStrip = `col${c}:${half}`;
          if (owners.has(hStrip) || candidateEndpoints(layer, hStrip, [midX, midY]).length < 2) continue;
          const hc = stripCenter(hStrip, board);
          const d1 = Math.abs(hc[0] - pA[0]) + Math.abs(hc[1] - pA[1]);
          const d2 = Math.abs(hc[0] - pB[0]) + Math.abs(hc[1] - pB[1]);
          freeHops.push({ strip: hStrip, score: d1 + d2 + Math.hypot(hc[0] - midX, hc[1] - midY) * 0.5 });
        }
      }
      freeHops.sort((a, b) => a.score - b.score);
      for (const hop of freeHops.slice(0, 3)) {
        const leg1 = tryDirectOnLayer(layer, task.stripA, hop.strip, "signal", extraSoft, extraBlocked);
        if (!leg1) continue;
        const tmpEntry = directEntry({ ...task, id: `${task.id}_A` }, leg1, layer);
        commitOn(layer, tmpEntry);
        const leg2 = tryDirectOnLayer(layer, hop.strip, task.stripB, "signal", extraSoft, extraBlocked);
        ripUpFrom(layer, (layer === 1 ? committedL1 : committedL2).length - 1);
        if (leg2) {
          return {
            task,
            wires: [tmpEntry.wires[0], makeWireSpec(`${task.id}_B`, task.net, task.role, leg2.from, leg2.to, leg2.polyline, leg2.fillet, layer)],
            geoms: [tmpEntry.geoms[0], { name: `${task.id}_B`, samples: samplePath(leg2.pieces, 0.35) }],
            endpoints: [epKey(leg1.from), epKey(leg1.to), epKey(leg2.from), epKey(leg2.to)],
            hopStrip: hop.strip,
            detours: (leg1.usedDetour ? 1 : 0) + (leg2.usedDetour ? 1 : 0),
          };
        }
      }
      return null;
    };

    const commitDirect = (layer: 1 | 2, task: Task, d: DirectRoute) => commitOn(layer, directEntry(task, d, layer));

    while (queue.length > 0) {
      const task = queue.shift()!;
      const avoidL1 = buildPinAvoidanceMap(env, queue, task, occupied, [...allGeomsL1(), ...l2DropPointGeoms()]);
      const mustUseL2 = forceLayer2.has(task.id);

      const directL1 = mustUseL2 ? null : tryDirectOnLayer(1, task.stripA, task.stripB, task.kind, avoidL1.soft, avoidL1.hardBlock);
      const bloatedL1 = directL1 && task.kind === "signal" && directL1.totalLen > Math.max(task.estDist * 1.45 + 14, 62);
      if (directL1 && !bloatedL1) { commitDirect(1, task, directL1); continue; }

      const avoidL2 = buildPinAvoidanceMap(env, queue, task, occupied, [...allGeomsL2(), ...allGeomsL1()]);
      const directL2 = tryDirectOnLayer(2, task.stripA, task.stripB, task.kind, avoidL2.soft, avoidL2.hardBlock);
      if (directL2 && (!directL1 || directL2.totalLen <= directL1.totalLen)) { commitDirect(2, task, directL2); continue; }

      if (directL1) { commitDirect(1, task, directL1); continue; }

      const hopL2 = tryHopSplitOnLayer(2, task, avoidL2.soft, avoidL2.hardBlock);
      if (hopL2) { commitOn(2, hopL2); continue; }
      const hopL1 = mustUseL2 ? null : tryHopSplitOnLayer(1, task, avoidL1.soft, avoidL1.hardBlock);
      if (hopL1) { commitOn(1, hopL1); continue; }

      const startsL2 = candidateEndpoints(2, task.stripA, stripCenter(task.stripB, board));
      const goalsL2 = candidateEndpoints(2, task.stripB, stripCenter(task.stripA, board));
      if ((!startsL2.length || !goalsL2.length) && l1RipsToL2 < maxL1RipsToL2 && committedL1.length > 0) {
        const starved: string[] = [];
        if (!startsL2.length) starved.push(task.stripA);
        if (!goalsL2.length) starved.push(task.stripB);
        const holes = starved.flatMap((st) => stripCandidateEndpoints(st, board, occupied, obstacles, stripCenter(st, board)).map((ep) => endpointToXY(ep, board)));
        let bestIdx = -1, bestHits = 0;
        const r2 = (wireSep + 0.1) ** 2;
        for (let ci = 0; ci < committedL1.length; ci++) {
          const c = committedL1[ci];
          if (c.task.kind === "rail_drop") continue;
          let hits = 0;
          for (const g of c.geoms) for (const [hx, hy] of holes) if (g.samples.some((p) => (p[0] - hx) ** 2 + (p[1] - hy) ** 2 < r2)) hits++;
          if (hits > bestHits) { bestHits = hits; bestIdx = ci; }
        }
        if (bestIdx >= 0) {
          const movedTask = ripUpFrom(1, bestIdx);
          forceLayer2.add(movedTask.id);
          l1RipsToL2++;
          queue.unshift(task, movedTask);
          continue;
        }
      }

      if (ripUpsL2 < maxRipUpsL2 && committedL2.length > 0 && startsL2.length && goalsL2.length) {
        const ideal = astarRoute(grid, startsL2, goalsL2, [], wireSep);
        const idealSamples = ideal ? samplePath(buildFilletedPath(ideal.polyline, Math.max(kit.min_bend_radius_mm, 2.4)).pieces, 0.5) : [];
        const hitRad2 = (wireSep + 1.6) ** 2;
        const blockerScores: { idx: number; hits: number }[] = [];
        for (let ci = 0; ci < committedL2.length; ci++) {
          const c = committedL2[ci];
          if ((ripCountsL2.get(c.task.id) ?? 0) >= 2) continue;
          let hits = 0;
          for (const g of c.geoms) for (const p of g.samples) if (idealSamples.some((ip) => (p[0] - ip[0]) ** 2 + (p[1] - ip[1]) ** 2 < hitRad2)) hits++;
          if (hits > 0) blockerScores.push({ idx: ci, hits });
        }
        blockerScores.sort((a, b) => b.hits - a.hits);
        if (blockerScores.length > 0) {
          const toRip = blockerScores.slice(0, Math.min(2, blockerScores.length)).map((b) => b.idx).sort((a, b) => b - a);
          const rippedTasks: Task[] = [];
          for (const idx of toRip) {
            const rt = ripUpFrom(2, idx);
            ripCountsL2.set(rt.id, (ripCountsL2.get(rt.id) ?? 0) + 1);
            rippedTasks.push(rt);
          }
          ripUpsL2++;
          queue.unshift(task, ...rippedTasks);
          continue;
        }
      }

      unroutedAll.push(task);
    }

    const l1WiresOut = committedL1.flatMap((c) => c.wires.map((w) => ({ ...w, layer: 1 as const })));
    const l2WiresOut = committedL2.flatMap((c) => c.wires.map((w) => ({ ...w, layer: 2 as const })));
    const wiresOut = [...l1WiresOut, ...l2WiresOut];
    const allCommitted = [...committedL1, ...committedL2];
    bestResult = scoreAttempt(spec, opts, t0, bestResult, orderings.length + stratIdx + 1, allCommitted, wiresOut, l2WiresOut.length, unroutedAll);
    if (bestResult.ok) return bestResult;
  }

  return bestResult;
}
