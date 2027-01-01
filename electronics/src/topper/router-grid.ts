// Autorouter obstacles, half-pitch routing grid, candidate endpoints, A* planar search, and netlist task decomposition.

import { checkTopper } from "./check.ts";
import { colToX, endpointToStrip, endpointToXY, epKey, isValidRailColumn, railToY, rowToY, samplePath, simplifyPolyline, stripCenter, stripInfo } from "./geometry.ts";
import { inferRole } from "./presets.ts";
import { ALL_ROWS, BOT_ROWS, TOP_ROWS, type BreadboardSpec, type CheckTopperOptions, type GridEndpoint, type JumperKit, type MainRow, type PathPiece, type RailId, type RouteTopperResult, type TopperSpec, type WireSpec } from "./types.ts";

export interface ObstacleBox {
  name: string;
  x0: number;
  x1: number;
  y0: number;
  y1: number;
  under_module?: boolean;
}

/** True when (x, y) lies within `pad` of an obstacle a wire may not cross (the space under a module it may). */
const hitsObstacle = (x: number, y: number, obstacles: ObstacleBox[], pad: number) =>
  obstacles.some((o) => !o.under_module && x >= o.x0 - pad && x <= o.x1 + pad && y >= o.y0 - pad && y <= o.y1 + pad);

export interface RoutedWireGeom {
  name: string;
  samples: [number, number][];
}

export interface Task {
  id: string;
  net: string;
  role: string;
  stripA: string;
  stripB: string;
  kind: "rail_drop" | "rail_bridge" | "signal";
  estDist: number;
}

export interface Grid {
  xs: number[];
  ys: number[];
  nx: number;
  ny: number;
  board: BreadboardSpec;
  blocked: Uint8Array;
  softCost: Float32Array;
}

export interface CommittedEntry {
  task: Task;
  wires: WireSpec[];
  geoms: RoutedWireGeom[];
  endpoints: string[];
  hopStrip?: string;
  detours: number;
}

export interface RouterEnv {
  spec: TopperSpec;
  kit: JumperKit;
  board: BreadboardSpec;
  skirtWall: number;
  channelHW: number;
  wireSep: number;
  obstacles: ObstacleBox[];
  baseOccupied: Set<string>;
  baseOwners: Map<string, string>;
  grid: Grid;
  baseTasks: Task[];
  orderings: ((a: Task, b: Task) => number)[];
}

export function buildObstacles(spec: TopperSpec, board: BreadboardSpec): {
  obstacles: ObstacleBox[];
  occupiedHoles: Set<string>;
  stripOwner: Map<string, string>;
  pinStrip: Map<string, string>;
} {
  const obstacles: ObstacleBox[] = [];
  const occupiedHoles = new Set<string>();
  const stripOwner = new Map<string, string>();
  const pinStrip = new Map<string, string>();

  const claimStrip = (strip: string, net?: string) => {
    const cur = stripOwner.get(strip);
    if (net) {
      if (!cur || cur === "RESERVED") stripOwner.set(strip, net);
    } else if (!cur) {
      stripOwner.set(strip, "RESERVED");
    }
  };

  for (const mod of spec.modules ?? []) {
    const cMin = Math.min(mod.window.col_start, mod.window.col_end);
    const cMax = Math.max(mod.window.col_start, mod.window.col_end);
    const y0 = Math.min(rowToY(mod.window.row_start, board), rowToY(mod.window.row_end, board));
    const y1 = Math.max(rowToY(mod.window.row_start, board), rowToY(mod.window.row_end, board));
    const x0 = colToX(cMin, board);
    const x1 = colToX(cMax, board);

    for (const p of mod.pins) {
      const ep: GridEndpoint = { col: p.col, row: p.row };
      occupiedHoles.add(epKey(ep));
      const st = endpointToStrip(ep);
      pinStrip.set(`${mod.name}.${p.name}`, st);
      claimStrip(st, p.net);
    }
    const rowLo = mod.window.row_start <= mod.window.row_end ? mod.window.row_start : mod.window.row_end;
    const rowHi = mod.window.row_start <= mod.window.row_end ? mod.window.row_end : mod.window.row_start;
    const touchesBot = rowLo <= "e";
    const touchesTop = rowHi >= "f";
    for (let c = cMin; c <= cMax; c++) {
      if (touchesBot) { occupiedHoles.add(epKey({ col: c, row: rowLo })); claimStrip(`col${c}:a-e`, undefined); }
      if (touchesTop) { occupiedHoles.add(epKey({ col: c, row: rowHi })); claimStrip(`col${c}:f-j`, undefined); }
    }

    if (y1 - y0 >= 16.0) {
      obstacles.push({ name: `${mod.name}-hdr-bot`, x0: x0 - 1.0, x1: x1 + 1.0, y0: y0 - 0.95, y1: y0 + 0.95 });
      obstacles.push({ name: `${mod.name}-hdr-top`, x0: x0 - 1.0, x1: x1 + 1.0, y0: y1 - 0.95, y1: y1 + 0.95 });
      for (const p of mod.pins) {
        if (p.row !== mod.window.row_start && p.row !== mod.window.row_end) {
          const [px, py] = endpointToXY({ col: p.col, row: p.row }, board);
          obstacles.push({ name: `${mod.name}.${p.name}`, x0: px - 0.95, x1: px + 0.95, y0: py - 0.95, y1: py + 0.95 });
        }
      }
      obstacles.push({ name: `${mod.name}-interior`, x0: x0 - 1.0, x1: x1 + 1.0, y0: y0 + 1.4, y1: y1 - 1.4, under_module: true });
    } else {
      const padX = Math.min(mod.window.pad_x_mm ?? 1.4, 1.35);
      const padY = Math.min(mod.window.pad_y_mm ?? 1.4, 1.25);
      obstacles.push({ name: mod.name, x0: x0 - padX, x1: x1 + padX, y0: y0 - padY, y1: y1 + padY });
    }
  }

  for (const conn of spec.connectors ?? []) {
    const pts = conn.pins.map((p) => {
      occupiedHoles.add(epKey(p.at));
      const st = endpointToStrip(p.at);
      pinStrip.set(`${conn.name}.${p.name}`, st);
      claimStrip(st, p.net);
      return endpointToXY(p.at, board);
    });
    const xs = pts.map((p) => p[0]), ys = pts.map((p) => p[1]);
    const cx = 0.5 * (Math.min(...xs) + Math.max(...xs)), cy = 0.5 * (Math.min(...ys) + Math.max(...ys));
    const sw = conn.slot_w_mm ?? Math.max(...xs) - Math.min(...xs) + 3.2;
    const sh = conn.slot_h_mm ?? Math.max(...ys) - Math.min(...ys) + 3.2;
    obstacles.push({ name: conn.name, x0: cx - sw * 0.5, x1: cx + sw * 0.5, y0: cy - sh * 0.5, y1: cy + sh * 0.5 });
  }

  for (const pas of spec.passives ?? []) {
    if (pas.kind === "electrolytic-cap" && pas.pos && pas.neg) {
      occupiedHoles.add(epKey(pas.pos));
      occupiedHoles.add(epKey(pas.neg));
      const posStrip = endpointToStrip(pas.pos), negStrip = endpointToStrip(pas.neg);
      pinStrip.set(`${pas.name}.pos`, posStrip);
      pinStrip.set(`${pas.name}.neg`, negStrip);
      claimStrip(posStrip, undefined);
      claimStrip(negStrip, undefined);
      const pPos = endpointToXY(pas.pos, board), pNeg = endpointToXY(pas.neg, board);
      const r = 0.5 * (pas.pocket_dia_mm ?? (pas.dia_mm ?? 8.0) + 1.0);
      const cx = 0.5 * (pPos[0] + pNeg[0]), cy = 0.5 * (pPos[1] + pNeg[1]);
      obstacles.push({ name: pas.name, x0: cx - r, x1: cx + r, y0: cy - r, y1: cy + r });
    } else if (pas.kind === "upright-resistor" && pas.body_at && pas.lead_at) {
      occupiedHoles.add(epKey(pas.body_at));
      occupiedHoles.add(epKey(pas.lead_at));
      const bStrip = endpointToStrip(pas.body_at), lStrip = endpointToStrip(pas.lead_at);
      pinStrip.set(`${pas.name}.1`, bStrip);
      pinStrip.set(`${pas.name}.2`, lStrip);
      claimStrip(bStrip, undefined);
      claimStrip(lStrip, undefined);
      const pb = endpointToXY(pas.body_at, board), pl = endpointToXY(pas.lead_at, board);
      obstacles.push({ name: pas.name, x0: Math.min(pb[0], pl[0]) - 1.3, x1: Math.max(pb[0], pl[0]) + 1.3, y0: Math.min(pb[1], pl[1]) - 1.3, y1: Math.max(pb[1], pl[1]) + 1.3 });
    }
  }

  for (const [netName, pins] of Object.entries(spec.nets)) {
    for (const p of pins) {
      const st = pinStrip.get(p) ?? (p.startsWith("col") || p.startsWith("rail:") ? p : undefined);
      if (st) claimStrip(st, netName);
    }
  }

  return { obstacles, occupiedHoles, stripOwner, pinStrip };
}

export function buildRoutingGrid(board: BreadboardSpec, obstacles: ObstacleBox[], channelHW: number, skirtWall: number): Grid {
  const marginX = board.length_mm * 0.5 + skirtWall - channelHW - 0.9;
  const marginY = board.width_mm * 0.5 + skirtWall - channelHW - 0.9;

  const xSet: number[] = [];
  const x0 = colToX(1, board), xEnd = colToX(board.columns, board);
  if (x0 - 2.54 >= -marginX) xSet.push(Number((x0 - 2.54).toFixed(2)));
  for (let i = 0; i <= (board.columns - 1) * 2; i++) xSet.push(Number((x0 + i * (board.pitch_mm * 0.5)).toFixed(2)));
  if (xEnd + 2.54 <= marginX) xSet.push(Number((xEnd + 2.54).toFixed(2)));
  const xs = [...new Set(xSet)].filter((x) => Math.abs(x) <= marginX + 0.01).sort((a, b) => a - b);

  const yRaw: number[] = ALL_ROWS.map((r) => rowToY(r, board));
  for (const [a, b] of [["a", "b"], ["b", "c"], ["c", "d"], ["d", "e"], ["f", "g"], ["g", "h"], ["h", "i"], ["i", "j"]] as [MainRow, MainRow][]) {
    yRaw.push(0.5 * (rowToY(a, board) + rowToY(b, board)));
  }
  yRaw.push(-1.8, 0.0, 1.8);
  const rowJ = rowToY("j", board);
  if (board.rail_groups > 0) {
    const innerRail = 5.5 * board.pitch_mm + board.rail_gap_mm;
    const outerRail = innerRail + board.rail_pitch_mm;
    const gap = innerRail - rowJ;
    if (gap >= 5.5) {
      yRaw.push(rowJ + gap * 0.28, rowJ + gap * 0.5, rowJ + gap * 0.72);
      yRaw.push(-(rowJ + gap * 0.28), -(rowJ + gap * 0.5), -(rowJ + gap * 0.72));
    } else if (gap >= 3.2) {
      yRaw.push(rowJ + gap * 0.5, -(rowJ + gap * 0.5));
    }
    yRaw.push(innerRail, outerRail, -innerRail, -outerRail);
    const outerBypass = Math.min(outerRail + 2.95, marginY - 0.1);
    if (outerBypass >= outerRail + 2.25 && outerBypass <= marginY) yRaw.push(outerBypass, -outerBypass);
  } else if (rowJ + 2.54 <= marginY) {
    yRaw.push(rowJ + 2.54, -(rowJ + 2.54));
  }
  const ys = [...new Set(yRaw.map((y) => Number(y.toFixed(2))))]
    .filter((y) => Math.abs(y) <= marginY + 0.01)
    .sort((a, b) => a - b);

  const nx = xs.length, ny = ys.length;
  const blocked = new Uint8Array(nx * ny);
  const softCost = new Float32Array(nx * ny);
  const pad = channelHW + 0.12;
  const innerR = 5.5 * board.pitch_mm + board.rail_gap_mm;
  const outerR = innerR + board.rail_pitch_mm;
  for (let iy = 0; iy < ny; iy++) {
    const y = ys[iy];
    for (let ix = 0; ix < nx; ix++) {
      const x = xs[ix], idx = iy * nx + ix;
      for (const ob of obstacles) {
        if (ob.under_module) {
          if (x >= ob.x0 && x <= ob.x1 && y >= ob.y0 && y <= ob.y1) softCost[idx] += 0.15;
        } else if (x >= ob.x0 - pad && x <= ob.x1 + pad && y >= ob.y0 - pad && y <= ob.y1 + pad) {
          blocked[idx] = 1;
          break;
        }
      }
      if (Math.abs(y) > board.width_mm * 0.5 - 2.0) softCost[idx] += 0.18;
      if (board.rail_groups > 0 && (Math.abs(Math.abs(y) - innerR) < 0.8 || Math.abs(Math.abs(y) - outerR) < 0.8)) {
        softCost[idx] += 0.45;
      }
    }
  }
  return { xs, ys, nx, ny, board, blocked, softCost };
}

function nearestIndex(arr: number[], val: number): number {
  let best = 0, bestD = Infinity;
  for (let i = 0; i < arr.length; i++) {
    const d = Math.abs(arr[i] - val);
    if (d < bestD) { bestD = d; best = i; }
  }
  return best;
}

export function stripCandidateEndpoints(
  strip: string,
  board: BreadboardSpec,
  occupiedHoles: Set<string>,
  obstacles: ObstacleBox[],
  targetXY: [number, number],
): GridEndpoint[] {
  const info = stripInfo(strip);
  const out: GridEndpoint[] = [];
  const margin = info.kind === "main" ? 0.5 : 0.8;
  const pushIfFree = (ep: GridEndpoint) => {
    if (occupiedHoles.has(epKey(ep))) return;
    const [x, y] = endpointToXY(ep, board);
    if (!hitsObstacle(x, y, obstacles, margin)) out.push(ep);
  };
  if (info.kind === "main") {
    for (const r of info.half === "bot" ? BOT_ROWS : TOP_ROWS) pushIfFree({ col: info.col, row: r });
  } else {
    for (let c = 1; c <= board.columns; c++) if (isValidRailColumn(c, board)) pushIfFree({ col: c, rail: info.rail });
  }
  out.sort((a, b) => {
    const pa = endpointToXY(a, board), pb = endpointToXY(b, board);
    return Math.hypot(pa[0] - targetXY[0], pa[1] - targetXY[1]) - Math.hypot(pb[0] - targetXY[0], pb[1] - targetXY[1]);
  });
  return out;
}

/**
 * Each wire's samples in square cells 1.5 sep wide, by wire and separation (built once: a wire's
 * samples never change). A sample within sep of a point lies in the point's cell or a neighbour.
 */
const sampleCells = new WeakMap<RoutedWireGeom, Map<number, Map<number, number[]>>>();
const cellKey = (i: number, j: number) => (i + 32768) * 65536 + (j + 32768);
function cellsOf(w: RoutedWireGeom, size: number): Map<number, number[]> {
  let bySize = sampleCells.get(w);
  if (!bySize) sampleCells.set(w, (bySize = new Map()));
  let cells = bySize.get(size);
  if (!cells) {
    bySize.set(size, (cells = new Map()));
    for (const [x, y] of w.samples) {
      const k = cellKey(Math.floor(x / size), Math.floor(y / size));
      const c = cells.get(k);
      if (c) c.push(x, y); else cells.set(k, [x, y]);
    }
  }
  return cells;
}

function pointClearOfWires(x: number, y: number, routed: RoutedWireGeom[], sep: number): boolean {
  const sep2 = sep * sep, size = sep * 1.5;
  const ci = Math.floor(x / size), cj = Math.floor(y / size);
  for (const w of routed) {
    const cells = cellsOf(w, size);
    for (let i = ci - 1; i <= ci + 1; i++) {
      for (let j = cj - 1; j <= cj + 1; j++) {
        const c = cells.get(cellKey(i, j));
        if (!c) continue;
        for (let k = 0; k < c.length; k += 2) {
          const dx = c[k] - x, dy = c[k + 1] - y;
          if (dx * dx + dy * dy < sep2) return false;
        }
      }
    }
  }
  return true;
}

export function pathClearOfWiresAndObs(
  pieces: PathPiece[],
  routed: RoutedWireGeom[],
  obstacles: ObstacleBox[],
  board: BreadboardSpec,
  channelHW: number,
  skirtWall: number,
  wireSep: number,
): boolean {
  const samples = samplePath(pieces, 0.35);
  const maxX = board.length_mm * 0.5 + skirtWall - channelHW - 0.6;
  const maxY = board.width_mm * 0.5 + skirtWall - channelHW - 0.6;
  const obsPad = Math.max(0.55, channelHW - 0.08);
  for (let idx = 0; idx < samples.length; idx++) {
    const [sx, sy] = samples[idx];
    if (Math.abs(sx) > maxX || Math.abs(sy) > maxY) return false;
    if (!pointClearOfWires(sx, sy, routed, wireSep)) return false;
    if (idx > 1 && idx < samples.length - 2 && hitsObstacle(sx, sy, obstacles, obsPad)) return false;
  }
  return true;
}

// A* retries change the terminals and the set of committed wires. Each
// unchanged wire still blocks exactly the same grid cells at a given pitch.
const blockedCells = new WeakMap<RoutedWireGeom, { grid: Grid; sep: number; indices: number[] }>();
function blockedByWire(grid: Grid, w: RoutedWireGeom, sep: number) {
  const saved = blockedCells.get(w);
  if (saved?.grid === grid && saved.sep === sep) return saved.indices;
  const { nx, ny, xs, ys } = grid;
  const indices = new Set<number>(), sep2 = sep * sep;
  for (const [px, py] of w.samples) {
    for (let iy = 0; iy < ny; iy++) {
      const dy = ys[iy] - py;
      if (dy < -sep) continue;
      if (dy > sep) break;
      const dy2 = dy * dy, rowOff = iy * nx;
      for (let ix = 0; ix < nx; ix++) {
        const dx = xs[ix] - px;
        if (dx < -sep) continue;
        if (dx > sep) break;
        if (dx * dx + dy2 < sep2) indices.add(rowOff + ix);
      }
    }
  }
  const result = { grid, sep, indices: [...indices] };
  blockedCells.set(w, result);
  return result.indices;
}

/** Orthogonal A* with turn penalty, multi-source to multi-target over valid strip holes. */
export function astarRoute(
  grid: Grid,
  starts: GridEndpoint[],
  goals: GridEndpoint[],
  routed: RoutedWireGeom[],
  wireSep: number,
  extraSoft?: Float32Array,
  extraBlocked?: Uint8Array,
): { from: GridEndpoint; to: GridEndpoint; polyline: [number, number][] } | null {
  const { xs, ys, nx, ny, board } = grid;
  if (!starts.length || !goals.length) return null;

  const dynBlocked = new Uint8Array(grid.blocked);
  if (extraBlocked) for (let i = 0; i < dynBlocked.length; i++) if (extraBlocked[i]) dynBlocked[i] = 1;
  const sep = wireSep + 0.04;
  for (const w of routed) {
    for (const index of blockedByWire(grid, w, sep)) dynBlocked[index] = 1;
  }

  const startCells = new Map<number, GridEndpoint>();
  for (const ep of starts) {
    const [px, py] = endpointToXY(ep, board);
    if (!pointClearOfWires(px, py, routed, wireSep)) continue;
    const cell = nearestIndex(ys, py) * nx + nearestIndex(xs, px);
    if (!startCells.has(cell)) startCells.set(cell, ep);
  }
  const goalCells = new Map<number, GridEndpoint>();
  const goalCoords: [number, number][] = [];
  for (const ep of goals) {
    const [px, py] = endpointToXY(ep, board);
    if (!pointClearOfWires(px, py, routed, wireSep)) continue;
    const ix = nearestIndex(xs, px), iy = nearestIndex(ys, py);
    const cell = iy * nx + ix;
    if (!goalCells.has(cell)) { goalCells.set(cell, ep); goalCoords.push([xs[ix], ys[iy]]); }
  }
  if (!startCells.size || !goalCells.size) return null;

  const totalStates = nx * ny * 5;
  const gScore = new Float32Array(totalStates).fill(1e18);
  const parentState = new Int32Array(totalStates).fill(-1);
  const closed = new Uint8Array(totalStates);

  const heapF: number[] = [], heapS: number[] = [];
  const push = (f: number, s: number) => {
    let i = heapF.length;
    heapF.push(f); heapS.push(s);
    while (i > 0) {
      const p = (i - 1) >> 1;
      if (heapF[p] <= heapF[i]) break;
      [heapF[p], heapF[i]] = [heapF[i], heapF[p]];
      [heapS[p], heapS[i]] = [heapS[i], heapS[p]];
      i = p;
    }
  };
  const pop = (): number => {
    const top = heapS[0], lastF = heapF.pop()!, lastS = heapS.pop()!;
    if (heapF.length > 0) {
      heapF[0] = lastF; heapS[0] = lastS;
      for (let i = 0, n = heapF.length;;) {
        const l = 2 * i + 1, r = l + 1;
        let sm = i;
        if (l < n && heapF[l] < heapF[sm]) sm = l;
        if (r < n && heapF[r] < heapF[sm]) sm = r;
        if (sm === i) break;
        [heapF[i], heapF[sm]] = [heapF[sm], heapF[i]];
        [heapS[i], heapS[sm]] = [heapS[sm], heapS[i]];
        i = sm;
      }
    }
    return top;
  };

  const heuristic = (ix: number, iy: number): number => {
    const x = xs[ix], y = ys[iy];
    let best = 1e9;
    for (const gc of goalCoords) { const d = Math.abs(x - gc[0]) + Math.abs(y - gc[1]); if (d < best) best = d; }
    return best;
  };

  for (const [cell] of startCells) {
    const st = cell * 5 + 4;
    gScore[st] = 0;
    push(heuristic(cell % nx, Math.floor(cell / nx)), st);
  }

  const DIRS: [number, number][] = [[1, 0], [-1, 0], [0, 1], [0, -1]];
  let goalState = -1;
  while (heapF.length > 0) {
    const st = pop();
    if (closed[st]) continue;
    closed[st] = 1;
    const cell = Math.floor(st / 5), dir = st % 5;
    if (goalCells.has(cell) && dir !== 4) { goalState = st; break; }
    const ix = cell % nx, iy = Math.floor(cell / nx), baseG = gScore[st];

    for (let nd = 0; nd < 4; nd++) {
      const nix = ix + DIRS[nd][0], niy = iy + DIRS[nd][1];
      if (nix < 0 || nix >= nx || niy < 0 || niy >= ny) continue;
      const ncell = niy * nx + nix;
      const isGoal = goalCells.has(ncell);
      if (!isGoal && dynBlocked[ncell]) continue;
      const stepDist = Math.abs(xs[nix] - xs[ix]) + Math.abs(ys[niy] - ys[iy]);
      if (stepDist > 1.8 && !pointClearOfWires(0.5 * (xs[ix] + xs[nix]), 0.5 * (ys[iy] + ys[niy]), routed, wireSep)) continue;
      const ng = baseG + stepDist + (dir !== 4 && dir !== nd ? 3.2 : 0) + (isGoal ? 0 : grid.softCost[ncell] + (extraSoft ? extraSoft[ncell] : 0));
      const nst = ncell * 5 + nd;
      if (ng < gScore[nst]) {
        gScore[nst] = ng;
        parentState[nst] = st;
        push(ng + heuristic(nix, niy), nst);
      }
    }
  }
  if (goalState < 0) return null;

  const cells: number[] = [];
  for (let cur = goalState; cur >= 0; cur = parentState[cur]) cells.push(Math.floor(cur / 5));
  cells.reverse();
  const fromEp = startCells.get(cells[0])!, toEp = goalCells.get(cells[cells.length - 1])!;
  const rawPts: [number, number][] = [endpointToXY(fromEp, board)];
  for (let i = 1; i < cells.length - 1; i++) rawPts.push([xs[cells[i] % nx], ys[Math.floor(cells[i] / nx)]]);
  rawPts.push(endpointToXY(toEp, board));
  return { from: fromEp, to: toEp, polyline: simplifyPolyline(rawPts) };
}

export function buildRoutingTasks(
  spec: TopperSpec,
  board: BreadboardSpec,
  pinStrip: Map<string, string>,
  stripOwner: Map<string, string>,
): Task[] {
  const tasks: Task[] = [];
  const railOwner = new Map<string, string>();
  for (const [st, owner] of stripOwner.entries()) {
    if (st.startsWith("rail:") && owner !== "RESERVED") railOwner.set(st, owner);
  }
  const canUseRail = (rail: string, netName: string) => { const cur = railOwner.get(rail); return !cur || cur === netName; };

  for (const [netName, pins] of Object.entries(spec.nets)) {
    const role = inferRole(netName);
    const strips = [...new Set(pins.map((p) => pinStrip.get(p) ?? (p.startsWith("col") || p.startsWith("rail:") ? p : undefined)).filter((s): s is string => Boolean(s)))];
    if (strips.length <= 1) continue;

    const railsInNet = strips.filter((s) => s.startsWith("rail:"));
    const mainStrips = strips.filter((s) => !s.startsWith("rail:"));
    const useRails = board.rail_groups > 0 && (railsInNet.length > 0 || (role === "gnd" && mainStrips.length >= 3));
    const onlyMinusRails = railsInNet.every((r) => r === "rail:top-" || r === "rail:bot-");

    if (useRails && role === "gnd" && onlyMinusRails) {
      const topMains = mainStrips.filter((s) => s.endsWith(":f-j"));
      const botMains = mainStrips.filter((s) => s.endsWith(":a-e"));
      const needTopRail = topMains.length > 0 || railsInNet.includes("rail:top-");
      const needBotRail = botMains.length > 0 || railsInNet.includes("rail:bot-");
      if ((!needTopRail || canUseRail("rail:top-", netName)) && (!needBotRail || canUseRail("rail:bot-", netName))) {
        if (needTopRail) railOwner.set("rail:top-", netName);
        if (needBotRail) railOwner.set("rail:bot-", netName);
        const topDist = Math.abs(railToY("top-", board) - rowToY("j", board));
        const botDist = Math.abs(railToY("bot-", board) - rowToY("a", board));
        for (const s of topMains) tasks.push({ id: `${netName}_${s.replace(":", "_")}`, net: netName, role, stripA: s, stripB: "rail:top-", kind: "rail_drop", estDist: topDist });
        for (const s of botMains) tasks.push({ id: `${netName}_${s.replace(":", "_")}`, net: netName, role, stripA: s, stripB: "rail:bot-", kind: "rail_drop", estDist: botDist });
        if (needTopRail && needBotRail) tasks.push({ id: `${netName}_BRIDGE`, net: netName, role, stripA: "rail:top-", stripB: "rail:bot-", kind: "rail_bridge", estDist: 45.0 });
        continue;
      }
    }

    if (useRails && railsInNet.length === 1) {
      const targetRail = railsInNet[0];
      const railY = railToY(targetRail.slice("rail:".length) as RailId, board);
      for (const s of mainStrips) {
        const info = stripInfo(s);
        const outerY = info.kind === "main" ? rowToY(info.half === "top" ? "j" : "a", board) : stripCenter(s, board)[1];
        tasks.push({ id: `${netName}_${s.replace(":", "_")}`, net: netName, role, stripA: s, stripB: targetRail, kind: "rail_drop", estDist: Math.abs(railY - outerY) });
      }
      continue;
    }

    const inTree = new Set<string>([strips[0]]);
    const remaining = new Set<string>(strips.slice(1));
    let edgeIdx = 0;
    while (remaining.size > 0) {
      let bestA = "", bestB = "", bestD = Infinity;
      for (const a of inTree) {
        const pa = stripCenter(a, board);
        for (const b of remaining) {
          const pb = stripCenter(b, board);
          const d = Math.hypot(pa[0] - pb[0], pa[1] - pb[1]);
          if (d < bestD) { bestD = d; bestA = a; bestB = b; }
        }
      }
      inTree.add(bestB);
      remaining.delete(bestB);
      edgeIdx += 1;
      tasks.push({ id: strips.length === 2 ? netName : `${netName}_${edgeIdx}`, net: netName, role, stripA: bestA, stripB: bestB, kind: "signal", estDist: bestD });
    }
  }
  return tasks;
}

export function buildPinAvoidanceMap(
  env: RouterEnv,
  pending: Task[],
  currentTask: Task,
  occupied: Set<string>,
  routed: RoutedWireGeom[],
): { soft: Float32Array; hardBlock: Uint8Array } {
  const { grid, board, obstacles, wireSep } = env;
  const soft = new Float32Array(grid.nx * grid.ny);
  const hardBlock = new Uint8Array(grid.nx * grid.ny);
  const keepStrips = new Set<string>();
  for (const t of pending) {
    if (t.id === currentTask.id) continue;
    if (t.stripA !== currentTask.stripA && t.stripA !== currentTask.stripB && !t.stripA.startsWith("rail:")) keepStrips.add(t.stripA);
    if (t.stripB !== currentTask.stripA && t.stripB !== currentTask.stripB && !t.stripB.startsWith("rail:")) keepStrips.add(t.stripB);
  }
  if (!keepStrips.size) return { soft, hardBlock };
  const rad2 = 1.65 * 1.65, hardRad2 = (wireSep + 0.05) ** 2;
  for (const st of keepStrips) {
    const info = stripInfo(st);
    if (info.kind !== "main") continue;
    const freeRows: MainRow[] = [];
    for (const r of info.half === "bot" ? BOT_ROWS : TOP_ROWS) {
      const ep: GridEndpoint = { col: info.col, row: r };
      if (occupied.has(epKey(ep))) continue;
      const [px, py] = endpointToXY(ep, board);
      if (hitsObstacle(px, py, obstacles, 0.5)) continue;
      if (!pointClearOfWires(px, py, routed, wireSep)) continue;
      freeRows.push(r);
    }
    if (freeRows.length === 1) {
      const [px, py] = endpointToXY({ col: info.col, row: freeRows[0] }, board);
      for (let iy = 0; iy < grid.ny; iy++) {
        const dy = grid.ys[iy] - py;
        if (dy * dy >= hardRad2) continue;
        const off = iy * grid.nx;
        for (let ix = 0; ix < grid.nx; ix++) if ((grid.xs[ix] - px) ** 2 + dy * dy < hardRad2) hardBlock[off + ix] = 1;
      }
      continue;
    }
    const penalty = freeRows.length === 2 ? 4.5 : 1.0;
    for (const r of freeRows) {
      const [px, py] = endpointToXY({ col: info.col, row: r }, board);
      for (let iy = 0; iy < grid.ny; iy++) {
        const dy = grid.ys[iy] - py;
        if (dy * dy >= rad2) continue;
        const off = iy * grid.nx;
        for (let ix = 0; ix < grid.nx; ix++) if ((grid.xs[ix] - px) ** 2 + dy * dy < rad2) soft[off + ix] += penalty;
      }
    }
  }
  return { soft, hardBlock };
}

export function makeWireSpec(
  name: string,
  net: string,
  role: string,
  from: GridEndpoint,
  to: GridEndpoint,
  poly: [number, number][],
  fillet: number,
  layer?: 1 | 2,
): WireSpec {
  const waypoints = poly.slice(1, -1).map(([x, y]) => ({ x: Number(x.toFixed(2)), y: Number(y.toFixed(2)) }));
  return {
    name, net, role,
    ...(layer ? { layer } : {}),
    from, to,
    ...(waypoints.length ? { waypoints, fillet_mm: Number(fillet.toFixed(2)) } : {}),
  };
}

export function epClearOfObs(ep: GridEndpoint, board: BreadboardSpec, obstacles: ObstacleBox[]): boolean {
  const [px, py] = endpointToXY(ep, board);
  return !hitsObstacle(px, py, obstacles, 0.2);
}

export function buildTaskOrderings(board: BreadboardSpec): ((a: Task, b: Task) => number)[] {
  const taskX = (t: Task) => Math.min(stripCenter(t.stripA, board)[0], stripCenter(t.stripB, board)[0]);
  const rankDropBridgeSig = (t: Task) => (t.kind === "rail_drop" ? 0 : t.kind === "rail_bridge" ? 1 : 2);
  const rankDropSigBridge = (t: Task) => (t.kind === "rail_drop" ? 0 : t.kind === "signal" ? 1 : 2);
  return [
    (a, b) => rankDropBridgeSig(a) - rankDropBridgeSig(b) || a.estDist - b.estDist || a.id.localeCompare(b.id),
    (a, b) => rankDropBridgeSig(a) - rankDropBridgeSig(b) || b.estDist - a.estDist || a.id.localeCompare(b.id),
    (a, b) => rankDropBridgeSig(a) - rankDropBridgeSig(b) || taskX(b) - taskX(a) || a.estDist - b.estDist,
    (a, b) => rankDropBridgeSig(a) - rankDropBridgeSig(b) || taskX(a) - taskX(b) || a.estDist - b.estDist,
    (a, b) => rankDropSigBridge(a) - rankDropSigBridge(b) || a.estDist - b.estDist || a.id.localeCompare(b.id),
  ];
}

export function scoreAttempt(
  spec: TopperSpec, opts: CheckTopperOptions, t0: number, best: RouteTopperResult | null,
  attempt: number, committed: CommittedEntry[], wires: WireSpec[], layer2: number, unrouted: Task[],
): RouteTopperResult {
  const routedSpec = { ...spec, wires };
  const check = checkTopper(routedSpec, opts);
  const candidate: RouteTopperResult = {
    ok: !unrouted.length && check.ok,
    passed: !unrouted.length && check.passed,
    routed_spec: routedSpec,
    check,
    router: {
      attempt,
      layers_used: layer2 ? 2 : 1,
      routed_wires: wires.length,
      layer1_wires: wires.length - layer2,
      layer2_wires: layer2,
      hop_splits: committed.filter((c) => c.hopStrip).length,
      kit_detours: committed.reduce((sum, c) => sum + c.detours, 0),
      elapsed_ms: Math.round((performance.now() - t0) * 10) / 10,
      ...(unrouted.length ? { unrouted: unrouted.map((u) => u.id) } : {}),
    },
  };
  const errors = (r: RouteTopperResult) => r.check.problems.filter((p) => p.severity === "error").length + (r.router.unrouted?.length ?? 0);
  return candidate.ok || !best || errors(candidate) < errors(best) ? candidate : best;
}
