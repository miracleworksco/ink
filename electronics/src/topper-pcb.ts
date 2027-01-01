// What a module on header pins looks like from above, for the wiring sheet
// (topper-sheet.ts): a real printed circuit board, drawn from the spec alone.
//
// Every board gets the same true things, wherever its pins are: solder mask with a
// lit edge, a gold pad under every header pin, a silkscreen tick beside each pin and
// the pin's own name from the spec where it fits and no jumper lies over it. On top
// of that a board's family (read from its name, label and catalog part) adds the
// hardware that makes it recognisable at a glance: a dev board's shield can, antenna,
// buttons and USB ports; a display's glass; a sensor's vented lid; a driver's chip
// and, on a stepper carrier, its current trimpot.
//
// Colors here are literal: they are the physical color of the thing (mask, gold,
// nickel), the same in the light and the dark theme.

import { clamp } from "./geom.ts";
import type { ModuleSpec } from "./topper/types.ts";

// ---------------------------------------------------------------- geometry, text and shapes shared with the sheet

/** Axis-aligned box in board millimetres (y up). */
export interface Box { x0: number; y0: number; x1: number; y1: number }
export const box = (cx: number, cy: number, w: number, h: number): Box => ({ x0: cx - w / 2, y0: cy - h / 2, x1: cx + w / 2, y1: cy + h / 2 });
export const grow = (b: Box, d: number): Box => ({ x0: b.x0 - d, y0: b.y0 - d, x1: b.x1 + d, y1: b.y1 + d });
export const hits = (a: Box, b: Box) => a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1;
export const within = (a: Box, b: Box) => a.x0 >= b.x0 && a.x1 <= b.x1 && a.y0 >= b.y0 && a.y1 <= b.y1;

// Advance widths (per 1000 em) of ASCII 32..126 in the sheet's sans at regular and
// semibold, measured in Chromium. Every label carries the width as its `textLength`,
// so the box the placer reserved always contains the glyphs, whatever font resolves.
const ADV_REGULAR = [278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584];
const ADV_SEMIBOLD = [278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722, 722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 333, 278, 333, 584, 556, 333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556, 278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584];
const ADV_OTHER: Record<string, number> = { "µ": 576, "−": 584, "×": 584, "·": 333, "Ω": 780, "→": 1000 };

/** Width in mm of `text` set `size` mm tall. */
export function textWidth(text: string, size: number, semibold: boolean): number {
  const table = semibold ? ADV_SEMIBOLD : ADV_REGULAR;
  let w = 0;
  for (const ch of text) w += table[ch.charCodeAt(0) - 32] ?? ADV_OTHER[ch] ?? 600;
  return (w * size) / 1000;
}

export type Shape =
  | { t: "rect"; cls: string; b: Box; rx?: number; fill?: string; style?: string }
  | { t: "circle"; cls: string; x: number; y: number; r: number }
  | { t: "line"; cls: string; x0: number; y0: number; x1: number; y1: number; w: number }
  | { t: "arc"; cls: string; x: number; y: number; r: number; a0: number; a1: number; w: number }
  | { t: "poly"; cls: string; pts: [number, number][] }
  /** An open stroked path through `pts`. */
  | { t: "trace"; cls: string; pts: [number, number][]; w: number }
  /** Semibold text `size` mm tall anchored at (x, y); `up` sets it reading bottom to top. */
  | { t: "text"; cls: string; x: number; y: number; size: number; s: string; anchor: "start" | "middle" | "end"; up?: boolean };

export const rect = (cls: string, b: Box, rx?: number, fill?: string): Shape => ({ t: "rect", cls, b, rx, fill });
const dot = (cls: string, x: number, y: number, r: number): Shape => ({ t: "circle", cls, x, y, r });

// ---------------------------------------------------------------- what a module is

export type BoardKind = "mcu" | "display" | "sensor" | "driver" | "board";
export type ModuleKind = "button" | BoardKind;

const moduleText = (mod: ModuleSpec) => `${mod.name} ${mod.label ?? ""} ${mod.catalog_ink ?? ""}`.toLowerCase();

/** What a module is, from its name, label and catalog part, then from its pin footprint. */
export function moduleKind(mod: ModuleSpec): ModuleKind {
  const text = moduleText(mod);
  if (/\b(?:btn|button|tact|switch|sw\d*)(?:\b|_)|pushbutton/.test(text.replaceAll("_", " "))) return "button";
  if (/oled|ssd1\d{3}|sh110\d|lcd|tft|display|st77\d\d|ili9\d{3}|e-?paper|e-?ink/.test(text)) return "display";
  if (/esp32|esp8266|esp-?\d|pico|arduino|nano|teensy|stm32|feather|devkit|lolin|wemos|rp2040|xiao|qt ?py|mcu|micro:?bit/.test(text)) return "mcu";
  if (/drv\d|tmc\d|a4988|l29[38]|tb6612|uln2|driver|mosfet|h-?bridge/.test(text)) return "driver";
  if (/bm[ep]\d|sht\d|aht\d|mpu\d|ina\d|vl53|lis\d|bno\d|scd\d|sgp\d|tsl\d|veml|ds18|dht\d|hx711|ads1|sensor|accel|gyro|imu/.test(text)) return "sensor";
  const w = mod.window;
  const straddles = [w.row_start, w.row_end].sort().join("") === "ef";
  return straddles && Math.abs(w.col_end - w.col_start) <= 3 && mod.pins.length <= 4 ? "button" : "board";
}

const isStepStick = (text: string) => /tmc\d|a4988|drv8825|stepstick|stepper/.test(text);
const isAirSensor = (text: string) => /bm[ep]\d|sht\d|aht\d|scd\d|sgp\d|dht\d|hdc\d|ms56|lps\d/.test(text);
const hasRadio = (text: string) => /esp|wroom|lolin|wemos|pico ?w|wifi|nrf|ble/.test(text);

/** Solder mask: the color each family is sold in. */
function maskColor(kind: BoardKind, text: string): string {
  if (kind === "mcu") return "#1a1c20"; // matte black dev board
  if (kind === "display") return "#1b2027";
  if (kind === "sensor") return isAirSensor(text) ? "#43276f" : "#1c3f78"; // the purple climate breakout, the blue IMU
  if (kind === "driver") return isStepStick(text) ? "#1c2130" : "#1e3a73";
  return "#27303a";
}

// ---------------------------------------------------------------- one board

/** Radius of the gold pad under a header pin. */
export const PAD_R = 0.8;
const SILK = 0.8; // mm, pin names
const SILK_MIN = 0.64;

export interface HeaderPin { x: number; y: number; name?: string; net?: string }

export interface BoardInput {
  mod: ModuleSpec;
  kind: BoardKind;
  /** The name printed on the part (`ESP32-S3`). */
  label: string;
  /** The board's outline. */
  body: Box;
  /** y of its header rows: two (the board spans them) or one (the board hangs off it). */
  rows: number[];
  pitch: number;
  /** Every header pin; the ones the spec names carry their name. */
  pins: HeaderPin[];
  /** Which end of the breadboard is nearer (−1 left, +1 right): a dev board's ports face it. */
  dir: 1 | -1;
  /** True where no jumper lies over `b`. */
  clear: (b: Box) => boolean;
}

export interface BoardArt {
  shapes: Shape[];
  /** Hardware on the board that nothing may be written over. */
  solids: Box[];
  /** The board and whatever overhangs it (a USB port). */
  extent: Box;
  /** The board says what it is without its name beside it (a display's glass, a can stamped with the name). */
  selfEvident: boolean;
}

/** A pin's name as its silkscreen has it: `GND_B` on net GND is `GND`, `FAN_PWM` is `FAN PWM`. */
function silkName(pin: HeaderPin): string {
  const name = pin.name ?? "";
  return (pin.net && name.startsWith(`${pin.net}_`) ? pin.net : name).replaceAll("_", " ");
}

/** A chip capacitor (tan) or resistor (black) with its two soldered ends, `len` long. */
function chip(cls: "tp-smd" | "tp-smd-res", cx: number, cy: number, len: number, wide: boolean): { shapes: Shape[]; b: Box } {
  const wid = len * 0.55;
  const b = wide ? box(cx, cy, len, wid) : box(cx, cy, wid, len);
  const mid = wide ? box(cx, cy, len * 0.5, wid) : box(cx, cy, wid, len * 0.5);
  return { shapes: [rect("tp-smd-end", b, 0.08), rect(cls, mid)], b };
}

/** A leadless chip: black body, pin-1 dot, a row of solder lands down each side. */
function qfn(cls: "tp-ic" | "tp-chip", b: Box): Shape[] {
  const s = Math.min(b.x1 - b.x0, b.y1 - b.y0);
  const out: Shape[] = [];
  if (s >= 2.4) {
    // Whole lands only: 0.24 mm of solder every 0.5 mm, centred on each side.
    const k = 0.14, len = Math.floor((s * 0.72 + 0.26) / 0.5) * 0.5 - 0.26;
    const [mx, my] = [(b.x0 + b.x1) / 2, (b.y0 + b.y1) / 2];
    for (const y of [b.y1 + k, b.y0 - k]) out.push({ t: "line", cls: "tp-lands", x0: mx - len / 2, x1: mx + len / 2, y0: y, y1: y, w: 0.34 });
    for (const x of [b.x0 - k, b.x1 + k]) out.push({ t: "line", cls: "tp-lands", x0: x, x1: x, y0: my - len / 2, y1: my + len / 2, w: 0.34 });
  }
  out.push(rect(cls, b, 0.2), dot("tp-ic-dot", b.x0 + Math.min(0.7, s * 0.22), b.y1 - Math.min(0.7, s * 0.22), Math.min(0.28, s * 0.09)));
  return out;
}

/** A mounting hole: plated ring, the breadboard showing through the drill. */
const mountHole = (x: number, y: number): Shape[] => [dot("tp-pad", x, y, 0.72), dot("tp-drill", x, y, 0.42)];

/**
 * The board `inp` describes, as shapes. Works for any module: the pads, ticks and pin
 * names come from its pins, the hardware from its family, each piece only where the
 * board has room for it.
 */
export function drawBoard(inp: BoardInput): BoardArt {
  const { mod, kind, label, body, rows, pins, dir, clear } = inp;
  const text = moduleText(mod);
  const shapes: Shape[] = [
    { t: "rect", cls: "tp-pcb", b: body, rx: 0.6, style: `--tp-pcb:${maskColor(kind, text)}` },
    rect("tp-pcb-lit", grow(body, -0.16), 0.46),
  ];
  const solids: Box[] = [];
  let extent = body;
  let selfEvident = false;
  const put = (b: Box, ...s: Shape[]) => { shapes.push(...s); solids.push(b); };
  const free = (b: Box) => within(b, grow(body, -0.3)) && !solids.some((s) => hits(grow(b, 0.15), s));

  // ---- header rows: which way is inboard of each, and how deep the pin names run.
  const single = rows.length === 1;
  const yT = Math.max(...rows), yB = Math.min(...rows);
  /** +1 when a single header row's board hangs toward +y. */
  const hang = single && body.y1 - yT > yT - body.y0 ? 1 : -1;
  const inboard = (y: number) => (single ? hang : Math.abs(y - yT) < 0.01 ? -1 : 1);
  const onRow = (p: HeaderPin) => rows.some((r) => Math.abs(p.y - r) < 0.01);
  const named = pins.filter((p) => p.name && onRow(p)).map((p) => ({ pin: p, s: silkName(p) }));
  const fitsAcross = named.every((n) => textWidth(n.s, 0.74, true) <= inp.pitch - 0.4);
  const reach = single ? (hang > 0 ? body.y1 - yT : yT - body.y0) : yT - yB;
  // Names set across the pins take one line; names set along them get up to this much of the board.
  const deepest = single ? Math.min(3.2, (reach - PAD_R) * 0.45) : clamp((reach - 2 * (PAD_R + 0.25) - 5) / 2, 0, 3.4);
  const firstWords = named.map((n) => n.s.split(" ")[0]);
  const fitted = named.map((n) => {
    if (fitsAcross) return { ...n, size: Math.min(SILK, (inp.pitch - 0.4) / textWidth(n.s, 1, true)) };
    for (const s of [n.s, n.s.split(" ")[0]]) {
      // A name too long for the board is cut to its first word, when no other pin starts with the same one.
      if (s !== n.s && firstWords.filter((f) => f === s).length > 1) break;
      const size = Math.min(SILK, deepest / textWidth(s, 1, true));
      if (size >= SILK_MIN) return { ...n, s, size };
    }
    return null;
  });
  const depth = fitsAcross
    ? (named.length ? SILK + 0.2 : 0.5)
    : Math.max(0.5, ...fitted.map((f) => (f ? textWidth(f.s, f.size, true) : 0)));
  const gap = PAD_R + 0.22;

  // ---- the clear middle of the board, where its hardware goes.
  const core: Box = single
    ? { x0: body.x0 + 0.6, x1: body.x1 - 0.6, y0: hang > 0 ? yT + gap + depth + 0.2 : body.y0 + 0.45, y1: hang > 0 ? body.y1 - 0.45 : yT - gap - depth - 0.2 }
    : { x0: body.x0 + 0.8, x1: body.x1 - 0.8, y0: yB + gap + depth + 0.2, y1: yT - gap - depth - 0.2 };
  const cw = core.x1 - core.x0, ch = core.y1 - core.y0;
  const cx = (core.x0 + core.x1) / 2, cy = (core.y0 + core.y1) / 2;

  // ---- a single-row breakout's mounting holes, in the corners its header leaves free.
  const xs = pins.filter(onRow).map((p) => p.x);
  const minX = Math.min(...xs), maxX = Math.max(...xs);
  let holes = false;
  if (single && (kind === "display" || kind === "sensor") && minX - PAD_R - (body.x0 + 0.95 + 0.72) >= 0.05 && body.x1 - 0.95 - 0.72 - (maxX + PAD_R) >= 0.05 && ch >= 2.4) {
    holes = true;
    for (const x of [body.x0 + 0.95, body.x1 - 0.95]) {
      for (const y of [body.y0 + 0.95, body.y1 - 0.95]) put(box(x, y, 1.5, 1.5), ...mountHole(x, y));
    }
  }

  if (cw < 2 || ch < 1.6) {
    // Too small a board for anything but its pads and their names.
  } else if (kind === "mcu") {
    // Ports at the end nearer the breadboard's edge, the radio module (antenna outermost) at the other.
    const far = dir < 0 ? body.x1 : body.x0;
    const L = body.x1 - body.x0;
    /** x at `u` mm from the far end toward the ports. */
    const X = (u: number) => far + dir * u;
    const seg = (u0: number, u1: number, y0: number, y1: number): Box => ({ x0: Math.min(X(u0), X(u1)), x1: Math.max(X(u0), X(u1)), y0, y1 });
    const radio = hasRadio(text);

    // USB: the shell overhangs the edge; two on a dev kit wide enough for both.
    const lim = single ? ch / 2 : (yT - yB) / 2 - gap - 1.7;
    const two = /devkit/.test(text) && lim * 2 >= 16;
    const ph = two ? Math.min(7.4, lim - 0.8) : Math.min(8.6, lim * 2 - 1);
    const portCy = two ? [cy + lim - ph / 2, cy - lim + ph / 2] : [cy];
    for (const py of ph >= 3 ? portCy : []) {
      const port = seg(L - 5.4, L + 1.2, py - ph / 2, py + ph / 2);
      const mouth = dir < 0 ? port.x0 : port.x1;
      put(port, rect("tp-metal", port, 0.9), rect("tp-metal-in", grow(port, -0.75), 0.5));
      for (const s of [-1, 1]) shapes.push(rect("tp-slot", box(mouth - dir * 2.5, py + s * ph * 0.2, 1.5, 0.5), 0.25));
      extent = { ...extent, x0: Math.min(extent.x0, port.x0), x1: Math.max(extent.x1, port.x1) };
    }

    // Radio module: its own little board, a meander antenna on the bare end, the shield can over the rest.
    let uMid = 1.2;
    if (radio) {
      const ant = clamp(L * 0.09, 2.6, 5);
      const canL = clamp(L * 0.26, 7, Math.min(15, ch * 1.15));
      const canH = Math.min(canL * 1.25, ch - 0.9);
      const sub = seg(0.35, 0.35 + ant + canL + 0.8, cy - canH / 2 - 0.45, cy + canH / 2 + 0.45);
      put(sub, rect("tp-sub", sub, 0.25));
      // The antenna: a feed from the can, then a square wave across the module's width.
      const a0 = 0.35 + 0.55, a1 = 0.35 + ant - 0.35;
      const fingers = Math.max(3, Math.floor((canH - 1.2) / 1.5));
      const step = (canH - 1.2) / fingers;
      const trace: [number, number][] = [[X(a1 + 0.5), cy - canH / 2 + 0.6], [X(a1), cy - canH / 2 + 0.6]];
      for (let i = 0; i <= fingers; i++) {
        const y = cy - canH / 2 + 0.6 + i * step;
        trace.push([X(i % 2 ? a0 : a1), y], [X(i % 2 ? a1 : a0), y]);
      }
      shapes.push({ t: "trace", cls: "tp-copper", pts: trace, w: 0.42 });
      const can = seg(0.35 + ant + 0.4, 0.35 + ant + 0.4 + canL, cy - canH / 2, cy + canH / 2);
      shapes.push(rect("tp-can", can, 0.45), rect("tp-metal-line", grow(can, -0.7), 0.3));
      // Stamped on the can where no jumper hides it: the part's name over two lines of fine print.
      const size = Math.min(1.3, (canL - 3) / textWidth(label, 1, true));
      if (size >= 0.7) {
        const w = textWidth(label, size, true);
        const mx = (can.x0 + can.x1) / 2;
        for (const dy of [0.2, 0.05, 0.35, -0.1, -0.3]) {
          const y = cy + canH * dy;
          if (!clear(grow({ x0: mx - w / 2, x1: mx + w / 2, y0: y - size * 2.1, y1: y + size / 2 }, 0.3))) continue;
          shapes.push({ t: "text", cls: "tp-etch", x: mx, y, size, s: label, anchor: "middle" });
          selfEvident = true;
          for (const [k, len] of [[1.15, 1], [1.75, 0.62]]) shapes.push({ t: "line", cls: "tp-etch-line", x0: mx - w / 2, x1: mx - w / 2 + w * len, y0: y - size * k, y1: y - size * k, w: 0.13 });
          break;
        }
      }
      uMid = 0.35 + ant + canL + 0.8 + 0.7;
    } else {
      const s = clamp(Math.min(ch - 1.2, cw * 0.3), 2.5, 7);
      const ic = box(X(3 + s / 2), cy, s, s);
      put(grow(ic, 0.3), ...qfn("tp-ic", ic));
      uMid = 3 + s + 1;
    }

    // Reset and boot buttons, silkscreened: inboard of the ports where there is room, else either side of the port.
    const uPort = L - 5.4 - 0.7;
    const names = /pico/.test(text) ? ["BOOTSEL"] : /esp|lolin|wemos/.test(text) ? ["BOOT", "RST"] : ["RST"];
    const tact = (b: Box, name?: string) => {
      const [mx, my] = [(b.x0 + b.x1) / 2, (b.y0 + b.y1) / 2];
      put(grow(b, 0.2), rect("tp-metal", b, 0.3), dot("tp-nub", mx, my, Math.min(b.x1 - b.x0, b.y1 - b.y0) * 0.27));
      if (!name) return;
      const w = textWidth(name, SILK, true);
      const lb = box(mx - dir * ((b.x1 - b.x0) / 2 + 0.5 + w / 2), my, w, SILK);
      if (free(lb) && clear(lb)) put(grow(lb, 0.1), { t: "text", cls: "tp-silk", x: (lb.x0 + lb.x1) / 2, y: my, size: SILK, s: name, anchor: "middle" });
    };
    let uFront = uPort;
    if (uPort - uMid >= 11) {
      const ys = two ? portCy : names.length > 1 ? [cy + ch * 0.28, cy - ch * 0.28] : [cy];
      names.forEach((name, i) => tact(seg(uPort - 3.1, uPort - 0.1, ys[i % ys.length] - 1.25, ys[i % ys.length] + 1.25), name));
      uFront = uPort - 3.1 - 0.9 - Math.max(...names.map((nm) => textWidth(nm, SILK, true)));
    } else if (!two && ch / 2 - ph / 2 >= 2.3) {
      const side = (ch / 2 - ph / 2 - 0.3) / 2;
      names.slice(0, 2).forEach((_, i) => tact(seg(L - 4.6, L - 1.6, cy + (i ? -1 : 1) * (ph / 2 + 0.3 + side) - Math.min(1.1, side), cy + (i ? -1 : 1) * (ph / 2 + 0.3 + side) + Math.min(1.1, side))));
    }

    // Between the two: the USB bridge and the regulator with their capacitors and the status LEDs,
    // in a band along each header row so the middle stays clear for the board's name.
    const mid = uFront - uMid;
    if (mid >= 12 && ch >= 9) {
      const hi = core.y1 - 2.3, lo = core.y0 + 2.3;
      const bridge = box(X(uFront - 2.6), hi, 3.2, 3.2);
      put(grow(bridge, 0.3), ...qfn("tp-chip", bridge));
      for (const [du, len] of [[5.4, 1.2], [6.6, 1.2]]) { const c = chip("tp-smd", X(uFront - du), hi, len, false); put(c.b, ...c.shapes); }
      // Regulator: a three-legged body with its wide heat tab.
      const reg = box(X(uFront - 2.6), lo + 0.2, 3.4, 1.9);
      put(grow(reg, 0.7), rect("tp-smd-end", box(X(uFront - 2.6), lo + 1.45, 2.2, 0.9), 0.1));
      for (const k of [-1, 0, 1]) shapes.push(rect("tp-smd-end", box(X(uFront - 2.6) + k * 1.15, lo - 1.05, 0.5, 0.8), 0.05));
      shapes.push(rect("tp-chip", reg, 0.15));
      for (const [du, cls] of [[5.6, "tp-smd"], [6.9, "tp-smd-res"]] as const) { const c = chip(cls, X(uFront - du), lo, 1.2, false); put(c.b, ...c.shapes); }
      // An addressable RGB LED, and a power LED with its resistor toward the module.
      const rgb = box(X(uFront - 9.4), lo, 2, 2);
      put(grow(rgb, 0.2), rect("tp-led", rgb, 0.2), dot("tp-led-lens", (rgb.x0 + rgb.x1) / 2, (rgb.y0 + rgb.y1) / 2, 0.68));
      const pwr = chip("tp-smd", X(uMid + 1.2), hi + 0.6, 1.3, true);
      put(pwr.b, pwr.shapes[0], rect("tp-led-on", box(X(uMid + 1.2), hi + 0.6, 0.6, 0.7)));
      const r1 = chip("tp-smd-res", X(uMid + 3.2), hi + 0.6, 1.2, true);
      put(r1.b, ...r1.shapes);
    } else if (mid >= 3 && ch >= 6) {
      const c1 = chip("tp-smd", X(uMid + 0.9), cy + ch * 0.3, 1.2, false), c2 = chip("tp-smd-res", X(uMid + 0.9), cy - ch * 0.3, 1.2, false);
      put(c1.b, ...c1.shapes); put(c2.b, ...c2.shapes);
    }
  } else if (kind === "display") {
    // Glass over the board, the lit area inside it, a ribbon of light across both.
    selfEvident = true;
    const glass: Box = holes ? { x0: body.x0 + 1.95, x1: body.x1 - 1.95, y0: core.y0, y1: core.y1 } : grow(core, single ? 0 : -0.3);
    const lit = grow(glass, -Math.min(0.55, (glass.y1 - glass.y0) * 0.14));
    const lw = lit.x1 - lit.x0, lh = lit.y1 - lit.y0;
    put(glass, rect("tp-glass", glass, 0.3), rect("tp-glass-lit", lit, 0.15));
    shapes.push({ t: "poly", cls: "tp-glare", pts: [[lit.x0 + lw * 0.52, lit.y1], [lit.x0 + lw * 0.64, lit.y1], [lit.x0 + lw * 0.64 - lh * 0.55, lit.y0], [lit.x0 + lw * 0.52 - lh * 0.55, lit.y0]] });
    shapes.push({ t: "poly", cls: "tp-glare", pts: [[lit.x0 + lw * 0.68, lit.y1], [lit.x0 + lw * 0.71, lit.y1], [lit.x0 + lw * 0.71 - lh * 0.55, lit.y0], [lit.x0 + lw * 0.68 - lh * 0.55, lit.y0]] });
  } else if (kind === "sensor") {
    // The sensor itself toward one end, its decoupling and pull-ups beside it.
    const s = Math.min(2.6, ch - 0.6, cw * 0.5);
    const inset = holes ? 2 : 0.4;
    const part = box(single ? core.x0 + inset + s / 2 : cx, single ? cy + hang * Math.min(0, (ch - s) / 2 - 0.5) : cy, s, s);
    if (isAirSensor(text)) {
      // A tiny metal lid with its off-centre vent.
      put(grow(part, 0.15), rect("tp-can", part, 0.22), rect("tp-lid-line", grow(part, -s * 0.09), 0.14), dot("tp-vent", part.x0 + s * 0.3, part.y1 - s * 0.3, Math.max(0.16, s * 0.085)));
    } else {
      put(grow(part, 0.3), ...qfn("tp-ic", part));
    }
    if (single) {
      const far = hang > 0 ? core.y1 : core.y0;
      for (const [i, cls] of (["tp-smd", "tp-smd", "tp-smd-res", "tp-smd-res"] as const).entries()) {
        const c = chip(cls, part.x1 + 1.2 + i * 1.5, far - hang * 1.45, 1.1, false);
        if (c.b.x1 <= core.x1 - inset && ch >= 3.4) put(c.b, ...c.shapes);
      }
    } else if (cw >= s + 5.6) {
      for (const side of [-1, 1]) { const c = chip("tp-smd", cx + side * (s / 2 + 1.5), cy, 1.1, true); put(c.b, ...c.shapes); }
    }
  } else {
    // A driver's chip with its bulk and bypass capacitors; any other breakout's one chip.
    const driver = kind === "driver";
    const s = clamp(Math.min(ch - 0.9, cw * 0.3), 1.6, driver ? 4.2 : 3.4);
    let x = single ? core.x0 + 0.4 : core.x0 + 0.3;
    const trimpot = driver && isStepStick(text) && cw >= 14 && ch >= 3.6;
    if (trimpot) {
      // The current trimpot: a square base, a brass dial, a cross slot to turn it by.
      const d = Math.min(3.3, ch - 0.6);
      const base = box(x + d / 2, cy, d, d);
      const a = 0.62;
      put(grow(base, 0.2), rect("tp-trim-base", base, 0.3), dot("tp-trimpot", x + d / 2, cy, d * 0.4));
      for (const t of [a, a + Math.PI / 2]) shapes.push({ t: "line", cls: "tp-trim-slot", x0: x + d / 2 - Math.cos(t) * d * 0.27, y0: cy - Math.sin(t) * d * 0.27, x1: x + d / 2 + Math.cos(t) * d * 0.27, y1: cy + Math.sin(t) * d * 0.27, w: 0.3 });
      x += d + 0.9;
    }
    if (!single && cw >= 12) {
      for (const k of [-1, 1]) { const c = chip("tp-smd", x + 0.35, cy + k * Math.min(1.1, ch * 0.24), 1.1, false); put(c.b, ...c.shapes); }
      x += 1.3;
    }
    const ic = single || cw >= 12 ? box(x + s / 2 + 0.2, cy, s, s) : box(cx, cy, s, s);
    put(grow(ic, 0.35), ...qfn("tp-ic", ic));
    if (!single && cw >= 12) {
      const cap = chip("tp-smd", ic.x1 + 1.05, cy + Math.min(1.1, ch * 0.24), 1.1, false), res = chip("tp-smd-res", ic.x1 + 1.05, cy - Math.min(1.1, ch * 0.24), 1.1, false);
      // Beside the chip, unless a trimpot has taken that room from the board's name.
      if (!trimpot) { put(cap.b, ...cap.shapes); put(res.b, ...res.shapes); }
      if (driver && ch >= 3.6) {
        // Bulk capacitor at the motor-supply end.
        const bulk = box(core.x1 - 1.1, cy, 1.5, Math.min(2.6, ch - 1));
        put(grow(bulk, 0.15), rect("tp-smd-end", bulk, 0.1), rect("tp-smd", box(core.x1 - 1.1, cy, 1.5, (bulk.y1 - bulk.y0) * 0.56)));
      }
    }
  }

  // ---- header pads, then the silkscreen beside them: a tick per pin, its name where that reads.
  for (const p of pins) shapes.push(dot("tp-pad", p.x, p.y, PAD_R));
  const silk: Shape[] = [];
  const labelled: Box[] = [];
  pin: for (const p of pins.filter(onRow)) {
    const dirIn = inboard(p.y);
    const f = fitted[named.findIndex((n) => n.pin === p)];
    const y0 = p.y + dirIn * gap;
    // A name runs at its fitted size, or smaller if that keeps it clear of a jumper; under one, it is left off.
    for (const size of f ? [f.size, f.size * 0.9, f.size * 0.8].filter((z) => z >= SILK_MIN) : []) {
      const w = textWidth(f!.s, size, true);
      const lb: Box = fitsAcross
        ? box(p.x, y0 + dirIn * size / 2, w, size)
        : { x0: p.x - size / 2, x1: p.x + size / 2, y0: Math.min(y0, y0 + dirIn * w), y1: Math.max(y0, y0 + dirIn * w) };
      if (solids.some((s) => hits(grow(lb, 0.1), s)) || !clear(grow(lb, 0.1)) || !within(lb, body)) continue;
      silk.push(fitsAcross
        ? { t: "text", cls: "tp-silk", x: p.x, y: y0 + dirIn * size / 2, size, s: f!.s, anchor: "middle" }
        : { t: "text", cls: "tp-silk", x: p.x, y: y0, size, s: f!.s, anchor: dirIn < 0 ? "end" : "start", up: true });
      labelled.push(grow(lb, 0.1));
      continue pin;
    }
    const tick: Box = { x0: p.x - 0.07, x1: p.x + 0.07, y0: Math.min(y0, y0 + dirIn * 0.45), y1: Math.max(y0, y0 + dirIn * 0.45) };
    if (solids.some((s) => hits(tick, s))) continue;
    silk.push({ t: "line", cls: "tp-silk-line", x0: p.x, x1: p.x, y0, y1: y0 + dirIn * 0.45, w: 0.14 });
    labelled.push(grow(tick, 0.1));
  }
  shapes.push(...silk);
  solids.push(...labelled);
  return { shapes, solids, extent, selfEvident };
}

// ---------------------------------------------------------------- style

/** Theme variables the board art adds: only the metals dim with the dark theme. */
export const PCB_LIGHT: Record<string, string> = {
  "can-hi": "#fbfbfc", "can-mid": "#dfe1e5", "can-lo": "#bfc3c9",
  silk: "#f3f4f6", gold: "#d9b24a", "gold-edge": "#a07f2c", copper: "#b9973f",
};
export const PCB_DARK: Record<string, string> = { "can-hi": "#e9eaec", "can-mid": "#c4c7cc", "can-lo": "#9da1a8" };

/** Brushed nickel for shield cans and sensor lids, deep glass for displays, turned brass for trimpots. */
export const PCB_DEFS =
  `<linearGradient id="tp-g-can" x1="0" y1="0" x2="1" y2="1">` +
  `<stop offset="0" class="tp-s-mid"/><stop offset=".3" class="tp-s-hi"/><stop offset=".52" class="tp-s-mid"/><stop offset=".78" class="tp-s-lo"/><stop offset="1" class="tp-s-mid"/></linearGradient>` +
  `<linearGradient id="tp-g-glass" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#1b2c44"/><stop offset=".55" stop-color="#0d1622"/><stop offset="1" stop-color="#0a1019"/></linearGradient>` +
  `<radialGradient id="tp-g-brass" cx=".38" cy=".34" r=".8"><stop offset="0" stop-color="#f6e2a4"/><stop offset=".55" stop-color="#d2ac50"/><stop offset="1" stop-color="#96762a"/></radialGradient>`;

export const PCB_STYLE = [
  `.tp-s-hi{stop-color:var(--tp-can-hi)}.tp-s-mid{stop-color:var(--tp-can-mid)}.tp-s-lo{stop-color:var(--tp-can-lo)}`,
  `.tp-pcb-lit{fill:none;stroke:#fff;stroke-width:.9;opacity:.11}`,
  `.tp-sub{fill:#101114;stroke:#3a3e46;stroke-width:.8}`,
  `.tp-pad{fill:var(--tp-gold);stroke:var(--tp-gold-edge);stroke-width:.8}.tp-drill{fill:var(--tp-body);stroke:var(--tp-gold-edge);stroke-width:.8}`,
  `.tp-copper{fill:none;stroke:var(--tp-copper);stroke-linejoin:miter}`,
  `.tp-can{fill:url(#tp-g-can);stroke:var(--tp-metal-edge);stroke-width:1.1}.tp-lid-line{fill:none;stroke:var(--tp-metal-edge);stroke-width:.6;opacity:.55}`,
  `.tp-etch{fill:#4b5058;font-weight:600;opacity:.85}.tp-etch-line{stroke:#4b5058;opacity:.45}`,
  `.tp-silk{fill:var(--tp-silk);font-weight:600}.tp-silk-line{stroke:var(--tp-silk);opacity:.8}`,
  `.tp-glass-lit{fill:url(#tp-g-glass)}`,
  `.tp-chip{fill:var(--tp-ic);stroke:var(--tp-ic-edge);stroke-width:.8}.tp-lands{stroke:var(--tp-pin);stroke-dasharray:2.4 2.6}`,
  `.tp-smd-end{fill:var(--tp-pin)}.tp-smd-res{fill:#16181b}`,
  `.tp-slot{fill:var(--tp-metal-edge);opacity:.75}.tp-nub{fill:var(--tp-plunger);stroke:var(--tp-metal-edge);stroke-width:.7}`,
  `.tp-led{fill:#f4f4f1;stroke:var(--tp-metal-edge);stroke-width:.7}.tp-led-lens{fill:#dfe3e8;stroke:#b6bcc5;stroke-width:.7}.tp-led-on{fill:#57d977}`,
  `.tp-trim-base{fill:#e9eaed;stroke:var(--tp-metal-edge);stroke-width:.9}.tp-trimpot{fill:url(#tp-g-brass);stroke:#7d6222;stroke-width:.9}.tp-trim-slot{stroke:#4d3c14;stroke-linecap:round}`,
].join("\n");
