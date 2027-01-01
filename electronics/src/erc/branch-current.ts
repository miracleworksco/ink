// How much of a net's current one stretch of its copper can carry, from what its pins are declared
// to draw (thermal.pinCurrentsA). A net's budget (thermal.netCurrentsA) is the most that flows
// anywhere on it; a stub to a pull-up or a logic pin carries only what that pin draws.

import { byType, type CircuitJson, type El } from "../bridge/types.ts";
import type { ConnectivityGraph } from "./board.ts";
import { copperGap, wireContacts, type Copper } from "./copper.ts";

/** A net's copper as a graph: a node per trace segment, pad, via or pour, joined where two touch on a layer. */
export const nodeOf = (c: Copper) => (c.segment === undefined ? c.id : `${c.id}#${c.segment}`);

/** A pin on the net: its label, the current it is declared to draw (none: up to the net's budget), its pads' nodes. */
interface Pin { label: string; amps?: number; pads: string[] }

export interface Branch {
  /** The most current that can cross the copper asked about (never above the net's budget). */
  amps: number;
  /** The pins that current is for: those of every piece but the one left out. Empty: the copper is not a branch. */
  pins: string[];
  /** None of those pins declares a current: each counts at the net's whole budget. */
  undeclared: boolean;
}

/** Every label a pin goes by in thermal.pinCurrentsA: "J3" (each pin of J3), "J3.pin3", "J3.3", "J3.GND". */
export function pinKeys(part: string, port: El): string[] {
  const n = port.pin_number;
  const names = [port.name, ...(port.port_hints ?? []), ...(n == null ? [] : [`pin${n}`, `${n}`])];
  return [...new Set(names.filter((x): x is string => typeof x === "string" && !!x).map((x) => `${part}.${x}`)), part];
}

/** Keys of thermal.pinCurrentsA that name no part or pin of this board. */
export function unknownPins(g: ConnectivityGraph, pinCurrentsA: Record<string, number>): string[] {
  const known = new Set<string>();
  for (const [id, ports] of g.portsByComp) {
    const part = g.compById.get(id)?.name;
    if (typeof part === "string") for (const p of ports) for (const k of pinKeys(part, p)) known.add(k);
  }
  return Object.keys(pinCurrentsA).filter((k) => !known.has(k));
}

/**
 * The branches of one net (root), or null where they cannot be told: no routed copper joins every
 * one of its pins' pads (unrouted, or a connection this model does not draw, as a via written only
 * in a trace's route), or a pad in its copper belongs to no pin, so nothing proves a stretch of
 * copper carries less than the net's whole budget. Copper joined in ways not drawn here only adds ways round: the pins on each side of a
 * cut still bound what crosses it.
 *
 * through(nodes): take those nodes out and see what is left. Whatever passes through them starts
 * or ends at a pin of some piece, and a piece's pins pass on no more than they draw, so the most that
 * crosses is the sum over the pieces, less one piece: the largest whose current cannot come back
 * to it through this copper, because it meets the copper in one place only (one stretch of a
 * wire's length, one layer of one via). A piece that reaches it in two places is joined another
 * way round, and this copper is one of its two ways: its pins count, however light a tap hangs
 * between them. Copper that holds nothing apart (a segment wholly in a loop or a pour, a dead end)
 * is no branch: it is charged the net's budget.
 */
export function netBranches(cj: CircuitJson, g: ConnectivityGraph, root: string, shapes: Copper[], budgetA: number, pinCurrentsA: Record<string, number>) {
  const adjacent = new Map<string, Set<string>>();
  const link = (a: string, b: string) => {
    if (a === b) return;
    for (const [u, v] of [[a, b], [b, a]]) adjacent.set(u, (adjacent.get(u) ?? new Set()).add(v));
  };
  for (const c of shapes) if (!adjacent.has(nodeOf(c))) adjacent.set(nodeOf(c), new Set());
  const shapesAt = Map.groupBy(shapes, nodeOf);
  // Touching copper on a layer; a via or plated hole is one node on every layer it spans.
  const sweep = shapes.map((c) => ({ c, left: c.core.box.xmin - c.radius, right: c.core.box.xmax + c.radius })).sort((a, b) => a.left - b.left);
  for (const [i, a] of sweep.entries()) {
    for (let j = i + 1; j < sweep.length && sweep[j].left <= a.right; j++) {
      const b = sweep[j];
      if (a.c.layer === b.c.layer && nodeOf(a.c) !== nodeOf(b.c) && copperGap(a.c, b.c, 0) === 0) link(nodeOf(a.c), nodeOf(b.c));
    }
  }
  // A part's pins joined inside it pass current between their pads.
  const padsOfPort = new Map<string, string[]>();
  const sourcePort = new Map(byType(cj, "pcb_port").map((p) => [p.pcb_port_id, p.source_port_id]));
  for (const p of cj) {
    if (p.type !== "pcb_smtpad" && p.type !== "pcb_plated_hole") continue;
    const port = sourcePort.get(p.pcb_port_id), id = p[`${p.type}_id`];
    if (!id || !adjacent.has(id)) continue;
    // A pad in the net's copper that is no pin's: current may enter there, and nothing says how much.
    if (!port) return null;
    padsOfPort.set(port, [...(padsOfPort.get(port) ?? []), id]);
  }
  const pins: Pin[] = [];
  for (const port of g.nodePorts.get(root) ?? []) {
    const pads = padsOfPort.get(port.source_port_id);
    // A pin of the net with no pad in its copper: where its current enters is unknown.
    if (!pads) return null;
    for (let i = 1; i < pads.length; i++) link(pads[0], pads[i]);
    const part = g.compById.get(port.source_component_id)?.name ?? "?";
    const key = pinKeys(part, port).find((k) => Object.hasOwn(pinCurrentsA, k));
    pins.push({ label: pinKeys(part, port)[0], pads, ...(key === undefined ? {} : { amps: pinCurrentsA[key] }) });
  }
  const pinsAt = new Map<string, Pin[]>();
  for (const pin of pins) for (const pad of pin.pads) pinsAt.set(pad, [...(pinsAt.get(pad) ?? []), pin]);

  /** The pieces left around the removed nodes, each as the pins it holds and its nodes that touch a removed one. */
  function pieces(removed: Set<string>): { held: Set<Pin>; touching: string[] }[] {
    const seen = new Set<string>(removed);
    const starts = new Set([...removed].flatMap((n) => [...(adjacent.get(n) ?? [])]));
    const out: { held: Set<Pin>; touching: string[] }[] = [];
    for (const start of starts) {
      if (seen.has(start)) continue;
      const held = new Set<Pin>(), touching: string[] = [];
      const stack = [start];
      seen.add(start);
      while (stack.length) {
        const n = stack.pop()!;
        if (starts.has(n)) touching.push(n);
        for (const pin of pinsAt.get(n) ?? []) held.add(pin);
        for (const m of adjacent.get(n) ?? []) if (!seen.has(m)) { seen.add(m); stack.push(m); }
      }
      out.push({ held, touching });
    }
    return out;
  }
  /**
   * Whether a piece meets the removed copper in one place, so nothing of its own passes through
   * it and back: on a wire, its nodes' stretches of the wire's length all overlap (none has a
   * cross-section of the wire between it and another); on a via or pad, they are on one layer of
   * one of them. A wire is taken at its narrow width, so a stretch is never wider than it is.
   */
  function onePlace(removed: Set<string>, touching: string[]): boolean {
    const places = new Set<string>();
    let from = -Infinity, to = Infinity;
    for (const v of removed) {
      const own = shapesAt.get(v) ?? [];
      const wire = own.find((c) => c.centreline && c.traceWidthMm);
      for (const n of touching) {
        if (!adjacent.get(v)?.has(n)) continue;
        const met = (shapesAt.get(n) ?? []).filter((b) => own.some((a) => a.layer === b.layer && copperGap(a, b, 0) === 0));
        // Joined some way this model does not draw: where is unknown.
        if (!met.length) return false;
        for (const b of met) {
          places.add(wire ? v : `${v}@${b.layer}`);
          if (wire) for (const [a, z] of wireContacts(wire.centreline!, wire.traceWidthMm! / 2, b)) { from = Math.max(from, a); to = Math.min(to, z); }
        }
      }
    }
    return places.size <= 1 && from <= to + 1e-9;
  }
  // Every pin's pad in one piece of copper, or the net is not wholly routed here.
  const first = pins[0]?.pads[0];
  if (first !== undefined) {
    const reach = new Set<string>([first]);
    const stack = [first];
    while (stack.length) for (const m of adjacent.get(stack.pop()!) ?? []) if (!reach.has(m)) { reach.add(m); stack.push(m); }
    if (pins.some((pin) => !pin.pads.some((pad) => reach.has(pad)))) return null;
  }
  const draw = (held: Set<Pin>) => Math.min(budgetA, [...held].reduce((sum, pin) => sum + Math.min(budgetA, pin.amps ?? budgetA), 0));
  return {
    /** Some pin of the net declares its own current: its branches are rated at what they carry. */
    declared: pins.some((pin) => pin.amps !== undefined),
    through(nodes: string[]): Branch {
      const removed = new Set(nodes);
      const sides = pieces(removed).map((p) => ({ ...p, amps: draw(p.held) })).sort((a, b) => b.amps - a.amps);
      if (sides.length < 2) return { amps: budgetA, pins: [], undeclared: false };
      const spared = sides.find((s) => onePlace(removed, s.touching));
      const counted = sides.filter((s) => s !== spared);
      const beyond = counted.flatMap((s) => [...s.held]);
      return {
        amps: Math.min(budgetA, counted.reduce((sum, s) => sum + s.amps, 0)),
        pins: beyond.map((pin) => pin.label).sort(),
        undeclared: beyond.length > 0 && beyond.every((pin) => pin.amps === undefined),
      };
    },
  };
}
