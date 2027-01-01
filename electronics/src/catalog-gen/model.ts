// A catalog board's vocabulary: the spec a board is written in, the parts and boards it becomes,
// the numbers and looks the .ink is written with, and each kind's defaults.

import { GENERATED_MARK, ledColor, type CircuitJson } from "../bridge.ts";
import { inkNum as n, r6 } from "../geom.ts";
import { LOOK } from "../part-sdf.ts";

export { n, r6 };
export const CATALOG_MARK = `${GENERATED_MARK} catalog-board`;
/** A board's name: a file stem. */
export const STEM = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;

export type Rgb = [number, number, number];
export type Side = "top" | "bottom";
export type V3 = [number, number, number];
/** A box, [x0, x1, y0, y1, z0, z1]. */
export type Box6 = [number, number, number, number, number, number];

export const KINDS = ["usb-c", "micro-usb", "usb-a", "usb-b", "hdmi", "micro-hdmi", "rj45", "barrel-jack", "qfn", "qfp", "soic", "dip", "bga",
  "sot23", "rf-module", "crystal", "button", "side-button", "header", "passive", "led"] as const;
export type Kind = (typeof KINDS)[number];
export type PassiveType = "resistor" | "capacitor" | "inductor" | "diode" | "electrolytic";
/** male: pins up; down: a male header under the board, pins down; female: a socket; holes: the bare plated strip. */
export type HeaderStyle = "male" | "down" | "female" | "holes";
export const CONNECTORS: readonly Kind[] = ["usb-c", "micro-usb", "usb-a", "usb-b", "hdmi", "micro-hdmi", "rj45", "barrel-jack"];

export interface ComponentSpec {
  kind: Kind;
  /** Its tag on the board (shape-of board NAME) and the port-NAME / led-NAME it makes. */
  name: string;
  /** Its body's centre on the board. */
  x: number; y: number;
  /** Degrees counter-clockwise; a connector's mouth faces its own -x. */
  rotation?: number;
  layer?: Side;
  /** Body length (its x), width (its y) and height above the face (mm); each kind has a default. */
  size?: [number, number, number];
  /** qfn, qfp, soic, dip, sot23: pins in all; header: pins in a row. */
  pins?: number;
  /** header: rows. */
  rows?: number;
  /** qfn, qfp, soic, header, bga: pitch. */
  pitch?: number;
  style?: HeaderStyle; type?: PassiveType;
  /** led: a colour name, #rrggbb or [r, g, b] in 0..1. */
  color?: string | Rgb;
  /** led: lit, as (attr glow k): a separate clear lens body glowing k times its colour. */
  glow?: number;
}

export interface CatalogBoardSpec {
  /** The file stem: NAME.ink and NAME.json. */
  name: string;
  title?: string; manufacturer?: string; mpn?: string; family?: string;
  /** The plate: length along x from the USB end (x = 0), width centred on y. */
  length?: number; width?: number;
  thickness?: number; cornerRadius?: number;
  /** Or any outline, [x, y] points; cornerRadius then rounds its corners. */
  outline?: [number, number][];
  notches?: { x: number; y: number; width: number; height: number; radius?: number }[];
  soldermask?: string | Rgb; silkscreen?: string | Rgb;
  holes?: { x: number; y: number; diameter: number; land?: number }[];
  traces?: { points: [number, number][]; width?: number; layer?: Side }[];
  /** A PCB meander antenna under the mask: its zone's centre and size, its trace width. */
  antenna?: { x: number; y: number; length: number; width: number; turns?: number; trace?: number; layer?: Side };
  labels?: { text: string; x: number; y: number; size?: number; rotation?: number; layer?: Side }[];
  components?: ComponentSpec[];
  /** Write require probes of the board's size, its holes and its ports. */
  includeProbes?: boolean;
  "firmware-profile"?: unknown; "hw-contract"?: unknown;
}

export interface CatalogPort { name: string; tag: string; kind: Kind; origin: V3; outward: V3 }

export interface GeneratedCatalogBoard {
  name: string; ink: string;
  record: Record<string, unknown>;
  ports: CatalogPort[];
  mounts: { name: string; x: number; y: number; diameter: number }[];
  /** LEDs drawn lit: their led-NAME body and glow. */
  lit: { body: string; glow: number }[];
}

/** A pad in its part's frame: w along the part's x, h along its y; hole: plated through. */
export interface Pad { x: number; y: number; w: number; h: number; round?: boolean; hole?: number; one?: boolean; neg?: boolean }

export interface Comp {
  kind: Kind; name: string; tag: string;
  x: number; y: number; rot: number; layer: Side;
  L: number; W: number; H: number;
  pads: Pad[];
  passive?: PassiveType; style?: HeaderStyle; rgb?: Rgb; glow?: number; pitch?: number; sourceId?: string;
}

export interface Board {
  name: string; source: string; bt: number;
  /** The plate's outline as a 2D field, and its points (for the record and the probes). */
  outline: string;
  outlinePts: [number, number][];
  cornerRadius: number; drills: string[];
  mounts: { x: number; y: number; d: number; land?: number }[];
  /** The faces: a Circuit JSON pcb-sdf.ts reads (board colours, pads, traces, silkscreen). */
  cj: CircuitJson;
  comps: Comp[];
  /** Whether a board point is the plate's material (for the probes: never a hole, a notch or a cutout). */
  solid: (x: number, y: number) => boolean;
  meta: Record<string, unknown>; notes: string[];
}

// ---------------------------------------------------------------- numbers and looks

/** 2D points as a (vec (vec x y) ...). */
export const vecs = (pts: number[][]) => `(vec ${pts.map(([x, y]) => `(vec ${n(x)} ${n(y)})`).join(" ")})`;
/** A round drill of radius r at (x, y). */
export const drill = (r: number, x: number, y: number) => `(move (circle-2d ${n(r)}) ${n(x)} ${n(y)} 0)`;
export const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));
/** The keys of o that are set, in keys' order. */
export const pick = (o: object, keys: readonly string[]) =>
  Object.fromEntries(keys.filter((k) => (o as Record<string, unknown>)[k] !== undefined).map((k) => [k, (o as Record<string, unknown>)[k]]));

/** The looks part-sdf.ts has, and a few of a catalog board's own. */
export const LK = {
  ...LOOK,
  /** A module's nickel-silver shield can. */
  shield: "(vec 0.79 0.8 0.82) 1 0.46",
  substrate: "(vec 0.035 0.05 0.07) 0 0.42",
  antenna: "(vec 0.09 0.12 0.16) 0 0.3",
  /** A BGA's laminate. */
  laminate: "(vec 0.2 0.22 0.13) 0 0.55",
  /** A side switch's moulded housing. */
  white: "(vec 0.93 0.93 0.91) 0 0.5",
  mlcc: "(vec 0.72 0.6 0.42) 0 0.55",
  /** A diode's cathode band. */
  band: "(vec 0.78 0.79 0.8) 0 0.45",
};

/** An LED's colour: [r, g, b], #rrggbb, or a name bridge.ts knows (red when none). */
export function ledRgb(c: string | Rgb | undefined): Rgb {
  if (Array.isArray(c)) return c;
  const hex = c?.trim().match(/^#?([0-9a-f]{6})$/i)?.[1];
  if (hex) return [0, 2, 4].map((i) => r6(parseInt(hex.slice(i, i + 2), 16) / 255)) as Rgb;
  return ledColor(c).match(/\(vec ([^)]*)\)/)![1].split(/\s+/).map(Number) as Rgb;
}

// ---------------------------------------------------------------- each kind's defaults

export const SIZE: Record<Kind, V3> = {
  "usb-c": [7.35, 8.94, 3.26], "micro-usb": [5, 7.5, 2.5], "usb-a": [14, 13.1, 5.7], "usb-b": [16.3, 12, 10.9],
  hdmi: [11.5, 15, 6], "micro-hdmi": [7.5, 6.6, 3], rj45: [21.3, 15.9, 13.4], "barrel-jack": [14.4, 9, 11],
  qfn: [5, 5, 0.9], qfp: [7, 7, 1.6], soic: [4.9, 3.9, 1.65], dip: [10.16, 6.35, 4.5], bga: [10, 10, 1.2], sot23: [2.9, 1.3, 1.1],
  "rf-module": [25.5, 18, 3.1], crystal: [3.2, 2.5, 0.8], button: [6, 6, 4.3], "side-button": [4, 2.9, 1.8],
  header: [2.54, 2.54, 8.5], passive: [1.6, 0.8, 0.45], led: [1.6, 0.8, 0.6],
};
export const PASSIVE: Record<PassiveType, V3> = {
  resistor: [1.6, 0.8, 0.45], capacitor: [1.6, 0.8, 0.8], inductor: [2, 1.25, 1], diode: [2.6, 1.6, 1.1], electrolytic: [6.6, 6.6, 5.8],
};
export const PINS: Partial<Record<Kind, number>> = { qfn: 32, qfp: 48, soic: 8, dip: 8, sot23: 3, header: 4 };
export const PITCH: Partial<Record<Kind, number>> = { qfn: 0.5, qfp: 0.5, soic: 1.27, dip: 2.54, header: 2.54, bga: 0.8 };
