// Automatic kit-aware single-layer & 2-layer breadboard topper autorouter entrypoint.

import { resolveAndCheckTopper } from "./check.ts";
import { readTopperSpec, writeTopperOutputs } from "./emit.ts";
import { buildFilletedPath, endpointToXY, epKey, isValidRailColumn, samplePath, stripCenter, stripInfo } from "./geometry.ts";
import { routeTwoLayerSpillover } from "./router-2layer.ts";
import { astarRoute, buildObstacles, buildPinAvoidanceMap, buildRoutingGrid, buildRoutingTasks, buildTaskOrderings, epClearOfObs, makeWireSpec, scoreAttempt, stripCandidateEndpoints, type CommittedEntry, type RoutedWireGeom, type RouterEnv, type Task } from "./router-grid.ts";
import { directEntry, kitTargetLengths, snapBetween, type DirectRoute } from "./router-snap.ts";
import type { CheckTopperOptions, GridEndpoint, MainRow, RouteTopperResult, TopperCheckResult, TopperSpec, WriteTopperOptions } from "./types.ts";

/** Each half's rows, outermost (nearest its rail) first. */
const OUTER_FIRST: Record<"top" | "bot", MainRow[]> = { top: ["j", "i", "h", "g", "f"], bot: ["a", "b", "c", "d", "e"] };

export function routeTopper(spec: TopperSpec, opts: CheckTopperOptions = {}): RouteTopperResult {
  const t0 = performance.now();
  const { check: baseCheck, kit, board } = resolveAndCheckTopper({ ...spec, wires: [] }, opts);
  const pl = baseCheck.plate;
  const channelHW = (kit.wire_diameter_mm + pl.channel_clearance_mm) * 0.5;
  const wireSep = kit.wire_diameter_mm + pl.channel_clearance_mm + 0.46;

  const { obstacles, occupiedHoles: baseOccupied, stripOwner: baseOwners, pinStrip } = buildObstacles(spec, board);
  const grid = buildRoutingGrid(board, obstacles, channelHW, pl.skirt_wall_mm);
  const baseTasks = buildRoutingTasks(spec, board, pinStrip, baseOwners);
  const orderings = buildTaskOrderings(board);
  const env: RouterEnv = { spec, kit, board, skirtWall: pl.skirt_wall_mm, channelHW, wireSep, obstacles, baseOccupied, baseOwners, grid, baseTasks, orderings };
  /** A straight run from hole `a` to hole `b`, snapped to a kit length. */
  const straight = (a: GridEndpoint, b: GridEndpoint, routed: RoutedWireGeom[]) => snapBetween(a, b, [endpointToXY(a, board), endpointToXY(b, board)], env, routed);

  const validSpecMaxLayers = spec.max_layers === 1 || spec.max_layers === 2 ? spec.max_layers : undefined;
  const effectiveMaxLayers: 1 | 2 = opts.maxLayers ?? validSpecMaxLayers ?? (spec.max_layers !== undefined ? 1 : 2);

  const railDropCols = new Set<string>();
  for (const t of baseTasks) {
    if (t.kind === "rail_drop") {
      const info = stripInfo(t.stripA);
      if (info.kind === "main") railDropCols.add(`${info.half}:${info.col}`);
    }
  }

  let bestResult: RouteTopperResult | null = null;

  for (let attempt = 0; attempt < orderings.length; attempt++) {
    const queue = [...baseTasks].sort(orderings[attempt]);
    const occupied = new Set(baseOccupied);
    const owners = new Map(baseOwners);
    const committed: CommittedEntry[] = [];
    let ripUps = 0;
    const maxRipUps = 16;
    const ripCounts = new Map<string, number>();

    const commitEntry = (entry: CommittedEntry) => {
      for (const ep of entry.endpoints) occupied.add(ep);
      if (entry.hopStrip) owners.set(entry.hopStrip, entry.task.net);
      committed.push(entry);
    };

    const ripUpEntry = (idx: number): Task => {
      const [removed] = committed.splice(idx, 1);
      for (const ep of removed.endpoints) occupied.delete(ep);
      if (removed.hopStrip) owners.delete(removed.hopStrip);
      return removed.task;
    };

    const allGeoms = (): RoutedWireGeom[] => committed.flatMap((c) => c.geoms);

    const tryDirect = (
      stripA: string,
      stripB: string,
      taskKind: Task["kind"],
      routedGeoms: RoutedWireGeom[],
      extraSoft?: Float32Array,
      allowPairFallback = true,
      protectedStrips?: Set<string>,
      extraBlocked?: Uint8Array,
    ): DirectRoute | null => {
      const centerA = stripCenter(stripA, board), centerB = stripCenter(stripB, board);
      const infoA = stripInfo(stripA), infoB = stripInfo(stripB);

      if (taskKind === "rail_drop" && infoA.kind === "main" && infoB.kind === "rail") {
        const neighborOrder = [infoA.col - 1, infoA.col + 1, infoA.col - 2, infoA.col + 2].filter((c) => isValidRailColumn(c, board));
        const halfStr = infoA.half === "top" ? "f-j" : "a-e";
        const colPenalty = (rc: number) => {
          let pen = 0;
          for (let c = Math.min(infoA.col, rc); c <= Math.max(infoA.col, rc); c++) {
            if (c === infoA.col) continue;
            if (railDropCols.has(`${infoA.half}:${c}`)) pen += 10;
            const owner = baseOwners.get(`col${c}:${halfStr}`);
            if (owner && owner !== "RESERVED") pen += 3;
          }
          return pen;
        };
        const railCols = [
          infoA.col,
          ...[...neighborOrder].sort((a, b) => colPenalty(a) - colPenalty(b) || Math.abs(a - infoA.col) - Math.abs(b - infoA.col)),
        ].filter((c) => isValidRailColumn(c, board));
        for (const r of OUTER_FIRST[infoA.half]) {
          const fromEp: GridEndpoint = { col: infoA.col, row: r };
          if (occupied.has(epKey(fromEp)) || !epClearOfObs(fromEp, board, obstacles)) continue;
          let bestDetour: DirectRoute | null = null;
          if (isValidRailColumn(infoA.col, board)) {
            const sameEp: GridEndpoint = { col: infoA.col, rail: infoB.rail };
            if (!occupied.has(epKey(sameEp)) && epClearOfObs(sameEp, board, obstacles)) {
              const p0 = endpointToXY(fromEp, board), p1 = endpointToXY(sameEp, board);
              const d = snapBetween(fromEp, sameEp, [p0, p1], env, routedGeoms);
              if (d) {
                if (!d.usedDetour || d.totalLen <= Math.hypot(p1[0] - p0[0], p1[1] - p0[1]) + 2.5) return d;
                bestDetour = d;
              }
            }
          }
          for (const rc of railCols) {
            if (rc === infoA.col) continue;
            const toEp: GridEndpoint = { col: rc, rail: infoB.rail };
            if (occupied.has(epKey(toEp)) || !epClearOfObs(toEp, board, obstacles)) continue;
            const d = straight(fromEp, toEp, routedGeoms);
            if (d) {
              if (!d.usedDetour) return d;
              if (!bestDetour || d.totalLen < bestDetour.totalLen) bestDetour = d;
            }
          }
          if (bestDetour) return bestDetour;
        }
      }

      if (taskKind === "rail_bridge" && infoA.kind === "rail" && infoB.kind === "rail") {
        const edgeCols = [2, 1, 3, 4, board.columns - 1, board.columns - 2].filter((c) => isValidRailColumn(c, board));
        for (const c of edgeCols) {
          const fromEp: GridEndpoint = { col: c, rail: infoA.rail }, toEp: GridEndpoint = { col: c, rail: infoB.rail };
          if (occupied.has(epKey(fromEp)) || occupied.has(epKey(toEp)) || !epClearOfObs(fromEp, board, obstacles) || !epClearOfObs(toEp, board, obstacles)) continue;
          const d = straight(fromEp, toEp, routedGeoms);
          if (d) return d;
        }
      }

      if (infoA.kind === "main" && infoB.kind === "main" && infoA.half === infoB.half) {
        const cLo = Math.min(infoA.col, infoB.col), cHi = Math.max(infoA.col, infoB.col);
        const rows = OUTER_FIRST[infoA.half];
        const halfStr = infoA.half === "top" ? "f-j" : "a-e";
        const rowHitsProtected = (r: MainRow): boolean => {
          if (!protectedStrips?.size) return false;
          for (let c = cLo + 1; c < cHi; c++) {
            if (protectedStrips.has(`col${c}:${halfStr}`) && !occupied.has(epKey({ col: c, row: r }))) return true;
          }
          return false;
        };
        for (const r of [...rows.filter((x) => !rowHitsProtected(x)), ...rows.filter(rowHitsProtected)]) {
          const fromEp: GridEndpoint = { col: infoA.col, row: r }, toEp: GridEndpoint = { col: infoB.col, row: r };
          if (occupied.has(epKey(fromEp)) || occupied.has(epKey(toEp)) || !epClearOfObs(fromEp, board, obstacles) || !epClearOfObs(toEp, board, obstacles)) continue;
          const d = straight(fromEp, toEp, routedGeoms);
          if (d && !d.usedDetour) return d;
        }
      }

      const starts = stripCandidateEndpoints(stripA, board, occupied, obstacles, centerB);
      const goals = stripCandidateEndpoints(stripB, board, occupied, obstacles, centerA);
      const found = astarRoute(grid, starts, goals, routedGeoms, wireSep, extraSoft, extraBlocked);
      if (!found) return null;
      const snapped = snapBetween(found.from, found.to, found.polyline, env, routedGeoms);
      if (snapped) return snapped;

      if (allowPairFallback && (starts.length > 1 || goals.length > 1)) {
        for (const s of starts.slice(0, 3)) {
          for (const g of goals.slice(0, 3)) {
            if (epKey(s) === epKey(found.from) && epKey(g) === epKey(found.to)) continue;
            const alt = astarRoute(grid, [s], [g], routedGeoms, wireSep, extraSoft, extraBlocked);
            if (!alt) continue;
            const altSnap = snapBetween(alt.from, alt.to, alt.polyline, env, routedGeoms);
            if (altSnap) return altSnap;
          }
        }
      }
      return null;
    };

    const tryHopSplit = (
      task: Task,
      routedGeoms: RoutedWireGeom[],
      extraSoft?: Float32Array,
      protectedStrips?: Set<string>,
      extraBlocked?: Uint8Array,
    ): CommittedEntry | null => {
      const pA = stripCenter(task.stripA, board), pB = stripCenter(task.stripB, board);
      const midX = 0.5 * (pA[0] + pB[0]), midY = 0.5 * (pA[1] + pB[1]);
      const kitLens = kitTargetLengths(kit);
      const kitGapCost = (d: number): number => {
        if (!kitLens.length) return 0;
        let best = 25.0;
        for (const K of kitLens) if (K + 0.6 >= d) { const slack = Math.max(0, K - d); if (slack < best) best = slack; }
        return best;
      };
      const freeHops: { strip: string; score: number }[] = [];
      for (let c = 1; c <= board.columns; c++) {
        for (const half of ["a-e", "f-j"] as const) {
          const hStrip = `col${c}:${half}`;
          if (owners.has(hStrip) || stripCandidateEndpoints(hStrip, board, occupied, obstacles, [midX, midY]).length < 2) continue;
          const hc = stripCenter(hStrip, board);
          const d1 = Math.abs(hc[0] - pA[0]) + Math.abs(hc[1] - pA[1]);
          const d2 = Math.abs(hc[0] - pB[0]) + Math.abs(hc[1] - pB[1]);
          freeHops.push({ strip: hStrip, score: (d1 + d2) * 0.6 + Math.hypot(hc[0] - midX, hc[1] - midY) * 0.4 + (kitGapCost(d1) + kitGapCost(d2)) * 1.4 });
        }
      }
      freeHops.sort((a, b) => a.score - b.score);

      for (const hop of freeHops.slice(0, 12)) {
        const leg1 = tryDirect(task.stripA, hop.strip, "signal", routedGeoms, extraSoft, false, protectedStrips, extraBlocked);
        if (!leg1) continue;
        const tmpGeom: RoutedWireGeom = { name: `${task.id}_A`, samples: samplePath(leg1.pieces, 0.35) };
        const k1 = epKey(leg1.from), k2 = epKey(leg1.to);
        occupied.add(k1); occupied.add(k2);
        const leg2 = tryDirect(hop.strip, task.stripB, "signal", [...routedGeoms, tmpGeom], extraSoft, false, protectedStrips, extraBlocked);
        occupied.delete(k1); occupied.delete(k2);
        if (leg2) {
          return {
            task,
            wires: [
              makeWireSpec(`${task.id}_A`, task.net, task.role, leg1.from, leg1.to, leg1.polyline, leg1.fillet),
              makeWireSpec(`${task.id}_B`, task.net, task.role, leg2.from, leg2.to, leg2.polyline, leg2.fillet),
            ],
            geoms: [tmpGeom, { name: `${task.id}_B`, samples: samplePath(leg2.pieces, 0.35) }],
            endpoints: [k1, k2, epKey(leg2.from), epKey(leg2.to)],
            hopStrip: hop.strip,
            detours: (leg1.usedDetour ? 1 : 0) + (leg2.usedDetour ? 1 : 0),
          };
        }
      }
      return null;
    };

    const commitDirect = (task: Task, d: DirectRoute) => commitEntry(directEntry(task, d));

    const unrouted: Task[] = [];
    while (queue.length > 0) {
      const task = queue.shift()!;
      const routedGeoms = allGeoms();
      const { soft: extraSoft, hardBlock } = buildPinAvoidanceMap(env, queue, task, occupied, routedGeoms);
      const protectedStrips = new Set<string>();
      for (const t of queue) {
        if (t.stripA !== task.stripA && t.stripA !== task.stripB && !t.stripA.startsWith("rail:")) protectedStrips.add(t.stripA);
        if (t.stripB !== task.stripA && t.stripB !== task.stripB && !t.stripB.startsWith("rail:")) protectedStrips.add(t.stripB);
      }

      const direct = tryDirect(task.stripA, task.stripB, task.kind, routedGeoms, extraSoft, true, protectedStrips, hardBlock);
      const bloatedDirect = direct && task.kind === "signal" && direct.totalLen > Math.max(task.estDist * 1.85 + 20, 88);
      if (direct && !bloatedDirect) { commitDirect(task, direct); continue; }

      const hopped = tryHopSplit(task, routedGeoms, extraSoft, protectedStrips, hardBlock);
      if (hopped && (!direct || hopped.geoms.reduce((s, g) => s + g.samples.length * 0.35, 0) < direct.totalLen * 0.92)) {
        commitEntry(hopped);
        continue;
      }
      if (direct) { commitDirect(task, direct); continue; }

      if (ripUps < maxRipUps && committed.length > 0) {
        const starts = stripCandidateEndpoints(task.stripA, board, baseOccupied, obstacles, stripCenter(task.stripB, board));
        const goals = stripCandidateEndpoints(task.stripB, board, baseOccupied, obstacles, stripCenter(task.stripA, board));
        const pinPts = [...starts, ...goals].map((ep) => endpointToXY(ep, board));
        const keepGeoms = committed.filter((c) => c.task.kind === "rail_drop" || (ripCounts.get(c.task.id) ?? 0) >= 2).flatMap((c) => c.geoms);
        const ideal = astarRoute(grid, starts, goals, keepGeoms, wireSep) ?? astarRoute(grid, starts, goals, [], wireSep);
        const idealSamples = ideal ? samplePath(buildFilletedPath(ideal.polyline, Math.max(kit.min_bend_radius_mm, 2.4)).pieces, 0.5) : [];
        const hitRad2 = (wireSep + 1.6) ** 2, pinRad2 = (wireSep + 0.6) ** 2;
        const blockerScores: { idx: number; hits: number }[] = [];
        for (let ci = 0; ci < committed.length; ci++) {
          const c = committed[ci];
          if (c.task.kind === "rail_drop" || (ripCounts.get(c.task.id) ?? 0) >= 2) continue;
          let hits = 0;
          for (const g of c.geoms) {
            for (const p of g.samples) {
              if (idealSamples.some((ip) => (p[0] - ip[0]) ** 2 + (p[1] - ip[1]) ** 2 < hitRad2)) hits += 1;
              if (pinPts.some((pp) => (p[0] - pp[0]) ** 2 + (p[1] - pp[1]) ** 2 < pinRad2)) hits += 6;
            }
          }
          if (hits > 0) blockerScores.push({ idx: ci, hits: hits * (c.task.kind === "signal" ? 10 : c.task.kind === "rail_bridge" ? 4 : 1) });
        }
        blockerScores.sort((a, b) => b.hits - a.hits);
        if (blockerScores.length > 0) {
          const toRip = blockerScores.slice(0, Math.min(2, blockerScores.length)).map((b) => b.idx).sort((a, b) => b - a);
          const rippedTasks: Task[] = [];
          for (const idx of toRip) {
            const rt = ripUpEntry(idx);
            ripCounts.set(rt.id, (ripCounts.get(rt.id) ?? 0) + 1);
            rippedTasks.push(rt);
          }
          ripUps += 1;
          queue.unshift(task, ...rippedTasks);
          continue;
        }
      }

      unrouted.push(task);
    }

    const wiresOut = committed.flatMap((c) => c.wires);
    bestResult = scoreAttempt(spec, opts, t0, bestResult, attempt + 1, committed, wiresOut, 0, unrouted);
    if (bestResult.ok) return bestResult;
  }

  if (effectiveMaxLayers === 2) {
    bestResult = routeTwoLayerSpillover(env, opts, t0, bestResult);
  }
  return bestResult!;
}

/** CLI helper for `ink pcb topper route SPEC.json`. */
export function runTopperRoute(specFile: string, opts: WriteTopperOptions = {}): TopperCheckResult {
  const { absSpec, spec } = readTopperSpec(specFile, opts.root);
  const routed = routeTopper(spec, opts);
  const { check, kit, board } = resolveAndCheckTopper(routed.routed_spec, opts);
  check.router = routed.router;
  if (!routed.ok) { check.ok = false; check.passed = false; }
  return writeTopperOutputs(routed.routed_spec, check, kit, board, absSpec, { ...opts, writeRoutedSpec: opts.write !== false });
}
