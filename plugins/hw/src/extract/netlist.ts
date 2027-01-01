// Netlist, component predicates, rail/pin name parsers, and board-native DC source detection.

import { circuitNets, isAcVoltageSource, parseVolts } from "@electronics/circuit.ts";
import type { CircuitJson, El } from "@electronics/bridge.ts";

export type { CircuitJson, El };

export const round3 = (x: number) => Math.round(x * 1000) / 1000;

/** "limit open" / "limitOpen" / "LED1" -> "LIMIT_OPEN" / "LIMIT_OPEN" / "LED1". */
export function toUpperSnake(s: string): string {
  const out = s.replace(/([a-z])([A-Z])/g, "$1_$2").replace(/[^A-Za-z0-9]+/g, "_").replace(/^_+|_+$/g, "").toUpperCase();
  if (!out) return "SIG";
  return /^[A-Z_]/.test(out) ? out : `SIG_${out}`;
}

/** The GPIO number in a pin name: GPIO4 -> 4, GP12 -> 12, IO5 -> 5, D7 -> 7. PA5 / A0 have none. */
export function parseGpioNumber(pin: string): number | undefined {
  const m = pin.trim().match(/^(?:GPIO|GP|IO|D)_?(\d+)$/i);
  return m ? Number(m[1]) : undefined;
}

/** A pin name that is a general-purpose I/O on some MCU or dev board. */
export const GPIO_PIN = /^(?:GPIO_?\d+|GP\d+|IO\d+|D\d+|A\d+|P[A-K]\d+|P\d_\d+)$/i;
/** MCU pins that are supplies or control, never firmware signals. */
const MCU_POWER_PIN = /^(?:GND\d*|AGND|DGND|VSS|3V3|3\.3V|5V|VIN|VBUS|VCC|VDD|VDDA|VSYS|VBAT|V3V3|EN|CHIP_PU|RST|RESET|NRST|RUN|AREF|IOREF|3V3_EN|NC|N\/C)$/i;
export const GROUND_NAME = /^(?:[ADP]?GND\d*|VSS[AD]?|0V|GROUND)$/i;
const POWER_NAME = /^(?:VCC|VDD|VIN|VBUS|VBAT|VSYS|VMOT|VMOTOR|V_MOTOR|VM|VIO|VREF|AVCC|AVDD|PWR|POWER|VPWR|VSUPPLY|V_SUPPLY)(?:_\w+)?$/i;
/** A bare voltage is a rail's whole name: 5V, +12V, 3V3, 3.3V, V5, V3V3, 3P3V (SENSE_5V is a signal). */
const BARE_VOLTAGE = /^\+?(?:\d+V\d*|\d+[P.]\d+V|V\d+(?:V\d+)?)$/i;

/** The voltage a rail's name spells: 3V3 / 3.3V / V3V3 -> 3.3, 5V / V5 / VCC_5V -> 5, 12V -> 12, VBUS -> 5. */
export function railVoltageFromName(name: string): number | undefined {
  const n = name.toUpperCase().replace(/^\+/, "");
  let m = n.match(/(?:^|[_V])(\d+)V(\d+)(?:$|_)/) ?? n.match(/^(\d+)V(\d+)$/);
  if (m) return Number(`${m[1]}.${m[2]}`);
  m = n.match(/(?:^|_)(\d+(?:[P.]\d+)?)V(?:$|_)/);
  if (m) return Number(m[1].replace("P", "."));
  m = n.match(/^V(\d+)$/);
  if (m) return Number(m[1]);
  if (/^VBUS|^USB_?5V|^VUSB/.test(n)) return 5;
  return undefined;
}

export const isExternalRail = (name: string) => /(?:^|_)(?:EXT|EXTERNAL)(?:_|$)/i.test(name);
export const isAdcReference = (name: string) => /^(?:net\.)?(?:VREF\+?|AREF|ADC_VREF|VDDA|AVDD|AVCC)$/i.test(name);
export const isGroundName = (n: string) => GROUND_NAME.test(n);
export const isPowerName = (n: string) => !isGroundName(n) && (POWER_NAME.test(n) || isAdcReference(n) || BARE_VOLTAGE.test(n.replace(/^(?:EXT|EXTERNAL)_|_(?:EXT|EXTERNAL)$/i, "")));
/** An MCU pin that is a supply or control pin, never a firmware signal (VCC_3V3, VIN_5V, GND, RST). */
export const isMcuSupplyPin = (n: string) => MCU_POWER_PIN.test(n) || isGroundName(n) || (!GPIO_PIN.test(n) && isPowerName(n));

export interface NPort { id: string; comp: El; compName: string; name: string; hints: string[]; pin: number }
export type RailKind = "ground" | "power";

export class Netlist {
  comps: El[] = [];
  compByName = new Map<string, El>();
  portsOf = new Map<string, NPort[]>();
  portsById = new Map<string, NPort>();
  netOf: Map<string, number>;
  netPorts: NPort[][];
  netName: (string | undefined)[];
  netGround: boolean[];

  constructor(readonly cj: CircuitJson) {
    const byId = new Map<string, El>();
    for (const e of cj) {
      if (e.type !== "source_component") continue;
      byId.set(e.source_component_id, e);
      this.comps.push(e);
      const name = String(e.name ?? e.source_component_id);
      if (!this.compByName.has(name)) this.compByName.set(name, e);
    }
    const ports: NPort[] = [];
    for (const e of cj) {
      if (e.type !== "source_port") continue;
      const comp = byId.get(e.source_component_id);
      if (!comp) continue;
      const p: NPort = { id: e.source_port_id, comp, compName: String(comp.name ?? comp.source_component_id), name: String(e.name), hints: (e.port_hints ?? []).map(String), pin: e.pin_number ?? 0 };
      ports.push(p);
      this.portsById.set(p.id, p);
      const list = this.portsOf.get(comp.source_component_id) ?? [];
      list.push(p);
      this.portsOf.set(comp.source_component_id, list);
    }
    for (const list of this.portsOf.values()) list.sort((a, b) => a.pin - b.pin);
    const { netOf, netPorts, nets } = circuitNets(cj, ports);
    this.netOf = netOf;
    this.netPorts = netPorts;
    this.netName = netPorts.map(() => undefined);
    this.netGround = netPorts.map(() => false);
    for (const n of nets) {
      const i = netOf.get(n.source_net_id)!;
      if (n.name && !this.netName[i]) this.netName[i] = String(n.name);
      if (n.is_ground) this.netGround[i] = true;
    }
  }

  ports(c: El): NPort[] { return this.portsOf.get(c.source_component_id) ?? []; }
  net(p: NPort): number { return this.netOf.get(p.id) ?? -1; }
  /** A port of c by name or hint ("anode", "gate", "pin2"). */
  port(c: El, key: string): NPort | undefined {
    const k = key.toLowerCase(), ps = this.ports(c);
    return ps.find((p) => p.name.toLowerCase() === k) ?? ps.find((p) => p.hints.some((h) => h.toLowerCase() === k));
  }
  label(net: number): string {
    return this.netName[net] ?? (this.netPorts[net][0] ? `${this.netPorts[net][0].compName}.${this.netPorts[net][0].name}` : `net${net}`);
  }
  /** All declared source_net names attached to each unioned net index. */
  allNetNames(): Map<number, string[]> {
    const out = new Map<number, string[]>();
    for (const e of this.cj) {
      if (e.type !== "source_net" || !e.name) continue;
      const n = this.netOf.get(e.source_net_id);
      if (n === undefined) continue;
      const list = out.get(n) ?? [];
      list.push(String(e.name));
      out.set(n, list);
    }
    return out;
  }
}

export const ftype = (c: El) => String(c.ftype ?? "");
export const isResistor = (c: El) => ftype(c) === "simple_resistor";
export const isSwitch = (c: El) => ftype(c) === "simple_switch" || ftype(c) === "simple_push_button";
export const isLed = (c: El) => ftype(c) === "simple_led";
export const isMosfet = (c: El) => ftype(c) === "simple_mosfet";
export const isBjt = (c: El) => ftype(c) === "simple_transistor";
const NON_CONNECTOR_FTYPES = new Set([
  "simple_resistor", "simple_led", "simple_mosfet", "simple_transistor",
  "simple_capacitor", "simple_inductor", "simple_diode", "simple_fuse", "simple_crystal",
]);
export const isNonConnectorPart = (c: El) => NON_CONNECTOR_FTYPES.has(ftype(c));
export const isConnectorLike = (c: El) => {
  if (ftype(c) === "simple_pin_header") return true;
  if (isNonConnectorPart(c) || isSwitch(c)) return false;
  if (/^(?:J|CN|CONN|HDR|H|P|TB|X)(?:$|[_0-9])/i.test(String(c.name ?? ""))) return true;
  return /pinrow|header|jst|molex|conn|terminal|(?<![a-z0-9])(?:xh|ph|sh|gh)(?![a-z0-9])/i.test(`${String(c.footprint ?? "")} ${String(c.manufacturer_part_number ?? "")}`);
};
export const hasHint = (p: NPort, h: string) => p.name.toLowerCase() === h || p.hints.some((x) => x.toLowerCase() === h);

export interface Attach { port: NPort; net: number; via?: El; viaOhms?: number }

/** Components hanging off a net, directly and through one series resistor whose far end is not a rail. */
export function attachments(nl: Netlist, net: number, mcu: El, isRail: (n: number) => boolean) {
  const direct: Attach[] = [];
  const pulls: { ohms: number; rail: number; resistor: El }[] = [];
  for (const p of nl.netPorts[net]) {
    if (p.comp === mcu) continue;
    if (isResistor(p.comp)) {
      const other = nl.ports(p.comp).find((q) => q !== p);
      if (!other) continue;
      const on = nl.net(other), ohms = Number(p.comp.resistance);
      if (on === net) continue;
      if (isRail(on)) { pulls.push({ ohms, rail: on, resistor: p.comp }); continue; }
      for (const q of nl.netPorts[on]) {
        if (q.comp !== p.comp && q.comp !== mcu) direct.push({ port: q, net: on, via: p.comp, viaOhms: Number.isFinite(ohms) ? ohms : undefined });
      }
      continue;
    }
    direct.push({ port: p, net });
  }
  return { direct, pulls };
}

/** The rails a component's ports sit on, other than the given net. */
export function otherRails(nl: Netlist, c: El, net: number, isRail: (n: number) => boolean): number[] {
  return nl.ports(c).map((p) => nl.net(p)).filter((n) => n !== net && n >= 0 && isRail(n));
}

/** A net's resistor to a rail: { rail, ohms } when one resistor joins it to one. */
export function resistorToRail(nl: Netlist, net: number, isRail: (n: number) => boolean, skip?: El) {
  for (const p of nl.netPorts[net]) {
    if (!isResistor(p.comp) || p.comp === skip) continue;
    const other = nl.ports(p.comp).find((q) => q !== p);
    if (other && isRail(nl.net(other))) return { rail: nl.net(other), ohms: Number(p.comp.resistance), resistor: p.comp };
  }
  return undefined;
}

/** LEDs in a transistor's switched path (collector / drain), directly or through a resistor. */
export function ledsOnNet(nl: Netlist, net: number, isRail: (n: number) => boolean): El[] {
  const out: El[] = [];
  for (const p of nl.netPorts[net]) {
    if (isLed(p.comp)) out.push(p.comp);
    else if (isResistor(p.comp)) {
      const o = nl.ports(p.comp).find((q) => q !== p);
      if (!o || isRail(nl.net(o))) continue;
      for (const q of nl.netPorts[nl.net(o)]) if (isLed(q.comp)) out.push(q.comp);
    }
  }
  return [...new Set(out)];
}

/** Board-native DC voltage sources in a Circuit JSON, mapped from every positive net alias (lowercased) and port label to the source name. */
export function findBoardPowerSources(cj: CircuitJson, existingNl?: Netlist): Map<string, string> {
  const nl = existingNl ?? new Netlist(cj);
  const sourceNameByNet = new Map<string, string>();
  const compKeyById = new Map<string, string>();
  const usedKeys = new Set<string>();
  for (const e of nl.comps) {
    const bare = String(e.name ?? e.source_component_id);
    let key = bare;
    for (let k = 2; usedKeys.has(key); k++) key = `${bare}#${k}`;
    usedKeys.add(key);
    compKeyById.set(e.source_component_id, key);
  }
  const allNames = nl.allNetNames();
  const record = (posNet: number, srcName: string) => {
    const names = new Set<string>((allNames.get(posNet) ?? []).map((s) => s.toLowerCase()));
    if (nl.netName[posNet]) names.add(nl.netName[posNet]!.toLowerCase());
    for (const p of nl.netPorts[posNet] ?? []) names.add(`${p.compName}.${p.name}`.toLowerCase());
    for (const nm of names) if (!sourceNameByNet.has(nm)) sourceNameByNet.set(nm, srcName);
  };
  const handled = new Set<string>();
  for (const e of cj) {
    if (e.type !== "simulation_voltage_source") continue;
    const pos = e.positive_source_port_id ?? e.positive_source_net_id ?? e.terminal1_source_port_id;
    const neg = e.negative_source_port_id ?? e.negative_source_net_id ?? e.terminal2_source_port_id;
    const compId = e.source_component_id ?? (pos ? nl.portsById.get(pos)?.comp.source_component_id : undefined);
    if (compId) handled.add(compId);
    if (isAcVoltageSource(e) || parseVolts(e.voltage) === undefined || !pos || !neg) continue;
    const pn = nl.netOf.get(pos), nn = nl.netOf.get(neg);
    if (pn === undefined || nn === undefined) continue;
    record(pn, (compId ? compKeyById.get(compId) : undefined) ?? String(e.simulation_voltage_source_id));
  }
  for (const e of nl.comps) {
    if (handled.has(e.source_component_id)) continue;
    if (ftype(e) !== "simple_power_source" && ftype(e) !== "simple_voltage_source") continue;
    if (parseVolts(e.voltage) === undefined) continue;
    const ps = nl.ports(e);
    const pp = nl.port(e, "pos") ?? nl.port(e, "terminal1") ?? ps[0];
    const np = nl.port(e, "neg") ?? nl.port(e, "terminal2") ?? ps[1];
    if (pp && np) record(nl.net(pp), compKeyById.get(e.source_component_id) ?? String(e.name));
  }
  return sourceNameByNet;
}
