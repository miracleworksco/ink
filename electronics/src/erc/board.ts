// Board-level Electrical Rule Checking (ERC) on tscircuit Circuit JSON:
//   - shorted power/ground nets & incompatible voltage-domain shorts
//   - supply pins whose name states a voltage wired to a rail of another voltage
//   - floating / unconnected required power & ground pins
//   - missing decoupling capacitors on active ICs
//   - missing bus termination (CAN, RS485) & I2C pull-up resistors

import { byType, doNotBuild, notMade, type CircuitJson, type El } from "../bridge/types.ts";
import { fpgaPackage, supplyBalls, supplyRanges } from "../fpga.ts";
import { checkBoardCurrent } from "./board-current.ts";
import { boardCopper } from "./copper.ts";
import { checkExposedPads } from "./exposed-pads.ts";
import { boardDrills, checkDfm, type FabMeasures } from "./dfm.ts";
import { checkBoardPairs } from "./board-pairs.ts";
import { isAcVoltageSource, parseVolts } from "../circuit.ts";
import { pinEnd } from "../part-choice.ts";
import { acShort, potential } from "./voltage.ts";
import { checkBoardVoltage } from "./board-voltage.ts";
import { checkConnectorKeepouts, pourKeepoutWarnings } from "./keepout.ts";
import { dist2, r6, type Pt2 } from "../geom.ts";
import { parseValue } from "../value.ts";
import { EXPOSED_PAD, classifyBusNet, classifyNet, domainsConflict, pinElectricalRole, positiveRail, supplyPinPolarity } from "./nets.ts";
import type { ErcDiagnostic, ErcOptions, NetDomain } from "./types.ts";

export class UnionFind {
  private parent = new Map<string, string>();
  find(x: string): string {
    const p = this.parent.get(x);
    if (p === undefined || p === x) {
      this.parent.set(x, x);
      return x;
    }
    const r = this.find(p);
    this.parent.set(x, r);
    return r;
  }
  union(a: string, b: string) {
    const ra = this.find(a), rb = this.find(b);
    if (ra !== rb) this.parent.set(rb, ra);
  }
}

export interface ConnectivityGraph {
  uf: UnionFind;
  compById: Map<string, El>;
  portsByComp: Map<string, El[]>;
  traceNodes: Map<string, string>;
  netById: Map<string, El>;
  tracedPorts: Set<string>;
  /** root -> sorted unique net names in that electrical node */
  nodeNets: Map<string, string[]>;
  /** root -> all source_port elements in that electrical node */
  nodePorts: Map<string, El[]>;
  /** component id -> list of { port, nodeRoot } */
  compPortNodes: Map<string, { port: El; root: string }[]>;
}

export function buildGraph(cj: CircuitJson): ConnectivityGraph {
  const uf = new UnionFind();
  const compById = new Map<string, El>();
  const portsByComp = new Map<string, El[]>();
  const portById = new Map<string, El>();
  const netById = new Map<string, El>();
  const tracedPorts = new Set<string>();
  const traceNodes = new Map<string, string>();
  const byConnKey = new Map<string, string>();

  const joinKey = (key: unknown, node: string) => {
    if (typeof key !== "string" || !key) return;
    const prev = byConnKey.get(key);
    if (prev) uf.union(prev, node);
    else byConnKey.set(key, node);
  };

  for (const sc of byType(cj, "source_component")) {
    if (typeof sc.source_component_id === "string") compById.set(sc.source_component_id, sc);
  }
  for (const sn of byType(cj, "source_net")) {
    if (typeof sn.source_net_id !== "string") continue;
    netById.set(sn.source_net_id, sn);
    const id = `n:${sn.source_net_id}`;
    uf.find(id);
    joinKey(sn.subcircuit_connectivity_map_key, id);
  }
  for (const sp of byType(cj, "source_port")) {
    if (typeof sp.source_port_id !== "string") continue;
    portById.set(sp.source_port_id, sp);
    const id = `p:${sp.source_port_id}`;
    uf.find(id);
    joinKey(sp.subcircuit_connectivity_map_key, id);
    if (typeof sp.source_component_id === "string") {
      const list = portsByComp.get(sp.source_component_id) ?? [];
      list.push(sp);
      portsByComp.set(sp.source_component_id, list);
    }
  }
  for (const st of byType(cj, "source_trace")) {
    const ps: string[] = (st.connected_source_port_ids ?? []).filter((x: unknown): x is string => typeof x === "string");
    const ns: string[] = (st.connected_source_net_ids ?? []).filter((x: unknown): x is string => typeof x === "string");
    const nodes = [...ps.map((p) => `p:${p}`), ...ns.map((n) => `n:${n}`)];
    if (typeof st.source_trace_id === "string" && nodes.length) traceNodes.set(st.source_trace_id, nodes[0]);
    for (const p of ps) tracedPorts.add(p);
    if (nodes.length) {
      for (let i = 1; i < nodes.length; i++) uf.union(nodes[0], nodes[i]);
      joinKey(st.subcircuit_connectivity_map_key, nodes[0]);
    }
  }
  // Internally connected pins on the same component (e.g. SOT-223 tab pin4 == pin2 VOUT, or multi-pad GND)
  for (const ic of byType(cj, "source_component_internal_connection")) {
    const ps: string[] = (ic.source_port_ids ?? []).filter((x: unknown): x is string => typeof x === "string");
    for (let i = 1; i < ps.length; i++) uf.union(`p:${ps[0]}`, `p:${ps[i]}`);
  }
  // Also honor `internally_connected_source_port_ids` array on source_component if present
  for (const sc of compById.values()) {
    const groups = sc.internally_connected_source_port_ids;
    if (Array.isArray(groups)) {
      for (const g of groups) {
        if (!Array.isArray(g)) continue;
        const ps = g.filter((x: unknown): x is string => typeof x === "string");
        for (let i = 1; i < ps.length; i++) uf.union(`p:${ps[0]}`, `p:${ps[i]}`);
      }
    }
  }

  const nodeNetSet = new Map<string, Set<string>>();
  for (const sn of netById.values()) {
    if (typeof sn.name !== "string" || !sn.name) continue;
    const r = uf.find(`n:${sn.source_net_id}`);
    let set = nodeNetSet.get(r);
    if (!set) { set = new Set(); nodeNetSet.set(r, set); }
    set.add(sn.name);
  }
  const nodeNets = new Map<string, string[]>();
  for (const [r, set] of nodeNetSet) nodeNets.set(r, [...set].sort());

  const nodePorts = new Map<string, El[]>();
  const compPortNodes = new Map<string, { port: El; root: string }[]>();
  for (const sp of portById.values()) {
    const r = uf.find(`p:${sp.source_port_id}`);
    const list = nodePorts.get(r) ?? [];
    list.push(sp);
    nodePorts.set(r, list);
    if (typeof sp.source_component_id === "string") {
      const cl = compPortNodes.get(sp.source_component_id) ?? [];
      cl.push({ port: sp, root: r });
      compPortNodes.set(sp.source_component_id, cl);
    }
  }

  return { uf, compById, portsByComp, traceNodes, netById, tracedPorts, nodeNets, nodePorts, compPortNodes };
}

function netVoltageOverride(netName: string, opts: ErcOptions): number | undefined {
  return opts.netVoltages?.[netName] ?? opts.netVoltages?.[netName.replace(/^net\./i, "")];
}

function domainOfNet(netName: string, opts: ErcOptions): NetDomain | null {
  return classifyNet(netName, netVoltageOverride(netName, opts));
}

/** Resolve the authoritative NetDomain of an electrical node from its named nets (explicit overrides first, then power/ground over signal). */
export function nodeDomain(nets: string[], opts: ErcOptions): NetDomain | null {
  for (const n of nets) {
    const override = netVoltageOverride(n, opts);
    if (override !== undefined && Number.isFinite(override)) return classifyNet(n, override);
  }
  let best: NetDomain | null = null;
  for (const n of nets) {
    const d = domainOfNet(n, opts);
    if (!d) continue;
    if (d.role === "power" && d.voltageV !== null) return d;
    if (d.role === "ground" && (!best || best.role === "signal")) best = d;
    if (d.role === "power" && (!best || best.role === "signal")) best = d;
    if (!best) best = d;
  }
  return best;
}

/** The nonzero voltage a power pin's own label spells out ("3V3", "VIN_5V"), else null. */
function pinRatedVoltage(pinName: string, hints: string[]): number | null {
  const label = [pinName, ...hints].map((s) => s.trim()).find((s) => s && !/^(?:pin)?\d+$/i.test(s));
  if (!label || !/\d/.test(label) || /\d\s*(?:-|~|TO)\s*\+?\d/i.test(label)) return null;
  if (pinElectricalRole(pinName, hints) !== "power") return null;
  const d = classifyNet(label);
  return d?.role === "power" && d.voltageV ? d.voltageV : null;
}

function pinLabel(compName: string, sp: El): string {
  return `${compName}.${sp.name ?? `pin${sp.pin_number ?? "?"}`}`;
}

export function parseResistanceOhms(sc: El): number | null {
  if (typeof sc.resistance === "number" && Number.isFinite(sc.resistance)) return sc.resistance;
  return typeof sc.resistance === "string" ? parseValue(sc.resistance, "Ω") : null;
}

// What makers call a converter's switching pin, its channel after it: SW, LX2, SWA, SW_BK, SW_B1. TI's boost converters call it L.
const SWITCHING_PIN = /^(?:V?SW|SWITCH|LX|PH|PHASE)(?:[A-Z]?\d*|_(?:\d+|BK|BUCK|B\d+|CH\d+))$/i, COIL_PIN = /^L_?\d*$/i;
const OUTPUT_PIN = /^(?:V?OUT|OUTPUT)\d*$/i;
// A gate driver can have a boost pin too. Avoid BOOT0 (processors) and COMP (op-amps).
const FEEDBACK_PIN = /^(?:V?FB[A-Z]?\d*(?:_[A-Z]+\d*)?|FEEDBACK\d*|VSENSE|VOS)$/i;
const BOOST_PIN = /^(?:C?BOOT|BOOST\d*|BTST\d*|BST\d*(?:_[A-Z]+\d*)?|BS|LX[A-Z]?\d*)$/i;
/** A voltage in SW_5V, 5V-LX or 5V_L need not mean a supply. An explicit voltage still counts. */
const SWITCHING_NET = /(?:^(?:net\.)?|[_-])(?:(?:V?SW|SWITCH|LX|PH|PHASE)[A-Z]?|L)\d*(?:[_-]|$)/i;

export const CONNECTOR_FTYPES = new Set(["simple_pin_header", "simple_connector"]);
/** An imported header can be a simple_chip: only its designator says so. */
const IMPORTED_CONNECTOR = /^(?:J|P|CN|CON|TB|USB|HDR|TERM)(?:[0-9_-]|$)/i;
const CONNECTOR_REFDES = /^(?:J|P|CN|CON|TB|X|USB|HDR|TERM)[A-Z0-9_-]*$/i;

// Follow DC links without merging the nets for shorts, layout or current.
// A floating chain (including a cycle) contributes no source of its own.
function supplyFeeds(g: ConnectivityGraph, unplaced: Set<string>, opts: ErcOptions) {
  const links = new UnionFind();
  const sources = new Set<string>();
  for (const [id, pins] of g.compPortNodes) {
    const sc = g.compById.get(id);
    if (!sc || sc.do_not_place || unplaced.has(id)) continue;
    const type = sc.ftype;
    const ohms = type === "simple_resistor" ? parseResistanceOhms(sc) : null;
    if (pins.length === 2 && (["simple_inductor", "simple_ferrite_bead", "simple_fuse"].includes(type)
      || (ohms !== null && ohms >= 0 && ohms <= 0.1)
      || (type === "simple_chip" && /^(?:FB|L)\d+$/i.test(sc.name)))) {
      links.union(pins[0].root, pins[1].root);
      continue;
    }
    const connector = CONNECTOR_FTYPES.has(type) || (!type && CONNECTOR_REFDES.test(sc.name));
    const source = type === "simple_power_source" || type === "simple_voltage_source";
    const regulator = type === "simple_voltage_regulator" || type === "simple_regulator";
    for (const { port, root } of pins) {
      const labels = [port.name, ...port.port_hints ?? []];
      if (connector && (pinElectricalRole(port.name ?? "", port.port_hints ?? []) === "ground"
        || nodeDomain(g.nodeNets.get(root) ?? [], opts)?.role === "ground")) continue;
      if (connector || (source && labels.some(l => /^(pos|positive|terminal1|\+)$/i.test(l)))
        || (regulator && labels.some(l => /^(OUT|SW)\d*$/i.test(l)))
        || ((regulator || type === "simple_chip") && labels.some(l => /^(V_?OUT|LDO_?OUT|REG_?OUT)\d*$/i.test(l)))) {
        sources.add(root);
      }
    }
  }
  const fed = new Set([...sources].map(root => links.find(root)));
  const names = new Map<string, string[]>();
  for (const [root, nets] of g.nodeNets) {
    const key = links.find(root);
    names.set(key, [...names.get(key) ?? [], ...nets]);
  }
  return (root: string) => ({ fed: fed.has(links.find(root)), nets: names.get(links.find(root)) ?? [] });
}

export interface BoardErcResult {
  errors: ErcDiagnostic[];
  warnings: ErcDiagnostic[];
  netsAnalyzed: number;
  /** Supply and ground pins left open on purpose (marked not-connected), as "board: U1.VIN_5V". */
  notConnected: string[];
  current: ReturnType<typeof checkBoardCurrent>["current"];
  traceMetrics: ReturnType<typeof checkBoardCurrent>["traceMetrics"];
  copperMetrics: ReturnType<typeof checkBoardCurrent>["copperMetrics"];
  unratedRails: ReturnType<typeof checkBoardCurrent>["unratedRails"];
  /** The smallest trace, gap and drill measured on the routed copper. */
  fab: FabMeasures;
}

/** Older Circuit JSON may identify polarization only in the footprint. */
export function polarizedCapacitors(cj: CircuitJson) {
  const omitted = new Set(byType(cj, "pcb_component").filter(e => e.do_not_place).map(e => e.source_component_id));
  return cj.filter(c => {
    if (c.type !== "source_component" || c.ftype !== "simple_capacitor" || c.do_not_place || omitted.has(c.source_component_id)) return false;
    if (c.are_pins_interchangeable === false || c.ink_pin_labels === null) return true;
    if (Object.values(c.ink_pin_labels ?? {}).flat().some(name => typeof name === "string" && pinEnd({ name }))) return true;
    return /(?:^|_)(?:polarized|electrolytic|positivepin[12]|negativepin[12])(?:_|$)/i.test(c.footprint ?? "");
  });
}

/** Compare the author's intent with the actual ports, then the DC bias on those ports.
 * Used by build/check as well as ERC, including on saved Circuit JSON. */
export function capacitorPolarity(cj: CircuitJson, board: string, opts: ErcOptions, graph?: ConnectivityGraph): ErcDiagnostic[] {
  const caps = polarizedCapacitors(cj);
  if (!caps.length) return [];
  const g = graph ?? buildGraph(cj);
  // A voltage source specifies a difference, not two voltages relative to ground.
  // Read its actual simulation terminals, as the DC simulator does.
  const sources = byType(cj, "simulation_voltage_source").map(s => {
    const terminal = (port: string, net: string) => port ? g.uf.find("p:" + port) : net ? g.uf.find("n:" + net) : undefined;
    const pos = terminal(s.positive_source_port_id ?? s.terminal1_source_port_id, s.positive_source_net_id);
    const neg = terminal(s.negative_source_port_id ?? s.terminal2_source_port_id, s.negative_source_net_id);
    return { pos, neg, volts: isAcVoltageSource(s) ? undefined : parseVolts(s.voltage) };
  });
  const omitted = new Set(byType(cj, "pcb_component").filter(e => e.do_not_place).map(e => e.source_component_id));
  const dc = (root: string) => {
    const values = new Set<number>();
    for (const net of g.nodeNets.get(root) ?? []) {
      const v = potential(net, opts);
      if (v?.acPeak) return;
      if (v) values.add(v.dc);
    }
    for (const p of g.nodePorts.get(root) ?? []) {
      const source = g.compById.get(p.source_component_id);
      if (!source || source.do_not_place || omitted.has(p.source_component_id)) continue;
      if (isAcVoltageSource(source)) return;
      if (Number.isFinite(p.provides_voltage)) values.add(p.provides_voltage);
    }
    return values.size === 1 ? [...values][0] : undefined;
  };
  const result: ErcDiagnostic[] = [];
  for (const c of caps) {
    const component = c.name ?? c.source_component_id;
    const pins = g.compPortNodes.get(c.source_component_id) ?? [];
    const plus = pins.find(p => pinEnd(p.port) === "anode"), minus = pins.find(p => pinEnd(p.port) === "cathode");
    const nets = pins.flatMap(p => g.nodeNets.get(p.root) ?? []);
    const report = (severity: "error" | "warning", message: string, fix: string) => result.push({
      board, component, nets, severity, category: "voltage-domain", message: `${board}: ${component} ${message}`, fix,
      code: severity === "error" ? "ERC_CAPACITOR_POLARITY" : "ERC_CAPACITOR_POLARITY_UNKNOWN",
    });
    const labels = c.ink_pin_labels;
    if (c.are_pins_interchangeable === true) {
      report("error", "has pinLabels or a polarized footprint but interchangeable pins.", "Set polarized on the capacitor or use a nonpolarized footprint.");
      continue;
    }
    if (labels !== undefined && (!labels || Object.entries(labels).some(([key, names]) => {
      const n = Array.isArray(labels) ? Number(key) + 1 : Number(key.replace(/^pin/, ""));
      const actual = pins.find(p => p.port.pin_number === n);
      return !actual || [names].flat().some(name => {
        const end = typeof name === "string" && pinEnd({ name });
        return !end || end !== pinEnd(actual.port);
      });
    }))) {
      report("error", "pinLabels do not match the compiled polarized capacitor.", "Remove pinLabels and wire .pos and .neg explicitly. Check the printed + and the factory placement before ordering.");
      continue;
    }
    if (pins.length !== 2 || !plus || !minus) {
      const conflict = pins.some(p => pinEnd(p.port) === "both") || (pins.length === 2 && pinEnd(pins[0].port) && pinEnd(pins[0].port) === pinEnd(pins[1].port));
      report(conflict ? "error" : "warning", "does not identify one positive and one negative pin.", "Check the footprint and mark the positive and negative pins separately.");
      continue;
    }
    const high = dc(plus.root), low = dc(minus.root);
    const label = (root: string) => g.nodeNets.get(root)?.join("/") || "unnamed net";
    const direct = sources.filter(s => (s.pos === plus.root && s.neg === minus.root) || (s.pos === minus.root && s.neg === plus.root));
    const reverse = direct.find(s => s.volts !== undefined && (s.pos === plus.root ? s.volts : -s.volts) < 0);
    const fix = "Wire the positive pin to the higher potential or choose a nonpolarized part.";
    if (reverse) {
      report("error", `is reverse biased by a ${Math.abs(reverse.volts!)} V source across its pins.`, fix);
    } else if (sources.some(s => s.volts === undefined && (s.pos === plus.root || s.pos === minus.root)) ||
        (!direct.length && (high === undefined || low === undefined))) {
      report("warning", `has unknown DC polarity across + (${label(plus.root)}) and − (${label(minus.root)}).`, "Declare the DC rails in electrical.netVoltages and check for reverse bias over the full waveform.");
    } else if (high !== undefined && low !== undefined && high < low) {
      report("error", `is reverse biased: + on ${label(plus.root)} (${high} V), − on ${label(minus.root)} (${low} V).`, fix);
    }
  }
  return result;
}

/** Run Electrical Rule Checking on a single board's Circuit JSON. */
export function checkBoardErc(cj: CircuitJson, boardName = "board", opts: ErcOptions = {}): BoardErcResult {
  const g = buildGraph(cj);
  const errors: ErcDiagnostic[] = [];
  const warnings: ErcDiagnostic[] = [];
  for (const d of capacitorPolarity(cj, boardName, opts, g)) (d.severity === "error" ? errors : warnings).push(d);
  const notConnected: string[] = [];
  const voltTol = opts.voltageToleranceV ?? 0.15;
  // Keep inspection and enclosure checks available, but never approve fabrication of a marked board.
  for (const message of doNotBuild(cj)) errors.push({ code: "ERC_DO_NOT_BUILD", severity: "error", category: "build", message, board: boardName });
  for (const message of notMade(cj)) errors.push({ code: "ERC_BOARD_INCOMPLETE", severity: "error", category: "build", message, board: boardName });

  // Some real imports have only ball coordinates. Keep the original names for
  // wiring and pin current declarations. A Zynq ball V5 is not a 5 V rating.
  const unplaced = new Set<string>(byType(cj, "pcb_component").filter(p => p.do_not_place).map(p => p.source_component_id));
  let feeds: ReturnType<typeof supplyFeeds> | undefined;
  const functions = new Map<El, string>();
  const electrical = (port: El): [string, string[]] => functions.has(port)
    ? [functions.get(port)!, []] : [String(port.name ?? ""), port.port_hints ?? []];
  for (const [cid, sc] of g.compById) {
    const pkg = fpgaPackage(sc.manufacturer_part_number);
    if (!pkg) continue;
    const component = sc.name ?? cid;
    feeds ??= supplyFeeds(g, unplaced, opts);
    const missing = supplyBalls(pkg);
    const rated = new Set<string>();
    const banks = new Map<string, { pin: string; rail: NetDomain; root: string }>();
    const seen = new Set<string>();
    for (const { port, root } of g.compPortNodes.get(cid) ?? []) {
      const labels: string[] = [port.name, ...port.port_hints ?? []];
      const ball = labels.find(s => /^[A-Z]\d+$/.test(s));
      if (!ball) continue;
      const supply = missing.get(ball);
      if (!supply) {
        if (/^V\d+$/.test(ball)) functions.set(port, labels.find(s => s && s !== ball && !/^(pin)?\d+$/i.test(s)) ?? "");
        continue;
      }
      missing.delete(ball);
      functions.set(port, supply);
      const pin = pinLabel(component, port);
      const nets = g.nodeNets.get(root) ?? [];
      if (!supply.startsWith("VCC")) continue;
      const key = `${supply}:${root}`;
      if (rated.has(key)) continue;
      rated.add(key);
      const feed = feeds(root);
      // Truly open pins already get ERC_FLOATING_POWER_PIN below.
      if (!feed.fed && !seen.has(root) && (nets.length || g.nodePorts.get(root)?.some(p => g.tracedPorts.has(p.source_port_id)))) {
        seen.add(root);
        warnings.push({
          code: "ERC_FPGA_NO_FEED", category: "floating-power-pin", severity: "warning", board: boardName,
          component, pins: [pin], nets, message: `${boardName}: ${pin} (${supply}) has no identifiable power source on ${nets.join("/") || "an unnamed net"}.`,
          fix: "Connect the bank to its regulator or external power connector.",
        });
      }
      const ranges = supplyRanges(pkg, sc.manufacturer_part_number, supply);
      const allowed = ranges.map(([lo, hi]) => `${lo}–${hi} V`).join(" or ");
      for (const name of feed.nets) {
        const rail = domainOfNet(name, opts);
        if (rail?.role !== "power" || rail.voltageV === null) continue;
        const volts = rail.voltageV;
        const other = banks.get(supply);
        if (!other) banks.set(supply, { pin, rail, root });
        const outside = !ranges.some(([lo, hi]) => volts >= lo && volts <= hi);
        if (other && root !== other.root && domainsConflict(other.rail, rail, voltTol)) {
          errors.push({
            code: "ERC_VOLTAGE_DOMAIN_SHORT", category: "voltage-domain", severity: "error", board: boardName,
            component, pins: [other.pin, pin], nets: [other.rail.label, rail.label],
            message: `${boardName}: ${other.pin} and ${pin} share ${supply} but receive ${other.rail.voltageV} V and ${volts} V.`,
            fix: `Use one rail within ${allowed} for every ${supply} ball on ${component}.`,
          });
        } else if (outside) errors.push({
          code: "ERC_FPGA_SUPPLY_VOLTAGE", category: "voltage-domain", severity: "error", board: boardName,
          component, pins: [pin], nets: [name], voltageV: volts,
          message: `${boardName}: ${pin} (${supply}) receives ${volts} V from ${name}, outside ${allowed} for ${sc.manufacturer_part_number}.`,
          fix: `Supply ${supply} within ${allowed} at the balls.`,
        });
      }
    }
    if (missing.size) warnings.push({
      code: "ERC_FPGA_PINOUT_INCOMPLETE", category: "floating-power-pin", severity: "warning", board: boardName,
      component, pins: [...missing.keys()], message: `${boardName}: ${component} has ${missing.size} supply or ground balls without identifiable ports. Verify the package against ${pkg.pinout}.`,
      fix: "Include each physical ball coordinate in pinLabels.",
    });
  }

  // 1. Shorted power/ground nets & incompatible voltage-domain shorts across connected net groups.
  const reportedNodeShorts = new Set<string>();
  for (const [root, nets] of g.nodeNets) {
    if (nets.length < 2) continue;
    const classified = nets.map((n) => ({ name: n, domain: domainOfNet(n, opts) })).filter((x) => x.domain !== null);
    for (let i = 0; i < classified.length; i++) {
      for (let j = i + 1; j < classified.length; j++) {
        const a = classified[i], b = classified[j];
        const conflict = domainsConflict(a.domain, b.domain, voltTol) ?? acShort(a.name, b.name, opts);
        if (!conflict) continue;
        const key = `${root}:${conflict.kind}:${[a.name, b.name].sort().join("|")}`;
        if (reportedNodeShorts.has(key)) continue;
        reportedNodeShorts.add(key);
        const touchedPins = (g.nodePorts.get(root) ?? []).slice(0, 8).map((sp) => {
          const cname = g.compById.get(sp.source_component_id)?.name ?? "?";
          return pinLabel(cname, sp);
        });
        if (conflict.kind === "power-ground") {
          errors.push({
            code: "ERC_POWER_GROUND_SHORT",
            severity: "error",
            category: "power-short",
            board: boardName,
            nets: [a.name, b.name].sort(),
            pins: touchedPins,
            message: `${boardName}: ${conflict.detail} (nets ${a.name} and ${b.name} are electrically joined)`,
            fix: `Separate net.${a.name} from net.${b.name} by removing the shorting trace or miswired pin`,
          });
        } else {
          errors.push({
            code: "ERC_VOLTAGE_DOMAIN_SHORT",
            severity: "error",
            category: "voltage-domain",
            board: boardName,
            nets: [a.name, b.name].sort(),
            pins: touchedPins,
            message: `${boardName}: ${conflict.detail} (nets ${a.name} and ${b.name} are electrically joined)`,
            fix: `Keep ${a.name} and ${b.name} isolated or connect them through a proper regulator/level-shifter`,
          });
        }
      }
    }
  }

  // Also check if a single active component has both a power pin and a ground pin shorted to the same electrical node.
  for (const [cid, pnodes] of g.compPortNodes) {
    const sc = g.compById.get(cid);
    if (!sc) continue;
    const ftype = String(sc.ftype ?? "");
    if (ftype === "simple_resistor" || ftype === "simple_capacitor" || ftype === "simple_inductor" || ftype === "simple_solderjumper") continue;
    const cname = String(sc.name ?? cid);
    const pwrByRoot = new Map<string, string[]>();
    const gndByRoot = new Map<string, string[]>();
    for (const { port, root } of pnodes) {
      if (!g.tracedPorts.has(port.source_port_id) && !(g.nodeNets.get(root)?.length)) continue;
      const labels = electrical(port), declared = opts.exposedPads?.[cname];
      // A pad the board's contract puts on a supply is where it belongs.
      if (declared && [labels[0], ...labels[1], String(port.pin_number), `pin${port.pin_number}`].includes(declared.pin) && g.nodeNets.get(root)?.includes(declared.net)) continue;
      const role = pinElectricalRole(...labels);
      if (role === "power") pwrByRoot.set(root, [...(pwrByRoot.get(root) ?? []), pinLabel(cname, port)]);
      if (role === "ground") gndByRoot.set(root, [...(gndByRoot.get(root) ?? []), pinLabel(cname, port)]);
    }
    for (const [root, pwrPins] of pwrByRoot) {
      const gndPins = gndByRoot.get(root);
      if (!gndPins?.length) continue;
      const nets = g.nodeNets.get(root) ?? [];
      errors.push({
        code: "ERC_POWER_GROUND_SHORT",
        severity: "error",
        category: "power-short",
        board: boardName,
        component: cname,
        pins: [...pwrPins, ...gndPins],
        ...(nets.length ? { nets } : {}),
        message: `${boardName}: ${cname} power pin (${pwrPins.join(", ")}) is shorted to ground pin (${gndPins.join(", ")})${nets.length ? ` on net ${nets.join("/")}` : ""}`,
        fix: `Connect ${pwrPins.join(", ")} to its power supply rail and ${gndPins.join(", ")} to GND`
          + (gndPins.some((p) => EXPOSED_PAD.test(p)) ? ". Where the datasheet puts the exposed pad on the supply, label it so, like VOUT_EP" : ""),
      });
    }
  }

  // A supply pin on a ground rail, or a ground pin on a positive rail: the part's supply is reversed
  // or miswired, which no short check sees because its two pins are on two different nodes.
  for (const [cid, pnodes] of g.compPortNodes) {
    const sc = g.compById.get(cid);
    if (!sc || !["simple_chip", "simple_connector", "simple_pin_header"].includes(String(sc.ftype ?? ""))) continue;
    const cname = String(sc.name ?? cid);
    const wrong: { pid: string; polarity: "positive" | "ground"; rail: NetDomain }[] = [];
    for (const { port, root } of pnodes) {
      const polarity = supplyPinPolarity(...electrical(port));
      const rail = polarity && nodeDomain(g.nodeNets.get(root) ?? [], opts);
      if (!rail || !polarity) continue;
      if (polarity === "ground" ? positiveRail(rail) : rail.role === "ground") wrong.push({ pid: pinLabel(cname, port), polarity, rail });
    }
    const swapped = wrong.some(w => w.polarity === "ground") && wrong.some(w => w.polarity === "positive");
    for (const { pid, polarity, rail } of wrong) {
      const volts = rail.voltageV ? ` (${rail.voltageV} V)` : "";
      errors.push({
        code: polarity === "ground" ? "ERC_GROUND_PIN_ON_SUPPLY" : "ERC_SUPPLY_PIN_ON_GROUND",
        severity: "error", category: "power-short", board: boardName, component: cname, pins: [pid], nets: [rail.label],
        message: `${boardName}: ${polarity === "ground" ? "ground" : "supply"} pin ${pid} is wired to ${polarity === "ground" ? "supply rail" : "ground"} ${rail.label}${volts}`
          + (swapped ? `: ${cname}'s supply and ground are swapped (${wrong.map(w => `${w.pid} on ${w.rail.label}`).join(", ")})` : ""),
        fix: polarity === "ground" ? `Wire ${pid} to ground, and the part's supply pins to ${rail.label}` : `Wire ${pid} to its supply rail, and the part's ground pins to ${rail.label}`,
      });
    }
  }

  // Only a direct connection matters. Following DC links would cross the inductor itself.
  const named = (port: El, pattern: RegExp) => {
    const [name, hints] = electrical(port);
    return [name, ...hints].some(label => pattern.test(label.trim()));
  };
  for (const [cid, pnodes] of g.compPortNodes) {
    const sc = g.compById.get(cid), cname = String(sc?.name ?? cid);
    if (!sc || sc.do_not_place || unplaced.has(cid) || CONNECTOR_FTYPES.has(sc.ftype) || IMPORTED_CONNECTOR.test(cname)) continue;
    // SW can also be a button input, PH a motor driver's direction pin.
    const feedback = pnodes.some(({ port }) => named(port, FEEDBACK_PIN));
    if (!feedback && !pnodes.some(({ port }) => named(port, BOOST_PIN))) continue;
    const switches = pnodes.filter(({ port }) =>
      named(port, SWITCHING_PIN) ||
      // L3 can also be a ball coordinate. Its other label may identify it as a supply or output.
      (feedback && named(port, COIL_PIN) && !named(port, OUTPUT_PIN) && supplyPinPolarity(...electrical(port)) === null));
    // Some converters label the switch OUTPUT. A chip with a separate SW pin can have a DC output too.
    const candidates = switches.length ? switches : pnodes.filter(({ port }) => named(port, OUTPUT_PIN));
    for (const { port, root } of candidates) {
      if (named(port, /^DC_?OUT\d*$/i)) continue;
      const nets = g.nodeNets.get(root) ?? [];
      const rail = nodeDomain(nets.filter(n => !SWITCHING_NET.test(n) || netVoltageOverride(n, opts) !== undefined), opts);
      const onRail = rail?.role === "power" && (feedback || positiveRail(rail));
      // A distinct output on this chip identifies its rail even when the net has no voltage label.
      const output = switches.length && pnodes.find(p => p.root === root && !switches.includes(p)
        && named(p.port, /^(?:V|DC)_?OUT\d*$/i));
      const pin = pinLabel(cname, port);
      let target: string;
      if (output) target = pinLabel(cname, output.port);
      else if (onRail) target = rail.label;
      else {
        const fed = g.nodePorts.get(root)?.find(p => p !== port && supplyPinPolarity(...electrical(p)) === "positive"
          && !g.compById.get(p.source_component_id)?.do_not_place && !unplaced.has(p.source_component_id));
        if (!fed) continue;
        target = pinLabel(g.compById.get(fed.source_component_id)?.name ?? fed.source_component_id, fed);
      }
      const found = { category: "power-short" as const, board: boardName, component: cname, pins: [pin], ...(nets.length ? { nets } : {}) };
      if (switches.length && feedback && (output || onRail || !nets.some(n => SWITCHING_NET.test(n)))) errors.push({
        ...found, code: "ERC_SWITCHING_PIN_ON_SUPPLY", severity: "error",
        message: `${boardName}: switching pin ${pin} is wired directly to ${target}. This can put switching pulses on the supply.`,
        fix: `Give ${pin} its own net and connect the inductor as shown in the datasheet for ${cname}.`,
      });
      else warnings.push({
        ...found, code: "ERC_SWITCHING_PIN_UNKNOWN", severity: "warning",
        message: `${boardName}: check whether ${pin} may connect directly to ${target}. `
          + (switches.length ? "A driver can switch a load directly, but a converter may need an inductor."
            : "OUTPUT can mean a switching pin or a regulated DC output."),
        fix: `Check the datasheet for ${cname}. Label a switching pin SW and wire it through the indicated inductor. Label a confirmed DC output DC_OUT.`,
      });
    }
  }

  // A supply pin whose name states its voltage ("3V3", "VIN_5V") wired to a rail of another known voltage.
  // Only labels that spell out one voltage count: a range ("VIN_5-24V") or a bare "VBUS" states no rating.
  for (const [cid, pnodes] of g.compPortNodes) {
    const cname = String(g.compById.get(cid)?.name ?? cid);
    for (const { port, root } of pnodes) {
      const pinV = pinRatedVoltage(...electrical(port));
      const rail = pinV === null ? null : nodeDomain(g.nodeNets.get(root) ?? [], opts);
      if (pinV === null || rail?.role !== "power" || rail.voltageV === null || Math.abs(rail.voltageV - pinV) <= voltTol) continue;
      const pid = pinLabel(cname, port);
      errors.push({
        code: "ERC_PIN_VOLTAGE_MISMATCH",
        severity: "error",
        category: "voltage-domain",
        board: boardName,
        component: cname,
        pins: [pid],
        nets: [rail.label],
        message: `${boardName}: ${pinV} V supply pin ${pid} is wired to ${rail.label} (${rail.voltageV} V)`,
        fix: `Wire ${pid} to a ${pinV} V rail, or feed it through a regulator from ${rail.label}`,
      });
    }
  }

  // 2. Floating / unconnected required power & ground pins on active chips / connectors.
  const ACTIVE_FOR_POWER_PIN_CHECK = new Set(["simple_chip", "simple_connector", "simple_pin_header"]);
  for (const [cid, pnodes] of g.compPortNodes) {
    const sc = g.compById.get(cid);
    if (!sc || !ACTIVE_FOR_POWER_PIN_CHECK.has(String(sc.ftype ?? ""))) continue;
    const cname = String(sc.name ?? cid);
    for (const { port, root } of pnodes) {
      const role = pinElectricalRole(...electrical(port));
      if (role !== "power" && role !== "ground") continue;
      // Connected if this port or any internally-joined partner port has a trace or a named net.
      const peers = g.nodePorts.get(root) ?? [];
      const connected = g.tracedPorts.has(port.source_port_id)
        || (g.nodeNets.get(root)?.length ?? 0) > 0
        || peers.some((peer) => peer.source_port_id !== port.source_port_id && g.tracedPorts.has(peer.source_port_id));
      if (!connected) {
        const pid = pinLabel(cname, port);
        // A pin the design marks not-connected (tscircuit's noConnect, do_not_connect on its
        // port) is unwired on purpose: a DevKit socket's spare 3V3 and 5 V pins. It is named in
        // the report, never silently passed, and a pin with no such mark still fails.
        if (port.do_not_connect === true) {
          notConnected.push(`${boardName}: ${pid}`);
          continue;
        }
        errors.push({
          code: "ERC_FLOATING_POWER_PIN",
          severity: "error",
          category: "floating-power-pin",
          board: boardName,
          component: cname,
          pins: [pid],
          message: `${boardName}: required ${role} pin ${pid}${functions.has(port) ? ` (${functions.get(port)})` : ""} is floating (no trace or net connected)`,
          fix: `Wire ${pid} to ${role === "ground" ? "net.GND" : "its power rail"}, or mark it not-connected where the part is meant to leave it open (noConnect={["${String(port.name ?? "")}"]} on ${cname})`,
        });
      }
    }
  }

  // 3. IC bypass. Index each capacitor in both directions so a lookup by
  // supply root returns its supply pad and the node across the capacitor.
  const maxBypassMm = 20;
  const positions = new Map<string, Pt2>();
  for (const e of cj) {
    if (e.type === "pcb_port" && Number.isFinite(e.x) && Number.isFinite(e.y))
      positions.set(e.source_port_id, { x: e.x, y: e.y });
  }
  const capsByRail = new Map<string, { name: string; pad?: Pt2; ground: string }[]>(), bulk: { name: string; uF: number; roots: string[] }[] = [];
  for (const sc of g.compById.values()) {
    if (sc.ftype !== "simple_capacitor" || sc.do_not_place || unplaced.has(sc.source_component_id)) continue;
    // Unknown values leave the connection eligible. A known bulk or RF
    // value cannot stand in for local high-frequency decoupling.
    const value = sc.capacitance ?? sc.value;
    const farads = typeof value === "string" ? parseValue(value, "F") : Number.isFinite(value) ? value : null;
    if (farads !== null && farads < 1e-9) continue;
    const pnodes = g.compPortNodes.get(sc.source_component_id) ?? [];
    const roots = [...new Set(pnodes.map((p) => p.root))];
    if (roots.length !== 2) continue;
    if (farads !== null && farads > 1e-5) { bulk.push({ name: String(sc.name ?? sc.source_component_id), uF: r6(farads * 1e6), roots }); continue; }
    for (const { port, root } of pnodes) {
      const caps = capsByRail.get(root) ?? [];
      const ground = root === roots[0] ? roots[1] : roots[0];
      caps.push({ name: String(sc.name ?? sc.source_component_id), pad: positions.get(port.source_port_id), ground });
      capsByRail.set(root, caps);
    }
  }

  for (const sc of g.compById.values()) {
    if (sc.ftype !== "simple_chip") continue;
    const cname = String(sc.name ?? sc.source_component_id);
    // Imported headers can also be simple_chip. Require a designator boundary
    // so names like PMIC and POWER_DRIVER remain subject to the IC checks. X is
    // not exempt: it also names active oscillators (KiCad's default), which need a bypass.
    if (IMPORTED_CONNECTOR.test(cname)) continue;
    const pnodes = g.compPortNodes.get(sc.source_component_id) ?? [];
    const gndRoots = new Set<string>();
    const pwrEntries: { port: El; root: string }[] = [];
    for (const pn of pnodes) {
      const role = pinElectricalRole(...electrical(pn.port));
      const nets = g.nodeNets.get(pn.root) ?? [];
      const dom = nodeDomain(nets, opts);
      if (role === "ground" || dom?.role === "ground") gndRoots.add(pn.root);
      else if (role === "power") pwrEntries.push(pn);
    }
    if (!gndRoots.size || !pwrEntries.length) continue;
    const missingRoots = new Set<string>();
    for (const { port, root } of pwrEntries) {
      if (missingRoots.has(root)) continue;
      // Only check connected power pins (floating power pins are already errors above).
      const connected = g.tracedPorts.has(port.source_port_id) || (g.nodeNets.get(root)?.length ?? 0) > 0;
      if (!connected) continue;
      const candidates = (capsByRail.get(root) ?? []).filter(c => gndRoots.has(c.ground));
      const pNet = (g.nodeNets.get(root) ?? [port.name ?? "VCC"])[0];
      if (!candidates.length) {
        missingRoots.add(root);
        const gNet = (g.nodeNets.get([...gndRoots][0]) ?? ["GND"])[0];
        const large = bulk.find((c) => c.roots.includes(root) && c.roots.some((r) => gndRoots.has(r)));
        warnings.push({
          code: "ERC_MISSING_DECOUPLING",
          severity: "warning",
          category: "decoupling",
          board: boardName,
          component: cname,
          pins: [pinLabel(cname, port)],
          nets: [pNet, gNet],
          message: `${boardName}: IC ${cname} (${pinLabel(cname, port)} on ${pNet}) has no ${large ? "small " : ""}decoupling capacitor to ${gNet}${large ? `: ${large.name} is there, but ${large.uF} µF is for slow changes, not fast ones` : ""}`,
          fix: `Add a 100 nF ceramic decoupling capacitor close to ${pinLabel(cname, port)} between net.${pNet} and net.${gNet}`,
        });
        continue;
      }
      // Straight-line distance is a lower bound on route length. Without
      // coordinates for every candidate we cannot establish that all are far.
      const pin = positions.get(port.source_port_id);
      if (!pin) continue;
      let nearest: { name: string; ground: string; mm: number } | undefined;
      for (const cap of candidates) {
        if (!cap.pad) { nearest = undefined; break; }
        const mm = dist2(pin, cap.pad);
        if (!nearest || mm < nearest.mm) nearest = { name: cap.name, ground: cap.ground, mm };
      }
      if (!nearest || nearest.mm <= maxBypassMm) continue;
      const pid = pinLabel(cname, port);
      const gNet = g.nodeNets.get(nearest.ground)?.[0] ?? "GND";
      warnings.push({
        code: "ERC_DISTANT_DECOUPLING", severity: "warning", category: "decoupling",
        board: boardName, component: cname, pins: [pid], nets: [pNet, gNet],
        features: [nearest.name], distanceMm: r6(nearest.mm),
        message: `${boardName}: ${pid} on ${pNet} is ${r6(nearest.mm)} mm from the nearest decoupling capacitor ${nearest.name} (over ${maxBypassMm} mm)`,
        fix: `Place a bypass capacitor between ${pNet} and ${gNet} beside ${pid} with a short ground return`,
      });
    }
  }

  // 4. Missing bus termination (CAN, RS485) and I2C pull-up warnings.
  // Index all resistors bridging pairs of electrical nodes.
  const pairKey = (r1: string, r2: string) => (r1 < r2 ? `${r1}|${r2}` : `${r2}|${r1}`);
  const resistorsBetween = new Map<string, { name: string; ohms: number | null }[]>();
  for (const sc of g.compById.values()) {
    if (sc.ftype !== "simple_resistor") continue;
    const pnodes = g.compPortNodes.get(sc.source_component_id) ?? [];
    const roots = [...new Set(pnodes.map((p) => p.root))];
    if (roots.length !== 2) continue;
    const k = pairKey(roots[0], roots[1]);
    const list = resistorsBetween.get(k) ?? [];
    list.push({ name: String(sc.name ?? sc.source_component_id), ohms: parseResistanceOhms(sc) });
    resistorsBetween.set(k, list);
  }

  // Collect positive power rail roots for I2C pull-up check.
  const positivePowerRoots = new Set<string>();
  for (const [root, nets] of g.nodeNets) {
    const dom = nodeDomain(nets, opts);
    if (positiveRail(dom)) positivePowerRoots.add(root);
  }

  const buses = new Map<string, { kind: "can" | "rs485" | "i2c"; lines: Map<string, { root: string; netName: string }> }>();
  for (const [root, nets] of g.nodeNets) {
    for (const n of nets) {
      const m = classifyBusNet(n);
      if (!m) continue;
      const key = `${m.kind}:${m.busId}`;
      const entry = buses.get(key) ?? { kind: m.kind, lines: new Map() };
      entry.lines.set(m.line, { root, netName: n });
      buses.set(key, entry);
    }
  }

  for (const [key, bus] of buses) {
    if (bus.kind === "can" || bus.kind === "rs485") {
      const hi = bus.lines.get("high"), lo = bus.lines.get("low");
      if (!hi || !lo || hi.root === lo.root) continue;
      const rs = resistorsBetween.get(pairKey(hi.root, lo.root)) ?? [];
      const hasValidTerm = rs.some((r) => r.ohms === null || (r.ohms >= 45 && r.ohms <= 240));
      if (!hasValidTerm) {
        const label = bus.kind.toUpperCase();
        const foundNote = rs.length ? ` (found ${rs.map((r) => `${r.name}=${r.ohms}Ω`).join(", ")}, outside 45–240 Ω)` : "";
        warnings.push({
          code: "ERC_MISSING_BUS_TERMINATION",
          severity: "warning",
          category: "termination",
          board: boardName,
          nets: [hi.netName, lo.netName],
          message: `${boardName}: ${label} bus (${hi.netName}/${lo.netName}) has no 120 Ω differential termination resistor${foundNote}`,
          fix: `Add a 120 Ω termination resistor between net.${hi.netName} and net.${lo.netName} (or a switchable termination jumper if this node is mid-bus)`,
        });
      }
    } else if (bus.kind === "i2c") {
      const sda = bus.lines.get("sda"), scl = bus.lines.get("scl");
      if (!sda || !scl) continue;
      for (const sig of [sda, scl]) {
        const pulled = [...positivePowerRoots].some((pr) => (resistorsBetween.get(pairKey(sig.root, pr))?.length ?? 0) > 0);
        if (!pulled) {
          warnings.push({
            code: "ERC_MISSING_I2C_PULLUP",
            severity: "warning",
            category: "termination",
            board: boardName,
            nets: [sig.netName],
            message: `${boardName}: I2C line ${sig.netName} (${key}) has no pull-up resistor to a positive supply rail`,
            fix: `Add a 2.2 kΩ–10 kΩ pull-up resistor from net.${sig.netName} to your logic supply rail`,
          });
        }
      }
    }
  }

  const roots = new Map<El, string>();
  const copper = boardCopper(cj, g, roots);
  const drills = boardDrills(cj, roots);
  checkBoardVoltage(cj, g, boardName, opts, errors, warnings, copper, drills);
  const { current, traceMetrics, copperMetrics, unratedRails } = checkBoardCurrent(cj, g, boardName, opts, errors, warnings, copper, roots);
  checkBoardPairs(cj, g, copper, drills, boardName, opts, errors, warnings);
  const fab = checkDfm(cj, copper, drills, boardName, opts.fabricator, errors, warnings, { outerOz: opts.copperWeightOz, innerOz: opts.innerCopperWeightOz });
  checkExposedPads(cj, g, copper, drills, boardName, opts, errors, warnings);
  warnings.push(...pourKeepoutWarnings(cj, boardName, opts.keepouts));
  checkConnectorKeepouts(cj, g.compById, boardName, opts, errors);
  return {
    errors,
    warnings,
    current,
    traceMetrics,
    copperMetrics,
    unratedRails,
    fab,
    netsAnalyzed: g.nodeNets.size,
    notConnected,
  };
}
