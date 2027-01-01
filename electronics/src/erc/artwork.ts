import { Point, Polygon, Segment } from "@flatten-js/core";
import { byType, type CircuitJson, type El } from "../bridge/types.ts";
import { textStrokes, unprintable } from "../pcb-sdf.ts";
import { copperGap, padOrPour, type Shape } from "./copper.ts";
import { LEGEND } from "../legend.ts";
import type { ErcDiagnostic, Fabricator } from "./types.ts";

function exposed(p: El): Shape | undefined {
  const m = p.soldermask_margin ?? 0;
  const [l, r, t, b] = ["left", "right", "top", "bottom"].map(k => p["soldermask_margin_" + k] ?? m);
  if (p.is_covered_with_solder_mask && ![l, r, t, b].some(Boolean)) return;
  if (p.shape === "rect" || p.shape === "rotated_rect") {
    // A positive margin exposes laminate. Intersect the opening with copper.
    const [left, right, top, bottom] = [l, r, t, b].map(v => Math.min(0, v));
    const offset = new Point((right - left) / 2, (top - bottom) / 2).rotate((p.ccw_rotation ?? 0) * Math.PI / 180);
    return padOrPour({ ...p, x: p.x + offset.x, y: p.y + offset.y, width: p.width + left + right, height: p.height + top + bottom });
  }
  const pad = padOrPour(p);
  if (!pad || m >= 0) return pad;
  if (pad.radius + m > 0) return { ...pad, radius: pad.radius + m };
  // A sharp polygon cannot shrink by a radius: keep its copper (within |m| of
  // the true opening) rather than calling it covered. A disc or pill is.
  if (!pad.radius && p.shape === "polygon") return pad;
}

// Ink as filled shapes, and the hollow an outline encloses: a land wholly
// inside the hollow is clear of the ink.
function strokes(e: El): { ink: Shape[]; hollow?: Shape } {
  const radius = (e.stroke_width ?? 0.1) / 2;
  function line(a: El, b: El, r = radius) {
    return { core: new Segment(new Point(a.x, a.y), new Point(b.x, b.y)), radius: r };
  }
  // The outline of a shape: a band of the stroke's width about its edge.
  // A rect rounded by less than the stroke is drawn as its sharp corners.
  function outline(shape: Shape, sharp?: Shape) {
    const { core, radius: r } = shape;
    if (r && r >= radius) return { ink: [{ core, radius: r + radius }], hollow: { core, radius: r - radius } };
    const edge = r ? sharp?.core : core;
    if (edge instanceof Polygon) return { ink: edge.vertices.map((a, i, v) => line(a, v[(i + 1) % v.length])) };
    return { ink: [{ core, radius: r + radius }] };
  }
  if (e.type === "pcb_silkscreen_line") return { ink: [line({ x: e.x1, y: e.y1 }, { x: e.x2, y: e.y2 })] };
  if (e.type === "pcb_silkscreen_path") return { ink: (e.route ?? []).slice(1).map((b: El, i: number) => line(e.route[i], b)) };
  if (e.type === "pcb_silkscreen_text" && !e.is_knockout) {
    const { segs, width } = textStrokes(e);
    return { ink: segs.map(([x, y, u, v]) => line({ x, y }, { x: u, y: v }, width / 2)) };
  }
  if (e.type === "pcb_silkscreen_circle" && e.center) {
    const disc = { core: new Point(e.center.x, e.center.y), radius: e.radius };
    return e.is_filled ? { ink: [disc] } : outline(disc);
  }
  // The viewer draws a rect's stroke only when unfilled, and a pill always as an outline.
  if (e.type === "pcb_silkscreen_rect" || e.type === "pcb_silkscreen_pill") {
    const pill = e.type === "pcb_silkscreen_pill";
    const shape = padOrPour({ ...e, shape: pill ? "pill" : "rect" });
    if (!shape) return { ink: [] };
    if (pill) return outline(shape);
    if (e.is_filled) return { ink: [shape] };
    if (e.has_stroke !== false) return outline(shape, padOrPour({ ...e, shape: "rect", corner_radius: 0 }));
  }
  return { ink: [] };
}

/** The room between a shape and the hollow about it, below zero where it is not inside. */
function inside(inner: Shape, outer: Shape): number {
  const core = outer.core;
  const depth = (v: Point) => core instanceof Polygon && core.contains(v) ? Math.min(...[...core.edges].map((e: any) => v.distanceTo(e.shape)[0])) : -v.distanceTo(core)[0];
  return Math.min(...inner.core.vertices.map(depth)) + outer.radius - inner.radius;
}

// The centre lines must turn back by more than 90 degrees, and the two
// legs must actually separate. A short dogleg buried in a pad is solid.
function acute(a: El, b: El, c: El, fab: boolean) {
  if (![a, b, c].every(p => p.route_type === "wire" && p.layer === b.layer && !p.is_inside_copper_pour)) return false;
  const ux = a.x - b.x, uy = a.y - b.y, vx = c.x - b.x, vy = c.y - b.y;
  const dot = ux * vx + uy * vy;
  if (dot <= 1e-9) return false;
  const u = Math.hypot(ux, uy), v = Math.hypot(vx, vy);
  // Report especially sharp (60 degrees or less) corners by default.
  // A fabrication review includes every acute corner.
  if (!fab && dot < u * v / 2) return false;
  const sin = Math.abs(ux * vy - uy * vx) / (u * v);
  if (!(Math.min(u, v) * sin > (a.width + b.width) / 2)) return false;
  return true;
}

// Repeated and straight-through points split a leg. Join them so each
// corner is judged on its whole legs.
function corners(route: El[]): El[] {
  const out: El[] = [];
  for (const p of route) {
    const b = out.at(-1), a = out.at(-2);
    const same = (q?: El): q is El => q?.route_type === "wire" && p.route_type === "wire" && q.layer === p.layer;
    if (same(b) && b.x === p.x && b.y === p.y) continue;
    if (same(a) && same(b) && !b.is_inside_copper_pour) {
      const ux = b.x - a.x, uy = b.y - a.y, vx = p.x - b.x, vy = p.y - b.y;
      if (ux * vx + uy * vy > 0 && Math.abs(ux * vy - uy * vx) <= 1e-9 * Math.hypot(ux, uy) * Math.hypot(vx, vy)) out.pop();
    }
    out.push(p);
  }
  return out;
}

export function checkArtwork(cj: CircuitJson, board: string, errors: ErcDiagnostic[], warnings: ErcDiagnostic[], fab?: Fabricator) {
  const pads = cj.filter(e => e.type === "pcb_smtpad" || e.type === "pcb_plated_hole");
  const on = (p: El, layer: string) => p.layers?.includes(layer) ?? (p.layer ? p.layer === layer : true);
  const id = (p: El) => p[p.type + "_id"] ?? p.type;
  const lands = pads.map(p => ({ p, shape: padOrPour(p), opening: exposed(p) }));
  for (const t of byType(cj, "pcb_trace")) {
    const route: El[] = t.route ?? [];
    for (const [i, p] of route.entries()) {
      if (p.route_type === "through_pad") {
        const ref = p.pcb_smtpad_id ?? p.pcb_plated_hole_id;
        const match = lands.some(({ p: pad, shape }) => shape && (!ref || id(pad) === ref)
          && ["start", "end"].every(side => {
            const pt = p[side], layer = p[side + "_layer"];
            return layer && on(pad, layer) && Number.isFinite(pt?.x) && Number.isFinite(pt?.y)
              && copperGap({ core: new Point(pt.x, pt.y), radius: 0 }, shape, 0) === 0;
          }));
        const before = route[i - 1], after = route[i + 1];
        const incoming = before?.layer ?? before?.to_layer ?? before?.end_layer;
        const outgoing = after?.layer ?? after?.from_layer ?? after?.start_layer;
        if (!match || !Number.isFinite(p.width) || p.width <= 0 ||
            (incoming && incoming !== p.start_layer) || (outgoing && outgoing !== p.end_layer)) errors.push({
          board, code: "ERC_PAD_ROUTE", category: "manufacturing", severity: "error", features: [id(t), ...(ref ? [ref] : [])],
          message: `${board}: ${id(t)} route point ${i} lacks two valid contacts on the same pad.`,
          fix: "Check the pad ID, entry and exit positions, layers and outgoing width.",
        });
      }
    }
    const bends = corners(route);
    for (const [i, p] of bends.entries()) {
      if (!i || i + 1 >= bends.length || p.route_type !== "wire") continue;
      if (acute(bends[i - 1], p, bends[i + 1], !!fab)) {
        const vertex = { core: new Point(p.x, p.y), radius: 0 };
        if (lands.some(l => l.shape && on(l.p, p.layer) && copperGap(vertex, l.shape, 0) === 0)) continue;
        warnings.push({ board, code: "ERC_ACUTE_TRACE", category: "manufacturing", severity: "warning", layer: p.layer, features: [id(t)],
          message: `${board}: ${id(t)} forms an acute copper notch at (${p.x}, ${p.y}) on ${p.layer}.`,
          fix: "Remove the backtrack or use two 45° bends." });
      }
    }
  }
  for (const e of cj) {
    if (!e.type?.startsWith("pcb_silkscreen_")) continue;
    const lost = e.type === "pcb_silkscreen_text" ? unprintable(e.text) : [];
    if (lost.length) warnings.push({ board, code: "ERC_LEGEND_LETTER", category: "manufacturing", severity: "warning", layer: e.layer, features: [id(e)],
      message: `${board}: "${e.text}" is printed without ${lost.map((ch) => `"${ch}"`).join(" ")}, which the font does not have.`, fix: "Write it with letters, digits and plain punctuation." });
    // Footprinter outlines can intentionally end on their own drills.
    // Inspect library artwork with the selected fab, or at Gerber export.
    if (!fab && e.pcb_component_id) continue;
    const { ink, hollow } = strokes(e);
    for (const { p, opening } of lands) {
      if (!opening || !on(p, e.layer) || !ink.some(s => copperGap(s, opening, 0) === 0)) continue;
      if (hollow && inside(opening, hollow) >= 0) continue;
      warnings.push({ board, code: "ERC_SILK_PAD", category: "manufacturing", severity: "warning", layer: e.layer, features: [id(e), id(p)],
        message: `${board}: ${id(e)} overlaps exposed copper on ${id(p)} (${e.layer}).`,
        fix: "Move the legend clear of the solderable land." });
    }
  }
  if (fab === "jlcpcb") checkLegend(cj, board, errors, warnings, lands.map(({ p, shape }) => ({ p, shape })), on, id);
}

/** JLCPCB prints lines from 0.15 mm, text from 1 mm tall, and nothing within 0.15 mm of a pad: one error for each, naming the worst. */
function checkLegend(cj: CircuitJson, board: string, errors: ErcDiagnostic[], warnings: ErcDiagnostic[], lands: { p: El; shape?: Shape }[], on: (p: El, layer: string) => boolean, id: (p: El) => string) {
  const short: Record<"line" | "text" | "pad", { e: El; mm: number; with?: string }[]> = { line: [], text: [], pad: [] };
  const what = (e: El) => e.type === "pcb_silkscreen_text" ? `"${e.text}"` : id(e);
  for (const e of cj) {
    if (!e.type?.startsWith("pcb_silkscreen_")) continue;
    if (e.is_knockout || !/_(line|path|text|circle|rect|pill)$/.test(e.type)) {
      warnings.push({ board, code: "ERC_LEGEND_UNCHECKED", category: "manufacturing", severity: "warning", layer: e.layer, features: [id(e)],
        message: `${board}: ${what(e)} is ${e.is_knockout ? "knockout text" : `a ${e.type.replace("pcb_silkscreen_", "")}`}, which is not checked against what jlcpcb prints.`,
        fix: "Measure it on the exported Gerber: lines and gaps of 0.15 mm, text 1 mm tall, 0.15 mm from a pad." });
      continue;
    }
    const { ink, hollow } = strokes(e);
    if (!ink.length) continue;
    const text = e.type === "pcb_silkscreen_text", pen = text ? textStrokes(e).width : e.is_filled ? 2 * (e.radius ?? Math.min(e.width, e.height) / 2) : e.stroke_width ?? 0.1;
    if (pen < LEGEND.line - 1e-6) short.line.push({ e, mm: pen });
    // A capital stands 0.7 of the font size, and its pen outside that. A lone "+" is shorter: it is measured.
    const tall = !text ? Infinity : /^\s*\++\s*$/.test(e.text) ? textStrokes(e).box!.h : 0.7 * (e.font_size ?? 1) + pen;
    if (tall < LEGEND.text - 1e-6) short.text.push({ e, mm: tall });
    let near: { mm: number; with: string } | undefined;
    for (const { p, shape } of lands) {
      if (!shape || !on(p, e.layer)) continue;
      const room = hollow ? inside(shape, hollow) : -1;
      const mm = room >= 0 ? room : Math.min(...ink.map((s) => copperGap(s, shape, LEGEND.pad)));
      if (mm < LEGEND.pad - 1e-5 && mm < (near?.mm ?? Infinity)) near = { mm, with: id(p) };
    }
    if (near) short.pad.push({ e, ...near });
  }
  for (const [kind, code, says, fix] of [
    ["line", "ERC_LEGEND_LINE", "printed with a line", "Give it a strokeWidth of at least 0.15 mm, or text a fontSize of at least 1.7 mm."],
    ["text", "ERC_LEGEND_TEXT", "text", "Give it a fontSize of at least 1.7 mm, or 1.8 mm for a lone \"+\"."],
    ["pad", "ERC_LEGEND_PAD", "from a pad", "Move the legend off the pad."]] as const) {
    const all = short[kind].sort((a, b) => a.mm - b.mm), worst = all[0];
    if (!worst) continue;
    const mm = Number(worst.mm.toFixed(3)), many = all.length > 1 ? `, and ${all.length - 1} more` : "";
    errors.push({ board, code, category: "manufacturing", severity: "error", layer: worst.e.layer, clearanceMm: mm, requiredClearanceMm: LEGEND[kind],
      features: [id(worst.e), ...(worst.with ? [worst.with] : [])], message: `${board}: ${what(worst.e)} is ${kind === "line" ? `${says} ${mm} mm wide` : kind === "text" ? `${says} ${mm} mm tall` : `${mm} mm ${says} (${worst.with})`}${many}, below the ${LEGEND[kind]} mm jlcpcb prints.`, fix });
  }
}
