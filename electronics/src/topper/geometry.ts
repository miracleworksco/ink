// Breadboard grid/rail coordinate math, strip helpers, and exact filleted 2D path geometry.

import { clamp } from "../geom.ts";
import { ROW_INDEX, type BreadboardSpec, type GridEndpoint, type MainRow, type OpeningRect, type PathPiece, type RailId, type WaypointSpec } from "./types.ts";

export function colToX(col: number, board: BreadboardSpec): number {
  return (col - 1 - 0.5 * (board.columns - 1)) * board.pitch_mm;
}

export function rowToY(row: MainRow, board: BreadboardSpec): number {
  const idx = ROW_INDEX[row];
  return idx < 5 ? -(1.5 + (4 - idx)) * board.pitch_mm : (1.5 + (idx - 5)) * board.pitch_mm;
}

export function railToY(rail: RailId, board: BreadboardSpec): number {
  const side = rail.startsWith("top") ? 1 : -1;
  const sign = rail.endsWith("+") ? "+" : "-";
  const outerSign = side > 0 ? board.rail_polarity.top_outer : board.rail_polarity.bot_outer;
  const outer = outerSign === sign ? 1 : 0;
  return side * (5.5 * board.pitch_mm + board.rail_gap_mm + outer * board.rail_pitch_mm);
}

/** Valid 1-based rail column numbers for grouped 5-hole power rails (skips 6, 12, 18, 24, ...). */
export function isValidRailColumn(col: number, board: BreadboardSpec): boolean {
  if (board.rail_groups <= 0) return false;
  const groupSpan = board.rail_group_size + 1;
  const maxCol = board.rail_groups * groupSpan - 1;
  if (col < 1 || col > maxCol) return false;
  return col % groupSpan !== 0;
}

export function endpointToXY(ep: GridEndpoint, board: BreadboardSpec): [number, number] {
  if (ep.rail) return [colToX(ep.col, board) + board.rail_x_offset_mm, railToY(ep.rail, board)];
  if (!ep.row) throw new Error(`endpoint at col ${ep.col} must specify row or rail`);
  return [colToX(ep.col, board), rowToY(ep.row, board)];
}

export function endpointToStrip(ep: GridEndpoint): string {
  if (ep.rail) return `rail:${ep.rail}`;
  if (!ep.row) throw new Error(`endpoint at col ${ep.col} must specify row or rail`);
  return ROW_INDEX[ep.row] < 5 ? `col${ep.col}:a-e` : `col${ep.col}:f-j`;
}

export function waypointToXY(wp: WaypointSpec, board: BreadboardSpec): [number, number] {
  if ("x" in wp && "y" in wp) return [wp.x, wp.y];
  return endpointToXY(wp as GridEndpoint, board);
}

export function epKey(ep: GridEndpoint): string {
  return ep.rail ? `r:${ep.rail}:${ep.col}` : `m:${ep.col}:${ep.row}`;
}

export function stripInfo(strip: string): { kind: "rail"; rail: RailId } | { kind: "main"; col: number; half: "bot" | "top" } {
  if (strip.startsWith("rail:")) return { kind: "rail", rail: strip.slice(5) as RailId };
  const m = strip.match(/^col(\d+):(a-e|f-j)$/);
  if (!m) throw new Error(`invalid breadboard strip "${strip}"`);
  return { kind: "main", col: Number(m[1]), half: m[2] === "a-e" ? "bot" : "top" };
}

export function stripCenter(strip: string, board: BreadboardSpec): [number, number] {
  const info = stripInfo(strip);
  if (info.kind === "rail") return [0, railToY(info.rail, board)];
  return [colToX(info.col, board), info.half === "bot" ? rowToY("c", board) : rowToY("h", board)];
}

export function computeLegHoleDims(
  ep: GridEndpoint,
  lengthErrorMm: number,
  channelWidth: number,
  board: BreadboardSpec,
): [number, number] {
  const hx = (ep.rail ? channelWidth + board.rail_x_slop_mm : channelWidth) + Math.min(0.6, Math.abs(lengthErrorMm));
  const hy = ep.rail ? channelWidth + 0.5 : channelWidth;
  return [hx, hy];
}

export function buildFilletedPath(pts: [number, number][], filletR: number): { pieces: PathPiece[]; minRadius: number | null; totalLength: number; bendsSummary: string } {
  const clean: [number, number][] = [];
  for (const p of pts) {
    const prev = clean[clean.length - 1];
    if (!prev || Math.hypot(p[0] - prev[0], p[1] - prev[1]) > 1e-4) clean.push(p);
  }
  if (clean.length < 2) return { pieces: [], minRadius: null, totalLength: 0, bendsSummary: "none" };
  if (clean.length === 2 || filletR <= 0.05) {
    const pieces: PathPiece[] = [];
    let total = 0;
    for (let i = 0; i < clean.length - 1; i++) {
      const [ax, ay] = clean[i], [bx, by] = clean[i + 1];
      const len = Math.hypot(bx - ax, by - ay);
      pieces.push({ kind: "line", ax, ay, bx, by, len });
      total += len;
    }
    return { pieces, minRadius: null, totalLength: total, bendsSummary: "straight" };
  }

  const n = clean.length;
  const trims: { t: number; r: number; cx: number; cy: number; a0: number; sweep: number; inPt: [number, number]; outPt: [number, number] }[] = [];
  const segLens: number[] = [];
  for (let i = 0; i < n - 1; i++) segLens.push(Math.hypot(clean[i + 1][0] - clean[i][0], clean[i + 1][1] - clean[i][1]));

  let minAchievedR: number | null = null;
  for (let i = 1; i < n - 1; i++) {
    const prev = clean[i - 1], curr = clean[i], next = clean[i + 1];
    const ux = (prev[0] - curr[0]) / segLens[i - 1], uy = (prev[1] - curr[1]) / segLens[i - 1];
    const vx = (next[0] - curr[0]) / segLens[i], vy = (next[1] - curr[1]) / segLens[i];
    const d = clamp(ux * vx + uy * vy, -1, 1);
    const cr = ux * vy - uy * vx;
    const interiorAngle = Math.acos(d);
    const turnAngle = Math.PI - interiorAngle;
    if (turnAngle < 1e-3 || Math.abs(cr) < 1e-5) {
      trims.push({ t: 0, r: 0, cx: curr[0], cy: curr[1], a0: 0, sweep: 0, inPt: curr, outPt: curr });
      continue;
    }
    const maxTrim = 0.48 * Math.min(segLens[i - 1], segLens[i]);
    const tanHalf = Math.tan(turnAngle * 0.5);
    let t = filletR * tanHalf, r = filletR;
    if (t > maxTrim) { t = maxTrim; r = t / tanHalf; }
    if (minAchievedR === null || r < minAchievedR) minAchievedR = r;
    const inPt: [number, number] = [curr[0] + ux * t, curr[1] + uy * t];
    const outPt: [number, number] = [curr[0] + vx * t, curr[1] + vy * t];
    const bx = ux + vx, by = uy + vy, bl = Math.hypot(bx, by);
    const distToCenter = r / Math.sin(interiorAngle * 0.5);
    const cx = curr[0] + (bx / bl) * distToCenter;
    const cy = curr[1] + (by / bl) * distToCenter;
    const a0 = Math.atan2(inPt[1] - cy, inPt[0] - cx);
    let sweep = Math.atan2(outPt[1] - cy, outPt[0] - cx) - a0;
    while (sweep > Math.PI) sweep -= 2 * Math.PI;
    while (sweep < -Math.PI) sweep += 2 * Math.PI;
    trims.push({ t, r, cx, cy, a0, sweep, inPt, outPt });
  }

  const pieces: PathPiece[] = [];
  let cursor = clean[0], total = 0;
  for (const tr of trims) {
    const d = Math.hypot(tr.inPt[0] - cursor[0], tr.inPt[1] - cursor[1]);
    if (d > 1e-4) {
      pieces.push({ kind: "line", ax: cursor[0], ay: cursor[1], bx: tr.inPt[0], by: tr.inPt[1], len: d });
      total += d;
    }
    if (tr.r > 1e-4 && Math.abs(tr.sweep) > 1e-4) {
      const arcLen = tr.r * Math.abs(tr.sweep);
      pieces.push({ kind: "arc", cx: tr.cx, cy: tr.cy, r: tr.r, a0: tr.a0, sweep: tr.sweep, len: arcLen });
      total += arcLen;
    }
    cursor = tr.outPt;
  }
  const tail = clean[n - 1];
  const dEnd = Math.hypot(tail[0] - cursor[0], tail[1] - cursor[1]);
  if (dEnd > 1e-4) {
    pieces.push({ kind: "line", ax: cursor[0], ay: cursor[1], bx: tail[0], by: tail[1], len: dEnd });
    total += dEnd;
  }

  // Written only when read: the kit-length search builds thousands of paths for their length alone.
  const bendsSummary = () => {
    const bendSteps: string[] = [];
    for (let i = 0; i < n - 1; i++) {
      const dx = clean[i + 1][0] - clean[i][0], dy = clean[i + 1][1] - clean[i][1];
      const dir = Math.abs(dx) >= Math.abs(dy) ? (dx >= 0 ? "right" : "left") : dy >= 0 ? "up" : "down";
      bendSteps.push(`${dir} ${Math.hypot(dx, dy).toFixed(1)} mm`);
    }
    return bendSteps.length <= 1 ? "straight" : `${bendSteps.join(" -> ")} (R${(minAchievedR ?? filletR).toFixed(1)} fillets)`;
  };
  return { pieces, minRadius: minAchievedR, totalLength: total, get bendsSummary() { return bendsSummary(); } };
}

export function samplePath(pieces: PathPiece[], step = 0.35): [number, number][] {
  const pts: [number, number][] = [];
  for (const p of pieces) {
    const n = Math.max(2, Math.ceil(p.len / step));
    for (let i = 0; i <= n; i++) {
      const u = i / n;
      if (p.kind === "line") pts.push([p.ax + (p.bx - p.ax) * u, p.ay + (p.by - p.ay) * u]);
      else { const a = p.a0 + p.sweep * u; pts.push([p.cx + p.r * Math.cos(a), p.cy + p.r * Math.sin(a)]); }
    }
  }
  return pts;
}

export function simplifyPolyline(pts: [number, number][]): [number, number][] {
  const dedup: [number, number][] = [];
  for (const p of pts) {
    const prev = dedup[dedup.length - 1];
    if (!prev || Math.hypot(p[0] - prev[0], p[1] - prev[1]) > 1e-3) dedup.push(p);
  }
  if (dedup.length <= 2) return dedup;
  const out: [number, number][] = [dedup[0]];
  for (let i = 1; i < dedup.length - 1; i++) {
    const a = out[out.length - 1], b = dedup[i], c = dedup[i + 1];
    const ux = b[0] - a[0], uy = b[1] - a[1], vx = c[0] - b[0], vy = c[1] - b[1];
    const den = Math.max(Math.hypot(ux, uy) * Math.hypot(vx, vy), 1e-9);
    if (Math.abs(ux * vy - uy * vx) / den > 1e-3 || (ux * vx + uy * vy) / den < 0) out.push(b);
  }
  out.push(dedup[dedup.length - 1]);
  return out;
}

export function distToOpening(px: number, py: number, op: OpeningRect): number {
  if (op.kind === "circle") return Math.hypot(px - op.cx, py - op.cy) - op.r;
  const dx = Math.abs(px - op.cx) - op.sx * 0.5;
  const dy = Math.abs(py - op.cy) - op.sy * 0.5;
  return Math.hypot(Math.max(dx, 0), Math.max(dy, 0)) + Math.min(Math.max(dx, dy), 0);
}
