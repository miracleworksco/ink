// Where everything goes on the wiring sheet, in board millimetres: each part as seen from above
// (a module on headers as its real circuit board, by topper-pcb.ts), and every label's spot.

import { clamp } from "../geom.ts";
import { colToX, endpointToXY, rowToY } from "../topper/geometry.ts";
import { ALL_ROWS, type BreadboardSpec, type MainRow, type OpeningRect, type PathPiece, type TopperCheckResult, type TopperSpec } from "../topper/types.ts";
import { box, drawBoard, grow, hits, moduleKind, PAD_R, rect, textWidth, within, type Box, type HeaderPin, type Shape } from "../topper-pcb.ts";
import { BAND_HEX, formatOhms, namesOnlyPower, parseOhms, partName, powerWay, resistorBands, type Polarity, type Power } from "./names.ts";

export const distToBox = (x: number, y: number, b: Box) => Math.hypot(Math.max(b.x0 - x, 0, x - b.x1), Math.max(b.y0 - y, 0, y - b.y1));

/** Points along a wire's path every `step` mm, with the unit tangent and the arc length so far. */
function walk(pieces: PathPiece[], step: number): { x: number; y: number; tx: number; ty: number; s: number }[] {
  const out: { x: number; y: number; tx: number; ty: number; s: number }[] = [];
  let s0 = 0;
  for (const p of pieces) {
    const k = Math.max(1, Math.ceil(p.len / step));
    for (let i = 0; i <= k; i++) {
      const t = i / k;
      if (p.kind === "line") {
        const len = Math.hypot(p.bx - p.ax, p.by - p.ay) || 1;
        out.push({ x: p.ax + (p.bx - p.ax) * t, y: p.ay + (p.by - p.ay) * t, tx: (p.bx - p.ax) / len, ty: (p.by - p.ay) / len, s: s0 + p.len * t });
      } else {
        const a = p.a0 + p.sweep * t;
        const dir = Math.sign(p.sweep) || 1;
        out.push({ x: p.cx + p.r * Math.cos(a), y: p.cy + p.r * Math.sin(a), tx: -Math.sin(a) * dir, ty: Math.cos(a) * dir, s: s0 + p.len * t });
      }
    }
    s0 += p.len;
  }
  return out;
}

/** A wire's path as points every 0.3 mm: what labels and silkscreen keep clear of. */
export const wirePoints = (pieces: PathPiece[]) => walk(pieces, 0.3).map((p): [number, number] => [p.x, p.y]);

// ---------------------------------------------------------------- parts: what each one looks like from above

interface Pin { x: number; y: number; polarity?: Polarity; pad: number; /** Side of the square no label may enter (a board's gold pad is wider than its pin). */ keep?: number }

export interface Part {
  label: string;
  /** Everything the part covers, legs and ports included. */
  extent: Box;
  /** The part's circuit board, when it has one: its name is silkscreened on it, and a signal label may sit on it too if it is roomy. */
  pcb?: Box;
  /** The part shows what it is (a display's glass, a can stamped with its name): with no room on its board for its name, it goes without one. */
  selfEvident?: boolean;
  /** Areas of the part no label may cover. */
  solids: Box[];
  shapes: Shape[];
  pins: Pin[];
}

const boxOfOpening = (op: OpeningRect): Box => box(op.cx, op.cy, op.kind === "circle" ? op.r * 2 : op.sx, op.kind === "circle" ? op.r * 2 : op.sy);

export function buildParts(spec: TopperSpec, check: TopperCheckResult, board: BreadboardSpec, power: Power): Part[] {
  const P = board.pitch_mm;
  const openings = new Map(check.openings.map((op) => [op.name, op]));
  const parts: Part[] = [];
  // Every jumper of either layer, as points along it: a board's silkscreen is left off where one lies over it.
  const wirePts = check.wires.flatMap((w) => wirePoints(w.pieces));
  const wireR = check.kit.wire_diameter_mm / 2;

  for (const mod of spec.modules ?? []) {
    const op = openings.get(mod.name);
    if (!op) continue;
    const win = boxOfOpening(op);
    const kind = moduleKind(mod);
    const cols = [Math.min(mod.window.col_start, mod.window.col_end), Math.max(mod.window.col_start, mod.window.col_end)];
    const headerRows = [...new Set([mod.window.row_start, mod.window.row_end])];

    // Pins: both header rows (a button: its four legs), plus any pin the spec lists elsewhere.
    const netAt = new Map(mod.pins.map((p) => [`${p.col}${p.row}`, p.net]));
    const at = new Set<string>(mod.pins.map((p) => `${p.col}${p.row}`));
    for (const row of headerRows) {
      for (let c = cols[0]; c <= cols[1]; c++) if (kind !== "button" || c === cols[0] || c === cols[1]) at.add(`${c}${row}`);
    }
    const pins: Pin[] = [...at].map((key) => {
      const net = netAt.get(key);
      return { x: colToX(parseInt(key, 10), board), y: rowToY(key.at(-1) as MainRow, board), polarity: net ? power.polarity.get(net) : undefined, pad: 0.9 };
    });
    const label = partName(mod.name, mod.label);

    if (kind === "button") {
      // 6 mm tactile switch: stamped metal cover, four staked corners, round plunger, a leg to each hole.
      const side = Math.min(6, op.sx, op.sy);
      const body = box(op.cx, op.cy, side, side);
      const shapes: Shape[] = pins.map((p) => rect("tp-leg", { x0: p.x - 0.35, x1: p.x + 0.35, y0: Math.min(p.y, clamp(p.y, body.y0, body.y1)), y1: Math.max(p.y, clamp(p.y, body.y0, body.y1)) }));
      shapes.push(rect("tp-metal", body, 0.45));
      for (const sx of [-1, 1]) for (const sy of [-1, 1]) shapes.push({ t: "circle", cls: "tp-stake", x: op.cx + sx * (side / 2 - 0.85), y: op.cy + sy * (side / 2 - 0.85), r: 0.4 });
      shapes.push({ t: "circle", cls: "tp-plunger", x: op.cx, y: op.cy, r: side * 0.29 }, { t: "circle", cls: "tp-plunger-ring", x: op.cx, y: op.cy, r: side * 0.19 });
      const extent = pins.reduce((b, p) => ({ x0: Math.min(b.x0, p.x - 0.5), y0: Math.min(b.y0, p.y - 0.5), x1: Math.max(b.x1, p.x + 0.5), y1: Math.max(b.y1, p.y + 0.5) }), body);
      parts.push({ label, extent, solids: [extent], shapes, pins });
      continue;
    }

    // A board on headers. One header row: the board hangs off it toward the middle of the breadboard,
    // on to the rim of the next row of tie points it does not cover, and stands a little wider
    // than its header where its neighbours leave it the room (its mounting holes go there).
    const body = { ...win };
    if (headerRows.length === 1) {
      const others = check.openings.filter((o) => o.name !== mod.name).map(boxOfOpening);
      const toward = rowToY(headerRows[0], board) > 0 ? -1 : 1;
      let far = (toward < 0 ? win.y0 : win.y1) + toward * 1.5 * P;
      const beyond = ALL_ROWS.map((r) => rowToY(r, board)).filter((y) => (toward < 0 ? y < far : y > far));
      if (beyond.length) {
        const reach = toward < 0 ? Math.max(Math.max(...beyond) + 1, far - 2.2) : Math.min(Math.min(...beyond) - 1, far + 2.2);
        const more: Box = { x0: win.x0 - 1.4, x1: win.x1 + 1.4, y0: Math.min(far, reach), y1: Math.max(far, reach) };
        if ((reach - far) * toward > 0 && !others.some((o) => hits(more, grow(o, 0.4)))) far = reach;
      }
      if (toward < 0) body.y0 = far;
      else body.y1 = far;
      const beside = others.filter((o) => o.y0 < body.y1 && body.y0 < o.y1);
      body.x0 -= clamp(Math.min(...beside.filter((o) => o.x1 <= win.x0).map((o) => win.x0 - o.x1), Infinity) / 2 - 0.25, 0.6, 1.4);
      body.x1 += clamp(Math.min(...beside.filter((o) => o.x0 >= win.x1).map((o) => o.x0 - win.x1), Infinity) / 2 - 0.25, 0.6, 1.4);
    }
    const header: HeaderPin[] = [...at].map((key, i) => {
      const pin = mod.pins.find((p) => `${p.col}${p.row}` === key);
      return { x: pins[i].x, y: pins[i].y, name: pin?.name, net: pin?.net };
    });
    const art = drawBoard({
      mod, kind, label, body, pitch: P, pins: header,
      rows: headerRows.map((r) => rowToY(r, board)),
      dir: op.cx <= 0 ? -1 : 1,
      clear: (b) => !wirePts.some(([x, y]) => distToBox(x, y, b) < wireR),
    });
    for (const pin of pins) pin.keep = 2 * PAD_R + 0.15;
    parts.push({ label, extent: art.extent, pcb: body, selfEvident: art.selfEvident, solids: art.solids, shapes: art.shapes, pins });
  }

  for (const conn of spec.connectors ?? []) {
    // Dupont housing: black block, one cavity per pin.
    const op = openings.get(conn.name);
    const pts = conn.pins.map((p) => endpointToXY(p.at, board));
    if (!pts.length) continue;
    const xs = pts.map((p) => p[0]), ys = pts.map((p) => p[1]);
    let body: Box = { x0: Math.min(...xs) - P / 2 - 0.15, x1: Math.max(...xs) + P / 2 + 0.15, y0: Math.min(...ys) - P / 2 - 0.15, y1: Math.max(...ys) + P / 2 + 0.15 };
    if (op) {
      const o = boxOfOpening(op);
      body = { x0: Math.max(body.x0, o.x0), x1: Math.min(body.x1, o.x1), y0: Math.max(body.y0, o.y0), y1: Math.min(body.y1, o.y1) };
    }
    const shapes: Shape[] = [rect("tp-housing", body, 0.3), ...pts.map(([x, y]) => rect("tp-cavity", box(x, y, 1.5, 1.5), 0.15))];
    const pins: Pin[] = conn.pins.map((p, i) => ({ x: pts[i][0], y: pts[i][1], polarity: p.net ? power.polarity.get(p.net) : undefined, pad: 0.7 }));
    const posNet = conn.pins.map((p) => p.net).find((net) => net && power.polarity.get(net) === "pos");
    const label = posNet && namesOnlyPower(conn.name) ? [posNet, powerWay(conn.name, conn.label)].filter(Boolean).join(" ")
      // "FAN_OUT" is where the fan goes. Where the pin is a supply itself, which way it goes stays said.
      : partName(posNet ? conn.name : conn.name.replace(/_(?:OUT|IN)$/i, ""));
    parts.push({ label, extent: body, solids: [body], shapes, pins });
  }

  for (const pas of spec.passives ?? []) {
    const op = openings.get(pas.name);
    if (!op) continue;
    const text = `${pas.label ?? ""} ${pas.name}`;
    if (pas.kind === "electrolytic-cap" && pas.pos && pas.neg) {
      // Radial can from above: sleeve, scored aluminium top, the stripe on the − side.
      const r = (pas.dia_mm ?? op.r * 2 - 1) / 2;
      const [px, py] = endpointToXY(pas.pos, board), [nx, ny] = endpointToXY(pas.neg, board);
      const toNeg = Math.atan2(ny - op.cy, nx - op.cx);
      const shapes: Shape[] = [
        { t: "circle", cls: "tp-sleeve", x: op.cx, y: op.cy, r },
        { t: "arc", cls: "tp-stripe", x: op.cx, y: op.cy, r: r * 0.91, a0: toNeg - 0.62, a1: toNeg + 0.62, w: r * 0.18 },
        { t: "circle", cls: "tp-captop", x: op.cx, y: op.cy, r: r * 0.8 },
        ...[90, 210, 330].map((deg): Shape => ({ t: "line", cls: "tp-score", x0: op.cx, y0: op.cy, x1: op.cx + r * 0.52 * Math.cos((deg * Math.PI) / 180), y1: op.cy + r * 0.52 * Math.sin((deg * Math.PI) / 180), w: 0.14 })),
      ];
      const cap = /(\d+(?:\.\d+)?)\s*([uµnp])F/i.exec(text);
      const label = cap ? `${cap[1]} ${cap[2].toLowerCase() === "u" ? "µ" : cap[2].toLowerCase()}F` : partName(pas.name, pas.label);
      const body = box(op.cx, op.cy, r * 2, r * 2);
      parts.push({ label, extent: body, solids: [body], shapes, pins: [{ x: px, y: py, polarity: "pos", pad: 0 }, { x: nx, y: ny, polarity: "neg", pad: 0 }] });
    } else if (pas.kind === "upright-resistor") {
      // Beige body with its real bands: the spec's, else read off its value.
      const body = boxOfOpening(op);
      const ohms = parseOhms(text);
      const bands = pas.bands ?? (ohms === null ? null : resistorBands(ohms));
      const wide = op.sx >= op.sy;
      const len = wide ? op.sx : op.sy;
      const shapes: Shape[] = [rect("tp-res", body, Math.min(op.sx, op.sy) / 2)];
      (bands ?? []).forEach((color, i) => {
        const a = (wide ? body.x0 : body.y0) + len * [0.2, 0.36, 0.52, 0.74][i];
        const b: Box = wide ? { x0: a, x1: a + len * 0.1, y0: body.y0 + 0.1, y1: body.y1 - 0.1 } : { y0: a, y1: a + len * 0.1, x0: body.x0 + 0.1, x1: body.x1 - 0.1 };
        shapes.push(rect("tp-band", b, 0, BAND_HEX[color.toLowerCase()] ?? "#71717b"));
      });
      if (wide) shapes.push({ t: "line", cls: "tp-res-hi", x0: body.x0 + op.sy * 0.45, x1: body.x1 - op.sy * 0.45, y0: body.y1 - op.sy * 0.24, y1: body.y1 - op.sy * 0.24, w: op.sy * 0.12 });
      parts.push({ label: ohms === null ? partName(pas.name, pas.label) : formatOhms(ohms), extent: body, solids: [body], shapes, pins: [] });
    }
  }
  return parts;
}

// ---------------------------------------------------------------- label placement

const NAME_SIZE = 1.55; // mm
const SIGNAL_SIZE = 1.4;
/** Sizes a board's own name is silkscreened in, largest first. */
const SILK_NAME_SIZES = [1.55, 1.3, 1.1];

export interface Label { text: string; kind: "name" | "signal"; x: number; y: number; h: number; onPcb: boolean; box: Box }

export interface Scene {
  bounds: Box;
  trench: Box;
  /** Active wires: sample points, net, bounding box. */
  wires: { net: string; pts: [number, number][]; bb: Box; len: number; pieces: PathPiece[] }[];
  wireR: number;
  pins: Box[];
  solids: Box[];
  pcbs: { b: Box; roomy: boolean }[];
  holes: [number, number][];
  stripes: Box[];
  labels: Box[];
}

const HARD = 1000;

/**
 * What it costs to put a label in `b`: HARD for each thing it must not touch (a wire,
 * a pin, a part's detail, another label, the edge of a board), small costs for the
 * things it merely should not (holes it would hide, a rail stripe, a stranger's wire
 * close enough to be mistaken for its own).
 */
function labelCost(sc: Scene, b: Box, opt: { ownPcb?: Box; net?: string }, base = 0, beat = Infinity): { cost: number; onPcb: boolean } {
  // Every cost adds (none is negative): once base + cost is no less than beat (the cheapest spot so far) this one cannot win.
  let cost = 0;
  if (!within(b, sc.bounds)) cost += HARD;
  for (const w of sc.wires) {
    const reach = sc.wireR + 0.9;
    if (!hits(grow(b, reach), w.bb)) continue;
    let near = Infinity;
    for (const [x, y] of w.pts) if ((near = Math.min(near, distToBox(x, y, b))) < sc.wireR + 0.3) break;
    if (near < sc.wireR + 0.3) cost += HARD;
    else if (near < reach && opt.net !== undefined && w.net !== opt.net) cost += 2;
    if (!(base + cost < beat)) return { cost, onPcb: false };
  }
  for (const p of sc.pins) if (hits(grow(b, 0.2), p)) cost += HARD;
  for (const s of sc.solids) if (hits(grow(b, 0.25), s)) cost += HARD;
  for (const l of sc.labels) if (hits(grow(b, 0.4), l)) cost += HARD;
  if (!(base + cost < beat)) return { cost, onPcb: false };
  let onPcb = false;
  for (const pcb of sc.pcbs) {
    if (!hits(grow(b, 0.3), pcb.b)) continue;
    // On a board: wholly on it; a part's name only on its own, a signal only where it cannot pass for the part's name.
    if (within(b, grow(pcb.b, -0.35)) && (opt.net === undefined ? pcb.b === opt.ownPcb : pcb.roomy)) onPcb = true;
    else cost += HARD;
  }
  if (!onPcb) {
    const k = grow(b, 0.75 + 0.2);
    for (const [x, y] of sc.holes) if (x > k.x0 && x < k.x1 && y > k.y0 && y < k.y1) cost += 0.25;
    for (const s of sc.stripes) if (hits(grow(b, 0.3), s)) cost += 1.5;
    if (hits(b, sc.trench) && !within(b, grow(sc.trench, 0.05))) cost += 0.8;
  }
  return { cost, onPcb };
}

/** The cheapest spot tried so far for one label (anything under HARD); `at` tries one more, `base` being its own preference. */
function cheapest(sc: Scene, text: string, kind: Label["kind"], opt: { ownPcb?: Box; net?: string }) {
  const pick = {
    best: null as Label | null,
    cost: HARD,
    at(x: number, y: number, w: number, h: number, base: number) {
      const b = box(x, y, w, h);
      const { cost, onPcb } = labelCost(sc, b, opt, base, pick.cost);
      if (base + cost < pick.cost) { pick.cost = base + cost; pick.best = { text, kind, x, y, h, onPcb, box: b }; }
    },
  };
  return pick;
}

/**
 * Each part's name. A circuit board carries its own as silkscreen, in the largest size
 * that finds free room on it; a part with no board (a button, a connector, a resistor),
 * or a board too crowded for its name, is named in the nearest free spot beside it.
 * Only a part that shows what it is (a display's glass) goes without.
 */
export function placeNames(sc: Scene, parts: Part[]): Label[] {
  const out: Label[] = [];
  // Small parts first: they have the fewest places to go.
  const order = [...parts].sort((a, b) => (a.extent.x1 - a.extent.x0) * (a.extent.y1 - a.extent.y0) - (b.extent.x1 - b.extent.x0) * (b.extent.y1 - b.extent.y0));
  for (const part of order) {
    const e = part.extent;
    const cx = (e.x0 + e.x1) / 2, cy = (e.y0 + e.y1) / 2;
    const pick = cheapest(sc, part.label, "name", { ownPcb: part.pcb });
    if (part.pcb) {
      const p = part.pcb;
      for (const h of SILK_NAME_SIZES) {
        const w = textWidth(part.label, h, true);
        for (let y = p.y0 + h / 2 + 0.4; y <= p.y1 - h / 2 - 0.4; y += 0.3175) {
          for (let x = p.x0 + w / 2 + 0.4; x <= p.x1 - w / 2 - 0.4; x += 0.3175) pick.at(x, y, w, h, Math.abs(x - cx) * 0.8 + Math.abs(y - cy));
        }
        if (pick.best) break;
      }
    }
    if (!pick.best && !part.selfEvident) {
      const w = textWidth(part.label, NAME_SIZE, true), h = NAME_SIZE;
      pick.cost = Infinity;
      for (const gap of [0.5, 1, 1.6, 2.3, 3.2, 4.4, 6, 8]) {
        const slideX = Math.max(0, (e.x1 - e.x0 + w) / 2 - 1), slideY = Math.max(0, (e.y1 - e.y0 - h) / 2);
        for (let d = -slideX; d <= slideX + 1e-9; d += 0.635) {
          pick.at(cx + d, e.y1 + gap + h / 2, w, h, 3 + gap + Math.abs(d) * 0.25);
          pick.at(cx + d, e.y0 - gap - h / 2, w, h, 3.2 + gap + Math.abs(d) * 0.25);
        }
        for (let d = -slideY; d <= slideY + 1e-9; d += 0.635) {
          pick.at(e.x1 + gap + w / 2, cy + d, w, h, 4.4 + gap + Math.abs(d) * 0.25);
          pick.at(e.x0 - gap - w / 2, cy + d, w, h, 4.6 + gap + Math.abs(d) * 0.25);
        }
      }
    }
    if (pick.best) { out.push(pick.best); sc.labels.push(pick.best.box); }
  }
  return out;
}

/** One label per signal net, beside its own wire in an open pocket. A net with no clean pocket goes unlabeled (its wires still answer on hover). */
export function placeSignals(sc: Scene, names: Map<string, string>, skip: Set<string>): Label[] {
  const out: Label[] = [];
  const byNet = new Map<string, Scene["wires"]>();
  for (const w of sc.wires) byNet.set(w.net, [...(byNet.get(w.net) ?? []), w]);
  const total = (ws: Scene["wires"]) => ws.reduce((a, w) => a + w.len, 0);
  const nets = [...byNet.keys()].filter((net) => !skip.has(net)).sort((a, b) => total(byNet.get(b)!) - total(byNet.get(a)!) || a.localeCompare(b));
  for (const net of nets) {
    const text = names.get(net) ?? net;
    const w = textWidth(text, SIGNAL_SIZE, false), h = SIGNAL_SIZE;
    const pick = cheapest(sc, text, "signal", { net });
    for (const wire of byNet.get(net)!) {
      for (const p of walk(wire.pieces, 0.635)) {
        const nx = -p.ty, ny = p.tx;
        const support = (w / 2) * Math.abs(nx) + (h / 2) * Math.abs(ny);
        for (const gap of [0.45, 0.9]) {
          for (const side of [1, -1]) {
            const d = side * (sc.wireR + gap + support);
            const base = gap * 0.5 + (Math.abs(p.ty) > 0.3 ? 1 : 0) + Math.abs(p.s / wire.len - 0.5) * 0.8 - Math.min(wire.len, 80) * 0.012;
            pick.at(p.x + nx * d, p.y + ny * d, w, h, base);
          }
        }
      }
    }
    if (pick.best) { out.push(pick.best); sc.labels.push(pick.best.box); }
  }
  return out;
}
