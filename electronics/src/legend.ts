// The printed legend, made to print. tscircuit's footprints draw outlines 0.1 mm wide, 0.05 mm from a pad, and part
// names 0.4 mm tall with a 0.036 mm pen; common shops print 0.15 mm lines, 1 mm text and nothing within 0.15 mm of a pad.
// Outlines are moved off the pads before they are cut, because the closed end of an LED's or a diode's is its polarity mark.
import { Point, Polygon, Segment } from "@flatten-js/core";
import { byType, type CircuitJson, type El } from "./bridge/types.ts";
import { copperGap, padOrPour, type Shape } from "./erc/copper.ts";
import { boardOutline, cutoutShapes } from "./erc/dfm.ts";
import { textStrokes, unprintable } from "./pcb-sdf.ts";

/** What a common shop prints (JLCPCB's legend limits), in mm. */
export const LEGEND = { line: 0.15, text: 1, pad: 0.15 };
/** tscircuit's pen is 0.09 of the font size and a capital 0.7 of it: the least size that prints both. */
export const FONT = 1.7;
const HOLE = 0.2, EDGE = 0.2, GAP = 0.1, SHORTEST = 0.4;

type Seg = [number, number, number, number];
const capsule = ([x, y, u, v]: Seg, radius: number): Shape => ({ core: Math.hypot(u - x, v - y) < 1e-9 ? new Point(x, y) : new Segment(new Point(x, y), new Point(u, v)), radius });
const segsOf = (route: El[]): Seg[] => route.slice(1).map((b, i) => [route[i].x, route[i].y, b.x, b.y]);

/** Lands and holes on a side, looked up by the bounds of what is printed near them. */
function obstacles(cj: CircuitJson, side: string) {
  const all: { shape: Shape; gap: number; box: any }[] = [];
  const add = (shape: Shape | undefined, gap: number) => { if (shape) all.push({ shape, gap, box: shape.core.box }); };
  for (const p of cj) {
    if (p.type === "pcb_smtpad" ? p.layer === side : p.type === "pcb_plated_hole") add(padOrPour(p), Math.max(LEGEND.pad, p.soldermask_margin ?? 0));
    else if (p.type === "pcb_hole") {
      const r = (p.hole_diameter ?? Math.max(p.hole_width ?? 0, p.hole_height ?? 0)) / 2;
      if (r > 0) add({ core: new Point(p.x, p.y), radius: r }, HOLE);
    } else if (p.type === "pcb_cutout") for (const s of cutoutShapes(p)) add(s, EDGE);
  }
  return (segs: Seg[], radius: number) => {
    const xs = segs.flatMap((s) => [s[0], s[2]]), ys = segs.flatMap((s) => [s[1], s[3]]), reach = radius + HOLE + 0.01;
    const [x0, x1, y0, y1] = [Math.min(...xs) - reach, Math.max(...xs) + reach, Math.min(...ys) - reach, Math.max(...ys) + reach];
    return all.filter(({ shape: { radius: r }, box: b }) => b.xmin - r <= x1 && b.xmax + r >= x0 && b.ymin - r <= y1 && b.ymax + r >= y0);
  };
}
type Near = ReturnType<ReturnType<typeof obstacles>>;
const clear = (seg: Seg, radius: number, near: Near) => near.every(({ shape, gap }) => copperGap(capsule(seg, radius), shape, gap) >= gap - 1e-6);

/** The parts of an outline that keep off every pad, once moving it did not. */
function cut(route: El[], radius: number, near: Near): El[][] {
  const runs: El[][] = [];
  let run: El[] = [];
  const end = () => { if (run.length > 1) runs.push(run); run = []; };
  for (const [x, y, u, v] of segsOf(route)) {
    if (clear([x, y, u, v], radius, near)) { if (!run.length) run.push({ x, y }); run.push({ x: u, y: v }); continue; }
    const n = Math.max(1, Math.ceil(Math.hypot(u - x, v - y) / 0.05)), at = (i: number) => ({ x: x + (u - x) * i / n, y: y + (v - y) * i / n });
    for (let i = 0; i < n; i++) {
      const a = at(i), b = at(i + 1);
      if (!clear([a.x, a.y, b.x, b.y], radius, near)) { end(); continue; }
      if (!run.length) run.push(a, b); else if (i) run[run.length - 1] = b; else run.push(b);
    }
  }
  end();
  return runs.filter((r) => segsOf(r).reduce((sum, [x, y, u, v]) => sum + Math.hypot(u - x, v - y), 0) >= SHORTEST);
}

const STEPS = Array.from({ length: 21 }, (_, i) => (i - 10) * 0.025);
const NUDGES = STEPS.flatMap((dx) => STEPS.map((dy) => [dx, dy])).sort((a, b) => Math.abs(a[0]) + Math.abs(a[1]) - Math.abs(b[0]) - Math.abs(b[1]));

type XY = { x: number; y: number };
type Bounds = XY & { x0: number; x1: number; y0: number; y1: number };
/** An end a part is marked at: the pad there, which way along the leads it lies from their middle, whether the part's record names it, and whether its footprint is one of tscircuit's own. */
type End = { part: El; pad: El; far: El; to: XY; mid: XY; says: "cathode" | "plus" | "pin 1"; known: boolean; library: boolean };

function bounds(pad: El): Bounds | undefined {
  const shape = padOrPour(pad), b = shape?.core.box, r = shape?.radius ?? 0;
  return b && { x: (b.xmin + b.xmax) / 2, y: (b.ymin + b.ymax) / 2, x0: b.xmin - r, x1: b.xmax + r, y0: b.ymin - r, y1: b.ymax + r };
}
const along = ({ to, mid }: End, p: El) => (p.x - mid.x) * to.x + (p.y - mid.y) * to.y;
const across = ({ to, mid }: End, p: El) => (p.y - mid.y) * to.x - (p.x - mid.x) * to.y;
const at = ({ to, mid }: End, u: number, v: number) => ({ x: mid.x + u * to.x - v * to.y, y: mid.y + u * to.y + v * to.x });
/** How far a pad reaches along the leads, towards the marked end or (-1) away from it, and across them. */
function reach(end: End, pad: El, way: 1 | -1) {
  const { core, radius } = padOrPour(pad)!, corners: El[] = core instanceof Point ? [core] : core.vertices, v = corners.map((q) => across(end, q));
  return { out: Math.max(...corners.map((q) => way * along(end, q))) + radius, from: Math.min(...v) - radius, to: Math.max(...v) + radius };
}

const MINUS = /^(cathode|neg|k|-)$/i, PLUS = /^(anode|pos|a|\+)$/i;
/** The parts an assembler can turn round, and the end each is marked at: a diode's or LED's cathode, a polarised capacitor's plus, a through-hole connector's or chip's pin 1. */
function markedEnds(cj: CircuitJson, parts: Map<string, El>, nameOf: (e: El) => El | undefined): End[] {
  const sources = new Map(byType(cj, "source_port").map((p) => [p.source_port_id, p])), ports = new Map(byType(cj, "pcb_port").map((p) => [p.pcb_port_id, sources.get(p.source_port_id)]));
  const pads = Map.groupBy(cj.filter((e) => e.type === "pcb_smtpad" || e.type === "pcb_plated_hole"), (e) => e.pcb_component_id);
  // A connector drawn as a chip counts too, unless its pins are labelled.
  const labelled = new Set(byType(cj, "pcb_silkscreen_text").filter((e) => e.text !== nameOf(e)?.name).map((e) => e.pcb_component_id));
  return [...parts.values()].flatMap((part): End[] => {
    const lands = pads.get(part.pcb_component_id) ?? [], source = nameOf(part), kind = source?.ftype ?? "", port = (e: El) => ports.get(e.pcb_port_id);
    const says = /^simple_(led|diode)$/.test(kind) ? "cathode" : kind === "simple_capacitor" && source!.are_pins_interchangeable === false ? "plus"
      : lands.every((e) => e.type === "pcb_plated_hole") && (/^simple_(connector|pin_header)$/.test(kind) || (kind === "simple_chip" && !labelled.has(part.pcb_component_id))) ? "pin 1" : undefined;
    if (!says || lands.length < 2 || (says !== "pin 1" && lands.length !== 2)) return [];
    const named = (names: RegExp) => lands.filter((e) => [port(e)?.name, ...(port(e)?.port_hints ?? [])].some((h) => names.test(h ?? "")));
    const [ours, theirs] = says === "cathode" ? [named(MINUS), named(PLUS)] : says === "plus" ? [named(PLUS), named(MINUS)] : [lands.filter((e) => port(e)?.pin_number === 1), []];
    // One pad named for its end, and not for the other end too; or the only pad the other name leaves.
    const pad = ours.length === 1 && !theirs.includes(ours[0]) ? ours[0] : !ours.length && theirs.length === 1 ? lands.find((e) => e !== theirs[0]) : undefined;
    if (!pad && says === "pin 1") return [];
    const here = bounds(pad ?? lands[0]);
    if (!here) return [];
    const [far, b, long] = lands.map((e) => { const b = bounds(e) ?? here; return [e, b, Math.hypot(here.x - b.x, here.y - b.y)] as const; }).sort((a, b) => b[2] - a[2])[0];
    return long < 0.1 ? [] : [{ part, pad: pad ?? lands[0], far, says, known: !!pad, library: typeof source!.footprint === "string" && !/[:/]/.test(source!.footprint), to: { x: (here.x - b.x) / long, y: (here.y - b.y) / long }, mid: { x: (here.x + b.x) / 2, y: (here.y + b.y) / 2 } }];
  });
}
const pathsOf = (cj: CircuitJson, part: El) => cj.filter((e) => e.type === "pcb_silkscreen_path" && e.pcb_component_id === part.pcb_component_id && e.layer === part.layer && e.route?.length > 1);
/** Where tscircuit drew a capacitor's "+": two strokes across each other. */
function cross(paths: El[], end: End): number | undefined {
  const strokes = paths.filter((p) => p.route.length === 2).map((p) => ({ p, x: (p.route[0].x + p.route[1].x) / 2, y: (p.route[0].y + p.route[1].y) / 2 }));
  const at = strokes.find((a) => strokes.some((b) => a !== b && Math.hypot(a.x - b.x, a.y - b.y) < 0.01));
  return at && along(end, at);
}
/** The path that closes a drawing past one end's pad: a side of it lying across the leads there. */
function closing(paths: El[], end: End, way: 1 | -1): El | undefined {
  const { out, from, to } = reach(end, way > 0 ? end.pad : end.far, way);
  return paths.find((p) => p.route.slice(1).some((b: El, i: number) => [p.route[i], b].every((q) => way * along(end, q) > out) && Math.abs(along(end, p.route[i]) - along(end, b)) < 0.05 && Math.abs(across(end, p.route[i]) - across(end, b)) > (to - from) / 2));
}

/**
 * tscircuit marks pin 1, whichever end the cathode is, and draws some parts no mark at all: turn the one round, add the other.
 * Only its own outlines, whose mark it is known to mean: a custom or imported drawing is left as it is, and listed as not
 * checked (ink_mark_unchecked). A part whose record does not say which end is which gets no mark rather than a guess.
 */
function markEnds(cj: CircuitJson, ends: End[], nameOf: (e: El) => El | undefined): CircuitJson {
  const added: El[] = [], dropped = new Set<El>();
  // A "+" is shorter than a letter: 1.8 prints it 1 mm tall.
  const text = ({ part, pad }: End, words: string, says: string) => added.push({ type: "pcb_silkscreen_text", pcb_silkscreen_text_id: `${part.pcb_component_id}_mark`, pcb_component_id: part.pcb_component_id, layer: part.layer, ink_mark: says,
    text: words, font: "tscircuit2024", font_size: words === "+" ? 1.8 : FONT, anchor_position: { x: bounds(pad)!.x, y: bounds(pad)!.y }, anchor_alignment: "center", ccw_rotation: 0 });
  for (const end of ends) {
    const { part, pad, says, known, library } = end, paths = pathsOf(cj, part);
    const drawn = () => cj.some((e) => e.type?.startsWith("pcb_silkscreen_") && e.pcb_component_id === part.pcb_component_id && (e.type !== "pcb_silkscreen_text" || (says !== "pin 1" && e.text !== nameOf(part)?.name)));
    const turn = () => { for (const p of paths) p.route = p.route.map((q: El) => ({ ...q, ...at(end, -along(end, q), across(end, q)) })); };
    if (!library && drawn()) part.ink_mark_unchecked = `${says} mark`;
    else if (!known) {
      for (const p of paths) dropped.add(p);
      (part.ink_not_printed ??= []).push(`${says} mark (no pin of it is named ${says === "plus" ? "pos or neg" : "cathode or anode"})`);
    } else if (says === "pin 1") text(end, "1", "pin 1 mark");
    else if (says === "plus") {
      const mark = cross(paths, end);
      if (mark === undefined) text(end, "+", "plus mark"); else if (mark < 0) turn();
    } else {
      if (closing(paths, end, -1)) turn();
      const box = closing(paths, end, 1);
      if (box) { box.ink_mark = "cathode mark"; continue; }
      // It draws this one no mark: a bar across the leads, past the cathode's pad.
      const { out, from, to } = reach(end, pad, 1), u = out + LEGEND.pad + LEGEND.line / 2 + 0.02;
      added.push({ type: "pcb_silkscreen_path", pcb_silkscreen_path_id: `${part.pcb_component_id}_mark`, pcb_component_id: part.pcb_component_id, layer: part.layer, ink_mark: "cathode mark", stroke_width: LEGEND.line, route: [at(end, u, from), at(end, u, to)] });
    }
  }
  // Each beside its part, not after the build's diagnostics, which end the file.
  return added.length || dropped.size ? cj.flatMap((e) => dropped.has(e) ? [] : e.type === "pcb_component" ? [e, ...added.filter((a) => a.pcb_component_id === e.pcb_component_id)] : [e]) : cj;
}

/**
 * Make what the footprints print meet LEGEND: their outlines and marks, and the parts' names and pin labels, each moved to
 * where it fits. What a board's author wrote on the board is left as it is, for ERC to judge. A name with no room nearest its own
 * part, or a label nearest its own pin, is left off, and its pcb_component lists it (ink_not_printed).
 */
export function printLegend(cj: CircuitJson): CircuitJson {
  const parts = new Map(byType(cj, "pcb_component").map((p) => [p.pcb_component_id, p]));
  const sources = new Map(byType(cj, "source_component").map((s) => [s.source_component_id, s]));
  const nameOf = (e: El) => sources.get(parts.get(e.pcb_component_id)?.source_component_id);
  const ends = markedEnds(cj, parts, nameOf);
  cj = markEnds(cj, ends, nameOf);
  const sides = new Map(["top", "bottom"].map((side) => [side, obstacles(cj, side)]));
  const gone = new Set<El>(), added = new Map<El, El[]>();
  const ink = new Map<string, { seg: Seg; r: number }[]>([["top", []], ["bottom", []]]);
  const drawn = (e: El, segs: Seg[]) => ink.get(e.layer)?.push(...segs.map((seg) => ({ seg, r: (e.stroke_width ?? LEGEND.line) / 2 })));
  for (const e of cj) {
    const part = parts.get(e.pcb_component_id), near = sides.get(e.layer);
    if (!e.type?.startsWith("pcb_silkscreen_") || !near) continue;
    if (e.type === "pcb_silkscreen_text") { if (!part || e.is_knockout) drawn(e, textStrokes(e).segs); continue; }
    if (part && e.stroke_width > 0) e.stroke_width = Math.max(e.stroke_width, LEGEND.line);
    if (e.type !== "pcb_silkscreen_path" || !(e.route?.length > 1)) continue;
    if (part) {
      // Stretched along the part's own sides, however it is turned.
      const r = e.stroke_width / 2, { x: cx, y: cy } = part.center ?? e.route[0], turned = (part.rotation ?? 0) * Math.PI / 180, [c, d] = [Math.cos(turned), Math.sin(turned)];
      const own: number[][] = e.route.map((p: El) => [(p.x - cx) * c + (p.y - cy) * d, (p.y - cy) * c - (p.x - cx) * d]);
      const hx = Math.max(...own.map(([u]) => Math.abs(u))), hy = Math.max(...own.map(([, v]) => Math.abs(v)));
      const by = (dx: number, dy: number) => own.map(([u, v], i) => { const s = hx > 0.01 ? u * (1 + dx / hx) : u, t = hy > 0.01 ? v * (1 + dy / hy) : v; return { ...e.route[i], x: cx + s * c - t * d, y: cy + s * d + t * c }; });
      const around = near(segsOf(by(0.25, 0.25)), r + 0.25);
      const fits = NUDGES.find(([dx, dy]) => hx + dx > 0 && hy + dy > 0 && segsOf(by(dx, dy)).every((s) => clear(s, r, around)));
      if (fits) { if (fits[0] || fits[1]) e.route = by(fits[0], fits[1]); } else {
        const [first, ...rest] = cut(e.route, r, around);
        if (!first) { gone.add(e); continue; }
        e.route = first;
        added.set(e, rest.map((route, i) => ({ ...e, pcb_silkscreen_path_id: `${e.pcb_silkscreen_path_id}_${i + 1}`, route })));
        for (const more of added.get(e)!) drawn(more, segsOf(more.route));
      }
    }
    drawn(e, segsOf(e.route));
  }
  nameParts(cj, { nameOf, parts, sides, ink, gone });
  if (gone.size || added.size) cj = cj.flatMap((e) => gone.has(e) ? [] : [e, ...(added.get(e) ?? [])]);
  for (const end of ends) {
    // Cut back to clear a pad, a mark may no longer say which end it is at.
    if (end.says !== "cathode" || !end.known || end.part.ink_mark_unchecked) continue;
    const { out } = reach(end, end.pad, 1);
    if (!pathsOf(cj, end.part).some((p) => p.ink_mark && p.route.some((q: El) => along(end, q) > out))) (end.part.ink_not_printed ??= []).push("cathode mark");
  }
  return cj;
}

const around = (step: number) => Array.from({ length: 1681 }, (_, i) => [(i % 41 - 20) * step, (Math.floor(i / 41) - 20) * step]).sort((a, b) => Math.hypot(a[0], a[1]) - Math.hypot(b[0], b[1]));
const AROUND = around(0.1), WIDE = around(0.25);

function nameParts(cj: CircuitJson, { nameOf, parts, sides, ink, gone }: { nameOf: (e: El) => El | undefined; parts: Map<string, El>; sides: Map<string, ReturnType<typeof obstacles>>; ink: Map<string, { seg: Seg; r: number }[]>; gone: Set<El> }) {
  const outline = boardOutline(cj), edge = outline.length ? new Polygon(outline) : undefined;
  // A via is a component too, but no name is misread as one's.
  const lands = cj.filter((e) => e.type === "pcb_smtpad" || e.type === "pcb_plated_hole").flatMap((e) => {
    const b = bounds(e);
    return b ? [{ p: parts.get(e.pcb_component_id), ...b }] : [];
  });
  const landed = new Set(lands.map((l) => l.p?.pcb_component_id));
  const bodies = [...parts.values()].filter((p) => landed.has(p.pcb_component_id)).map((p) => ({ p, x0: p.center.x - p.width / 2, x1: p.center.x + p.width / 2, y0: p.center.y - p.height / 2, y1: p.center.y + p.height / 2 }));
  // Pin 1 first, then the pins' labels, then names.
  const order = (e: El) => e.ink_mark ? 0 : nameOf(e)?.name === e.text ? 2 : 1;
  for (const e of byType(cj, "pcb_silkscreen_text").sort((a, b) => order(a) - order(b))) {
    const part = e.type === "pcb_silkscreen_text" && !e.is_knockout ? parts.get(e.pcb_component_id) : undefined, near = sides.get(e.layer);
    if (!part || !near) continue;
    const source = nameOf(e), named = source?.name === e.text, was = { ...e.anchor_position };
    e.font_size = Math.max(e.font_size ?? 0, FONT);
    e.anchor_alignment = "center";
    // A letter of it is not in the font: half a label is worse than none.
    if (unprintable(e.text).length || !textStrokes(e).box) { gone.add(e); if (String(e.text ?? "").trim()) (part.ink_not_printed ??= []).push(e.text); continue; }
    const apart = (o: { x0: number; x1: number; y0: number; y1: number }, b: { x0: number; x1: number; y0: number; y1: number }) => Math.hypot(Math.max(0, o.x0 - b.x1, b.x0 - o.x1), Math.max(0, o.y0 - b.y1, b.y0 - o.y1));
    const own = bodies.find((o) => o.p === part);
    // A label is its nearest pin's, and must stay so: "24V" over the ground pin is worse than none.
    const pins = named ? [] : lands.filter((l) => l.p === part).sort((a, b) => Math.hypot(a.x - was.x, a.y - was.y) - Math.hypot(b.x - was.x, b.y - was.y));
    const fits = (x: number, y: number, turn: number, room: number) => {
      Object.assign(e, { anchor_position: { x, y }, ccw_rotation: turn });
      const { segs, width } = textStrokes(e), r = width / 2;
      const xs = segs.flatMap((s) => [s[0], s[2]]), ys = segs.flatMap((s) => [s[1], s[3]]), b = { x0: Math.min(...xs) - r, x1: Math.max(...xs) + r, y0: Math.min(...ys) - r, y1: Math.max(...ys) + r };
      // Nearest its own part, or it would be read as a neighbour's.
      const keep = own ? apart(own, b) + room : 0;
      if (pins.length > 1 && pins.slice(1).some((l) => apart(l, b) <= apart(pins[0], b) + 0.2)) return false;
      if (bodies.some((o) => o.p !== part && o.p.layer === e.layer && apart(o, b) <= keep)) return false;
      if (edge && ![[b.x0, b.y0], [b.x1, b.y0], [b.x1, b.y1], [b.x0, b.y1]].every(([u, v]) => { const p = new Point(u, v); return edge.contains(p) && [...edge.edges].every((s: any) => p.distanceTo(s.shape)[0] >= EDGE); })) return false;
      const around = near(segs, r);
      if (!segs.every((s) => clear(s, r, around))) return false;
      const block: Shape = { core: new Polygon([new Point(b.x0, b.y0), new Point(b.x1, b.y0), new Point(b.x1, b.y1), new Point(b.x0, b.y1)]), radius: 0 };
      if (ink.get(e.layer)!.some(({ seg, r: w }) => copperGap(capsule(seg, w), block, GAP) < GAP)) return false;
      ink.get(e.layer)!.push(...segs.map((seg) => ({ seg, r })));
      return true;
    };
    const { x, y } = part.center, w = textStrokes({ ...e, ccw_rotation: 0 }).box!;
    const places: [number, number, number][] = [[was.x, was.y, (e.ccw_rotation ?? 0) % 180], ...(named ? [[x, y, 0], [x, y, 90]] as [number, number, number][] : [])];
    if (e.ink_mark) {
      // Beside the part's outline, to be seen once the part is on; within it where there is no room.
      const all = pathsOf(cj, part).flatMap((p) => p.route as El[]), [x0, x1, y0, y1] = [Math.min(...all.map((p) => p.x)), Math.max(...all.map((p) => p.x)), Math.min(...all.map((p) => p.y)), Math.max(...all.map((p) => p.y))];
      const seen = (dx: number, dy: number) => was.x + dx < x0 || was.x + dx > x1 || was.y + dy < y0 || was.y + dy > y1 || !all.length;
      places.length = 0;
      for (const out of [true, false]) for (const [dx, dy] of WIDE) if (seen(dx, dy) === out) places.push([was.x + dx, was.y + dy, 0]);
    } else if (!named) for (const turn of [0, 90]) for (const [dx, dy] of AROUND) places.push([was.x + dx, was.y + dy, turn]);
    else for (let out = 0.2; out <= 1.6; out += 0.2) for (const slide of [0, 0.25, -0.25, 0.5, -0.5, 0.75, -0.75, 1, -1]) for (const s of [1, -1]) {
      const px = part.width / 2 + out, py = part.height / 2 + out;
      places.push([x + slide * (part.width + w.w) / 2, y + s * (py + w.h / 2), 0], [x + s * (px + w.w / 2), y + slide * (part.height + w.h) / 2, 0],
        [x + s * (px + w.h / 2), y + slide * (part.height + w.w) / 2, 90]);
    }
    if (![0.3, 0.2].some((room) => places.some(([u, v, turn]) => fits(u, v, turn, room)))) { gone.add(e); (part.ink_not_printed ??= []).push(e.ink_mark ?? e.text); }
  }
}
