// What a supplier's own record says of its part: its maker's number, which end its pin 1 is, and the pads drawn for it.
// Kept from the parts lookup, so the board's part can be held to it (landing.ts, runner/build.ts).
import type { El } from "./bridge/types.ts";
import { type End, pin1End } from "./part-choice.ts";

/** A supplier's pad (mm): its number, what the supplier calls that contact, where it is, its size, and its hole. */
export interface SupplierPad { pin: string; names?: string[]; x: number; y: number; w: number; h: number; hole?: number; /** How long its hole is, where that is a slot. */ slot?: number; slotAngle?: number }
/** `pin1`: null where the record does not say. */
export interface SupplierPart { number: string; mpn?: string; /** By its pins' names, or by the "+" drawn at one end. */ pin1: End | null; pads: SupplierPad[]; /** The bare holes its pegs stand in, and how wide. */ pegs?: { x: number; y: number; hole: number }[]; /** The box round what the supplier draws of its body: [left, bottom, right, top]. */ body?: [number, number, number, number] }

const KEPT = Symbol.for("ink.electronics.supplierParts");
const mm = (v: unknown) => +Number(v).toFixed(4);

/** Direction of a slot's long axis in degrees, modulo a half turn. */
export function slotAngle(p: El): number | undefined {
  if (p.hole_diameter || !(p.hole_width > 0 && p.hole_height > 0) || p.hole_width === p.hole_height) return undefined;
  return Number(p.hole_ccw_rotation ?? p.ccw_rotation ?? 0) + (p.hole_height > p.hole_width ? 90 : 0);
}

function padsOf(cj: El[]): SupplierPad[] {
  const called = new Map(cj.filter((e) => e.type === "source_port").map((e) => [String(e.pin_number), (e.port_hints ?? []).filter((h: string) => !/^(pin)?\d+$/i.test(h))]));
  return cj.filter((e) => e.type === "pcb_smtpad" || e.type === "pcb_plated_hole").map((p) => {
    const xs = p.points?.map((q: El) => q.x), ys = p.points?.map((q: El) => q.y);
    const w = xs ? Math.max(...xs) - Math.min(...xs) : p.width ?? p.rect_pad_width ?? p.outer_width ?? p.outer_diameter ?? 2 * (p.radius ?? 0);
    const h = ys ? Math.max(...ys) - Math.min(...ys) : p.height ?? p.rect_pad_height ?? p.outer_height ?? p.outer_diameter ?? w;
    const across = Math.abs((Number(p.ccw_rotation) || 0) % 180 - 90) < 1;
    const hole = p.type === "pcb_plated_hole" ? p.hole_diameter ?? Math.min(p.hole_width, p.hole_height) : undefined;
    const pin = String(p.port_hints?.[0] ?? "").replace(/^pin/i, ""), names = called.get(pin);
    return { pin, ...(names?.length && { names }), x: mm(xs ? (Math.max(...xs) + Math.min(...xs)) / 2 : p.x), y: mm(ys ? (Math.max(...ys) + Math.min(...ys)) / 2 : p.y), w: mm(across ? h : w), h: mm(across ? w : h), ...(hole !== undefined && { hole: mm(hole) }), ...(hole !== undefined && slotAngle(p) !== undefined && { slot: mm(Math.max(p.hole_width, p.hole_height)), slotAngle: slotAngle(p) }) };
  });
}

const pegsOf = (cj: El[]) => cj.filter((e) => e.type === "pcb_hole").map((e) => ({ x: mm(e.x), y: mm(e.y), hole: mm(e.hole_diameter ?? Math.min(e.hole_width, e.hole_height)) }));

function bodyIn(cj: El[]): SupplierPart["body"] {
  const at = cj.filter((e) => e.type === "pcb_silkscreen_path" || e.type === "pcb_fabrication_note_path").flatMap((e) => e.route ?? []), xs = at.map((q: El) => q.x), ys = at.map((q: El) => q.y);
  return at.length ? [mm(Math.min(...xs)), mm(Math.min(...ys)), mm(Math.max(...xs)), mm(Math.max(...ys))] : undefined;
}

/** The end a two-ended part's record draws a "+" at: two filled strokes across each other (EasyEDA draws tantalums and electrolytics so, and names their pins nothing). */
function plusAt(cj: El[]): End | undefined {
  const bars = cj.filter((e) => e.type === "pcb_fabrication_note_path" && e.is_filled && e.route?.length).map((e) => {
    const xs = e.route.map((q: El) => q.x), ys = e.route.map((q: El) => q.y), [x0, x1, y0, y1] = [Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)];
    return { x: (x0 + x1) / 2, y: (y0 + y1) / 2, w: x1 - x0, h: y1 - y0 };
  });
  const plus = bars.filter((a) => a.w > 2 * a.h && bars.some((b) => b.h > 2 * b.w && Math.abs(a.x - b.x) < 0.1 && Math.abs(a.y - b.y) < 0.1 && a.w < 2 * b.h && b.h < 2 * a.w));
  const pads = padsOf(cj), one = pads.find((p) => p.pin === "1"), two = pads.find((p) => p.pin === "2");
  if (pads.length !== 2 || !one || !two || !plus.length) return undefined;
  const nearer = plus.map((p) => Math.hypot(p.x - one.x, p.y - one.y) - Math.hypot(p.x - two.x, p.y - two.y));
  return nearer.every((d) => d < -0.5) ? "anode" : nearer.every((d) => d > 0.5) ? "cathode" : undefined;
}

/** Has a parts engine keep the record of each part it is asked for. */
export function keepRecords(engine: any): void {
  if (!engine?.fetchPartCircuitJson || engine[KEPT]) return;
  const kept = engine[KEPT] = new Map<string, SupplierPart>(), ask = engine.fetchPartCircuitJson;
  engine.fetchPartCircuitJson = async (what: any) => {
    const cj = await ask.call(engine, what), number = String(what?.supplierPartNumber ?? "");
    if (number && Array.isArray(cj) && cj.length) {
      const pegs = pegsOf(cj), body = bodyIn(cj);
      kept.set(number, { number, mpn: cj.find((e: El) => e.type === "source_component")?.manufacturer_part_number, pin1: pin1End(cj.filter((e: El) => e.type === "source_port")) ?? plusAt(cj) ?? null, pads: padsOf(cj), ...(pegs.length && { pegs }), ...(body && { body }) });
    }
    return cj;
  };
}

/** The record of the part a component is ordered as: the first number the parts list carries. Undefined where none was read. */
export function supplied(engine: any, component: El): SupplierPart | undefined {
  const numbers = component.supplier_part_numbers, first = [numbers?.lcsc, numbers?.jlcpcb].flat().find(Boolean);
  return first && engine?.[KEPT]?.get(String(first).trim());
}

/** The record a component carries, where it is of the part it is ordered as now: a saved board's number can have been changed since. */
export function recordOf(component: El): SupplierPart | undefined {
  const record = component.ink_supplier_part as SupplierPart | undefined, first = [component.supplier_part_numbers?.lcsc, component.supplier_part_numbers?.jlcpcb].flat().map((v) => String(v ?? "").replace(/\s+/g, "")).find(Boolean);
  return record && record.number === first ? record : undefined;
}
