// The wiring of an Ink model as Ink solved it, read for the loads a contract binds to it by their pins.

import type { Feed, FeedFuse, FeedWire, PowerRail } from "../schema.ts";
import { runInk } from "./model.ts";
import type { ModuleEnv } from "./sexpr.ts";

/** What `(load NAME (pins + -) ...)` asks of the wiring. */
export interface Bound { rail: PowerRail; load: string; pins: [string, string]; state?: string[] }

type Step = { amps: number | null } & (
  | { wire: string; core?: string }
  | { fuse: [string, string]; hold: number | null; trip: number | null; breaks_volts: number | null }
  | { contact: [string, string] }
  | { resistor: [string, string]; ohms: number });
interface Fed { load: string[]; source: string[]; volts: number | null; amps: number | null; set?: string[]; ways: Step[][] }
interface Wire { awg?: number; mm2?: number; insulation_c?: number; length_mm: number; held_by?: string[] }
interface Target { target: string; ok: boolean; error?: { message: string }; circuit?: Fed[]; wiring?: Record<string, { ambient_c?: number | [number, number]; wires: Record<string, Wire> }> }

const mA = (amps: number | null) => amps === null ? undefined : Number((amps * 1000).toPrecision(12));
const coreOf = (s: { wire: string; core?: string }) => s.core ? `${s.wire}:${s.core}` : s.wire;

/** Each bound load's current and feed, from the solved circuit of the model `text`. */
export function readFeeds(text: string, bound: Bound[], defs: ModuleEnv, searchPaths: string[]): Map<Bound, { currentMa: number; feed: Feed }> {
  const ask = (targets?: string[]) => {
    const answer = runInk(text, defs, searchPaths, file => ["inspect", file, ...(targets ? ["--targets", targets.join(",")] : []), "--ports"]) as { targets: Target[] };
    for (const t of answer.targets) if (!t.ok) throw new Error(`ink inspect ${t.target}: ${t.error?.message}`);
    return answer.targets;
  };
  const [root] = ask(), circuit = root.circuit ?? [];
  // A wire's make and way are with the wiring that lays it, in its own assembly: root/cab/loom/feed is feed of loom in root/cab.
  const steps = circuit.flatMap(f => f.ways.flat()).filter((s): s is Step & { wire: string; core?: string } => "wire" in s);
  const split = (wire: string) => { const at = wire.split("/"); return { wire: at.pop()!, wiring: at.pop()!, assembly: at.join("/") }; };
  const assemblies = new Map([[root.target, root]]);
  const inner = [...new Set(steps.map(s => split(s.wire).assembly))].filter(a => !assemblies.has(a));
  if (inner.length) for (const t of ask(inner)) assemblies.set(t.target, t);
  const laid = (wire: string) => {
    const at = split(wire), wiring = assemblies.get(at.assembly)?.wiring?.[at.wiring], w = wiring?.wires[at.wire];
    if (!w) throw new Error(`ink inspect names wire ${wire}, but not what it is`);
    // Of a coldest and a warmest, a wire is judged at the warmest.
    return { ...w, ambientC: [wiring!.ambient_c].flat().at(-1), holds: (w.held_by ?? []).map(h => `${at.assembly}/${at.wiring}/${h}`) };
  };
  // Conductors that carry current share their heat where they share a hold, or a cable.
  const together = new Map<string, Set<string>>();
  for (const s of steps) for (const place of [s.wire, ...laid(s.wire).holds]) together.set(place, (together.get(place) ?? new Set()).add(coreOf(s)));

  // Loads the contract does not name go through its wires and fuses too, some only once something is switched.
  const others = new Map<string, Set<string>>(), keyOf = (s: Step) => "wire" in s ? coreOf(s) : "fuse" in s ? s.fuse.join(" to ") : undefined;
  for (const f of circuit) if (!bound.some(b => b.pins.every((p, i) => p === f.load[i]))) for (const s of f.ways.flat()) {
    const key = keyOf(s);
    if (key) others.set(key, (others.get(key) ?? new Set()).add(f.load.join(" ")));
  }

  const step = (s: Step): (FeedWire | FeedFuse)[] => {
    const currentMa = mA(s.amps), unnamed = others.get(keyOf(s) ?? "");
    const through = { ...(currentMa !== undefined && { currentMa }), ...(unnamed && { unnamed: [...unnamed].sort() }) };
    if ("fuse" in s) return [{ fuse: s.fuse.join(" to "), ...(s.hold !== null && { holdMa: mA(s.hold) }), ...(s.trip !== null && { tripMa: mA(s.trip) }),
      ...(s.breaks_volts !== null && { voltageRatingV: s.breaks_volts }), ...through }];
    if (!("wire" in s)) return [];
    const w = laid(s.wire);
    return [{ wire: coreOf(s), ...(w.awg !== undefined && { awg: w.awg }), ...(w.mm2 !== undefined && { mm2: w.mm2 }),
      ...(w.insulation_c !== undefined && { insulationC: w.insulation_c }), lengthMm: w.length_mm, ...through,
      bundled: Math.max(...[s.wire, ...w.holds].map(p => together.get(p)!.size)), ...(w.ambientC !== undefined && { ambientC: w.ambientC }) }];
  };
  return new Map(bound.map(b => {
    const at = `rail ${b.rail.name} load ${b.load}`, said = b.pins.join(" ");
    const mine = circuit.filter(f => f.load.length === 2 && f.load.every((p, i) => p === b.pins[i]));
    const same = (set: string[] = []) => set.length === (b.state?.length ?? 0) && set.every(s => b.state!.includes(s));
    const fed = mine.find(f => same(f.set));
    if (!fed) {
      const how = mine.length ? `it is fed only with ${mine.map(f => (f.set ?? ["nothing switched"]).join(", ")).join("; or ")}: say (state "...")`
        : circuit.length ? `the fed loads are ${[...new Set(circuit.map(f => `(${f.load.join(" ")})`))].join(", ")}` : "the model has no wiring that feeds a load";
      throw new Error(`${at}: nothing feeds (pins ${said})${b.state ? ` with ${b.state.join(", ")}` : ""}: ${how}`);
    }
    if (fed.amps === null) throw new Error(`${at}: nothing says what (pins ${said}) draw. Give the amps in the part's (takes ...), or (set ...) in the wiring`);
    if (fed.volts !== null && Math.abs(fed.volts - Math.abs(b.rail.voltageV)) > 0.1 * Math.abs(b.rail.voltageV)) {
      throw new Error(`${at}: ${fed.volts} V reach it from ${fed.source.join(" ")}, which is not the rail's ${b.rail.voltageV} V`);
    }
    return [b, { currentMa: mA(fed.amps)!, feed: { pins: b.pins, ...(b.state && { state: b.state }), supply: fed.ways[0].flatMap(step), return: fed.ways[1].flatMap(step) } }];
  }));
}
