// The placement file: where the factory puts each part, and which way round.
//
// The assembler puts its own drawing of the part (JLCPCB's library) at that point, by the drawing's origin, turned that
// much counterclockwise. So the drawing is laid on the pads as they are. tscircuit instead writes the middle of the box
// round the turned part, and a turn from the corner pin 1 is at, which goes wrong four ways:
//   - at an odd angle, the middle of that box is not the middle of the part;
//   - where pads differ in size, as a power package's tab does, it is not the drawing's origin (a TO-252: 0.8 mm);
//   - a footprint numbered from another corner than the maker's has its pin 1 elsewhere, and the part still goes one way;
//   - on the back, the part is seen through the board.
// JLCPCB publishes no rule for the back. Its placement preview turns a part there the other way: -(the board's angle) + (the
// turn between the drawings), as measured in public by others (PLACEMENT.md). Two of its customers
// report its engineers reading it otherwise, so every part there whose turn matters is named for the factory to confirm.
import type { CircuitJson, El } from "./bridge/types.ts";
import { outlineOf } from "./landing.ts";

/** A contact as a drawing has it: its number, what it is called, where its pad is (mm, y up), the hole drilled for it if one is, and for a pad of the board how far it reaches from its middle. */
export interface Contact { pin: string; names: string[]; x: number; y: number; hole?: number; reach?: Point }
type Point = [x: number, y: number];
/** The assembler's drawing of a part: its contacts, and its origin, where the lookup said it. */
export interface Drawing { contacts: Contact[]; origin?: Point }

/** Where tscircuit says pin 1 is, each a quarter turn counterclockwise from the last: a part with its rows upright, and lying. */
const CORNERS = [["leftside_top", "bottomside_left", "rightside_bottom", "topside_right"], ["leftside_bottom", "bottomside_right", "rightside_top", "topside_left"]];
const DRAWINGS = Symbol.for("ink.electronics.supplierDrawings");
const isPad = (e: El) => e.type === "pcb_smtpad" || e.type === "pcb_plated_hole";
const span = (at: Point[]) => { const xs = at.map((p) => p[0]), ys = at.map((p) => p[1]); return [Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)]; };
const middle = (at: Point[]): Point => { const [x0, x1, y0, y1] = span(at); return [(x0 + x1) / 2, (y0 + y1) / 2]; };
const at = (v: number) => +v.toFixed(6) + 0;
const isNumber = (h: unknown) => /^(pin)?\d+$/i.test(String(h ?? ""));

/** The hole a lead goes in (mm, across a slot's short way), or none for a pad on the face. */
const holeOf = (e: El): number | undefined => (e.type === "pcb_plated_hole" ? e.hole_diameter ?? Math.min(e.hole_width, e.hole_height) : undefined);
/** A part whose two ends differ, by its type. */
const isMarked = (part?: El) => /^simple_(led|diode|battery)$/.test(part?.ftype) || (part?.ftype === "simple_capacitor" && part.are_pins_interchangeable === false);

/** Where a drawing's origin is among its pads (mm, y up), from EasyEDA's record; tscircuit moves the drawing and does not say how far. */
function originOf(record: any, contacts: Contact[]): Point | undefined {
  const drawn = record?.result?.packageDetail?.dataStr, MM = 0.254, pads: Point[] = [];
  for (const shape of Array.isArray(drawn?.shape) ? drawn.shape : []) {
    const [kind, form, x, y, , , , , , , points] = String(shape).split("~");
    if (kind !== "PAD") continue;
    // A pad of its own shape is placed by a point that need not be its middle.
    const n = form === "POLYGON" ? points.trim().split(/\s+/).map(Number) : [Number(x), Number(y)];
    const [px, py] = middle(n.flatMap((v, i): Point[] => (i % 2 ? [] : [[v, n[i + 1]]])));
    pads.push([(px - Number(drawn.head?.x)) * MM, (Number(drawn.head?.y) - py) * MM]);
  }
  // The two are one drawing moved, so the box round the pads' middles is one size and moved as far. Each pad, whatever it is numbered.
  const here = contacts.map((c): Point => [c.x, c.y]), size = (of: Point[]) => { const [x0, x1, y0, y1] = span(of); return [x1 - x0, y1 - y0]; };
  if (!pads.length || pads.length !== here.length || size(pads).some((v, i) => !(Math.abs(v - size(here)[i]) < 0.02))) return undefined;
  const [x, y] = middle(here), [px, py] = middle(pads);
  return [x - px, y - py];
}

/** How a drawing lies on a footprint: quarter turns counterclockwise, where its origin comes from the part's `center` (mm), and what of the two is a guess. */
export interface Lay { turn: number; at: Point; unsure?: "way" | "place" }

/** Has a build keep the assembler's drawing of each part it looks up. tscircuit's own note of an earlier lookup has no drawing in it, so it asks again. */
export function keepDrawings(platform: any): void {
  const engine = platform?.partsEngine, cache = platform?.localCacheEngine;
  if (!engine?.fetchPartCircuitJson || engine[DRAWINGS]) return;
  const kept = engine[DRAWINGS] = new Map<string, Drawing>(), ask = engine.fetchPartCircuitJson;
  engine.fetchPartCircuitJson = async (what: any) => {
    let record: any;
    const through = what?.platformFetch ?? engine.defaultPlatformFetch ?? fetch;
    const cj = await ask.call(engine, { ...what, platformFetch: async (url: any, init?: any) => {
      const answer = await through(url, init);
      if (/\/api\/components\/[0-9a-f]{32}/.test(String(url?.url ?? url)) && answer?.ok && answer.clone) record = await answer.clone().json().catch(() => undefined);
      return answer;
    } });
    if (what?.supplierPartNumber && Array.isArray(cj)) {
      const called = new Map<string, string[]>();
      for (const e of cj) if (e.type === "source_port") called.set(String(e.pin_number), [e.name, ...(e.port_hints ?? [])].filter((h) => h && !isNumber(h)));
      // tscircuit numbers the names a part has more than once (GND1, GND2, by its own order), and the board may count the other way.
      const own = new Set((Array.isArray(record?.result?.dataStr?.shape) ? record.result.dataStr.shape : []).filter((s: any) => /^P~/.test(s)).map((s: string) => s.split("^^")[3]?.split("~")[4]));
      const plain = (name: string) => { const bare = name.replace(/\d+$/, ""); return !own.has(name) && own.has(bare) ? bare : name; };
      const contacts = cj.filter(isPad).map((p: El) => {
        const pin = String(p.port_hints?.[0] ?? "").replace(/^pin/i, ""), [x, y] = middle(outlineOf(p));
        return { pin, names: (called.get(pin) ?? []).map(plain), x, y, hole: holeOf(p) };
      });
      kept.set(String(what.supplierPartNumber).trim(), { contacts, origin: originOf(record, contacts) });
    }
    return cj;
  };
  const get = cache?.getItem;
  if (get) cache.getItem = (key: string) => (key.startsWith("part-orientation-analysis:") ? null : get.call(cache, key));
}
const drawingOf = (engine: any, part: El | undefined): Drawing | undefined => {
  const n = part?.supplier_part_numbers, first = [n?.lcsc, n?.jlcpcb].flat().find(Boolean);
  return first && engine?.[DRAWINGS]?.get(String(first).trim());
};

/** A point of the board as the part's own footprint has it, about the part's `center`: turned back, and from the side the part is on. */
const own = (pcb: El, [x, y]: Point): Point => {
  const a = -(Number(pcb.rotation) || 0) * Math.PI / 180, dx = x - pcb.center.x, dy = y - pcb.center.y;
  return [(pcb.layer === "bottom" ? -1 : 1) * (dx * Math.cos(a) - dy * Math.sin(a)), dx * Math.sin(a) + dy * Math.cos(a)];
};

/** How far off the middle of a hole of its own size a lead still goes in (mm). */
const SLACK = 0.2;

/** One spelling of a contact's name: "1IN+", "IN1P" and "IN1+" are one, and so are "VDD_1" and "VDD1". */
const spelt = (name: string) => {
  const n = name.toUpperCase().replace(/\+/g, "P").replace(/-/g, "N").replace(/[^A-Z0-9]/g, "");
  return n.replace(/\d/g, "") + n.replace(/\D/g, "");
};
/** The ends of a part with two: makers number a diode from its cathode and tscircuit from its anode, and each has its own word for them. */
const END: Record<string, string> = Object.fromEntries([["ANODE", "A ANODE P POS POSITIVE PLUS LEDA LEDP"], ["CATHODE", "K C CATHODE N NEG NEGATIVE MINUS LEDK LEDC LEDN"]].flatMap(([end, all]) => all.split(" ").map((n) => [n, end])));

/**
 * How the assembler's drawing of a part lies on the footprint drawn for it: quarter turns counterclockwise, and where its
 * origin comes, in the footprint's frame. By where the pads are, then by their numbers unless the names speak against
 * them, then by the names. Null where nothing tells which way round, and `unsure` where the best there is does not settle
 * it: "way" where the names speak against it, or do not say of a part whose ends differ (`marked`: a diode, an LED, a
 * polarized capacitor) which is which, as makers number those from either end; "place" where a contact comes down on no
 * pad or beside its hole, a pad has no contact, or the drawing's origin is not known.
 */
export function layOn(drawn: Contact[], drawing: Drawing, marked = false): Lay | null {
  const bought = drawing.contacts, ends = marked || (drawn.length === 2 && bought.length === 2);
  const centre = (cs: Contact[]) => middle(cs.map((c): Point => [c.x, c.y])), turned = <P extends { x: number; y: number }>(p: P): P => ({ ...p, x: -p.y, y: p.x });
  const about = (cs: Contact[]) => { const [mx, my] = centre(cs); return cs.map((c) => ({ ...c, x: c.x - mx, y: c.y - my, names: [...new Set(c.names.map(spelt).map((n) => (ends ? END[n] ?? n : n)).filter(Boolean))] })); };
  if (!drawn.length || !bought.length || (drawn.length < 2) !== (bought.length < 2)) return null;
  const ours = about(drawn), [dx, dy] = centre(drawn), [bx, by] = centre(bought);
  const ways: { turn: number; at: Point; off: number; numbered: boolean; agree: number; against: number; met: boolean }[] = [];
  let theirs = about(bought), origin = drawing.origin ? { x: drawing.origin[0] - bx, y: drawing.origin[1] - by } : { x: 0, y: 0 };
  for (let turn = 0; turn < 4; turn++, theirs = theirs.map(turned), origin = turned(origin)) {
    const nearest = (c: Contact, among: Contact[]) => among.reduce((a, b) => (Math.hypot(b.x - c.x, b.y - c.y) < Math.hypot(a.x - c.x, a.y - c.y) ? b : a));
    const pairs = theirs.map((t) => [t, nearest(t, ours)] as const).filter(([t, o]) => nearest(o, theirs) === t);
    if (pairs.length < Math.min(ours.length, theirs.length)) continue;
    const mean = (of: (t: Contact, o: Contact) => number) => pairs.reduce((s, [t, o]) => s + of(t, o), 0) / pairs.length;
    const told = pairs.filter(([t, o]) => t.names.length && o.names.length), same = told.filter(([t, o]) => o.names.some((n) => t.names.includes(n)));
    ways.push({
      turn, at: [dx + origin.x + mean((t, o) => o.x - t.x), dy + origin.y + mean((t, o) => o.y - t.y)],
      off: mean((t, o) => Math.hypot(t.x - o.x, t.y - o.y)),
      numbered: pairs.every(([t, o]) => !isNumber(t.pin) || !isNumber(o.pin) || t.pin === o.pin) && pairs.some(([t, o]) => isNumber(t.pin) && t.pin === o.pin),
      agree: new Set(same.flatMap(([, o]) => o.names)).size,
      // The board calls this pad by a name the part has on another.
      against: told.filter(([t, o]) => !same.some(([s]) => s === t) && theirs.some((u) => u !== t && u.names.some((n) => o.names.includes(n)))).length,
      met: true,
    });
    // Laid there, each contact comes down on a pad, and each pad has one.
    const way = ways.at(-1)!, mx = way.at[0] - dx - origin.x, my = way.at[1] - dy - origin.y;
    const on = (t: Contact, o: Contact) => (t.hole || o.hole ? !!o.hole && Math.hypot(t.x + mx - o.x, t.y + my - o.y) <= SLACK + Math.max(0, o.hole - (t.hole ?? o.hole)) / 2 : Math.abs(t.x + mx - o.x) <= (o.reach?.[0] ?? 0) + 0.05 && Math.abs(t.y + my - o.y) <= (o.reach?.[1] ?? 0) + 0.05);
    way.met = theirs.every((t) => ours.some((o) => on(t, o))) && ours.every((o) => theirs.some((t) => on(t, o)));
  }
  const least = Math.min(...ways.map((w) => w.off)), fits = ways.filter((w) => w.off <= least + 0.25), named = fits.filter((w) => !w.against && w.agree >= 2);
  const best = (fits.length === 1 ? fits[0] : fits.find((w) => w.numbered && !w.against)) ?? (named.length === 1 ? named[0] : null);
  if (!best) return null;
  const differ = marked || (ends && ours.some((o) => o.names.some((n) => n === "ANODE" || n === "CATHODE")));
  const unsure = !drawing.origin || !best.met ? "place" : best.against || ours.length < 2 || (differ && !best.agree) ? "way" : undefined;
  return { turn: best.turn, at: best.at, ...(unsure ? { unsure } : {}) };
}

/** The turn between the drawings from the corners tscircuit found pin 1 at, for a board built before `recordTurns`; null where they cannot say. */
function byCorner(pcb: El): number | null {
  const way = CORNERS.find((c) => c.includes(pcb.pin1_location)), from = way?.indexOf(pcb.supplier_pin1_location_map?.jlcpcb) ?? -1;
  if (!way || from < 0) return null;
  const turn = way.indexOf(pcb.pin1_location) - from;
  if (pcb.layer !== "bottom") return (turn + 4) % 4;
  // On the back tscircuit read the corner as if the part were turned and not turned over: half a turn less twice the part's own.
  const angle = (Number(pcb.rotation) || 0) / 90;
  return Number.isInteger(angle) ? (((turn - 2 + 2 * angle) % 4) + 4) % 4 : null;
}

/** Writes on each part that was looked up how its drawing lies on its footprint (`ink_placement`, from the part's `center`): null where nothing tells. */
export function recordTurns(cj: CircuitJson, engine: any): void {
  const parts = new Map(cj.filter((e) => e.type === "source_component").map((e) => [e.source_component_id, e]));
  const ports = new Map(cj.filter((e) => e.type === "source_port").map((e) => [e.source_port_id, e])), pcbPorts = new Map(cj.filter((e) => e.type === "pcb_port").map((e) => [e.pcb_port_id, e]));
  for (const pcb of cj) {
    if (pcb.type !== "pcb_component" || pcb.do_not_place) continue;
    const drawing = drawingOf(engine, parts.get(pcb.source_component_id)), pads = cj.filter((e) => isPad(e) && e.pcb_component_id === pcb.pcb_component_id);
    if (!drawing?.contacts.length || !pads.length) continue;
    const lies = layOn(pads.map((p) => {
      const port = ports.get(pcbPorts.get(p.pcb_port_id)?.source_port_id), edge = outlineOf(p).map((q) => own(pcb, q)), [x, y] = middle(edge), [x0, x1, y0, y1] = span(edge);
      const hints = [port?.name, ...(port?.port_hints ?? []), ...(p.port_hints ?? [])].filter((h) => h && !/^unnamed_/.test(h));
      return { pin: String(port?.pin_number ?? String(hints.find(isNumber) ?? "").replace(/^pin/i, "")), names: hints.filter((h) => !isNumber(h)), x, y, hole: holeOf(p), reach: [(x1 - x0) / 2, (y1 - y0) / 2] as Point };
    }), drawing, isMarked(parts.get(pcb.source_component_id)));
    pcb.ink_placement = lies && { ...lies, at: lies.at.map(at) };
  }
}

/** A board as tscircuit's placement writer must be told it, for the file to say what JLCPCB's preview reads. */
export function forPlacement(cj: CircuitJson): CircuitJson {
  return cj.map((pcb) => {
    if (pcb.type !== "pcb_component" || !pcb.center) return pcb;
    const pads = cj.filter((e) => isPad(e) && e.pcb_component_id === pcb.pcb_component_id);
    if (!pads.length) return pcb;
    // With no drawing to lay on it: JLCPCB's origins are, most often, in the middle of the pads' own middles.
    const back = pcb.layer === "bottom", [mx, my]: Point = pcb.ink_placement?.at ?? middle(pads.map((p) => middle(outlineOf(p).map((q) => own(pcb, q)))));
    const a = (Number(pcb.rotation) || 0) * Math.PI / 180, x = back ? -mx : mx;
    const turn = pcb.ink_placement?.turn ?? byCorner(pcb);
    return {
      ...pcb,
      // Rounded, so that a part at 0 is not written at "-0.000".
      center: { x: at(pcb.center.x + x * Math.cos(a) - my * Math.sin(a)), y: at(pcb.center.y + x * Math.sin(a) + my * Math.cos(a)) },
      rotation: ((back ? -1 : 1) * (Number(pcb.rotation) || 0) + 360) % 360,
      ...(turn === null ? { supplier_pin1_location_map: undefined } : { pin1_location: CORNERS[0][turn], supplier_pin1_location_map: { ...pcb.supplier_pin1_location_map, jlcpcb: CORNERS[0][0] } }),
    };
  });
}

/** Where tscircuit's writer puts a part, and at what angle. */
const written = (pcb: El) => ({ ...pcb.center, angle: (Number(pcb.rotation) || 0) + 90 * (byCorner({ ...pcb, layer: "top" }) ?? 0) });

/** What the person must be told before the parts in a placement file are fitted, and the parts to confirm. */
export function toConfirm(cj: CircuitJson, recorded = true): { warnings: string[]; parts: string[] } {
  const parts = new Map(cj.filter((e) => e.type === "source_component").map((e) => [e.source_component_id, e])), now = forPlacement(cj);
  const back: string[] = [], untold: string[] = [], old: string[] = [], unread: string[] = [], changed: string[] = [], edited: string[] = [], missed: string[] = [];
  cj.forEach((pcb, i) => {
    const part = parts.get(pcb.source_component_id);
    if (pcb.type !== "pcb_component" || !pcb.center || pcb.do_not_place || !part || part.ftype === "simple_test_point") return;
    const pads = cj.filter((e) => isPad(e) && e.pcb_component_id === pcb.pcb_component_id).length, name = part.name ?? pcb.pcb_component_id;
    if (!pads) return;
    const eitherWay = pads === 2 && part.are_pins_interchangeable !== false && /^simple_(resistor|capacitor|inductor|fuse|crystal|resonator)$/.test(part.ftype);
    // The part lookup does not cover the saved angle or centre. In particular
    // a change from the old writer need not be a correction.
    // The file as every Ink before `ink_placement` wrote it.
    const was = written(pcb), is = written(now[i]), off = (((was.angle - is.angle) % 360) + 360) % (eitherWay ? 180 : 360);
    if (pcb.ink_placement && !recorded) edited.push(name);
    else if (pcb.ink_placement && (off || Math.hypot(was.x - is.x, was.y - is.y) > 0.1)) changed.push(name);
    // Looked up by an Ink that kept no drawing; or not looked up, or nothing came.
    if (pcb.ink_placement === undefined) (pcb.supplier_pin1_location_map ? old : unread).push(name);
    if (pcb.ink_placement?.unsure === "place") missed.push(name);
    if (eitherWay) return;
    if (pcb.ink_placement === null || pcb.ink_placement?.unsure === "way") untold.push(name);
    else if (pcb.layer === "bottom" && pcb.ink_placement?.unsure !== "place") back.push(name);
  });
  const ask = "Confirm pin 1 of these with the factory before you order";
  return {
    parts: [...new Set([...untold, ...missed, ...old, ...unread, ...back, ...edited])],
    warnings: [
      ...(edited.length ? [`The saved board does not match a recorded build. Rebuild the source and confirm the placement and orientation of ${edited.join(", ")} in the factory preview.`] : []),
      ...(changed.length ? [`If you exported this board with an earlier Ink, that placement file has these parts in the wrong place or the wrong way round. Use the new file instead: ${changed.join(", ")}`] : []),
      ...(old.length ? [`This saved board was built by an earlier Ink, which did not compare its parts with JLCPCB's drawings, so the placement file can be wrong. Build the board again and export that, or check these in JLCPCB's placement preview before you order: ${old.join(", ")}`] : []),
      ...(unread.length ? [`Ink did not have JLCPCB's drawing of these parts, so the placement file has them as they are drawn on the board, which may be out of place or the wrong way round. Check each in JLCPCB's placement preview before you order: ${unread.join(", ")}`] : []),
      ...(missed.length ? [`Where the placement file puts these is a guess: the pads or pins JLCPCB draws do not all meet the ones drawn here, or its drawing came without its origin. Compare each with its datasheet, and check it in JLCPCB's placement preview before you order: ${missed.join(", ")}`] : []),
      ...(untold.length ? [`JLCPCB's drawing of these does not settle which way round they go: its numbers and names are not those drawn here, or it does not say which end is plus. The placement file has the likeliest. ${ask}: ${untold.join(", ")}`] : []),
      ...(back.length ? [`JLCPCB does not publish how it reads the angle of a part on the back of a board. ${ask}: ${back.join(", ")}`] : []),
    ],
  };
}
