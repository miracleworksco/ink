// What a part's model says: each island's material from its colour, its box, which way the part
// mates, and the looks its pieces are drawn in.

import type { Island, Rgb } from "../glb-islands.ts";
import { mid, n, pin, span } from "./fields.ts";

/** One drawn piece of a part: a field in the part's own frame and how it looks. */
export interface Piece { field: string; look: string }

export type Kind = "metal" | "gold" | "plastic" | "colored";

export function hsv(c: Rgb) {
  const mx = Math.max(c.r, c.g, c.b), mn = Math.min(c.r, c.g, c.b);
  const s = mx > 0 ? (mx - mn) / mx : 0;
  let h = 0;
  if (mx > mn) {
    if (mx === c.r) h = ((c.g - c.b) / (mx - mn)) % 6;
    else if (mx === c.g) h = (c.b - c.r) / (mx - mn) + 2;
    else h = (c.r - c.g) / (mx - mn) + 4;
    h = (h * 60 + 360) % 360;
  }
  return { h, s, v: mx };
}

/** What a model's material most likely is, from its colour (tscircuit's models carry no metalness). */
export function kindOf(c: Rgb): Kind {
  const { h, s, v } = hsv(c);
  if (s < 0.15) return v >= 0.6 ? "metal" : "plastic";
  if (h >= 25 && h <= 55 && s >= 0.35 && s <= 0.75 && v >= 0.6) return "gold";
  return "colored";
}

/** A brass or gold yellow (a lead plated yellow, a copper winding): any saturation. */
export const yellowish = (c: Rgb) => { const { h, s, v } = hsv(c); return h >= 15 && h <= 60 && s >= 0.35 && v >= 0.4; };
/** Copper: an orange-brown of middling brightness (a coil's enamelled wire). */
export const coppery = (c: Rgb) => { const { h, s, v } = hsv(c); return h >= 12 && h <= 38 && s >= 0.45 && v >= 0.3 && v <= 0.85; };
export const greyish = (c: Rgb) => hsv(c).s < 0.15;
export const isMetal = (k: Kind) => k === "metal" || k === "gold";

/** PBR looks: (vec r g b) metallic roughness. */
export const LOOK = {
  tin: "(vec 0.8 0.8 0.82) 1 0.3",
  gold: "(vec 0.93 0.76 0.42) 1 0.25",
  epoxy: "(vec 0.07 0.07 0.08) 0 0.55",
  ceramic: "(vec 0.9 0.88 0.84) 0 0.6",
  coat: "(vec 0.05 0.05 0.05) 0 0.35",
  ledBase: "(vec 0.93 0.92 0.88) 0 0.5",
  dimple: "(vec 0.16 0.16 0.17) 0 0.8",
  /** Natural nylon (a JST housing). */
  nylon: "(vec 0.92 0.9 0.82) 0 0.62",
  /** An aluminium can's bare top. */
  alu: "(vec 0.84 0.85 0.87) 1 0.34",
  /** A can's rubber seal. */
  rubber: "(vec 0.05 0.05 0.055) 0 0.85",
  /** Matte black housing (a barrel jack). */
  housing: "(vec 0.035 0.035 0.04) 0 0.6",
  ferrite: "(vec 0.11 0.11 0.115) 0 0.8",
  /** Enamelled copper wire. */
  winding: "(vec 0.74 0.38 0.16) 1 0.3",
  /** A display's cover glass over its black mask, and its active area. */
  glass: "(vec 0.006 0.007 0.01) 0 0.04",
  pixels: "(vec 0.012 0.022 0.045) 0 0.09",
  bezel: "(vec 0.03 0.03 0.035) 0 0.3",
  ledGreen: "(vec 0.2 0.95 0.3) 0 0.15",
  ledAmber: "(vec 1 0.6 0.08) 0 0.15",
  anodized: "(vec 0.06 0.06 0.07) 0.6 0.42",
  aluminium: "(vec 0.8 0.81 0.83) 1 0.4",
  /** A DIP switch's toggle. */
  nub: "(vec 0.95 0.95 0.93) 0 0.4",
  /** A diode's cathode polarity band. */
  band: "(vec 0.78 0.79 0.8) 0 0.45",
};

export const rgbLook = (c: Rgb, metallic: number, rough: number) => `(vec ${n(c.r)} ${n(c.g)} ${n(c.b)}) ${metallic} ${rough}`;
export function lookOf(c: Rgb, kind: Kind, rough = 0.5): string {
  if (kind === "metal") return LOOK.tin;
  if (kind === "gold") return LOOK.gold;
  return kind === "plastic" && c.r + c.g + c.b < 1.65 ? LOOK.epoxy : rgbLook(c, 0, rough);
}
export const mix = (c: Rgb, to: Rgb, t: number): Rgb => ({ r: c.r + (to.r - c.r) * t, g: c.g + (to.g - c.g) * t, b: c.b + (to.b - c.b) * t });

export const dims = (i: Island) => span(i.lo, i.hi);
/** An island's area in plan. */
export const area = (i: Island) => dims(i)[0] * dims(i)[1];
export const vol = (i: Island) => dims(i).reduce((a, b) => a * b, 1);
export const center = (i: Island) => mid(i.lo, i.hi);
export const inside = (a: Island, b: Island, tol = 1e-3) => [0, 1, 2].every((k) => a.lo[k] >= b.lo[k] - tol && a.hi[k] <= b.hi[k] + tol);
export const insidePlan = (a: Island, b: Island, tol = 1e-3) => [0, 1].every((k) => a.lo[k] >= b.lo[k] - tol && a.hi[k] <= b.hi[k] + tol);
export const isRound = (i: Island, k: number, at = 0.97) => (i.round?.[k] ?? 0) >= at;

/** An axis of a part's own frame, [0 x | 1 y | 2 z, sign]: +z is out of the board. */
export type Axis = [0 | 1 | 2, 1 | -1];

export interface PartContext {
  ftype: string;
  /** The axes along which its footprint says a plug goes in (tscircuit's insertion_direction), if it says. */
  declared?: Axis[];
  /** Pad 1's centre in the part's frame, if it has one. */
  pin1?: [number, number];
  /** Mean pad centre in the part's frame (used to break ties on open-backed shells). */
  padCenter?: [number, number];
  /** Where a cable goes in, in the part's frame (USB-C), if known. */
  insertion?: [number, number];
  padCount: number;
  /** An LED's declared colour as a look's (vec r g b), drawn in its lens rather than the model's. */
  ledRgb?: string;
  /** What the part is called: its footprint string, part number, and model file (to tell its family). */
  hints?: string;
  /** The part's footprint string, when known (standard IC packages are never drawn as connector families). */
  footprint?: string;
  /** Its negative pad's centre in the part's frame (a polarised capacitor's stripe faces it). */
  neg?: [number, number];
}

/** Which way a part mates, in its own frame, and what says so. */
export interface Facing { axis: Axis; source: "footprint" | "model" }

/**
 * Which way a part mates: the axis its footprint declares, else the model's opening (openings:
 * the open faces of its housing, whose centre is center). Where that leaves more than one (a
 * shell open at both ends, or a footprint's direction halfway between two axes at 45 degrees),
 * the other signal decides, then tscircuit's cable insertion point (its guess from where the
 * footprint reaches furthest past its pads), then the face farthest from the pads. The
 * insertion point and the pads only break ties: alone they are guesses, and a symmetric
 * footprint makes them point anywhere.
 */
export function facing(openings: Axis[], center: number[], ctx: PartContext): Facing | null {
  const same = (p: Axis, q: Axis) => p[0] === q[0] && p[1] === q[1];
  const first = ctx.declared?.length ? { axes: ctx.declared, source: "footprint" as const } : openings.length ? { axes: openings, source: "model" as const } : null;
  if (!first) return null;
  let axes = first.axes;
  const narrow = (by: Axis[]) => {
    const both = axes.filter((p) => by.some((q) => same(p, q)));
    if (both.length) axes = both;
  };
  if (first.source === "footprint") narrow(openings);
  if (axes.length > 1 && ctx.insertion) {
    const dx = ctx.insertion[0] - center[0], dy = ctx.insertion[1] - center[1];
    const ax = Math.abs(dx), ay = Math.abs(dy), mx = Math.max(ax, ay);
    // Require a decisive offset from center and off the 45-degree diagonal so floating-point noise never flips a 45-degree tie 90 degrees.
    if (Math.hypot(dx, dy) > 0.05 && Math.abs(ax - ay) > 0.05 * mx) narrow([ax > ay ? [0, dx > 0 ? 1 : -1] : [1, dy > 0 ? 1 : -1]]);
  }
  if (axes.length > 1 && ctx.padCenter) {
    const pad = ctx.padCenter;
    const away = ([a, s]: Axis) => (a === 2 ? 0 : s * (center[a] - pad[a]));
    const best = Math.max(...axes.map(away));
    axes = axes.filter((p) => away(p) >= best - 1e-6);
  }
  // If multiple axes remain tied (e.g. a 45-degree footprint declaration with no model or
  // asymmetric pads to disambiguate), refuse to pick an arbitrary 90-degree-wrong axis.
  if (axes.length !== 1) return null;
  return { axis: axes[0], source: first.source };
}

/** Which way a housing island mates (facing), from its open sides, else its open top. */
export const opening = (i: Island, ctx: PartContext) => facing(i.openFaces ?? (i.openTop ? [[2, 1]] : []), center(i), ctx);

/** An island as drawn: its material, its colour, and whether it is a slender pin. */
export type T = { i: Island; kind: Kind; color: Rgb; slender: boolean };
export interface Out { pieces: Piece[]; claimed: Set<T> }
export type Dir = { a: 0 | 1; s: 1 | -1 } | null; // null: the mouth faces up
/** A side a part mates toward, or null where it mates upward or nothing says. */
export const sideOf = (f: Facing | null): Dir => (f && f.axis[0] !== 2 ? { a: f.axis[0] as 0 | 1, s: f.axis[1] } : null);

/** Coloured like a pin, lead or contact: metal, brass-yellow, or a grey not too dark. */
export const pinColored = (t: T) => isMetal(t.kind) || yellowish(t.color) || (greyish(t.color) && hsv(t.color).v >= 0.3);
/** How a pin, lead or contact looks: gold where its model is yellow, else tin. */
export const pinLook = (t: T) => (t.kind === "gold" || yellowish(t.color) ? LOOK.gold : LOOK.tin);
export const largest = (ts: T[]) => [...ts].sort((p, q) => vol(q.i) - vol(p.i))[0];

/** Islands within a box (its insides: what a hollowed housing must show or hide itself). */
export const within = (all: T[], box: Island, but: Set<T>, tol = 0.05) => all.filter((t) => !but.has(t) && inside(t.i, box, tol));

/** A pin island drawn as a pin, claimed. */
export function drawPin(t: T, out: Out) {
  out.pieces.push({ field: pin(t.i.lo, t.i.hi, isRound(t.i, 2)), look: pinLook(t) });
  out.claimed.add(t);
}
