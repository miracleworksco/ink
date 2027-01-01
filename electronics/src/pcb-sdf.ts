// The board's faces as ink fields: copper, solder mask, its openings, the
// silkscreen and the plated barrels, from the Circuit JSON.
//
// After Dekal (github.com/Timot05/Dekal, lib/circuit_*.ml): copper, mask and
// silkscreen are 2D fields in the board's plane, each piece the distance to
// its outline (a trace a line with a width, a pad a rectangle or circle
// turned as its part is, a via a ring), and a layer is the union of its
// pieces. Like Dekal's page, the board itself stays one plate: the layers are
// laid over its faces as paint (std's paint picks a piece's look at the
// point a ray hits), not as solids. So the board's shape, its clearances
// and its frames are the same plate they always were, a board with a
// thousand traces costs the viewer one plate to march, and its copper costs
// only where a ray lands on it (the viewport's paint tree keeps, in each
// cell, only the pieces that reach it).
//
// What a face shows, first match wins:
//   exposed copper (a pad, a plated hole's ring, an untented via) -> its
//     finish (ENIG gold);
//   the mask opened round it, bare laminate (a pad's soldermask_margin);
//   silkscreen (never printed over an opening);
//   copper under the mask (traces, pours, tented vias) -> mask, lighter;
//   the mask.
// Inside the board (a hole's wall, the board's edge): plated barrels where a
// plated hole or via is, else the FR4 core.

import { glyphAdvanceRatio, textMetrics } from "@tscircuit/alphabet";
import { lineAlphabet } from "./runner/gerber-font.ts";
import { byType, type CircuitJson, type El } from "./bridge/types.ts";
import { inkNum as n, r6 } from "./geom.ts";

type Side = "top" | "bottom";
const SIDES: Side[] = ["top", "bottom"];

/** A 2D field placed: turned by rot degrees about its centre, moved to (x, y). */
function at(g: string, x: number, y: number, rot = 0): string {
  const t = rot % 360 ? `(rotate-z ${g} ${n(rot)})` : g;
  return x || y ? `(move ${t} ${n(x)} ${n(y)} 0)` : t;
}

const rectG = (w: number, h: number, r = 0) => (r > 1e-6 ? `(rounded-rect-2d ${n(w)} ${n(h)} ${n(Math.min(r, w / 2, h / 2))})` : `(rect-2d ${n(w)} ${n(h)})`);
const pillG = (w: number, h: number) => `(rounded-rect-2d ${n(w)} ${n(h)} ${n(Math.min(w, h) / 2)})`;
const discG = (r: number) => `(circle-2d ${n(r)})`;

function polygonG(pts: { x: number; y: number; bulge?: number }[], dx = 0, dy = 0): string | null {
  const p = [...pts];
  while (p.length > 3 && Math.hypot(p[0].x - p[p.length - 1].x, p[0].y - p[p.length - 1].y) < 1e-9) p.pop();
  if (p.length < 3) return null;
  return `(polygon (vec ${p.map((q) => `(vec ${n(q.x + dx)} ${n(q.y + dy)}${q.bulge ? ` ${n(q.bulge)}` : ""})`).join(" ")}))`;
}

/** Within r of a polyline: a trace, a silkscreen stroke. */
function strokeG(pts: { x: number; y: number }[], w: number): string | null {
  const p = pts.filter((q, i) => i === 0 || Math.hypot(q.x - pts[i - 1].x, q.y - pts[i - 1].y) > 1e-9);
  if (!p.length || !(w > 0)) return null;
  if (p.length === 1) return `(move ${discG(w / 2)} ${n(p[0].x)} ${n(p[0].y)} 0)`;
  return `(- (polyline-distance-2d (vec ${p.map((q) => `(vec ${n(q.x)} ${n(q.y)})`).join(" ")})) ${n(w / 2)})`;
}

/** An SMD pad's copper. */
function smtPadG(p: El): string | null {
  const rot = p.ccw_rotation ?? 0;
  switch (p.shape) {
    case "rect": case "rotated_rect":
      return at(rectG(p.width, p.height, p.rect_border_radius ?? p.corner_radius ?? 0), p.x, p.y, rot);
    case "circle": return at(discG(p.radius), p.x, p.y);
    case "pill": case "rotated_pill": case "oval":
      return at(p.radius !== undefined && p.radius < Math.min(p.width, p.height) / 2 ? rectG(p.width, p.height, p.radius) : pillG(p.width, p.height), p.x, p.y, rot);
    case "polygon": return Array.isArray(p.points) ? polygonG(p.points) : null;
    default: return null;
  }
}

/** A plated hole's copper (its ring or pad), the same on each face it is on. */
function platedPadG(h: El): string | null {
  const rot = h.ccw_rotation ?? 0;
  switch (h.shape) {
    case "circle": return at(discG(h.outer_diameter / 2), h.x, h.y);
    case "oval": case "pill":
      return at(h.shape === "pill" ? pillG(h.outer_width, h.outer_height) : `(warp (circle-2d 1) (/ x ${n(h.outer_width / 2)}) (/ y ${n(h.outer_height / 2)}) z)`, h.x, h.y, rot);
    case "circular_hole_with_rect_pad": case "pill_hole_with_rect_pad": case "rotated_pill_hole_with_rect_pad":
      return at(rectG(h.rect_pad_width, h.rect_pad_height, h.rect_border_radius ?? 0), h.x, h.y, h.rect_ccw_rotation ?? rot);
    case "hole_with_polygon_pad": return Array.isArray(h.pad_outline) ? polygonG(h.pad_outline, h.x, h.y) : null;
    default: return null;
  }
}

/** A copper pour: rect, polygon, or brep (outer ring less its inner rings; arcs by bulge). */
function pourG(p: El): string | null {
  if (p.shape === "rect") return at(rectG(p.width, p.height), p.center?.x ?? 0, p.center?.y ?? 0, p.rotation ?? 0);
  if (p.shape === "polygon") return Array.isArray(p.points) ? polygonG(p.points) : null;
  if (p.shape === "brep" && p.brep_shape?.outer_ring?.vertices) {
    const outer = polygonG(p.brep_shape.outer_ring.vertices);
    if (!outer) return null;
    const inner = (p.brep_shape.inner_rings ?? []).map((r: El) => polygonG(r.vertices ?? [])).filter(Boolean);
    return inner.length ? `(subtract ${outer} ${inner.join(" ")})` : outer;
  }
  return null;
}

/** Parse a Circuit JSON length in mm (number or string with mm, um, cm, mil, or in unit). */
function parseMm(v: unknown, fallback: number): number {
  if (typeof v === "number" && Number.isFinite(v)) return v;
  if (typeof v === "string") {
    const m = v.trim().match(/^([+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)\s*(mm|um|µm|cm|mil|in)?$/i);
    if (m) {
      const val = Number(m[1]);
      if (Number.isFinite(val)) {
        const u = m[2]?.toLowerCase();
        if (u === "in") return val * 25.4;
        if (u === "mil") return val * 0.0254;
        if (u === "cm") return val * 10;
        if (u === "um" || u === "µm") return val * 1e-3;
        return val;
      }
    }
  }
  return fallback;
}

/** Text as the font can print it: its dashes are all "-", so "−5V" does not lose its sign. */
const letters = (text: unknown) => String(text ?? "").replace(/[\u2010-\u2015\u2212]/g, "-");
/** The characters of a text the font has no letter for, which would be left out of the print. */
export const unprintable = (text: unknown): string[] => [...new Set(letters(text).replace(/\s/g, ""))].filter((ch) => !(lineAlphabet as Record<string, unknown>)[ch]);

/**
 * Silkscreen/copper text as tscircuit's own stroke font (@tscircuit/alphabet, the
 * font its views draw): each glyph a few strokes, font_size the em, the pen
 * the font's own stroke ratio. Bottom text is mirrored, to read from below.
 * When is_knockout is set, the anchor aligns the padded knockout rectangle
 * (mirroring horizontal padding with the glyphs), matching tscircuit.
 */
export function textStrokes(t: El): { segs: [number, number, number, number][]; width: number; box?: { x: number; y: number; w: number; h: number; deg: number } } {
  const F = parseMm(t.font_size, 1);
  if (!(F > 0)) return { segs: [], width: 0 };
  const lines = letters(t.text).split("\n");
  const lh = textMetrics.lineHeightRatio * F;
  const raw: [number, number, number, number][] = [];
  lines.forEach((line, li) => {
    let x = 0;
    const y = -li * lh;
    for (const ch of line) {
      const g = (lineAlphabet as Record<string, { x1: number; y1: number; x2: number; y2: number }[]>)[ch];
      const adv = ((glyphAdvanceRatio as Record<string, number>)[ch] ?? (ch === " " ? textMetrics.spaceWidthRatio : textMetrics.glyphWidthRatio)) * F;
      for (const s of g ?? []) raw.push([x + s.x1 * F, y + s.y1 * F, x + s.x2 * F, y + s.y2 * F]);
      x += adv;
    }
  });
  if (!raw.length) return { segs: [], width: 0 };
  const xs = raw.flatMap((s) => [s[0], s[2]]), ys = raw.flatMap((s) => [s[1], s[3]]);
  const [x0, x1, y0, y1] = [Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)];
  const width = textMetrics.strokeWidthRatio * F;
  const pad = t.is_knockout ? (t.knockout_padding ?? {}) : null;
  const pL = pad ? parseMm(pad.left, 0.2) : 0;
  const pR = pad ? parseMm(pad.right, 0.2) : 0;
  const pT = pad ? parseMm(pad.top, 0.2) : 0;
  const pB = pad ? parseMm(pad.bottom, 0.2) : 0;
  const bx0 = x0 - (pad ? width / 2 + pL : 0);
  const bx1 = x1 + (pad ? width / 2 + pR : 0);
  const by0 = y0 - (pad ? width / 2 + pB : 0);
  const by1 = y1 + (pad ? width / 2 + pT : 0);
  const al = String(t.anchor_alignment ?? "center");
  const mirror = t.layer === "bottom" || t.is_mirrored === true ? -1 : 1;
  // Anchor in the text's own reading frame first, then mirror (matching tscircuit for both ordinary and knockout text).
  const ax = /left/.test(al) ? bx0 : /right/.test(al) ? bx1 : (bx0 + bx1) / 2;
  const ay = /top/.test(al) ? by1 : /bottom/.test(al) ? by0 : (by0 + by1) / 2;
  const a = ((t.ccw_rotation ?? 0) * Math.PI) / 180, c = Math.cos(a), s = Math.sin(a);
  const ox = t.anchor_position?.x ?? 0, oy = t.anchor_position?.y ?? 0;
  const tf = (x: number, y: number): [number, number] => {
    const u = mirror * (x - ax), v = y - ay;
    return [ox + c * u - s * v, oy + s * u + c * v];
  };
  const segs = raw.map(([a1, b1, a2, b2]) => [...tf(a1, b1), ...tf(a2, b2)] as [number, number, number, number]);
  // The padded knockout rectangle's centre on the board and its size in the text's own frame.
  const [bx, by] = tf((bx0 + bx1) / 2, (by0 + by1) / 2);
  const bw = pad ? bx1 - bx0 : x1 - x0 + width;
  const bh = pad ? by1 - by0 : y1 - y0 + width;
  return { segs, width, box: { x: bx, y: by, w: bw, h: bh, deg: t.ccw_rotation ?? 0 } };
}

/**
 * Printed text as the strokes ERC checks and the viewer draws, for the Gerbers: tscircuit's exporter would
 * draw its letters at 0.7 of that size, and up to 0.15 mm away.
 */
export function textAsStrokes(cj: El[]): any[] {
  return cj.flatMap((e) => {
    if (e.type !== "pcb_silkscreen_text" || e.is_knockout) return [e];
    const { segs, width } = textStrokes(e);
    return segs.map(([x, y, u, v], i) => ({ type: "pcb_silkscreen_path", pcb_silkscreen_path_id: `${e.pcb_silkscreen_text_id}_${i}`,
      pcb_component_id: e.pcb_component_id, layer: e.layer, stroke_width: width, route: [{ x, y }, { x: u, y: v }] }));
  });
}

type Pt = { x: number; y: number };

/** A polyline's points less those within tol of the line between their neighbours (Douglas-Peucker). */
function simplify(p: Pt[], tol: number): Pt[] {
  if (p.length < 3) return p;
  const [a, b] = [p[0], p[p.length - 1]];
  const dx = b.x - a.x, dy = b.y - a.y, l = Math.hypot(dx, dy);
  let far = -1, k = 0;
  for (let i = 1; i < p.length - 1; i++) {
    const d = l < 1e-12 ? Math.hypot(p[i].x - a.x, p[i].y - a.y) : Math.abs((p[i].x - a.x) * dy - (p[i].y - a.y) * dx) / l;
    if (d > far) { far = d; k = i; }
  }
  if (far <= tol) return [a, b];
  return [...simplify(p.slice(0, k + 1), tol).slice(0, -1), ...simplify(p.slice(k), tol)];
}

/**
 * Segments joined end to end into polylines (a glyph's strokes are a few polylines), each
 * simplified within tol: a glyph's curves are many short segments, far finer than its pen.
 */
function chains(segs: [number, number, number, number][], tol: number): Pt[][] {
  const out: Pt[][] = [];
  for (const [a, b, c, d] of segs) {
    const last = out[out.length - 1];
    const end = last?.[last.length - 1];
    if (end && Math.abs(end.x - a) < 1e-9 && Math.abs(end.y - b) < 1e-9) last.push({ x: c, y: d });
    else out.push([{ x: a, y: b }, { x: c, y: d }]);
  }
  return out.map((c) => simplify(c, tol));
}

/**
 * Text as strokes of tscircuit's font; knocked out (is_knockout), the box round it less its
 * strokes, padded by knockout_padding.
 */
function textG(e: El): string[] {
  const { segs, width, box } = textStrokes(e);
  // Simplified within a quarter of the pen's width: what that moves is under a pixel of the stroke.
  const strokes = chains(segs, width / 4).map((c) => strokeG(c, width)).filter(Boolean) as string[];
  if (!e.is_knockout || !box) return strokes;
  const rect = at(rectG(box.w, box.h), box.x, box.y, box.deg);
  return [strokes.length ? `(subtract ${rect} ${strokes.length === 1 ? strokes[0] : `(min ${strokes.join(" ")})`})` : rect];
}

function silkG(e: El): string[] {
  const w = e.stroke_width ?? 0.1;
  switch (e.type) {
    case "pcb_silkscreen_path": return [strokeG(e.route ?? [], w)].filter(Boolean) as string[];
    case "pcb_silkscreen_line": return [strokeG([{ x: e.x1, y: e.y1 }, { x: e.x2, y: e.y2 }], w)].filter(Boolean) as string[];
    case "pcb_silkscreen_circle":
      return [e.is_filled ? at(discG(e.radius), e.center.x, e.center.y) : at(`(- (abs (circle-2d ${n(e.radius)})) ${n(w / 2)})`, e.center.x, e.center.y)];
    case "pcb_silkscreen_rect": {
      const g = rectG(e.width, e.height, e.corner_radius ?? 0);
      const out: string[] = [];
      if (e.is_filled) out.push(at(g, e.center.x, e.center.y, e.ccw_rotation ?? 0));
      if (e.has_stroke !== false && !e.is_filled) out.push(at(`(- (abs ${g}) ${n(w / 2)})`, e.center.x, e.center.y, e.ccw_rotation ?? 0));
      return out;
    }
    case "pcb_silkscreen_pill": return [at(`(- (abs ${pillG(e.width, e.height)}) ${n(w / 2)})`, e.center.x, e.center.y, e.ccw_rotation ?? 0)];
    case "pcb_silkscreen_oval":
      return [at(`(- (abs (warp (circle-2d 1) (/ x ${n(e.radius_x)}) (/ y ${n(e.radius_y)}) z)) ${n(w / 2)})`, e.center.x, e.center.y, e.ccw_rotation ?? 0)];
    case "pcb_silkscreen_text": return textG(e);
    default: return [];
  }
}

/** Colours, as tscircuit names them, to linear-ish RGB for the mask and silkscreen. */
const MASK_COLORS: Record<string, [number, number, number]> = {
  green: [0.04, 0.3, 0.13], red: [0.55, 0.06, 0.06], blue: [0.05, 0.16, 0.5], black: [0.03, 0.03, 0.035],
  white: [0.88, 0.88, 0.86], yellow: [0.8, 0.68, 0.08], purple: [0.3, 0.1, 0.42], matte_green: [0.05, 0.27, 0.12],
  matte_black: [0.025, 0.025, 0.028], orange: [0.8, 0.32, 0.04],
};
/** A matte mask (tscircuit's matte_green, matte_black) scatters more than a glossy one. */
const matte = (name: unknown) => typeof name === "string" && /matte/i.test(name);
/** A colour by tscircuit's name (matte_ before any of them), #rrggbb, or [r, g, b] in 0..1. */
function colorOf(name: unknown, fallback: [number, number, number]): [number, number, number] {
  if (Array.isArray(name) && name.length === 3 && name.every((c) => typeof c === "number" && c >= 0 && c <= 1)) return name as [number, number, number];
  if (typeof name !== "string") return fallback;
  const k = name.trim().toLowerCase().replace(/[\s-]+/g, "_");
  const named = MASK_COLORS[k] ?? MASK_COLORS[k.replace(/^matte_/, "")];
  if (named) return named;
  const m = k.replace(/^matte_/, "").match(/^#?([0-9a-f]{6})$/);
  if (m) return [0, 2, 4].map((i) => parseInt(m[1].slice(i, i + 2), 16) / 255) as [number, number, number];
  return fallback;
}
/** A 3-vector (or any) as (vec a b c). */
export const v3 = (c: readonly number[]) => `(vec ${c.map(n).join(" ")})`;

export interface Look { rgb: [number, number, number]; metallic: number; roughness: number }
export type SurfaceLooks = Record<"finish" | "laminate" | "silk" | "under" | "mask" | "core", Look>;

/** How each layer of a face looks, for a board's mask and silkscreen colours. */
export function surfaceLooks(board: El): SurfaceLooks {
  const mask = colorOf(board.solder_mask_color, MASK_COLORS.green);
  const silk = colorOf(board.silkscreen_color, [0.94, 0.94, 0.9]);
  // Copper under the mask shows through it lighter (the mask is thinner over a raised trace) and a
  // little warmer, whatever the mask's colour.
  const under = mask.map((c, i) => r6(Math.min(1, c * 1.15 + 0.07 * [0.72, 0.45, 0.2][i]))) as [number, number, number];
  return {
    finish: { rgb: [0.93, 0.76, 0.42], metallic: 1, roughness: 0.22 }, // ENIG gold
    laminate: { rgb: [0.62, 0.58, 0.4], metallic: 0, roughness: 0.7 },
    silk: { rgb: silk, metallic: 0, roughness: 0.85 },
    under: { rgb: under, metallic: 0, roughness: 0.32 },
    mask: { rgb: mask, metallic: 0, roughness: matte(board.solder_mask_color) ? 0.68 : 0.38 },
    core: { rgb: [0.72, 0.68, 0.48], metallic: 0, roughness: 0.75 }, // FR4 seen at an edge or a hole's wall
  };
}

/** True iff a via spans both outer board faces (not explicitly marked blind or buried). */
export function isThroughVia(v: El): boolean {
  if (v.through_hole === false) return false;
  if (v.topmost_drill_layer && v.topmost_drill_layer !== "top") return false;
  if (v.bottommost_drill_layer && v.bottommost_drill_layer !== "bottom") return false;
  if (Array.isArray(v.layers) && v.layers.length > 0) {
    return v.layers.includes("top") && v.layers.includes("bottom");
  }
  if (v.from_layer && v.to_layer) {
    return [v.from_layer, v.to_layer].includes("top") && [v.from_layer, v.to_layer].includes("bottom");
  }
  return true;
}

/** Which outer faces ("top"/"bottom") a via touches. */
function viaOuterSides(v: El): Side[] {
  if (isThroughVia(v)) return SIDES;
  const touched = new Set<string>();
  for (const l of [v.topmost_drill_layer, v.bottommost_drill_layer, v.from_layer, v.to_layer, ...(Array.isArray(v.layers) ? v.layers : [])]) {
    if (l === "top" || l === "bottom") touched.add(l);
  }
  return SIDES.filter((s) => touched.has(s));
}

/**
 * Solder mask aperture for an SMD pad or plated hole, honoring is_covered_with_solder_mask,
 * negative (mask-defined) soldermask_margin, and per-edge margins on rect pads.
 */
function padMaskAperture(p: El, padG: string, isPlated: boolean): { exposed: string | null; margin: string | null } {
  const m = typeof p.soldermask_margin === "number" ? p.soldermask_margin : 0;
  const hasPerEdge = !isPlated && (p.shape === "rect" || p.shape === "rotated_rect")
    && [p.soldermask_margin_left, p.soldermask_margin_right, p.soldermask_margin_top, p.soldermask_margin_bottom].some((v) => typeof v === "number");
  const ml = hasPerEdge && typeof p.soldermask_margin_left === "number" ? p.soldermask_margin_left : m;
  const mr = hasPerEdge && typeof p.soldermask_margin_right === "number" ? p.soldermask_margin_right : m;
  const mt = hasPerEdge && typeof p.soldermask_margin_top === "number" ? p.soldermask_margin_top : m;
  const mb = hasPerEdge && typeof p.soldermask_margin_bottom === "number" ? p.soldermask_margin_bottom : m;
  const anyNonZero = ml !== 0 || mr !== 0 || mt !== 0 || mb !== 0;
  // Fully covered by solder mask when marked covered with no explicit opening margin.
  if (p.is_covered_with_solder_mask === true && !anyNonZero) return { exposed: null, margin: null };
  if (!anyNonZero) return { exposed: padG, margin: null };
  const anyNeg = ml < 0 || mr < 0 || mt < 0 || mb < 0;
  const anyPos = ml > 0 || mr > 0 || mt > 0 || mb > 0;
  let ap: string | null = null;
  if (!isPlated && (p.shape === "rect" || p.shape === "rotated_rect")) {
    const w = p.width + ml + mr, h = p.height + mt + mb;
    if (!(w > 1e-6 && h > 1e-6)) return { exposed: null, margin: null };
    const rot = p.ccw_rotation ?? 0;
    const rad = (rot * Math.PI) / 180, c = Math.cos(rad), s = Math.sin(rad);
    const dx = (mr - ml) / 2, dy = (mt - mb) / 2;
    const br = p.rect_border_radius ?? p.corner_radius ?? 0;
    ap = at(rectG(w, h, Math.max(0, br + m)), p.x + c * dx - s * dy, p.y + s * dx + c * dy, rot);
  } else if (!isPlated && p.shape === "circle") {
    const r = p.radius + m;
    if (!(r > 1e-6)) return { exposed: null, margin: null };
    ap = at(discG(r), p.x, p.y);
  } else if (isPlated && p.shape === "circle") {
    const r = p.outer_diameter / 2 + m;
    if (!(r > 1e-6)) return { exposed: null, margin: null };
    ap = at(discG(r), p.x, p.y);
  } else {
    ap = `(- ${padG} ${n(m)})`;
  }
  const needClip = anyNeg || (hasPerEdge && (p.rect_border_radius ?? p.corner_radius ?? 0) > 0);
  return {
    exposed: needClip ? `(max ${padG} ${ap})` : padG,
    margin: anyPos ? ap : null,
  };
}

export interface Surface {
  /** defs: the 2D layers (copper-top, ...) and the board's look, (vec color metallic roughness). */
  defs: string[];
  /** Expressions for the PCB's colour, metallic and roughness. */
  color: string; metallic: string; roughness: string;
}

/**
 * The board's faces: its 2D layers as defs, and the look of the PCB at a point. band: how far
 * each face's mask wraps down the board's edge and a hole's wall (a catalog board's 0.08 mm
 * leaves the FR4 core showing between them, as Dekal draws it).
 */
export function boardSurface(cj: CircuitJson, band?: number): Surface {
  const board = cj.find((e) => e.type === "pcb_board") ?? {};
  const t = typeof board.thickness === "number" && board.thickness > 0 ? board.thickness : 1.6;
  const edgeBand = band ?? Math.min(0.08, t * 0.15);
  const copper: Record<Side, string[]> = { top: [], bottom: [] };
  const open: Record<Side, string[]> = { top: [], bottom: [] }; // exposed copper
  const margin: Record<Side, string[]> = { top: [], bottom: [] }; // the mask's opening round it, where wider
  const silk: Record<Side, string[]> = { top: [], bottom: [] };
  const barrels: string[] = [];
  const sideOf = (l: unknown): Side | null => (l === "top" || l === "bottom" ? l : null);
  for (const p of byType(cj, "pcb_smtpad")) {
    const s = sideOf(p.layer), g = smtPadG(p);
    if (!s || !g) continue;
    copper[s].push(g);
    const mask = padMaskAperture(p, g, false);
    if (mask.exposed) open[s].push(mask.exposed);
    if (mask.margin) margin[s].push(mask.margin);
  }
  for (const h of byType(cj, "pcb_plated_hole")) {
    const g = platedPadG(h);
    if (!g) continue;
    barrels.push(g);
    const layers: unknown[] = Array.isArray(h.layers) ? h.layers : SIDES;
    const mask = padMaskAperture(h, g, true);
    for (const s of SIDES) if (layers.includes(s)) {
      copper[s].push(g);
      if (mask.exposed) open[s].push(mask.exposed);
      if (mask.margin) margin[s].push(mask.margin);
    }
  }
  for (const v of byType(cj, "pcb_via")) {
    if (!(v.outer_diameter > 0)) continue;
    const g = at(discG(v.outer_diameter / 2), v.x, v.y);
    if (isThroughVia(v)) barrels.push(g);
    for (const s of viaOuterSides(v)) {
      copper[s].push(g);
      const tented = (s === "top" ? v.tented_on_top : v.tented_on_bottom) ?? v.is_tented ?? (s === "top" ? board.default_via_tented_on_top : board.default_via_tented_on_bottom);
      if (!tented) open[s].push(g);
    }
  }
  for (const t of byType(cj, "pcb_trace")) {
    // Each wire segment route[i] -> route[i+1] uses route[i]'s outgoing layer and width; batch equal consecutive segments.
    const route: El[] = t.route ?? [];
    let run: { x: number; y: number }[] = [];
    let key = "";
    const flush = () => {
      const [layer, w] = key.split("|");
      const s = sideOf(layer);
      if (s && run.length >= 2) { const g = strokeG(run, Number(w)); if (g) copper[s].push(g); }
      run = [];
    };
    for (let i = 0; i + 1 < route.length; i++) {
      const a = route[i], b = route[i + 1];
      let layer: unknown, width: unknown;
      if (a.route_type === "wire" && (b.route_type === "wire" || b.route_type === "via")) {
        layer = a.layer; width = a.width;
      } else if (a.route_type === "via" && b.route_type === "wire") {
        layer = b.layer; width = b.width;
      } else {
        flush(); key = ""; continue;
      }
      const k = `${layer}|${width}`;
      const last = run[run.length - 1];
      const contiguous = last && Math.abs(last.x - a.x) < 1e-9 && Math.abs(last.y - a.y) < 1e-9;
      if (k !== key || !contiguous) {
        flush();
        key = k;
        run = [{ x: a.x, y: a.y }, { x: b.x, y: b.y }];
      } else {
        run.push({ x: b.x, y: b.y });
      }
      if (b.route_type === "via") { flush(); key = ""; }
    }
    flush();
  }
  for (const p of byType(cj, "pcb_copper_pour")) {
    const s = sideOf(p.layer), g = pourG(p);
    if (!s || !g) continue;
    copper[s].push(g);
    if (p.covered_with_solder_mask === false) open[s].push(g);
  }
  // Copper text: on its face's copper, under the mask like a trace.
  for (const e of byType(cj, "pcb_copper_text")) {
    const s = sideOf(typeof e.layer === "object" ? e.layer?.name : e.layer);
    if (s) copper[s].push(...textG({ ...e, layer: s }));
  }
  for (const e of cj.filter((e) => typeof e.type === "string" && e.type.startsWith("pcb_silkscreen_"))) {
    const s = sideOf(e.layer ?? "top");
    if (!s) continue;
    for (const g of silkG(e)) silk[s].push(g);
  }
  const un = (gs: string[]) => (gs.length === 0 ? "1e6" : gs.length === 1 ? gs[0] : `(min\n    ${gs.join("\n    ")})`);
  const defs: string[] = [];
  defs.push(`; The board's faces, 2D fields in its plane (< 0 inside): copper on each face, the copper`);
  defs.push(`; the mask leaves bare, the silkscreen, and the plated barrels' outlines.`);
  for (const s of SIDES) {
    defs.push(`(def copper-${s} ${un(copper[s])})`);
    defs.push(`(def exposed-${s} ${un(open[s])})`);
    if (margin[s].length) defs.push(`(def mask-open-${s} (min exposed-${s} ${un(margin[s])}))`);
    defs.push(`(def silk-${s} ${un(silk[s])})`);
  }
  defs.push(`(def plated ${un(barrels)})`);
  for (const [k, v] of Object.entries(surfaceLooks(board))) defs.push(`(def look-${k} (vec ${v3(v.rgb)} ${n(v.metallic)} ${n(v.roughness)}))`);
  const face = (s: Side) => {
    let f = `(select copper-${s} look-under look-mask)`;
    if (silk[s].length) f = `(select silk-${s} look-silk ${f})`;
    if (margin[s].length) f = `(select mask-open-${s} look-laminate ${f})`;
    if (open[s].length) f = `(select exposed-${s} look-finish ${f})`;
    return f;
  };
  defs.push(`; How the PCB looks at a point, (vec color metallic roughness): its top face, its bottom`);
  defs.push(`; face, or inside (a hole's wall, the board's edge): a plated barrel or the FR4 core.`);
  defs.push(`(def pcb-look (select (- z (- thickness ${n(edgeBand)}))\n  (select (- ${n(edgeBand)} z)\n    ${barrels.length ? "(select plated look-finish look-core)" : "look-core"}\n    ${face("bottom")})\n  ${face("top")}))`);
  return {
    defs,
    color: "(nth pcb-look 0)", metallic: "(nth pcb-look 1)", roughness: "(nth pcb-look 2)",
  };
}
