// Does the part ordered sit on the pads drawn for it?
//
// The pinout check asks which function each pad carries, by the pad's number. A 48-pin order code on 32 pads, or a
// chip whose leads end short of its pads, passes that and every rule of the board house. Where a part number says its
// package, this puts each lead's foot on the drawn pads: enough of them, each foot on the pad of its own number, and,
// for a button, the feet that are one piece of metal on one net. A part whose package is not known here is not checked.

import type { CircuitJson, El } from "./bridge.ts";
import { QUAD, sizesOf } from "./footprint-names.ts";
import { classifyNet } from "./erc/nets.ts";
import { partNumbers } from "./pinout.ts";
import { type SupplierPad, type SupplierPart, recordOf, slotAngle } from "./supplier-part.ts";
import { pin1End } from "./part-choice.ts";

/** Where a lead touches the board (mm, part centred, seen from above): its pin, or for a button the terminal it is part of. */
interface Foot { x: number; y: number; w: number; h: number; pin?: number; terminal?: string }
interface Body {
  what: string; footprint: string; feet: Foot[]; source: string;
  /** The side of the square metal pad under it (mm), where it has one. */
  exposed?: number;
  /** The least hole its legs go through (mm), for a part that stands in holes. */
  hole?: number;
}

const n2 = (v: number) => String(+v.toFixed(2));

/** Feet of two or four rows, counted anticlockwise from the top of the left side. `tip` is where a lead ends. */
function rows(perSide: [left: number, bottom: number], tip: [x: number, y: number], foot: number, width: number, pitch: number): Foot[] {
  const [ny, nx] = perSide, out: Foot[] = [];
  const add = (x: number, y: number, side: boolean) => out.push({ x, y, w: side ? foot : width, h: side ? width : foot, pin: out.length + 1 });
  for (let i = 0; i < ny; i++) add(foot / 2 - tip[0], ((ny - 1) / 2 - i) * pitch, true);
  for (let i = 0; i < nx; i++) add((i - (nx - 1) / 2) * pitch, foot / 2 - tip[1], false);
  for (let i = 0; i < ny; i++) add(tip[0] - foot / 2, (i - (ny - 1) / 2) * pitch, true);
  for (let i = 0; i < nx; i++) add(((nx - 1) / 2 - i) * pitch, tip[1] - foot / 2, false);
  return out;
}
/** A lead's nominal width at a pitch: MS-026's b, and near enough TSSOP's. */
const leadWidth = (pitch: number) => (pitch >= 0.8 ? 0.37 : pitch >= 0.65 ? 0.3 : pitch >= 0.5 ? 0.22 : 0.18);

/** An LQFP's leads end 1 mm outside its body, their feet 0.6 mm long. */
const lqfpFeet = (pins: number, [w, h, p] = QUAD[pins][0]): Foot[] => rows([pins / 4, pins / 4], [w / 2 + 1, h / 2 + 1], 0.6, leadWidth(p), p);

const ST = "ST's order codes: the pin count letter, then the package's";
const ST_PINS: Record<string, number> = { K: 32, C: 48, R: 64, V: 100, Z: 144, I: 176, B: 208 };
/** ST's UFQFPN bodies and the metal pad under them (mm; DS12232 tables 78, 80 and 83); 0.5 mm pitch, terminals 0.4 mm long. The 28-pin one has no pad. */
const ST_QFN: Record<string, [pins: number, body: number, exposed?: number]> = { G: [28, 4], K: [32, 5, 3.5], C: [48, 7, 5.6] };

function stm32(m: string): Body | null {
  const code = /^STM32(?:[CFGHLU][0-9][0-9A-Z]{2}|W[A-Z][0-9][0-9A-Z])([A-Z])[0-9A-Z]([TPU])[0-9]/.exec(m);
  if (!code) return null;
  const [, count, pack] = code;
  if (pack === "T" && ST_PINS[count]) {
    const pins = ST_PINS[count], [w, h, p] = QUAD[pins][0];
    return { what: `a ${pins}-pin LQFP, ${w} x ${h} mm, its leads ${p} mm apart`, footprint: sizesOf("lqfp", pins)[0][1], feet: lqfpFeet(pins), source: ST };
  }
  if (pack === "P" && count === "F") return { what: "a TSSOP-20, its leads 0.65 mm apart", footprint: sizesOf("tssop", 20)[0][1], feet: rows([10, 0], [3.2, 0], 0.6, leadWidth(0.65), 0.65), source: ST };
  if (pack === "U" && ST_QFN[count]) {
    const [pins, w, exposed] = ST_QFN[count];
    return { what: `a ${pins}-pin UFQFPN, ${w} x ${w} mm, its terminals 0.5 mm apart`, footprint: exposed ? `qfn${pins}_w${w + 1}mm_h${w + 1}mm_p0.5mm_pl0.875mm_pw0.25mm_thermalpad${exposed}x${exposed}mm` : "kicad:Package_DFN_QFN/QFN-28_4x4mm_P0.5mm",
      feet: rows([pins / 4, pins / 4], [w / 2, w / 2], 0.4, 0.25, 0.5), exposed, source: ST };
  }
  return null;
}

/** Four-legged buttons: the part, half its span lead tip to lead tip, half the way between its rows, a foot, lands, and whose drawing. */
const BUTTONS: [part: RegExp, tip: number, row: number, foot: [w: number, h: number], footprint: string, source: string, hole?: number][] = [
  [/^TS-1187A-/, 3.2, 1.85, [0.5, 0.5], "smdpushbutton4_px6mm_py3.7mm_pw1mm_ph0.75mm", "XKB drawing TS-1187A-X-X-X, A2"],
  [/^TL3342/, 3.2, 1.85, [0.5, 0.5], "smdpushbutton4_px6.3mm_py3.8mm_pw1.7mm_ph1mm", "E-Switch TL3342"],
  [/^TL3305/, 3.75, 1.5, [0.6, 0.7], "smdpushbutton4_px7.2mm_py3mm_pw1.6mm_ph1.4mm", "E-Switch TL3305"],
  [/^KH-6X6X[\d.]+H-STM/, 4.5, 2.25, [0.6, 0.7], "smdpushbutton4_px9mm_py4.5mm_pw1mm_ph1mm", "Kinghelm RS6647WA-LF"],
  [/^B3F-10[0-6][0-9]/, 3.4, 2.25, [0.3, 0.7], "pushbutton", "Omron B3F, 6 x 6 mm models", 0.9],
];
/** The two feet farther apart are one piece of metal on every one of them: the switch is between the rows. */
function button(m: string): Body | null {
  const b = BUTTONS.find(([part]) => part.test(m));
  if (!b) return null;
  const [, tip, row, [w, h], footprint, source, hole] = b;
  return {
    what: `a button whose leads ${n2(2 * tip)} mm apart are joined inside it, two and two`, footprint, source, hole,
    feet: [-1, 1].flatMap((x) => [-1, 1].map((y) => ({ x: x * (tip - w / 2), y: y * row, w, h, terminal: y > 0 ? "one side" : "the other" }))),
  };
}

/** The body a part number names, or null where this file does not know it. */
export const bodyOf = (partNumber: unknown): Body | null => {
  const m = typeof partNumber === "string" ? partNumber.trim().toUpperCase() : "";
  return m ? stm32(m) ?? button(m) : null;
};

type Point = [x: number, y: number];
/** A pad about its part's middle: its box, and its true outline where that is no plain rectangle. */
export interface Pad { x: number; y: number; w: number; h: number; number: number | null; /** What the board calls the pin on it, and whether anything is wired to it. */ names?: string[]; wired?: boolean; net?: string; hole?: number; /** Its drill's longest way across: no copper there. */ drilled?: number; slotAngle?: number; /** A bare hole, for a peg. */ peg?: boolean; outline?: Point[]; /** Where its middle is on the board. */ on?: Point }

const box = (p: { x: number; y: number; w: number; h: number }): Point[] => [[p.x - p.w / 2, p.y - p.h / 2], [p.x + p.w / 2, p.y - p.h / 2], [p.x + p.w / 2, p.y + p.h / 2], [p.x - p.w / 2, p.y + p.h / 2]];
const round = (x: number, y: number, r: number): Point[] => Array.from({ length: 48 }, (_, i) => [x + r * Math.cos(i * Math.PI / 24), y + r * Math.sin(i * Math.PI / 24)]);
function inside(outline: Point[], [x, y]: Point): boolean {
  let within = false;
  for (let i = 0, j = outline.length - 1; i < outline.length; j = i++) {
    const [a, b] = outline[i], [c, d] = outline[j];
    if (b > y !== d > y && x < (c - a) * (y - b) / (d - b) + a) within = !within;
  }
  return within;
}
/** The share of a foot's length that has at least `width` of the foot's width on an outline, read on a grid of 20 x 20 points. */
function held(f: Omit<Foot, "pin">, outline: Point[], width: number, drilled?: Pad): number {
  const along = f.w >= f.h, N = 20, step = (i: number) => (i + 0.5) / N - 0.5;
  let length = 0;
  for (let i = 0; i < N; i++) {
    let across = 0;
    for (let j = 0; j < N; j++) {
      const at: Point = along ? [f.x + step(i) * f.w, f.y + step(j) * f.h] : [f.x + step(j) * f.w, f.y + step(i) * f.h];
      if (inside(outline, at) && !(drilled?.drilled && Math.hypot(at[0] - drilled.x, at[1] - drilled.y) < drilled.drilled / 2)) across++;
    }
    if (across >= width * N) length++;
  }
  return length / N;
}
/** A foot and a pad whose boxes do not meet need no closer look. */
const meet = (f: Foot, p: Pad) => Math.abs(f.x - p.x) < (f.w + p.w) / 2 && Math.abs(f.y - p.y) < (f.h + p.h) / 2;
/** A foot is landed with three quarters of its length and half its width on copper (IPC-A-610, class 2). */
const landed = (f: Foot, p: Pad) => meet(f, p) && held(f, p.outline ?? box(p), 0.5, p) >= 0.75;
/** A leg goes into a hole whole or not at all. */
const threaded = (f: Foot, p: Pad) => held(f, round(p.x, p.y, p.hole! / 2), 1) === 1;
const turned = (p: Pad): Pad => ({ ...p, x: -p.y, y: p.x, w: p.h, h: p.w, slotAngle: p.slotAngle === undefined ? undefined : p.slotAngle + 90, outline: p.outline?.map(([x, y]): Point => [-y, x]) });

/** A pad's outline on the board. Rounded corners are taken for square ones. */
export function outlineOf(p: El): Point[] {
  if (Array.isArray(p.points)) return p.points.map((q: any): Point => [q.x, q.y]);
  const w = p.width ?? p.rect_pad_width ?? p.outer_width ?? p.outer_diameter ?? 2 * (p.radius ?? 0), h = p.height ?? p.rect_pad_height ?? p.outer_height ?? p.outer_diameter ?? w;
  const a = (Number(p.ccw_rotation ?? p.rect_ccw_rotation) || 0) * Math.PI / 180, turn = ([x, y]: Point): Point => [p.x + x * Math.cos(a) - y * Math.sin(a), p.y + x * Math.sin(a) + y * Math.cos(a)];
  if (!/circle|pill/.test(String(p.shape)) || p.rect_pad_width) return box({ x: 0, y: 0, w, h }).map(turn);
  // A circle, or a pill: its two round ends, each half of one.
  const r = Math.min(w, h) / 2, [dx, dy] = [w / 2 - r, h / 2 - r];
  return round(0, 0, r).map(([x, y]) => turn([x + (x >= 0 ? dx : -dx), y + (y >= 0 ? dy : -dy)]));
}

/** The mask's margins round a pad (left, right, top, bottom): below zero it lies over the pad's edge. */
const margins = (p: El): number[] => ["left", "right", "top", "bottom"].map((k) => p[`soldermask_margin_${k}`] ?? p.soldermask_margin ?? 0);
/** A pad drawn by its corners, its mask over their edges: what is left open is not worked out here. */
const unclear = (p: El) => Array.isArray(p.points) && margins(p).some((m) => m < 0);
/** What of a pad the solder mask leaves open, or null where it covers the pad. An opening wider than the copper adds none. */
function open(p: El): El | null {
  const [l, r, t, b] = margins(p), m = p.soldermask_margin ?? 0;
  if (p.is_covered_with_solder_mask && ![l, r, t, b].some(Boolean)) return null;
  const [left, right, top, bottom] = [l, r, t, b].map((v) => Math.min(0, v));
  if (!left && !right && !top && !bottom) return p;
  if (/rect/.test(String(p.shape)) && p.width) {
    const a = (Number(p.ccw_rotation) || 0) * Math.PI / 180, x = (right - left) / 2, y = (top - bottom) / 2;
    if (p.width + left + right <= 0 || p.height + top + bottom <= 0) return null;
    return { ...p, x: p.x + x * Math.cos(a) - y * Math.sin(a), y: p.y + x * Math.sin(a) + y * Math.cos(a), width: p.width + left + right, height: p.height + top + bottom };
  }
  const less = Object.fromEntries(["width", "height", "outer_width", "outer_height", "outer_diameter", "rect_pad_width", "rect_pad_height"].filter((k) => p[k]).map((k) => [k, p[k] + 2 * m]));
  return Object.values(less).some((v) => v <= 0) || (p.radius && p.radius + m <= 0) ? null : { ...p, ...less, ...(p.radius && { radius: p.radius + m }) };
}

/** A component's pads about their own middle, as its footprint has them: turned back, and from the side it sits on. */
export function padsOf(pcb: El, pads: El[], numberOf: (p: El) => number | null, netOf: (p: El) => string | undefined, usable: (p: El) => boolean, calledBy: (p: El) => Pick<Pad, "names" | "wired" | "peg" | "hole"> = () => ({})): Pad[] {
  const turn = -(Number(pcb.rotation) || 0) * Math.PI / 180, c = Math.cos(turn), s = Math.sin(turn), flip = pcb.layer === "bottom" ? -1 : 1;
  const span = (at: Point[]) => { const xs = at.map((q) => q[0]), ys = at.map((q) => q[1]); return [Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)]; };
  const home = (p: El) => outlineOf(p).map(([x, y]): Point => { const [a, b] = [x - pcb.center.x, y - pcb.center.y]; return [flip * (a * c - b * s), a * s + b * c]; });
  // The middle is the whole footprint's; a pad under the mask is part of that, and takes no solder.
  const all = pads.filter(usable).map((p) => ({ p, whole: home(p), bare: open(p) }));
  if (!all.length) return [];
  const [left, right, bottom, top] = span(all.flatMap((q) => q.whole)), [mx, my] = [(left + right) / 2, (bottom + top) / 2];
  return all.filter((q) => q.bare).map(({ p, bare }) => {
    const at = outlineOf(bare!), mid = span(at), about = home(bare!).map(([x, y]): Point => [x - mx, y - my]), [x0, x1, y0, y1] = span(about);
    const angle = slotAngle(p);
    return { x: (x0 + x1) / 2, y: (y0 + y1) / 2, w: x1 - x0, h: y1 - y0, on: [(mid[0] + mid[1]) / 2, (mid[2] + mid[3]) / 2], outline: about, number: numberOf(p), net: netOf(p), hole: p.type === "pcb_plated_hole" ? p.hole_diameter ?? Math.min(p.hole_width, p.hole_height) : undefined,
      slotAngle: angle === undefined ? undefined : flip * (angle - (Number(pcb.rotation) || 0)),
      drilled: p.type === "pcb_plated_hole" ? p.hole_diameter ?? Math.max(p.hole_width, p.hole_height) : undefined, ...calledBy(p) };
  });
}

/** The nearest two of some places, middle to middle. */
const pitchOf = (at: { x: number; y: number }[]) => Math.min(...at.flatMap((a, i) => at.slice(i + 1).map((b) => Math.hypot(a.x - b.x, a.y - b.y))));

const UNNUMBERED = "some of its pads have no number to hold its pins to";
/** What keeps a body off its pads, or null where every foot lands. */
export function misfit(body: Pick<Body, "feet" | "hole">, all: Pad[]): string | null {
  const { feet, hole } = body;
  // Legs need holes they go through; feet need copper on the part's own side, which a hole's pad has too.
  const pads = hole ? all.filter((p) => p.hole !== undefined && p.hole >= hole) : all;
  if (hole && pads.length < feet.length) return `it stands on ${feet.length} legs and its footprint has ${pads.length} plated holes of ${n2(hole)} mm or more`;
  if (pads.length < feet.length) return `its footprint has ${pads.length} open pads on its side of the board`;
  const sits = hole ? threaded : landed;
  let on = false, unnumbered = false;
  for (let k = 0, p = pads; k < 4; k++, p = p.map(turned)) {
    if (!feet.every((f) => p.some((q) => sits(f, q)))) continue;
    on = true;
    if (feet[0].pin !== undefined) {
      if (feet.every((f) => p.some((q) => q.number === f.pin && sits(f, q)))) return null;
      if (feet.every((f) => p.some((q) => (q.number === f.pin || q.number === null) && sits(f, q)))) unnumbered = true;
      continue;
    }
    // One piece of metal is one net, and the two pieces are not.
    const nets = new Map<string, Set<string>>();
    for (const f of feet) for (const q of p) if (q.net && sits(f, q)) nets.set(f.terminal!, (nets.get(f.terminal!) ?? new Set()).add(q.net));
    const sides = [...nets.values()];
    if (sides.some((s) => s.size > 1)) return "its pads put leads that are joined inside it on different nets, so it conducts whether pressed or not";
    if (sides.length === 2 && [...sides[0]][0] === [...sides[1]][0]) return "both its sides are on one net, so pressing it does nothing";
    return null;
  }
  if (on) return unnumbered ? UNNUMBERED : "its pads are numbered unlike its pins";
  const reach = (at: { x: number; y: number; w: number; h: number }[]) => Math.max(...at.map((a) => Math.max(Math.abs(a.x) + a.w / 2, Math.abs(a.y) + a.h / 2)));
  return `its leads miss the pads: they end ${n2(reach(feet))} mm from its middle, ${n2(pitchOf(feet))} mm apart, and the pads reach ${n2(reach(pads))} mm, ${n2(pitchOf(pads))} mm apart`;
}

/** A contact's name as compared: a second GND or VBUS is the same supply, and a second CC is not. */
const called = (name: string) => name.toUpperCase().replace(/^((?:GND|VBUS))\d+$/, "$1");
/** The metal shell's tabs, which are one piece: EasyEDA's EH1 to EH4 and what boards call them. */
const SHELL = /^(?:EH|SHELL|SHIELD)\d*$/;
/** Match alternate spellings without conflating separate channels such as G1/G2 or VOUT1/VOUT2. */
const LONG: Record<string, string> = { GATE: "G", SOURCE: "S", DRAIN: "D", BASE: "B", COLLECTOR: "C", EMITTER: "E" };
const ENDS: Record<string, string> = { A: "+", ANODE: "+", POS: "+", POSITIVE: "+", P: "+", K: "-", C: "-", CATHODE: "-", NEG: "-", NEGATIVE: "-", N: "-" };
const kindOf = (name: string, ends: boolean) => {
  const n = name.toUpperCase().replace(/[^A-Z0-9+-]/g, ""), base = n.replace(/\d+$/, ""), short = LONG[base] ?? base;
  if (/^(?:NC|EP|EH|SHELL)$/.test(short)) return short;
  const full = short + n.slice(base.length);
  return (ends ? ENDS[full] : undefined) ?? full;
};
// Supply numbers distinguish contacts, but not a return from a positive rail.
const RETURN = /^(?:[ADPS]?GND[AD]?|[ADP]?VSS[AD]?|VEE)\d*$/, SUPPLY = /^(?:[ADP]?VCC(?:IO|A)?|[ADP]?VDD(?:IO|A)?|VBUS|VIN|VBAT|VPOS)\d*$/;
/** A wired pad the board calls by one name and the supplier by another that it has elsewhere, or a supply the one calls ground; undefined where no name speaks against the drawing. `same`: every wired pad has a name both give it. */
function crossed(theirs: SupplierPad[], under: Pad[][], all: Pad[]): { why?: string; same: boolean } {
  const ends = theirs.length === 2, kinds = (names?: string[]) => [...new Set((names ?? []).map((n) => kindOf(n, ends)).filter(Boolean))], has = theirs.map((f) => kinds(f.names));
  // A lone source can be marked S1 on one side and S on the other.
  // Once a second channel exists its number must agree.
  const labels = [...has.flat(), ...all.flatMap(p => kinds(p.names))];
  const single = (x: string, y: string) => /^[GSD]$/.test(x) && y === x + "1" && !labels.some(n => n.startsWith(x) && /^\d+$/.test(n.slice(1)) && n !== y);
  /** PA0_WKUP is PA0, and WKUP. */
  const parts = (names?: string[]) => (names ?? []).flatMap((n) => n.toUpperCase().split(/[_/]+/));
  let same = all.some((p) => p.wired);
  for (const q of all.filter((p) => p.wired)) {
    const i = theirs.findIndex((f, j) => under[j].includes(q) && f.pin === String(q.number)), a = kinds(q.names), b = i < 0 ? [] : has[i];
    if (a.some(n => b.some(m => n === m || single(n, m) || single(m, n))) || (i >= 0 && (parts(theirs[i].names).some((n) => a.includes(n)) || parts(q.names).some((n) => b.includes(n))))) continue;
    same = false;
    if (!a.length || !b.length) continue;
    const elsewhere = theirs.find((_, j) => j !== i && has[j].some((n) => a.includes(n)));
    const supply = (a.some((n) => RETURN.test(n)) && b.some((n) => SUPPLY.test(n))) || (a.some((n) => SUPPLY.test(n)) && b.some((n) => RETURN.test(n)));
    if (elsewhere || supply) return { same: false, why: `pad ${q.number} is ${q.names!.join("/")} here and ${theirs[i].names!.join("/")} on the part` };
  }
  return { same };
}
/** What a USB-C socket must have right to be safe to plug in. */
const USB = ["VBUS", "GND", "CC1", "CC2"];

/** How the pads drawn and those a supplier draws for its part compare: `turn` is the quarter turns that bring the board's onto the supplier's, where they are one. */
export function compare(record: SupplierPart, drawn: Pad[], leg?: number, joined = false): { why: string } | { turn: number; by: "number" | "name"; /** Every wired pad has a name both give it. */ named?: boolean } {
  const all = drawn.filter((p) => !p.peg);
  if (!all.length) return { why: "it has no pads" };
  // Middle to middle of where the pads are, whatever size either draws them.
  const middle = (at: { x: number; y: number }[]) => (["x", "y"] as const).map((k) => (Math.min(...at.map((p) => p[k])) + Math.max(...at.map((p) => p[k]))) / 2);
  const [mx, my] = middle(record.pads), [ox, oy] = middle(all), ours: Pad[] = drawn.map((p) => ({ ...p, x: p.x - ox, y: p.y - oy, outline: p.outline?.map(([x, y]): Point => [x - ox, y - oy]) }));
  if (leg && record.pads.some((p) => (p.hole ?? 0) > HEADER_HOLE)) leg = undefined;
  const theirs = record.pads.map((p) => ({ ...p, x: p.x - mx, y: p.y - my, hole: p.hole && (leg ?? p.hole) }));
  if (!theirs.length) return { why: `JLCPCB's record of ${record.number} has no pads to compare` };
  const pegs = (record.pegs ?? []).map((p) => ({ ...p, x: p.x - mx, y: p.y - my }));
  type Theirs = (typeof theirs)[number];
  const there = (f: Theirs, p: Pad) => (f.hole ? p.hole !== undefined && Math.hypot(f.x - p.x, f.y - p.y) <= NEAR : p.hole === undefined && landed(f as unknown as Foot, p));
  let tight: { ours: number; theirs: number; what: string } | undefined, unlike: string | undefined, unheld = false;
  for (let k = 0, every = ours; k < 4; k++, every = every.map(turned)) {
    const p = every.filter((q) => !q.peg);
    const under = theirs.map((f) => p.filter((q) => there(f, q)));
    if (under.some((qs) => !qs.length)) continue;
    const pegged = pegs.map((g) => every.find((q) => q.peg && Math.hypot(g.x - q.x, g.y - q.y) <= NEAR));
    const drills = [...theirs.flatMap((f, i) => { const q = under[i][0]; return f.hole ? [{ theirs: f.hole, ours: q.hole ?? 0, what: "holes" }, ...(f.slot && !leg ? [{ theirs: f.slot, ours: q.drilled ?? 0, what: "slots" }] : [])] : []; }),
      ...pegs.flatMap((g, i) => (pegged[i] ? [{ theirs: g.hole, ours: pegged[i]!.hole ?? 0, what: "peg holes" }] : []))];
    const small = drills.find((h) => h.ours < h.theirs - 1e-6);
    const numbered = theirs.every((f, i) => under[i].some((q) => String(q.number) === f.pin));
    const names = numbered ? undefined : misnamed(theirs, under, p);
    if (names) { unlike ??= names; continue; }
    if (pegged.some((q) => !q)) { unheld = true; continue; }
    if (!small && !leg && theirs.some((f, i) => {
      const q = under[i][0];
      if (!f.slot || f.slot <= (q.hole ?? 0)) return false;
      return f.slotAngle === undefined || q.slotAngle === undefined || Math.abs(Math.sin((q.slotAngle - f.slotAngle) * Math.PI / 180)) > 1e-9;
    })) return { why: "its slot direction could not be matched to the supplier's drawing" };
    if (!small && !numbered) return { turn: k, by: "name", named: true };
    // A pin of the board's on a pad the part has nothing for is a part with fewer pins.
    const bare = !small && p.find((q) => q.number !== null && !under.some((qs) => qs.some((o) => o === q || o.number === q.number)));
    if (bare) return { why: `its pad ${bare.number} has nothing of ${record.number} on it` };
    const said = joined ? { same: false } : crossed(theirs, under, p);
    if (!small && said.why) return { why: `${said.why}, by the supplier's record of ${record.number}` };
    if (!small) return { turn: k, by: "number", named: said.same };
    tight = small;
  }
  if (tight) return { why: `its ${n2(tight.ours)} mm ${tight.what} are smaller than the ${n2(tight.theirs)} mm ${leg ? "its pins need" : `the supplier drills for ${record.number}`}` };
  if (unheld) return { why: `it stands on ${pegs.length} peg${pegs.length > 1 ? "s" : ""} by the supplier's drawing of ${record.number}, and the board has no hole where ${pegs.length > 1 ? "each" : "it"} goes` };
  return { why: unlike ? `its pads are numbered unlike those the supplier draws for ${record.number}, ${unlike}` : `its pads differ from the ones JLCPCB draws for ${record.number}` };
}
/** A supplier's record with its pads where the part's own drawing puts its leads, where Ink has that: the maker's word on where they are, the supplier's on what each is called. */
function heldBy(record: SupplierPart | undefined, body: Body | null): SupplierPart | undefined {
  const feet = new Map((body?.feet ?? []).filter((f) => f.pin).map((f) => [String(f.pin), f])), pads = record?.pads.filter((p) => feet.has(p.pin)) ?? [];
  if (!record || !feet.size || pads.length !== feet.size) return record;
  const at = [...feet.values()], half = (k: "x" | "y", w: "w" | "h", side: 1 | -1) => side * Math.max(...at.map((f) => side * f[k] + f[w] / 2));
  return { ...record, pads: pads.map((p) => { const { x, y, w, h } = feet.get(p.pin)!; return { ...p, x, y, w, h }; }), body: [half("x", "w", -1), half("y", "h", -1), half("x", "w", 1), half("y", "h", 1)] };
}
/** The corners, on the board, of the box round what the supplier draws of a part's body: `turn` is compare's. */
function bodyOnBoard(record: SupplierPart, pcb: El, pads: Pad[], turn: number): Point[] {
  const middle = (at: { x: number; y: number }[]) => (["x", "y"] as const).map((k) => (Math.min(...at.map((p) => p[k])) + Math.max(...at.map((p) => p[k]))) / 2);
  const [mx, my] = middle(record.pads), [ox, oy] = middle(pads.filter((p) => !p.peg)), [l, b, r, t] = record.body!, by = pads.find((p) => p.on)!;
  const a = (Number(pcb.rotation) || 0) * Math.PI / 180, c = Math.cos(a), s = Math.sin(a), flip = pcb.layer === "bottom" ? -1 : 1;
  return ([[l, b], [r, b], [r, t], [l, t]] as Point[]).map(([x, y]) => {
    let q: Point = [x - mx, y - my];
    for (let k = 0; k < turn; k++) q = [q[1], -q[0]];
    const dx = flip * (q[0] + ox - by.x), dy = q[1] + oy - by.y;
    return [by.on![0] + dx * c - dy * s, by.on![1] + dx * s + dy * c];
  });
}
/** How far (mm) two boxes reach into each other, the shortest way out. */
function overlap(a: Point[], b: Point[]): number {
  let least = Infinity;
  for (const box of [a, b]) for (const i of [0, 1]) {
    const [ex, ey] = [box[i + 1][0] - box[i][0], box[i + 1][1] - box[i][1]], long = Math.hypot(ex, ey) || 1, on = (at: Point[]) => at.map(([x, y]) => (x * ex + y * ey) / long), [p, q] = [on(a), on(b)];
    least = Math.min(least, Math.max(...p) - Math.min(...q), Math.max(...q) - Math.min(...p));
  }
  return least;
}
/** What keeps the names of pads that lie on each other from being the same contacts, for every one that is wired; undefined where all agree. */
function misnamed(theirs: SupplierPad[], under: Pad[][], all: Pad[]): string | undefined {
  const wired = all.filter((p) => p.wired), met = new Set<Pad>(), agreed = new Set<string>();
  for (const [i, f] of theirs.entries()) for (const q of under[i].filter((p) => p.wired)) {
    const a = (q.names ?? []).map(called), b = (f.names ?? []).map(called), same = a.find((n) => b.includes(n)) ?? (a.some((n) => SHELL.test(n)) && b.some((n) => SHELL.test(n)) ? "SHELL" : undefined);
    if (!b.length) return `and its record does not name them: compare each with the datasheet`;
    if (!same) return `and pad ${q.number} is ${q.names?.join("/") || "not named"} here where the supplier's ${f.pin} is ${f.names!.join("/")}: compare them with the datasheet`;
    met.add(q);
    agreed.add(same);
  }
  const alone = wired.find((p) => !met.has(p));
  if (alone) return `and pad ${alone.number} (${alone.names?.join("/") || "not named"}) has none of the supplier's under it`;
  // One of a kind on either side: a name given twice says nothing of which is which.
  const twice = [...agreed].find((n) => !/^(?:GND|VBUS|SHELL)$/.test(n) && theirs.filter((f) => (f.names ?? []).map(called).includes(n)).length > 1);
  if (twice) return `and the supplier's record names ${twice} twice`;
  const usb = theirs.some((f) => (f.names ?? []).map(called).some((n) => /^CC\d?$/.test(n))) || all.some((p) => (p.names ?? []).map(called).some((n) => /^CC\d?$/.test(n)));
  const missing = usb ? USB.filter((n) => !agreed.has(n)) : [];
  if (missing.length) return `and ${missing.join(", ")} could not be matched by name: compare them with the datasheet`;
  return wired.length ? undefined : "and nothing on it is wired to tell them by";
}
/** What keeps the pads drawn from being those the supplier draws for the part ordered, or null where they are. A supplier's pad is its part's foot and some room round it, so holding it as a foot is held asks more, never less. */
export function unlike(record: SupplierPart, all: Pad[], leg?: number): string | null {
  const found = compare(record, all, leg);
  return "why" in found ? found.why : null;
}
/** How far from a supplier's hole the board's may be (mm): the room a leg has in it. */
const NEAR = 0.1;
/** How far two parts' drawings may reach into each other (mm): a supplier's box takes in its marks and lines too. */
const ROOM = 0.3;
/** The posts of a 2.54 mm header are 0.64 mm square, 0.91 mm across their corners. What needs a wider hole than suppliers drill for those is no such header. */
const HEADER_LEG = 0.95, HEADER_HOLE = 1.2;
/** A chip resistor's, capacitor's or LED's size is its package: its pads were held to that size when its name was checked (footprint-names.ts). */
const CHIP = /^(?:res|cap|led|diode)?(?:0201|0402|0603|0805|1206|1210|2010|2512)(?:_(?:non)?polarized)?$/;

/** The pad that lies under most of the metal pad in the part's middle. */
const underMiddle = (side: number, pads: Pad[]) => pads.find((p) => held({ x: 0, y: 0, w: side, h: side }, p.outline ?? box(p), 0.7, p) >= 0.7);

/** Each part whose package its number names, held to the pads drawn for it. */
export function validateLanding(cj: CircuitJson): { errors: { type: string; message: string }[]; warnings: { type: string; message: string }[]; unverified: string[]; /** Parts whose every wired pin the supplier's record calls by the same name. */ named?: Set<string> } {
  const named = new Set<string>(), wiredPorts = new Set(cj.filter((e) => e.type === "source_trace").flatMap((e) => e.connected_source_port_ids ?? []));
  const errors: { type: string; message: string }[] = [], warnings: { type: string; message: string }[] = [], unverified: string[] = [], twoPads: string[] = [];
  const pads = new Map<string, El[]>(), holes = new Map<string, El[]>(), pcbs = new Map<string, El>(), ports = new Map<string, El>(), pcbPorts = new Map<string, El>();
  for (const e of cj) {
    if (e.type === "pcb_hole" && typeof e.pcb_component_id === "string") holes.set(e.pcb_component_id, [...(holes.get(e.pcb_component_id) ?? []), { ...e, shape: "circle", outer_diameter: e.hole_diameter ?? Math.min(e.hole_width, e.hole_height) }]);
    else if ((e.type === "pcb_smtpad" || e.type === "pcb_plated_hole") && typeof e.pcb_component_id === "string") pads.set(e.pcb_component_id, [...(pads.get(e.pcb_component_id) ?? []), e]);
    else if (e.type === "pcb_component") pcbs.set(e.source_component_id, e);
    else if (e.type === "source_port") ports.set(e.source_port_id, e);
    else if (e.type === "pcb_port") pcbPorts.set(e.pcb_port_id, e);
  }
  const netNames = new Map<string, string[]>();
  for (const e of cj) if (e.type === "source_net" && typeof e.subcircuit_connectivity_map_key === "string") netNames.set(e.subcircuit_connectivity_map_key, [...(netNames.get(e.subcircuit_connectivity_map_key) ?? []), String(e.name)]);
  const portOf = (p: El) => ports.get(pcbPorts.get(p.pcb_port_id)?.source_port_id);
  const numberOf = (p: El) => {
    for (const h of p.port_hints ?? []) { const m = /^(?:pin)?(\d+)$/i.exec(String(h)); if (m) return Number(m[1]); }
    // A pad named by its function alone has its number on the pin it is wired to.
    return portOf(p)?.pin_number ?? null;
  };
  /** What is wrong with the way round a polarised capacitor goes; a diode's and an LED's are compared as the board compiles. */
  const backwards = (sc: El, record: SupplierPart): string | undefined => {
    if (sc.ftype !== "simple_capacitor" || sc.are_pins_interchangeable !== false) return undefined;
    const end = pin1End([...ports.values()].filter((p) => p.source_component_id === sc.source_component_id));
    if (!end || !record.pin1 || end === record.pin1) return undefined;
    return `pin 1 is its ${end === "anode" ? "+" : "-"} here and the ${record.pin1 === "anode" ? "+" : "-"} of ${record.number}, so it would be fitted backwards. Swap its pin labels, and wire + to the higher voltage`;
  };
  const bodies: { name: string; layer: string; at: Point[] }[] = [];
  for (const sc of cj) {
    if (sc.type !== "source_component") continue;
    const name = sc.name ?? sc.source_component_id, body = bodyOf(sc.manufacturer_part_number);
    const pcb = pcbs.get(sc.source_component_id), drawn = pcb && pads.get(pcb.pcb_component_id);
    const footprint = typeof sc.footprint === "string" ? sc.footprint.trim() : "";
    if (body && pcb && drawn?.length && !drawn.some(unclear)) {
      // A surface-mount pad on the other face is no pad for it.
      const at = padsOf(pcb, drawn, numberOf, (p) => portOf(p)?.subcircuit_connectivity_map_key, (p) => p.type === "pcb_plated_hole" || p.layer === pcb.layer);
      const why = misfit(body, at);
      const is = `${name}: ${sc.manufacturer_part_number} is ${body.what} (${body.source})`;
      if (why === UNNUMBERED) unverified.push(`${name}: ${sc.manufacturer_part_number} sits on its pads, but ${why}`);
      if (why && why !== UNNUMBERED) errors.push({ type: "pcb_part_does_not_fit_error", message: `${is}, but ${why}. Use footprint="${body.footprint}", or order a part that fits the pads` });
      else if (body.exposed) {
        const under = underMiddle(body.exposed, at), nets = (under?.net && netNames.get(under.net)) || [];
        const metal = `${is}, with a ${body.exposed} x ${body.exposed} mm metal pad under it that is its ground`;
        if (!under) warnings.push({ type: "pcb_exposed_pad_warning", message: `${metal}, and nothing is drawn for it. Use footprint="${body.footprint}" and join the thermalpad to ground` });
        else if (nets.some((net) => classifyNet(net)?.role === "power")) errors.push({ type: "pcb_part_does_not_fit_error", message: `${metal}, and the pad there is on ${nets.map((net) => `net.${net}`).join(", ")}: join it to ground` });
        else if (!nets.some((net) => classifyNet(net)?.role === "ground")) warnings.push({ type: "pcb_exposed_pad_warning", message: `${metal}, and the pad there is not on a ground net: join the thermalpad to ground` });
      }
      if (why) continue;
    }
    if (!pcb) continue;
    // A supplier's record of the part ordered says where its pads are. What neither it nor the part's size settles is said, not passed over.
    const record = heldBy(recordOf(sc), body);
    // A missing drawing or a bad fit does not cancel an explicit polarity mismatch.
    if (record && !sc.do_not_place && !pcb.do_not_place) {
      const wrong = backwards(sc, record);
      if (wrong) errors.push({ type: "pcb_pinout_polarity_error", message: `${name}: ${wrong}` });
    }
    if (record && drawn?.some(unclear)) { unverified.push(`${name}: one of its pads is a shape Ink cannot compare with the supplier's`); continue; }
    if (record && drawn?.length) {
      const at = padsOf(pcb, [...drawn, ...(holes.get(pcb.pcb_component_id) ?? [])], numberOf, () => undefined, (p) => p.type !== "pcb_smtpad" || p.layer === pcb.layer, (p) => {
        if (p.type === "pcb_hole") return { peg: true, hole: p.outer_diameter };
        const port = portOf(p), names = [port?.name, ...(port?.port_hints ?? [])].filter((h) => h && !/^(pin)?\d+$/i.test(h) && !/^unnamed_/.test(h));
        return { names: [...new Set<string>(names)], wired: port ? wiredPorts.has(port.source_port_id) : false };
      });
      const found = compare(record, at, sc.ftype === "simple_pin_header" && Math.abs(pitchOf(at.filter((p) => !p.peg)) - 2.54) < 0.01 ? HEADER_LEG : undefined, /^simple_(push_button|switch)$/.test(sc.ftype));
      if ("why" in found) unverified.push(`${name}: ${found.why}`);
      else if (found.named) named.add(name);
      if ("why" in found) continue;
      if (record.body) bodies.push({ name, layer: pcb.layer, at: bodyOnBoard(record, pcb, at, found.turn) });
      continue;
    }
    if (drawn?.length === 2 && CHIP.test(footprint) && /^simple_(resistor|capacitor|led|inductor)$/.test(sc.ftype)) continue;
    if (body && !drawn?.some(unclear)) continue;
    const { partNumber, lcsc } = partNumbers(sc);
    const order = partNumber || (lcsc[0] ? `LCSC ${lcsc[0]}` : "no part number");
    if (drawn?.length === 2) twoPads.push(name);
    else unverified.push(`${name}: ${order} on ${drawn?.length ?? 0} pads${footprint ? ` (${footprint})` : ""}`);
  }
  for (const [i, a] of bodies.entries()) for (const b of bodies.slice(i + 1)) {
    const into = a.layer === b.layer ? overlap(a.at, b.at) : 0;
    if (into > ROOM) unverified.push(`${a.name}: as its supplier draws it, it reaches ${n2(into)} mm over ${b.name}`);
  }
  if (twoPads.length) unverified.push(`Parts with two pads: ${twoPads.join(", ")}`);
  return { errors, warnings, unverified, ...(named.size && { named }) };
}
