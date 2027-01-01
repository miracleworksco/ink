// A board from a tscircuit board compiled to Circuit JSON (no GLB export): moved into the catalog
// frame, each part's kind read from what it is called, its body sized round its own pads, a
// connector's mouth turned the way a plug comes in, and its LEDs lit by simulate() when asked.

import { notMade } from "../bridge/types.ts";
import { basename } from "node:path";
import { boardOf, boardRect, byType, cutout2d, hole2d, ident, mountingHoles, rayToOutline, type CircuitJson, type El } from "../bridge.ts";
import { pointInPoly, uniqueName } from "../geom.ts";
import { packageHeightEstimate } from "../packages.ts";
import { isThroughVia } from "../pcb-sdf.ts";
import { boardName, compileBoardJson } from "../runner.ts";
import { ledVisuals, simulate, type SimulateOptions } from "../simulate.ts";
import { emit, writeCatalogBoard } from "./emit.ts";
import { CONNECTORS, drill, ledRgb, n, r6, SIZE, STEM, vecs, type Board, type Comp, type GeneratedCatalogBoard, type Kind, type Pad, type PassiveType, type Rgb } from "./model.ts";
import { placement } from "./parts.ts";

/** tscircuit's insertion_direction names as the board direction a plug comes in from (the way the mouth faces). */
const INSERTION: Record<string, [number, number]> = {
  from_left: [-1, 0], from_x_neg: [-1, 0], from_right: [1, 0], from_x_pos: [1, 0],
  from_top: [0, 1], from_front: [0, 1], from_y_pos: [0, 1], from_bottom: [0, -1], from_back: [0, -1], from_y_neg: [0, -1],
};

/** What a tscircuit part is, from its ftype and what it is called (its footprint, part number and model). */
function kindOf(ftype: string, hints: string, footprint: string): { kind: Kind; passive?: PassiveType } {
  const h = hints.toLowerCase(), f = footprint.toLowerCase();
  if (ftype === "simple_led") return { kind: "led" };
  if (ftype === "simple_resistor") return { kind: "passive", passive: "resistor" };
  if (ftype === "simple_capacitor") return { kind: "passive", passive: /electrolytic|radial|cp_elec|v-?chip|\balum/.test(h) ? "electrolytic" : "capacitor" };
  if (ftype === "simple_inductor") return { kind: "passive", passive: "inductor" };
  if (ftype === "simple_diode") return { kind: "passive", passive: "diode" };
  if (ftype === "simple_pin_header") return { kind: "header" };
  if (ftype === "simple_push_button" || ftype === "simple_switch") return { kind: /side/.test(h) ? "side-button" : "button" };
  if (ftype === "simple_crystal" || ftype === "simple_resonator") return { kind: "crystal" };
  const named: [Kind, RegExp][] = [
    ["rj45", /rj-?45|8p8c|magjack|ethernet/], ["barrel-jack", /barrel|\bdc-?0\d\d|\bpj-?0\d\d|dc.?jack|power.?jack/],
    ["micro-hdmi", /micro.?hdmi|hdmi.?d\b/], ["hdmi", /hdmi/], ["micro-usb", /micro.?usb|usb.?micro|micro.?b\b/],
    ["usb-c", /usb.?c|type.?c/], ["usb-b", /usb.?b\b/], ["usb-a", /usb/],
    ["bga", /bga/], ["qfp", /qfp/], ["qfn", /qfn|dfn|\bson\b|lga|mlp/], ["soic", /soic|ssop|tssop|msop|\bsop|so-?\d/], ["sot23", /^sot|sc-?70/], ["dip", /dip/],
  ];
  for (const [k, re] of named) if (re.test(k === "sot23" ? f : h)) return { kind: k };
  // Anything else: a block over its pads.
  return { kind: "qfn" };
}

/** Each pcb_component's source component, footprint and kind (only pcb_* elements move, so this reads any framing). */
function cjKinds(cj: CircuitJson) {
  const src = new Map(byType(cj, "source_component").map((s) => [s.source_component_id, s]));
  const cad = new Map(byType(cj, "cad_component").map((c) => [c.pcb_component_id, c]));
  return (pc: El) => {
    const s = src.get(pc.source_component_id) ?? {};
    const cc = cad.get(pc.pcb_component_id);
    const footprint: string = cc?.footprinter_string ?? (typeof s.footprint === "string" ? s.footprint : "");
    const model = String(Object.entries(cc ?? {}).find(([k, v]) => /^model_.*_url$/.test(k) && typeof v === "string")?.[1] ?? "").replace(/^.*[\\/]/, "");
    return { s, footprint, ...kindOf(s.ftype ?? "", [footprint, s.manufacturer_part_number, model].filter(Boolean).join(" "), footprint) };
  };
}

/**
 * The Circuit JSON's pcb_* elements in the catalog frame: the board's -x edge at x = 0 and its
 * width centred on y = 0, turned half a turn first if its USB connectors sit toward +x.
 */
function reframe(cj: CircuitJson, turn: (b: { minX: number; maxX: number }) => boolean): CircuitJson {
  const b = boardOf(cj);
  const pts = b.outline ?? [{ x: b.center.x - b.width / 2, y: b.center.y - b.height / 2 }, { x: b.center.x + b.width / 2, y: b.center.y + b.height / 2 }];
  const xs = pts.map((p) => p.x), ys = pts.map((p) => p.y);
  const minX = Math.min(...xs), maxX = Math.max(...xs), cy = (Math.min(...ys) + Math.max(...ys)) / 2;
  const flip = turn({ minX, maxX });
  const P = (x: number, y: number) => (flip ? [maxX - x, cy - y] : [x - minX, y - cy]);
  const R = (x: number, y: number) => (flip ? [-x, -y] : [x, y]);
  const ANGLES = ["ccw_rotation", "rotation", "rect_ccw_rotation", "hole_ccw_rotation"];
  const FLIPPED: Record<string, string> = { from_left: "from_right", from_right: "from_left", from_x_neg: "from_x_pos", from_x_pos: "from_x_neg", from_top: "from_bottom", from_bottom: "from_top", from_front: "from_back", from_back: "from_front", from_y_pos: "from_y_neg", from_y_neg: "from_y_pos" };
  const walk = (v: any, rel = false): any => {
    if (Array.isArray(v)) return v.map((q) => walk(q, rel));
    if (!v || typeof v !== "object") return v;
    const o: Record<string, any> = {};
    for (const [k, q] of Object.entries(v)) o[k] = walk(q, rel || k === "pad_outline");
    if (typeof o.x === "number" && typeof o.y === "number") [o.x, o.y] = rel ? R(o.x, o.y) : P(o.x, o.y);
    for (const [a, c] of [["x1", "y1"], ["x2", "y2"]]) if (typeof o[a] === "number" && typeof o[c] === "number") [o[a], o[c]] = P(o[a], o[c]);
    if (typeof o.hole_offset_x === "number") o.hole_offset_x = flip ? -o.hole_offset_x : o.hole_offset_x;
    if (typeof o.hole_offset_y === "number") o.hole_offset_y = flip ? -o.hole_offset_y : o.hole_offset_y;
    if (flip) {
      for (const k of ANGLES) if (typeof o[k] === "number") o[k] = (o[k] + 180) % 360;
      if (typeof o.insertion_direction === "string" && FLIPPED[o.insertion_direction]) o.insertion_direction = FLIPPED[o.insertion_direction];
    }
    return o;
  };
  return cj.map((e) => (typeof e.type === "string" && e.type.startsWith("pcb_") ? walk(e) : e));
}

/** A tscircuit pad as a Pad in its part's frame. */
function cjPad(e: El, local: (x: number, y: number) => [number, number], rot: number): Pad {
  const [x, y] = local(e.x, e.y);
  const quarter = (deg: number) => Math.abs(((((deg - rot) % 180) + 180) % 180) - 90) < 45;
  const hints: string[] = (e.port_hints ?? []).map((h: unknown) => String(h).toLowerCase());
  const tags = { ...(hints.some((h) => h === "1" || h === "pin1") ? { one: true } : {}), ...(hints.some((h) => ["neg", "negative", "cathode", "minus", "-"].includes(h)) ? { neg: true } : {}) };
  const dims = (w: number, h: number, deg: number) => (quarter(deg) ? { w: h, h: w } : { w, h });
  if (e.type === "pcb_plated_hole") {
    const hole = typeof e.hole_diameter === "number" ? e.hole_diameter : Math.min(e.hole_width ?? 1, e.hole_height ?? 1);
    if (e.shape === "circle") return { x, y, w: e.outer_diameter, h: e.outer_diameter, round: true, hole, ...tags };
    if (typeof e.rect_pad_width === "number") return { x, y, ...dims(e.rect_pad_width, e.rect_pad_height, e.rect_ccw_rotation ?? 0), hole, ...tags };
    return { x, y, ...dims(e.outer_width ?? hole, e.outer_height ?? hole, e.ccw_rotation ?? 0), hole, ...tags };
  }
  if (e.shape === "circle") return { x, y, w: 2 * e.radius, h: 2 * e.radius, round: true, ...tags };
  if (e.shape === "polygon" && Array.isArray(e.points)) {
    const ps = e.points.map((q: El) => local(q.x, q.y));
    const us = ps.map((q: number[]) => q[0]), vs = ps.map((q: number[]) => q[1]);
    return { x: (Math.min(...us) + Math.max(...us)) / 2, y: (Math.min(...vs) + Math.max(...vs)) / 2, w: Math.max(...us) - Math.min(...us), h: Math.max(...vs) - Math.min(...vs), ...tags };
  }
  return { x, y, ...dims(e.width ?? 0.5, e.height ?? 0.5, e.ccw_rotation ?? 0), ...tags };
}

/** A body from its pads, in its own frame: [L, W] and its centre's offset. */
function bodyFromPads(kind: Kind, pads: Pad[], passive?: PassiveType): { L: number; W: number; cx: number; cy: number } {
  const smt = pads.filter((p) => !p.hole);
  const lo = (k: "x" | "y", d: "w" | "h") => Math.min(...pads.map((p) => p[k] - p[d] / 2)), hi = (k: "x" | "y", d: "w" | "h") => Math.max(...pads.map((p) => p[k] + p[d] / 2));
  const cx = (lo("x", "w") + hi("x", "w")) / 2, cy = (lo("y", "h") + hi("y", "h")) / 2;
  const outerW = hi("x", "w") - lo("x", "w"), outerH = hi("y", "h") - lo("y", "h");
  if ((kind === "passive" || kind === "led") && smt.length === 2 && passive !== "electrolytic") {
    const px = Math.max(...smt.map((p) => Math.abs(p.x - cx)));
    return { L: 0.97 * 2 * px, W: 0.85 * Math.max(...smt.map((p) => p.h)), cx, cy };
  }
  if (kind === "soic" || kind === "qfp" || kind === "sot23") {
    // Each axis with a row of pads beyond both ends: the body reaches just under their inner edges; else past the rows' ends.
    const axis = (k: "x" | "y", d: "w" | "h", c: number) => {
      const far = Math.max(...smt.map((p) => Math.abs(p[k] - c)));
      const row = smt.filter((p) => Math.abs(p[k] - c) > 0.9 * far && p[d] >= p[d === "w" ? "h" : "w"]);
      const both = row.some((p) => p[k] > c) && row.some((p) => p[k] < c);
      return both ? 2 * (Math.min(...row.map((p) => Math.abs(p[k] - c) - p[d] / 2)) + 0.18) : null;
    };
    const ax = axis("x", "w", cx), ay = axis("y", "h", cy);
    return { L: ax ?? outerW + 0.4, W: ay ?? outerH + 0.4, cx, cy };
  }
  if (kind === "header" || kind === "dip" || kind === "button") {
    const ps = pads.filter((p) => p.hole).length ? pads.filter((p) => p.hole) : pads;
    const span = (vs: number[]) => (vs.length ? Math.max(...vs) - Math.min(...vs) : 0);
    const sx = span(ps.map((p) => p.x)), sy = span(ps.map((p) => p.y));
    if (kind === "button") { const side = Math.min(sx, sy) + 1.5; return { L: side, W: side, cx, cy }; }
    if (kind === "dip") return sx >= sy ? { L: sx + 1, W: sy - 1.27, cx, cy } : { L: sx - 1.27, W: sy + 1, cx, cy };
    return { L: sx + 2.54, W: sy + 2.54, cx, cy };
  }
  return { L: Math.max(0.5, outerW - 0.2), W: Math.max(0.5, outerH - 0.2), cx, cy };
}

/** Each tscircuit part as a Comp, drawn by its kind round its own pads. */
function compsFromCj(cj: CircuitJson, bt: number, outline: { x: number; y: number }[], kinds: ReturnType<typeof cjKinds>): { comps: Comp[]; notes: string[] } {
  const tags = new Set<string>(["pcb"]), comps: Comp[] = [], notes: string[] = [];
  for (const pc of byType(cj, "pcb_component")) {
    const { s, footprint, kind, passive } = kinds(pc);
    const name: string = s.name ?? pc.pcb_component_id;
    const tag = uniqueName(ident(name), (s) => tags.has(s), "-");
    tags.add(tag);
    const els = cj.filter((e) => (e.type === "pcb_smtpad" || e.type === "pcb_plated_hole") && e.pcb_component_id === pc.pcb_component_id);
    let c: Comp = { kind, name, tag, x: pc.center.x, y: pc.center.y, rot: pc.rotation ?? 0, layer: pc.layer === "bottom" ? "bottom" : "top", L: 1, W: 1, H: 1, pads: [], passive, sourceId: pc.source_component_id };
    const padsAt = (cc: Comp) => { const at = placement(cc, bt); return els.map((e) => cjPad(e, at.local, at.deg)); };
    if (CONNECTORS.includes(kind)) {
      // The mouth faces the way a plug comes in: explicit insertion_direction first, else cable_insertion_center, else nearest edge.
      const ic = pc.cable_insertion_center;
      const icVec: [number, number] | undefined = ic && typeof ic.x === "number" && typeof ic.y === "number" ? [ic.x - pc.center.x, ic.y - pc.center.y] : undefined;
      let d: [number, number] | undefined = INSERTION[pc.insertion_direction] ?? icVec;
      if (!d || Math.hypot(d[0], d[1]) < 1e-6) {
        const gaps = ([[1, 0], [-1, 0], [0, 1], [0, -1]] as [number, number][]).map((u) => ({ u, g: rayToOutline(outline, pc.center.x, pc.center.y, u[0], u[1]) }));
        d = gaps.reduce((a, b) => (b.g < a.g ? b : a)).u;
        notes.push(`${name}: no insertion direction; its mouth faces the nearest board edge`);
      }
      // Snapped to the nearest of the footprint's own axes.
      const r0 = ((pc.rotation ?? 0) * Math.PI) / 180, ang = Math.atan2(d[1], d[0]);
      const snapped = r0 + Math.round((ang - r0) / (Math.PI / 2)) * (Math.PI / 2);
      const u: [number, number] = [r6(Math.cos(snapped)) || 0, r6(Math.sin(snapped)) || 0];
      const [L, W, H] = SIZE[kind];
      const icProj = icVec ? icVec[0] * u[0] + icVec[1] * u[1] : -1;
      const reach = icProj > 0 ? icProj : Math.abs(u[0]) * pc.width / 2 + Math.abs(u[1]) * pc.height / 2;
      c = { ...c, x: pc.center.x + u[0] * (reach - L / 2), y: pc.center.y + u[1] * (reach - L / 2), rot: r6(((snapped * 180) / Math.PI + 180 + 360) % 360), L, W, H };
      c.pads = padsAt(c);
    } else {
      c.pads = padsAt(c);
      if (!c.pads.length) { notes.push(`${name}: no pads; not drawn`); continue; }
      const b = bodyFromPads(kind, c.pads, passive);
      const est = packageHeightEstimate({ footprint, ftype: s.ftype })?.heightMm;
      const H = kind === "passive" ? (passive === "resistor" ? est ?? 0.45 : passive === "electrolytic" ? SIZE.passive[2] : passive === "diode" ? 0.9 * b.W : b.W)
        : kind === "led" ? 0.75 * b.W : kind === "header" ? 8.5 : kind === "button" ? SIZE.button[2] : ["qfn", "qfp", "soic", "sot23", "dip"].includes(kind) ? est ?? SIZE[kind][2] : SIZE[kind][2];
      // Move the frame to the body's centre (the pads re-read round it).
      const at = placement(c, bt), [bx, by] = at.point(b.cx, b.cy, 0);
      c = { ...c, x: bx, y: by, L: b.L, W: b.W, H };
      c.pads = padsAt(c);
      if (kind === "header") c.style = pc.gender === "female" ? "female" : "male";
      if (kind === "led") c.rgb = ledRgb(s.color);
    }
    comps.push(c);
  }
  return { comps, notes };
}

interface CjOptions { name: string; source: string; soldermask?: string | Rgb; glow?: Map<string, { glow: number; color: Rgb }>; meta?: Record<string, unknown> }

/** The board a tscircuit Circuit JSON describes, in the catalog frame. */
function boardFromCircuitJson(raw: CircuitJson, o: CjOptions): Board {
  // Turn the board half a turn when its USB connectors sit in its +x half, so the USB end is x = 0.
  const kinds = cjKinds(raw);
  const usb = byType(raw, "pcb_component").filter((pc) => /^(usb|micro-usb)/.test(kinds(pc).kind));
  const cj = reframe(raw, ({ minX, maxX }) => usb.length > 0 && usb.reduce((t, pc) => t + pc.center.x, 0) / usb.length > (minX + maxX) / 2);
  const b = boardOf(cj);
  const pts: [number, number][] = (b.outline ?? boardRect(b)).map((p) => [p.x, p.y]);
  const ring = pts.map(([x, y]) => ({ x, y }));
  const outline = b.outline ? `(polygon ${vecs(pts)})` : `(move (rect-2d ${n(b.width)} ${n(b.height)}) ${n(b.center.x)} ${n(b.center.y)} 0)`;
  const notes: string[] = [], drills: string[] = [];
  const holes = mountingHoles(cj), bores = [...byType(cj, "pcb_hole"), ...byType(cj, "pcb_plated_hole")], vias = byType(cj, "pcb_via"), cuts = byType(cj, "pcb_cutout");
  for (const h of bores) {
    const g = hole2d(h);
    if (g) drills.push(g); else notes.push(`${h.pcb_hole_id ?? h.pcb_plated_hole_id}: hole shape ${h.hole_shape ?? h.shape} not drawn`);
  }
  for (const v of vias) if (v.hole_diameter > 0 && isThroughVia(v)) drills.push(drill(v.hole_diameter / 2, v.x, v.y));
  for (const c of cuts) { const g = cutout2d(c); if (g) drills.push(`${g} ; cutout`); else notes.push(`${c.pcb_cutout_id}: ${c.shape} cutout not drawn`); }
  const { comps, notes: partNotes } = compsFromCj(cj, b.thickness, ring, kinds);
  for (const c of comps) {
    const lit = c.kind === "led" && c.sourceId ? o.glow?.get(c.sourceId) : undefined;
    if (lit && lit.glow > 0) { c.glow = lit.glow; c.rgb = lit.color; }
  }
  const board = { ...(cj.find((e) => e.type === "pcb_board") ?? {}), ...(o.soldermask ? { solder_mask_color: o.soldermask } : {}) };
  // Round each hole and cutout by a circle that holds it: the probes stay clear of all of them.
  const reach = (e: El): [number, number, number] | null => {
    if (e.shape === "path" || e.shape === "polygon") {
      const ps: El[] = e.route ?? e.points ?? [];
      if (!ps.length) return null;
      const cx = ps.reduce((t, q) => t + q.x, 0) / ps.length, cy = ps.reduce((t, q) => t + q.y, 0) / ps.length;
      return [cx, cy, Math.max(...ps.map((q) => Math.hypot(q.x - cx, q.y - cy))) + (e.slot_width ?? 0) / 2];
    }
    const c = e.center ?? { x: (e.x ?? 0) + (e.hole_offset_x ?? 0), y: (e.y ?? 0) + (e.hole_offset_y ?? 0) };
    const r = e.radius ?? (typeof e.hole_diameter === "number" ? e.hole_diameter / 2 : Math.hypot(e.width ?? e.hole_width ?? 0, e.height ?? e.hole_height ?? 0) / 2);
    return typeof c?.x === "number" ? [c.x, c.y, r] : null;
  };
  const keepClear = [...bores, ...vias, ...cuts].map(reach).filter((q): q is [number, number, number] => !!q);
  return {
    name: o.name, source: o.source, bt: b.thickness, outline, outlinePts: pts, cornerRadius: 0, drills,
    mounts: holes.map((h) => ({ x: r6(h.x + (h.hole_offset_x ?? 0)), y: r6(h.y + (h.hole_offset_y ?? 0)), d: typeof h.hole_diameter === "number" ? h.hole_diameter : Math.min(h.hole_width ?? 0, h.hole_height ?? 0) })),
    cj: cj.map((e) => (e.type === "pcb_board" ? board : e)), comps,
    solid: (x, y) => pointInPoly({ x, y }, ring) && keepClear.every(([cx, cy, r]) => Math.hypot(x - cx, y - cy) > r + 0.1),
    meta: { title: o.name, ...(o.meta ?? {}) }, notes: [...notes, ...partNotes],
  };
}

export interface TsxOptions {
  /** A board .tsx (or its compiled .circuit.json). */
  file: string;
  /** The file stem; default the board's name. */
  name?: string;
  /** Write NAME.ink and NAME.json into this directory. */
  out?: string;
  root?: string | null; soldermask?: string | Rgb;
  /** Simulate the board so (and draw its lit LEDs glowing). */
  lit?: SimulateOptions;
  includeProbes?: boolean;
  /** Record fields: title, manufacturer, mpn, family, firmware-profile, hw-contract. */
  meta?: Record<string, unknown>;
}

/** A catalog board from a tscircuit board: compiled (routing off, no GLB), drawn, and its LEDs lit if asked. */
export async function generateCatalogBoardFromTsx(o: TsxOptions): Promise<GeneratedCatalogBoard & { files?: { ink: string; record: string } }> {
  const cj = await compileBoardJson(o.file, o.root);
  const missing = notMade(cj);
  if (missing.length) throw new Error(`${basename(o.file)} did not build whole: ${missing.join("; ")}`);
  let glow: CjOptions["glow"];
  if (o.lit) {
    const r = await simulate(cj, o.lit);
    if (r.errors.length || r.failures.length) throw new Error(`simulation failed: ${[...r.errors, ...r.failures].join("; ")}`);
    const vis = ledVisuals(r);
    glow = new Map(r.leds.filter((l) => l.sourceComponentId && vis[l.name]?.glow > 0).map((l) => [l.sourceComponentId!, { glow: vis[l.name].glow, color: vis[l.name].color }]));
  }
  const name = o.name ?? boardName(o.file);
  if (!STEM.test(name)) throw new Error(`name: a file stem of letters, digits, ".", "_" and "-", got ${JSON.stringify(name)}`);
  const gen = emit(boardFromCircuitJson(cj, { name, source: basename(o.file), soldermask: o.soldermask, glow, meta: o.meta }), { includeProbes: o.includeProbes });
  return o.out ? { ...gen, files: writeCatalogBoard(gen, { out: o.out, root: o.root }) } : gen;
}
