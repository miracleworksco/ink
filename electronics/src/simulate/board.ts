// The board as a circuit: nets and pins from the compiled Circuit JSON, and the
// elements (supplies, switch contacts, loads, parts) the options put on them.

import { circuitNets, isAcVoltageSource, parseVolts } from "../circuit.ts";
import type { CircuitJson, El } from "../bridge.ts";
import { uniqueName } from "../geom.ts";
import { discreteParts, type PinFn } from "../pinout.ts";
import {
  BJT, BODY_DIODE, isChangeover, LED_VF, ledModel, listOf, MOSFET, MOSFET_DEPLETION_VTO, RESISTOR_MW, SHORT_OHMS, SILICON_DIODE, SWITCH_ON_OHMS,
  type Elem, type SimulateOptions, type SwitchKind,
} from "./model.ts";

export interface Port { id: string; comp: El; name: string; hints: string[]; label: string; pin: number }

const norm = (s: string) => s.trim().toLowerCase();

export class Board {
  ports = new Map<string, Port>();
  comps = new Map<string, El>(); // by unique key (bare name when unique, else name#2, name#3...)
  keyById = new Map<string, string>(); // source_component_id -> unique key
  byBareName = new Map<string, string[]>(); // bare name -> all unique keys
  portsOf = new Map<string, Port[]>(); // by source_component_id
  netOf: Map<string, number>; // port or source_net id -> net
  netNames: string[];
  netPorts: Port[][];
  namedNets = new Map<string, number>(); // lowercased source_net name -> net (when unique)
  namedNetAll = new Map<string, number[]>(); // lowercased source_net name -> all distinct net indices
  symbols = new Map<string, string>(); // source_component_id -> schematic symbol name

  constructor(readonly cj: CircuitJson) {
    const byId = new Map<string, El>();
    for (const e of cj) {
      if (e.type === "source_component") {
        byId.set(e.source_component_id, e);
        const bare = String(e.name ?? e.source_component_id);
        const key = uniqueName(bare, (s) => this.comps.has(s), "#");
        this.comps.set(key, e);
        this.keyById.set(e.source_component_id, key);
        listOf(this.byBareName, bare).push(key);
      }
      if (e.type === "schematic_component" && e.symbol_name) this.symbols.set(e.source_component_id, e.symbol_name);
    }
    for (const e of cj) {
      if (e.type !== "source_port") continue;
      const comp = byId.get(e.source_component_id);
      if (!comp) continue;
      const key = this.keyById.get(comp.source_component_id) ?? comp.name;
      const p: Port = { id: e.source_port_id, comp, name: e.name, hints: (e.port_hints ?? []).map(String), label: `${key}.${e.name}`, pin: e.pin_number ?? 0 };
      this.ports.set(p.id, p);
      listOf(this.portsOf, comp.source_component_id).push(p);
    }
    for (const list of this.portsOf.values()) list.sort((a, b) => a.pin - b.pin);
    const { netOf, netPorts, nets } = circuitNets(cj, this.ports);
    this.netOf = netOf;
    this.netPorts = netPorts;
    this.netNames = netPorts.map(() => "");
    for (const n of nets) {
      const i = netOf.get(n.source_net_id)!;
      if (n.name) {
        if (!this.netNames[i]) this.netNames[i] = n.name;
        const k = norm(n.name);
        const list = listOf(this.namedNetAll, k);
        if (!list.includes(i)) list.push(i);
        if (!this.namedNets.has(k)) this.namedNets.set(k, i);
      }
    }
    const usedNetNames = new Set<string>();
    this.netNames = this.netNames.map((name, i) => {
      const uniq = uniqueName(name || this.netPorts[i][0]?.label || `net${i}`, (s) => usedNetNames.has(s), "#");
      usedNetNames.add(uniq);
      return uniq;
    });
  }

  portsOfComp(c: El): Port[] { return this.portsOf.get(c.source_component_id) ?? []; }

  /** A port of c by name, pin number or hint ("anode", "drain", "VBUS"). */
  port(c: El, key: string): Port | undefined {
    const k = norm(key);
    const ps = this.portsOfComp(c);
    return ps.find((p) => norm(p.name) === k) ?? ps.find((p) => p.hints.some((h) => norm(h) === k));
  }

  /** "COMP.PIN", "net.NAME" or a net's name -> net index. */
  resolve(ref: string, what: string): number {
    const r = ref.trim();
    const rawNet = r.replace(/^net\./i, "");
    const netMatches = this.namedNetAll.get(norm(rawNet));
    if (/^net\./i.test(r) || (!r.includes(".") && netMatches !== undefined)) {
      if (!netMatches?.length) throw new Error(`${what}: no net named ${rawNet} (nets: ${[...this.namedNets.keys()].join(", ") || "none named"})`);
      if (netMatches.length > 1) throw new Error(`${what}: net ${rawNet} is ambiguous (${netMatches.length} isolated nets share this name; reference COMP.PIN instead)`);
      return netMatches[0];
    }
    const dot = r.indexOf(".");
    if (dot < 0) throw new Error(`${what}: "${r}" is neither COMP.PIN nor a named net`);
    const compKey = r.slice(0, dot);
    const matches = this.byBareName.get(compKey);
    if (matches && matches.length > 1) {
      throw new Error(`${what}: ${compKey} is ambiguous (${matches.length} components share this name: ${matches.join(", ")})`);
    }
    const comp = this.comps.get(compKey);
    if (!comp) throw new Error(`${what}: no component ${compKey}`);
    const p = this.port(comp, r.slice(dot + 1));
    if (!p) throw new Error(`${what}: ${compKey} has no pin ${r.slice(dot + 1)} (pins: ${this.portsOfComp(comp).map((q) => [q.name, ...q.hints.filter((h) => !/^\d+$/.test(h) && h !== q.name)].join("/")).join(", ")})`);
    return this.netOf.get(p.id)!;
  }

  /** The pin "COMP.PIN" names, or undefined for a net. */
  pinNamed(ref: string): Port | undefined {
    const r = ref.trim(), dot = r.indexOf(".");
    const comp = dot < 0 || /^net\./i.test(r) ? undefined : this.comps.get(r.slice(0, dot));
    return comp && this.port(comp, r.slice(dot + 1));
  }

  net(p: Port | undefined): number { return p ? this.netOf.get(p.id)! : -1; }
}

function switchKind(b: Board, c: El): SwitchKind {
  const sym = b.symbols.get(c.source_component_id) ?? (typeof c.ink_switch_symbol === "string" ? c.ink_switch_symbol : "");
  const nc = c.is_normally_closed === true || sym.includes("normally_closed");
  for (const k of ["spdt", "dpdt", "dpst", "spst"] as const) {
    if (sym.startsWith(k)) return (nc ? `${k}-nc` : k) as SwitchKind;
  }
  if (c.ftype === "simple_push_button") return nc ? "push-nc" : "push";
  return nc ? "spst-nc" : "spst";
}

/** The closed contacts (pairs of ports) of a switch in a state, following tscircuit's schematic symbols:
 * a two-terminal switch joins pin1 and its second terminal (the lowest pin not internally tied to pin1);
 * SPDT pin1 is common to pin2/pin3; DPST joins 1-2 and 3-4; DPDT commons 1 and 4 throw to 2/5 or 3/6. */
export function contacts(b: Board, c: El, kind: SwitchKind, state: boolean | string): Port[][] {
  const ps = b.portsOfComp(c);
  const pin = (n: number) => ps.find((p) => p.pin === n);
  const pair = (x?: Port, y?: Port) => (x && y ? [[x, y]] : []);
  const actuated = state === true;
  switch (kind) {
    case "spst": case "spst-nc": case "push": case "push-nc": {
      const closed = kind.endsWith("-nc") ? !actuated : actuated;
      if (!closed) return [];
      const p1 = pin(1) ?? ps[0];
      const n1 = b.net(p1);
      return pair(p1, ps.find((p) => p !== p1 && b.net(p) !== n1));
    }
    case "dpst": case "dpst-nc": {
      const closed = kind === "dpst-nc" ? !actuated : actuated;
      return closed ? [...pair(pin(1), pin(2)), ...pair(pin(3), pin(4))] : [];
    }
    case "spdt": case "spdt-nc": case "dpdt": case "dpdt-nc": {
      let throwPin: number | undefined;
      if (typeof state === "string") {
        throwPin = ps.find((p) => norm(p.name) === norm(state) || p.hints.some((h) => norm(h) === norm(state)))?.pin;
      } else if (kind.endsWith("-nc")) {
        // tscircuit's spdt_normally_closed / dpdt_normally_closed joins pin1 to pin3 at rest (false) and throws to pin2 when actuated (true).
        throwPin = actuated ? 2 : 3;
      } else {
        return [];
      }
      if (kind.startsWith("spdt")) return throwPin === 2 || throwPin === 3 ? pair(pin(1), pin(throwPin)) : [];
      const upper = throwPin === 3 || throwPin === 6;
      const lower = throwPin === 2 || throwPin === 5;
      return upper ? [...pair(pin(1), pin(3)), ...pair(pin(4), pin(6))] : lower ? [...pair(pin(1), pin(2)), ...pair(pin(4), pin(5))] : [];
    }
  }
}

/** A switch's closed contacts as resistors (`name`, or `name_1`, `name_2`... for several). */
export const contactElems = (b: Board, name: string, on: Port[][]): Elem[] =>
  on.map(([x, y], i) => ({ kind: "R", name: on.length > 1 ? `${name}_${i + 1}` : name, role: "switch", part: name, pins: [x.id, y.id], a: b.net(x), b: b.net(y), ohms: SWITCH_ON_OHMS }));

/** A chip resistor's size, from its footprint. */
export function resistorSize(b: Board, c: El): string | undefined {
  const fp = b.cj.find((e) => e.type === "cad_component" && e.source_component_id === c.source_component_id)?.footprinter_string
    ?? (typeof c.footprint === "string" ? c.footprint : "");
  return String(fp).match(new RegExp(`(${Object.keys(RESISTOR_MW).join("|")})`))?.[1];
}

// Parts that pass no direct current.
const NOT_SIMULATED_SILENTLY = new Set(["simple_capacitor", "simple_crystal", "simple_resonator", "simple_connector", "simple_pin_header", "simple_test_point", "simple_fiducial", "simple_ground", "simple_voltage_source", "simple_voltage_probe", "simple_pinout", "simple_mounting_hole"]);

/** The elements of a board under the options. Throws on options that name pins, nets or switches the board does not have. */
export function buildCircuit(b: Board, o: SimulateOptions, warnings: string[]) {
  const elems: Elem[] = [];
  // Per supply element, in order: how the results name and limit it.
  const sourceMeta: { name: string; positive: string; negative: string; maxCurrentMa: number | null; from: "options" | "board" }[] = [];

  // Supplies: the board's own DC sources, then the given ones.
  const sourcedCompIds = new Set<string>();
  const unread: string[] = []; // sources that are AC or say no voltage
  const labelOf = (id: string) => b.ports.get(id)?.label ?? b.netNames[b.netOf.get(id)!];
  for (const e of b.cj) {
    if (e.type !== "simulation_voltage_source") continue;
    const pos = e.positive_source_port_id ?? e.positive_source_net_id ?? e.terminal1_source_port_id;
    const neg = e.negative_source_port_id ?? e.negative_source_net_id ?? e.terminal2_source_port_id;
    const compId = e.source_component_id ?? (pos ? b.ports.get(pos)?.comp.source_component_id : undefined);
    // Mark the backing component as handled even if it is AC so the fallback loop never re-adds an AC source as DC.
    if (compId) sourcedCompIds.add(compId);
    const v = parseVolts(e.voltage);
    if (isAcVoltageSource(e) || v === undefined) { if (compId) unread.push(compId); continue; }
    if (!pos || !neg || !b.netOf.has(pos) || !b.netOf.has(neg)) continue;
    const name = (compId ? b.keyById.get(compId) : undefined) ?? e.simulation_voltage_source_id;
    elems.push({ kind: "V", name, p: b.netOf.get(pos)!, n: b.netOf.get(neg)!, volts: v });
    sourceMeta.push({ name, positive: labelOf(pos), negative: labelOf(neg), maxCurrentMa: null, from: "board" });
  }
  for (const [key, c] of b.comps) {
    if (sourcedCompIds.has(c.source_component_id)) continue;
    if (c.ftype !== "simple_power_source" && c.ftype !== "simple_voltage_source") continue;
    const v = parseVolts(c.voltage);
    if (v === undefined) { unread.push(c.source_component_id); continue; }
    const ps = b.portsOfComp(c);
    const p = b.port(c, "pos") ?? b.port(c, "terminal1") ?? ps[0];
    const n = b.port(c, "neg") ?? b.port(c, "terminal2") ?? ps[1];
    if (!p || !n) continue;
    elems.push({ kind: "V", name: key, p: b.net(p), n: b.net(n), volts: v });
    sourceMeta.push({ name: key, positive: p.label, negative: n.label, maxCurrentMa: null, from: "board" });
  }
  (o.supplies ?? []).forEach((s, i) => {
    const name = s.name ?? `supply${i + 1}`;
    const p = b.resolve(s.positive, `supply ${name} positive`);
    const n = s.negative ? b.resolve(s.negative, `supply ${name} negative`) : b.namedNets.get("gnd");
    if (n === undefined) throw new Error("a supply without negative needs a net named GND");
    if (!Number.isFinite(s.voltage)) throw new Error(`supply ${name}: voltage must be a number`);
    if (s.maxCurrentMa != null && (!Number.isFinite(s.maxCurrentMa) || s.maxCurrentMa < 0)) throw new Error(`supply ${name}: maxCurrentMa must be finite and non-negative`);
    elems.push({ kind: "V", name, p, n, volts: s.voltage });
    sourceMeta.push({ name, positive: s.positive, negative: s.negative ?? "GND", maxCurrentMa: s.maxCurrentMa ?? null, from: "options" });
  });

  // Switches.
  const switchNames = [...b.comps.entries()].filter(([, c]) => c.ftype === "simple_switch" || c.ftype === "simple_push_button").map(([k]) => k);
  for (const k of Object.keys(o.switches ?? {})) {
    if (!switchNames.includes(k)) throw new Error(`switches: ${k} is not a switch on this board (switches: ${switchNames.join(", ") || "none"})`);
  }
  const switchState = new Map<string, { kind: SwitchKind; state: boolean | string; contacts: Port[][]; all: Port[][]; elems: Elem[] }>();
  for (const name of switchNames) {
    const c = b.comps.get(name)!;
    const kind = switchKind(b, c);
    const state = o.switches?.[name] ?? false;
    if ((kind === "spdt" || kind === "dpdt") && typeof state !== "string" && state !== false) {
      throw new Error(`switches: ${name} is ${kind.toUpperCase()}: give the throw pin its common connects to ("pin2" or "pin3"), not ${JSON.stringify(state)}`);
    }
    if (typeof state === "string" && !isChangeover(kind)) throw new Error(`switches: ${name} is ${kind}: give true (pressed) or false`);
    const on = contacts(b, c, kind, state);
    if (typeof state === "string" && !on.length) throw new Error(`switches: ${name} has no throw ${state}`);
    if (kind === "spdt" && state === false) warnings.push(`${name} is SPDT and was given no throw: treated as centre-off (its common touches nothing)`);
    const all = isChangeover(kind) ? [...contacts(b, c, kind, "pin2"), ...contacts(b, c, kind, "pin3")] : contacts(b, c, kind, !kind.endsWith("-nc"));
    const ce = contactElems(b, name, on);
    switchState.set(name, { kind, state, contacts: on, all, elems: ce });
    elems.push(...ce);
  }

  // Loads.
  const loads = (o.loads ?? []).map((l, i) => {
    const name = l.name ?? (l.positive.split(".")[0] === l.negative.split(".")[0] && l.positive.includes(".") ? l.positive.split(".")[0] : `load${i + 1}`);
    if (!(l.resistanceOhms > 0)) throw new Error(`load ${name}: resistanceOhms must be positive`);
    const a = b.resolve(l.positive, `load ${name} positive`), k = b.resolve(l.negative, `load ${name} negative`);
    elems.push({ kind: "R", name: `load_${name}`, role: "load", a, b: k, ohms: l.resistanceOhms });
    const at = [b.pinNamed(l.positive), b.pinNamed(l.negative)];
    return { ...l, name, a, k, across: at[0]?.comp === at[1]?.comp ? at[0]?.comp : undefined };
  });

  // Parts.
  const ledVf = new Map<string, number>();
  const notSimulated: El[] = unread.map((id) => b.comps.get(b.keyById.get(id) ?? "")).filter((c): c is El => !!c);
  for (const k of Object.keys(o.ledForwardVoltage ?? {})) {
    if (b.comps.get(k)?.ftype !== "simple_led") throw new Error(`ledForwardVoltage: ${k} is not an LED on this board`);
  }
  // MOSFETs and BJTs drawn as other parts (an import's <chip>), known by part number.
  const discrete = discreteParts(b.cj);
  const mosfet = (c: El, key: string, type: "n" | "p", d: number, g: number, s: number, vto = MOSFET[type].vto) => {
    if (d < 0 || g < 0 || s < 0) { notSimulated.push(c); return; }
    elems.push({ kind: "M", name: key, part: key, type, d, g, s, vto, kp: MOSFET[type].kp });
    elems.push({ kind: "D", name: `${key}_body`, part: key, role: "body", ...(type === "n" ? { a: s, k: d } : { a: d, k: s }), m: BODY_DIODE });
  };
  const bjt = (c: El, key: string, type: "npn" | "pnp", cc: number, bb: number, e: number) => {
    if (cc < 0 || bb < 0 || e < 0) { notSimulated.push(c); return; }
    elems.push({ kind: "Q", name: key, part: key, type, c: cc, b: bb, e, ...BJT[type] });
  };
  for (const [key, c] of b.comps) {
    const pin = (k: string) => b.net(b.port(c, k));
    const two = () => { const ps = b.portsOfComp(c); return [b.net(ps[0]), b.net(ps[1])]; };
    switch (c.ftype) {
      case "simple_resistor": {
        const [x, y] = two();
        if (typeof c.resistance === "number" && c.resistance >= 0 && x >= 0 && y >= 0) {
          elems.push({ kind: "R", name: key, part: key, role: "resistor", a: x, b: y, ohms: c.resistance > 0 ? c.resistance : SHORT_OHMS, nominalOhms: c.resistance });
        } else notSimulated.push(c);
        break;
      }
      case "simple_inductor": case "simple_fuse": {
        const [x, y] = two();
        // A coil whose winding was given is that load.
        const winding = c.ftype === "simple_inductor" ? loads.findIndex((l) => l.across === c) : -1;
        if (winding >= 0) { elems.filter((e) => e.kind === "R" && e.role === "load")[winding].part = key; break; }
        if (x >= 0 && y >= 0) elems.push({ kind: "R", name: key, part: key, role: "short", a: x, b: y, ohms: SHORT_OHMS });
        else notSimulated.push(c);
        break;
      }
      case "simple_led": case "simple_diode": {
        const a = pin("anode"), k = pin("cathode");
        if (a < 0 || k < 0) { notSimulated.push(c); break; }
        if (c.ftype === "simple_led") {
          const cKey = norm(String(c.color ?? "")).replace(/[_-]+/g, " ");
          let vf = o.ledForwardVoltage?.[key] ?? o.ledForwardVoltage?.[c.name] ?? LED_VF[cKey];
          if (vf === undefined) { vf = LED_VF.red; warnings.push(`${key}: colour ${c.color ? `"${c.color}" unknown` : "not given"}, forward voltage taken as ${vf} V at 20 mA (set ledForwardVoltage)`); }
          ledVf.set(key, vf);
          elems.push({ kind: "D", name: key, part: key, role: "led", a, k, m: ledModel(vf) });
        } else elems.push({ kind: "D", name: key, part: key, role: "diode", a, k, m: SILICON_DIODE });
        break;
      }
      case "simple_mosfet": {
        const type = c.channel_type === "p" ? "p" : "n";
        mosfet(c, key, type, pin("drain"), pin("gate"), pin("source"), c.mosfet_mode === "depletion" ? (type === "n" ? -MOSFET_DEPLETION_VTO : MOSFET_DEPLETION_VTO) : undefined);
        break;
      }
      case "simple_transistor": {
        bjt(c, key, c.transistor_type === "pnp" ? "pnp" : "npn", pin("collector"), pin("base"), pin("emitter"));
        break;
      }
      case "simple_switch": case "simple_push_button": case "simple_power_source": break;
      default: {
        const q = discrete.get(c.source_component_id);
        const at = (f: PinFn) => b.net(b.ports.get(q!.terminals[f]!));
        if (q?.polarity === "n" || q?.polarity === "p") mosfet(c, key, q.polarity, at("drain"), at("gate"), at("source"));
        else if (q?.polarity === "npn" || q?.polarity === "pnp") bjt(c, key, q.polarity, at("collector"), at("base"), at("emitter"));
        else if (!NOT_SIMULATED_SILENTLY.has(c.ftype)) notSimulated.push(c);
      }
    }
  }
  return { elems, sourceMeta, switchState, loads, ledVf, notSimulated };
}
