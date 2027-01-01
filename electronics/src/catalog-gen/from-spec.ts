// A board from a declarative spec: the spec checked, each part from its kind's defaults and
// standard footprint, the plate, its holes, notches, traces, antenna and labels.

import { readFileSync } from "node:fs";
import { ident, type CircuitJson } from "../bridge.ts";
import { pointInPoly } from "../geom.ts";
import { emit } from "./emit.ts";
import { drill, KINDS, ledRgb, n, PASSIVE, pick, PINS, PITCH, SIZE, STEM, type Board, type CatalogBoardSpec, type Comp, type ComponentSpec, type GeneratedCatalogBoard, type Kind, type Side, type V3 } from "./model.ts";
import { meander, padElement, placement, standardPads } from "./parts.ts";

/** A spec, checked: every key known, every number a number, every name unique. Throws saying what to fix. */
export function parseSpec(raw: unknown): CatalogBoardSpec {
  const fail = (m: string): never => { throw new Error(`catalog spec: ${m}`); };
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) fail("give a JSON object");
  const s = raw as Record<string, any>;
  const TOP = ["name", "title", "manufacturer", "mpn", "family", "length", "width", "thickness", "cornerRadius", "outline", "notches", "soldermask", "silkscreen", "holes", "traces", "antenna", "labels", "components", "includeProbes", "firmware-profile", "hw-contract"];
  const COMP = ["kind", "name", "x", "y", "rotation", "layer", "size", "pins", "rows", "pitch", "style", "type", "color", "glow"];
  const known = (o: Record<string, unknown>, keys: string[], where: string) => { for (const k of Object.keys(o)) if (!keys.includes(k)) fail(`${where}: unknown key "${k}" (known: ${keys.join(", ")})`); };
  const num = (v: unknown, where: string, pos = false) => { if (typeof v !== "number" || !Number.isFinite(v) || (pos && v <= 0)) fail(`${where}: ${pos ? "a positive " : "a "}number, got ${JSON.stringify(v)}`); return v as number; };
  const color = (v: unknown, where: string) => { if (v !== undefined && typeof v !== "string" && !(Array.isArray(v) && v.length === 3 && v.every((c) => typeof c === "number" && c >= 0 && c <= 1))) fail(`${where}: a colour name, #rrggbb or [r, g, b] in 0..1`); };
  const side = (v: unknown, where: string) => { if (v !== undefined && v !== "top" && v !== "bottom") fail(`${where}: "top" or "bottom"`); };
  known(s, TOP, "board");
  if (typeof s.name !== "string" || !STEM.test(s.name)) fail(`name: a file stem of letters, digits, ".", "_" and "-", got ${JSON.stringify(s.name)}`);
  if (s.outline !== undefined) {
    if (!Array.isArray(s.outline) || s.outline.length < 3) fail("outline: at least three [x, y] points");
    s.outline.forEach((p: unknown, i: number) => { if (!Array.isArray(p) || p.length !== 2) fail(`outline[${i}]: an [x, y] point`); num((p as number[])[0], `outline[${i}]`); num((p as number[])[1], `outline[${i}]`); });
  } else { num(s.length, "length", true); num(s.width, "width", true); }
  if (s.thickness !== undefined) num(s.thickness, "thickness", true);
  if (s.cornerRadius !== undefined && num(s.cornerRadius, "cornerRadius") < 0) fail("cornerRadius: 0 or more");
  color(s.soldermask, "soldermask"); color(s.silkscreen, "silkscreen");
  for (const [i, h] of (s.holes ?? []).entries()) { num(h.x, `holes[${i}].x`); num(h.y, `holes[${i}].y`); num(h.diameter, `holes[${i}].diameter`, true); if (h.land !== undefined && num(h.land, `holes[${i}].land`, true) <= h.diameter) fail(`holes[${i}].land: wider than its diameter`); }
  for (const [i, t] of (s.notches ?? []).entries()) { num(t.x, `notches[${i}].x`); num(t.y, `notches[${i}].y`); num(t.width, `notches[${i}].width`, true); num(t.height, `notches[${i}].height`, true); }
  for (const [i, t] of (s.traces ?? []).entries()) { if (!Array.isArray(t.points) || t.points.length < 2) fail(`traces[${i}].points: two or more [x, y] points`); side(t.layer, `traces[${i}].layer`); }
  if (s.antenna) { for (const k of ["x", "y"]) num(s.antenna[k], `antenna.${k}`); for (const k of ["length", "width"]) num(s.antenna[k], `antenna.${k}`, true); side(s.antenna.layer, "antenna.layer"); }
  for (const [i, l] of (s.labels ?? []).entries()) { if (typeof l.text !== "string" || !l.text) fail(`labels[${i}].text: some text`); num(l.x, `labels[${i}].x`); num(l.y, `labels[${i}].y`); side(l.layer, `labels[${i}].layer`); }
  const tags = new Set<string>(["pcb"]);
  for (const [i, c] of (s.components ?? []).entries()) {
    const where = `components[${i}]${c?.name ? ` (${c.name})` : ""}`;
    if (!c || typeof c !== "object") fail(`${where}: an object`);
    known(c, COMP, where);
    if (!KINDS.includes(c.kind)) fail(`${where}.kind: one of ${KINDS.join(", ")}`);
    if (typeof c.name !== "string" || !c.name) fail(`${where}.name: a name`);
    const tag = ident(c.name);
    if (tags.has(tag)) fail(`${where}.name: "${tag}" is taken${tag === "pcb" ? " (the plate's tag)" : ""}`);
    tags.add(tag);
    num(c.x, `${where}.x`); num(c.y, `${where}.y`);
    if (c.rotation !== undefined) num(c.rotation, `${where}.rotation`);
    side(c.layer, `${where}.layer`);
    if (c.size !== undefined && !(Array.isArray(c.size) && c.size.length === 3 && c.size.every((v: unknown) => typeof v === "number" && v > 0))) fail(`${where}.size: [length, width, height], positive`);
    if (c.pins !== undefined && !(Number.isInteger(c.pins) && c.pins > 0)) fail(`${where}.pins: a positive whole number`);
    const pins = c.pins ?? PINS[c.kind as Kind];
    if ((c.kind === "qfn" || c.kind === "qfp") && pins % 4) fail(`${where}.pins: a multiple of 4`);
    if ((c.kind === "soic" || c.kind === "dip") && pins % 2) fail(`${where}.pins: even`);
    if (c.kind === "sot23" && ![3, 5, 6].includes(pins)) fail(`${where}.pins: 3, 5 or 6`);
    if (c.rows !== undefined && !(Number.isInteger(c.rows) && c.rows > 0)) fail(`${where}.rows: a positive whole number`);
    if (c.pitch !== undefined) num(c.pitch, `${where}.pitch`, true);
    if (c.style !== undefined && !["male", "down", "female", "holes"].includes(c.style)) fail(`${where}.style: male, down, female or holes`);
    if (c.type !== undefined && !Object.hasOwn(PASSIVE, c.type)) fail(`${where}.type: one of ${Object.keys(PASSIVE).join(", ")}`);
    color(c.color, `${where}.color`);
    if (c.glow !== undefined && num(c.glow, `${where}.glow`) < 0) fail(`${where}.glow: 0 or more`);
    if (c.glow !== undefined && c.kind !== "led") fail(`${where}.glow: only an led glows`);
  }
  return s as CatalogBoardSpec;
}

/** A part from its spec: its kind's defaults, its standard footprint. */
function specComp(cs: ComponentSpec): Comp {
  const kind = cs.kind, pins = cs.pins ?? PINS[kind] ?? 0, rows = cs.rows ?? 1, p = cs.pitch ?? PITCH[kind] ?? 2.54;
  const down = kind === "header" && cs.style === "down";
  const style = kind === "header" ? (down ? "male" : cs.style ?? "male") : undefined;
  const passive = kind === "passive" ? cs.type ?? "resistor" : undefined;
  const base: V3 = kind === "header" ? [pins * p, rows * p, 8.5] : kind === "dip" ? [(pins / 2) * p - 0.3, 6.35, 4.5]
    : passive ? PASSIVE[passive] : SIZE[kind];
  const [L, W, H] = cs.size ?? base;
  const c = {
    kind, name: cs.name, tag: ident(cs.name), x: cs.x, y: cs.y, rot: cs.rotation ?? 0, layer: down ? "bottom" : cs.layer ?? "top",
    L, W, H, passive, style, pitch: p, ...(kind === "led" ? { rgb: ledRgb(cs.color) } : {}), ...(cs.glow ? { glow: cs.glow } : {}),
  } as Omit<Comp, "pads">;
  return { ...c, pads: standardPads(c, pins, rows, p) };
}

/** The board a spec describes. */
function boardFromSpec(spec: CatalogBoardSpec): Board {
  const bt = spec.thickness ?? 1.6, r = spec.cornerRadius ?? 0;
  let outline: string, pts: [number, number][], inOutline: (x: number, y: number) => boolean;
  if (spec.outline) {
    pts = spec.outline.map(([x, y]) => [x, y]);
    const ring = pts.map(([x, y]) => ({ x, y }));
    outline = `(polygon (vec ${pts.map(([x, y]) => `(vec ${n(x)} ${n(y)}${r > 0 ? ` 0 ${n(r)}` : ""})`).join(" ")}))`;
    // Clear of every rounded corner by more than its radius, so the probes never sit on a round.
    inOutline = (x, y) => pointInPoly({ x, y }, ring) && pts.every(([u, v]) => Math.hypot(x - u, y - v) > r + 0.2);
  } else {
    const L = spec.length!, W = spec.width!, rr = Math.min(r, L / 2, W / 2);
    pts = [[0, -W / 2], [L, -W / 2], [L, W / 2], [0, W / 2]];
    outline = rr > 0 ? `(move (rounded-rect-2d ${n(L)} ${n(W)} ${n(rr)}) ${n(L / 2)} 0 0)` : `(move (rect-2d ${n(L)} ${n(W)}) ${n(L / 2)} 0 0)`;
    inOutline = (x, y) => { const qx = Math.abs(x - L / 2) - (L / 2 - rr), qy = Math.abs(y) - (W / 2 - rr); return Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) + Math.min(Math.max(qx, qy), 0) - rr < 0; };
  }
  const notches = spec.notches ?? [], holes = spec.holes ?? [];
  const drills: string[] = [
    ...holes.map((h) => `${drill(h.diameter / 2, h.x, h.y)} ; mount`),
    ...notches.map((t) => `(move ${t.radius ? `(rounded-rect-2d ${n(t.width)} ${n(t.height)} ${n(Math.min(t.radius, t.width / 2, t.height / 2))})` : `(rect-2d ${n(t.width)} ${n(t.height)})`} ${n(t.x)} ${n(t.y)} 0) ; notch`),
  ];
  const comps = (spec.components ?? []).map(specComp);
  const bores: [number, number, number][] = holes.map((h) => [h.x, h.y, h.diameter / 2]);
  const cj: CircuitJson = [{ type: "pcb_board", thickness: bt, solder_mask_color: spec.soldermask ?? "green", silkscreen_color: spec.silkscreen ?? "white" }];
  for (const c of comps) {
    const at = placement(c, bt);
    for (const p of c.pads) {
      cj.push(padElement(c, p, at));
      if (p.hole) {
        const [x, y] = at.point(p.x, p.y, 0);
        drills.push(drill(p.hole / 2, x, y));
        bores.push([x, y, p.hole / 2]);
      }
    }
  }
  // A mounting hole's land: plated copper round it on both faces, its wall plated.
  for (const h of holes) if (h.land) cj.push({ type: "pcb_plated_hole", shape: "circle", x: h.x, y: h.y, outer_diameter: h.land, hole_diameter: h.diameter, layers: ["top", "bottom"] });
  const wire = (points: [number, number][], width: number, layer: Side) => ({ type: "pcb_trace", route: points.map(([x, y]) => ({ route_type: "wire", x, y, width, layer })) });
  for (const t of spec.traces ?? []) cj.push(wire(t.points, t.width ?? 0.25, t.layer ?? "top"));
  if (spec.antenna) {
    const a = spec.antenna, w = a.trace ?? 0.5;
    cj.push(wire(meander(a.x - a.length / 2 + w / 2, a.x + a.length / 2 - w / 2, a.y - a.width / 2 + w / 2, a.y + a.width / 2 - w / 2, a.turns ?? 4), w, a.layer ?? "top"));
  }
  for (const l of spec.labels ?? []) cj.push({ type: "pcb_silkscreen_text", text: l.text, font_size: l.size ?? 1, anchor_position: { x: l.x, y: l.y }, anchor_alignment: "center", ccw_rotation: l.rotation ?? 0, layer: l.layer ?? "top" });
  const solid = (x: number, y: number) => inOutline(x, y)
    && bores.every(([u, v, r]) => Math.hypot(x - u, y - v) > r + 0.1)
    && !notches.some((t) => Math.abs(x - t.x) < t.width / 2 + 0.1 && Math.abs(y - t.y) < t.height / 2 + 0.1);
  return {
    name: spec.name, source: `${spec.name} catalog spec`, bt, outline, outlinePts: pts, cornerRadius: r, drills,
    mounts: holes.map((h) => ({ x: h.x, y: h.y, d: h.diameter, ...(h.land ? { land: h.land } : {}) })), cj, comps, solid,
    meta: { title: spec.title ?? spec.name, ...pick(spec, ["manufacturer", "mpn", "family", "firmware-profile", "hw-contract"]) }, notes: [],
  };
}

/** A catalog board from a declarative spec. */
export function generateCatalogBoardFromSpec(spec: CatalogBoardSpec): GeneratedCatalogBoard {
  const s = parseSpec(spec);
  return emit(boardFromSpec(s), { includeProbes: s.includeProbes });
}

/** A spec read from a .json file, or null when the file is not one (a .tsx, or a Circuit JSON array). */
export function readSpec(file: string): CatalogBoardSpec | null {
  if (!file.endsWith(".json")) return null;
  const raw = JSON.parse(readFileSync(file, "utf8"));
  return Array.isArray(raw) ? null : parseSpec(raw);
}
