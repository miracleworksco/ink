import { Segment } from "@flatten-js/core";
import type { CircuitJson, El } from "../bridge/types.ts";
import { r6 } from "../geom.ts";
import { parseValue } from "../value.ts";
import type { ConnectivityGraph } from "./board.ts";
import { copperGap, layerStack, padOrPour, type Copper, type Shape } from "./copper.ts";
import { boardOutline, cutoutShapes, type Drill } from "./dfm.ts";
import type { ErcDiagnostic, ErcOptions } from "./types.ts";
import { HIGH_VOLTAGE, isolationSide, peakDifference, potential, type Potential } from "./voltage.ts";

// IPC-2221B Table 6-1, conductor columns in mm. B1 internal, B2/B3 bare
// external below/above 3050 m, B4 permanent polymer, A5 conformal assembly.
// B4 and A5 coincide above 30 V in revision B.
const spacing = [
  // through V   B1    B2    B3    B4/A5
  [50,          0.10, 0.60,  0.60, 0.13],
  [100,         0.10, 0.60,  1.50, 0.13],
  [150,         0.20, 0.60,  3.20, 0.40],
  [170,         0.20, 1.25,  3.20, 0.40],
  [250,         0.20, 1.25,  6.40, 0.40],
  [300,         0.20, 1.25, 12.50, 0.40],
  [500,         0.25, 2.50, 12.50, 0.80],
];
const perVolt = [0, 0.0025, 0.005, 0.025, 0.00305];

function minimum(peak: number, layer: string, opts: ErcOptions) {
  const coated = opts.externalCoating === "permanent-polymer" || opts.externalCoating === "conformal";
  const col = /^inner\d+$/.test(layer) ? 1 : coated ? 4 : (opts.altitudeM ?? 0) > 3050 ? 3 : 2;
  const row = spacing.find(r => peak <= r[0]) ?? spacing[spacing.length - 1];
  return row[col] + Math.max(0, peak - 500) * perVolt[col];
}

// If several paths carry the same source, keep the one with the least uncertainty.
enum Transfer { Direct, Reactive, Rectified, Resistive }

/**
 * A node's working potential and where it comes from: its own name (or a declared voltage); carried
 * through a series part from a hazardous node (inherited); or, with none of those, taken as
 * low-voltage copper at 0 V, or as the primary side's hazard when only the primary side reaches it.
 */
interface Rail extends Potential { name: string; source?: string; transfer?: Transfer; assumed?: "low" | "primary" }
interface Link { to: string; via: string }
type Side = "primary" | "secondary";

const hazardous = (v: Potential) => v.acPeak > 0 || Math.abs(v.dc) > HIGH_VOLTAGE;

function isolationDevice(sc: El, opts: ErcOptions): boolean {
  if (sc.isolation_device === true || sc.is_isolation_device === true || opts.isolationDevices?.includes(sc.name)) return true;
  const labels = [sc.ftype, sc.isolation_type];
  if (sc.ftype === "simple_chip" || sc.ftype === "simple_capacitor" || !sc.ftype) labels.push(sc.name);
  return labels.some(label =>
    /^(?:simple_)?(?:opto_?coupler|opto_?isolator|relay|(?:isolation_)?transformer|CY\d+|y[_-]?cap(?:acitor)?)(?:[_-]?\d+)?$/i.test(label));
}

// Parts whose far side is the same conductor while closed and sees the whole voltage while open:
// fuses (PTC too), switches and buttons, thermistors, chokes and ferrites, jumpers. A relay
// passes only between its contacts, never to its coil.
const SERIES_FTYPES = new Set(["simple_fuse", "simple_switch", "simple_push_button", "simple_inductor", "simple_ferrite_bead", "simple_solderjumper", "simple_jumper"]);
const SERIES_NAME = /^(?:F|FU|FUSE|PTC|PPTC|NTC|PTH|RT|TH|SW|S|L|FL|LF|CMC|FB|JP|SJ)\d+[A-Z]?$/i;
const RELAY_NAME = /^(?:K|RL|RLY|RELAY)\d*[A-Z]?$/i;
const CONTACT_PIN = /^(?:COM|NO|NC|C|LINE|LOAD|CONTACT)[_-]?\d*[A-Z]?$/i;

// A rectifier can expose either output to line peak on alternate half cycles.
// Do not generalize from a two-terminal diode to all pins of a diode array.
const RECTIFIER = /^(?:simple_)?(?:bridge_?rectifier|rectifier|diode_bridge)$/i;
const BRIDGE_NAME = /^(?:BR|DB|BRIDGE|RECT)\d+[A-Z]?$/i;

function bridgePins(pins: { port: El }[]): boolean {
  if (pins.length !== 4) return false;
  const match = (re: RegExp) => pins.filter(({ port }) => [port.name, ...port.port_hints ?? []].some(h => re.test(h))).length;
  return match(/^(?:AC[_-]?[12]?|~)$/i) === 2 && match(/^(?:PLUS|POS|DC\+|\+)$/i) === 1 && match(/^(?:MINUS|NEG|DC-|-)$/i) === 1;
}

// A drill only establishes shank reach. A keepout can describe a larger head or
// standoff on one face. Neither clearance space nor a routed void implies metal.
function accessibleCopper(cj: CircuitJson, drills: Drill[], opts: ErcOptions, board: string, errors: ErcDiagnostic[]) {
  const metal: Copper[] = [];
  const stack = layerStack(cj);
  function add(id: string, shapes: Shape[], layers = stack, root = `accessible metal ${id}`) {
    if (layers.some(l => !stack.includes(l))) return;
    for (const layer of layers) for (const shape of shapes) metal.push({ id, root, layer, core: shape.core, radius: shape.radius });
  }
  for (const h of drills) if (!h.plated && !h.component) add(h.id, [h], h.layers, `mounting hole ${h.id}`);
  for (const id of new Set(opts.accessibleMetal)) {
    const before = metal.length;
    if (id === "outline") {
      const points = boardOutline(cj);
      add(id, points.map((p, i) => ({ core: new Segment(p, points[(i + 1) % points.length]), radius: 0 })));
    } else {
      const contract = opts.keepouts?.find(k => k.name === id);
      const features: El[] = contract ? [contract] : cj.filter(e =>
        ["pcb_keepout", "pcb_cutout", "pcb_plated_hole"].includes(e.type) && (e.ink_feature_name === id || e[e.type + "_id"] === id));
      if (features.length === 1) {
        const f = features[0];
        if (f.type === "pcb_cutout") add(id, cutoutShapes(f));
        else {
          const shape = padOrPour(f);
          if (shape) add(id, [shape], f.layers ?? (f.type === "pcb_plated_hole" ? stack : ["top"]));
        }
      }
    }
    if (metal.length === before) errors.push({
      code: "ERC_ACCESSIBLE_METAL_UNRESOLVED", severity: "error", category: "high-voltage-clearance", board, features: [id],
      message: `${board}: cannot measure the declared accessible metal at ${id}.`,
      fix: "Name a supported keepout, cutout, plated hole or the board outline.",
    });
  }
  return metal;
}

export function checkBoardVoltage(cj: CircuitJson, g: ConnectivityGraph, board: string, opts: ErcOptions,
  errors: ErcDiagnostic[], warnings: ErcDiagnostic[], conductors: Copper[], drills: Drill[]) {
  const primary = new Map<string, string>(), secondary = new Map<string, string>();
  const named = new Map<string, Rail[]>();
  const unrated = new Map<string, string>();
  let low = 0, high = 0;
  for (const sn of g.netById.values()) {
    if (!sn.name) continue;
    const root = g.uf.find(`n:${sn.source_net_id}`);
    const side = isolationSide(sn.name, opts.isolationDomains?.[sn.name] ?? sn.isolation_domain);
    if (side) (side === "primary" ? primary : secondary).set(root, sn.name);
    const v = potential(sn.name, opts);
    if (!v) {
      if (side === "primary") unrated.set(root, sn.name);
      continue;
    }
    low = Math.min(low, v.dc - v.acPeak);
    high = Math.max(high, v.dc + v.acPeak);
    named.set(root, [...(named.get(root) ?? []), { name: sn.name, ...v }]);
  }
  const barrier = primary.size > 0 && secondary.size > 0;
  const inherited = new Map<string, Rail[]>();
  // A primary or high-voltage name with no voltage cannot be screened: said, never passed silently.
  const warnUnrated = () => {
    for (const [root, name] of unrated) {
      // A converter can boost or double its input. Its source peak is still
      // useful for screening, but cannot establish the output's working voltage.
      const paths = inherited.get(root);
      if (named.has(root) || paths?.some(v => v.transfer === Transfer.Direct)) continue;
      warnings.push({
        code: "ERC_HIGH_VOLTAGE_UNRATED", severity: "warning", category: "high-voltage-clearance", board, nets: [name],
        message: `${board}: ${name} is named as primary or high-voltage copper but states no voltage. ${paths ? "The inherited voltage used for clearance may be lower than the working voltage." : "Its clearance to other copper is not checked."}`,
        fix: `Give ${name} a working voltage (the board contract's electrical.netVoltages or netAcRmsV), or a name that states one (400V_BUS, AC_L_230VAC).`,
      });
    }
  };
  const hardware = accessibleCopper(cj, drills, opts, board, errors);
  if (!barrier && high - low <= HIGH_VOLTAGE) return warnUnrated();

  // How components join nodes: every non-isolating part for the barrier walk, and series parts
  // (series) for carrying a hazardous potential to a node that has none of its own.
  const components = new Set<string>();
  const links = new Map<string, Link[]>();
  function link(a: string, b: string, via: string) {
    for (const [from, to] of [[a, b], [b, a]]) {
      const edges = links.get(from) ?? [];
      edges.push({ to, via });
      links.set(from, edges);
    }
  }
  const series = new Map<string, (Link & { acOnly: boolean; transfer: Transfer })[]>();
  for (const [id, pins] of g.compPortNodes) {
    const sc = g.compById.get(id);
    if (!sc || sc.do_not_place) continue;
    const name = sc.name ?? id;
    const chip = sc.ftype === "simple_chip" || !sc.ftype;
    const relay = sc.ftype === "simple_relay" || (chip && RELAY_NAME.test(name)) || /^(?:simple_)?relay/i.test(sc.isolation_type);
    if (isolationDevice(sc, opts) && !relay) continue;
    const passing = relay ? pins.filter(({ port }) => [port.name, ...port.port_hints ?? []].some(h => CONTACT_PIN.test(h))) : pins;
    const roots = [...new Set(passing.map(p => p.root))];
    components.add(name);
    for (const root of roots.slice(1)) link(roots[0], root, name);
    const capacitor = sc.ftype === "simple_capacitor";
    const resistor = sc.ftype === "simple_resistor";
    const diode = sc.ftype === "simple_diode" || sc.ftype === "simple_led" || (chip && /^D\d+$/i.test(name));
    const passive = roots.length === 2 && (capacitor || resistor || diode);
    const bridge = RECTIFIER.test(sc.ftype) || (chip && roots.length <= 4 && (BRIDGE_NAME.test(name) || bridgePins(pins)));
    if (!relay && !passive && !bridge && !SERIES_FTYPES.has(sc.ftype) && !(chip && SERIES_NAME.test(name))) continue;
    // Separate poles can carry different DC rails. A bridge instead steers
    // either input polarity to its outputs, including DC polarity protection.
    const acOnly = capacitor || (!bridge && roots.length > 3);
    const transfer = resistor && parseValue(String(sc.resistance), "Ω") !== 0 ? Transfer.Resistive
      : diode || bridge ? Transfer.Rectified
      : capacitor || sc.ftype === "simple_inductor" ? Transfer.Reactive : Transfer.Direct;
    for (const a of roots) for (const b of roots) {
      if (a !== b) series.set(a, [...(series.get(a) ?? []), { to: b, via: name, acOnly, transfer }]);
    }
  }
  // Every hazardous rail that reaches a node is kept, not only the first: a node one part from 48 V
  // and two from 230 V AC carries the 230 V. A node is walked again whenever a rail new to it
  // arrives; there are finitely many rails, so the walk ends.
  const queue = [...named].flatMap(([root, list]) => list.filter(hazardous).map(rail => ({ root, rail, fromSecondary: secondary.has(root) })));
  for (const { root, rail, fromSecondary } of queue) {
    const source = rail.source ?? rail.name;
    for (const { to, via, acOnly, transfer } of series.get(root) ?? []) {
      if (named.has(to) || (fromSecondary ? primary : secondary).has(to) || (acOnly && !rail.acPeak)) continue;
      const have = inherited.get(to) ?? [];
      const mode = Math.max(transfer, rail.transfer ?? Transfer.Direct);
      const old = have.find(v => v.source === source);
      if (old && old.transfer! <= mode) continue;
      const next = { ...rail, source, transfer: mode, name: `${label(to)} (${source} through ${via})` };
      inherited.set(to, [...have.filter(v => v !== old), next]);
      queue.push({ root: to, rail: next, fromSecondary });
    }
  }

  // Which side of a barrier each node is on: its own, or the side whose nodes reach it through
  // non-isolating parts. A node both reach is a bridge (reported below), and takes neither.
  const sides = new Map<string, Side | "both">();
  if (barrier) {
    for (const [side, start] of [["primary", primary], ["secondary", secondary]] as const) {
      const seen = new Set(start.keys());
      const walk = [...start.keys()];
      for (const root of walk) {
        const was = sides.get(root);
        sides.set(root, was && was !== side ? "both" : side);
        for (const { to } of links.get(root) ?? []) {
          if (seen.has(to) || primary.has(to) || secondary.has(to)) continue;
          seen.add(to);
          walk.push(to);
        }
      }
    }
  }
  const hazard = [...primary.keys()].flatMap(root => named.get(root) ?? []).filter(hazardous)
    .sort((a, b) => b.acPeak + Math.abs(b.dc) - a.acPeak - Math.abs(a.dc))[0];

  function label(root: string): string {
    const nets = g.nodeNets.get(root);
    if (nets?.length) return nets.join("/");
    const pins = (g.nodePorts.get(root) ?? []).slice(0, 3).map(sp => `${g.compById.get(sp.source_component_id)?.name ?? "?"}.${sp.name ?? `pin${sp.pin_number ?? "?"}`}`);
    return pins.length ? pins.join("/") : "unconnected copper";
  }
  const accessible = new Set(hardware.map(h => h.root));
  const railsOf = new Map<string, Rail[]>();
  function rails(root: string): Rail[] {
    let list = railsOf.get(root);
    if (list) return list;
    list = named.get(root) ?? inherited.get(root) ?? [];
    if (!named.has(root) && !list.some(v => v.transfer === Transfer.Direct || v.transfer === Transfer.Reactive) && sides.get(root) === "primary" && hazard) {
      list = [{ ...hazard, name: `${label(root)} (primary side, as ${hazard.name})`, assumed: "primary" }, ...list];
    }
    // The diode may block or the divider may pull down. Keep the 0 V case
    // against other high rails as well as testing the open-circuit peak.
    if (list.every(v => v.transfer === Transfer.Resistive || (v.transfer === Transfer.Rectified && !v.acPeak))) {
      list = [...list, { name: accessible.has(root) ? root : label(root), dc: 0, acPeak: 0, assumed: "low" }];
    }
    railsOf.set(root, list);
    return list;
  }
  // Copper of no known voltage is low-voltage copper at 0 V against a hazardous rail; two such
  // nodes are not compared. A node only the primary side reaches is held off the secondary side.
  const secondaryOf = (root: string) => accessible.has(root) || secondary.has(root) || sides.get(root) === "secondary";
  function compared(u: Rail, a: string, v: Rail, b: string): boolean {
    if (u.assumed === "primary") return secondaryOf(b) && v.assumed !== "primary";
    if (v.assumed === "primary") return secondaryOf(a);
    return !(u.assumed && v.assumed);
  }

  // Sweep by left edge per layer. Only keep the tightest gap for each
  // electrical pair on that layer, independent of route segmentation.
  const swept = [...conductors, ...hardware].map(c => ({ ...c, left: c.core.box.xmin - c.radius, right: c.core.box.xmax + c.radius }));
  swept.sort((a, b) => a.layer.localeCompare(b.layer) || a.left - b.left);
  // Copper the netlist places on no node (a pad with no port, a trace whose net is not named on
  // the board) is the node of whatever copper it touches: one conductor, not a 0 V neighbour.
  const node = (root: string) => root.startsWith("n:") || root.startsWith("p:");
  const alias = new Map<string, string>();
  for (let i = 0; i < swept.length; i++) {
    for (let j = i + 1; j < swept.length && swept[j].layer === swept[i].layer && swept[j].left <= swept[i].right; j++) {
      const [a, b] = [swept[i], swept[j]];
      if (a.root === b.root || node(a.root) === node(b.root) || accessible.has(a.root) || accessible.has(b.root) || copperGap(a, b, 0) > 0) continue;
      const [loose, held] = node(a.root) ? [b.root, a.root] : [a.root, b.root];
      if (!alias.has(loose)) alias.set(loose, held);
    }
  }
  const copper = swept.map(c => alias.has(c.root) ? { ...c, root: alias.get(c.root)! } : c);
  const worst = new Map<string, ErcDiagnostic & { requiredClearanceMm: number; clearanceMm: number }>();
  for (let i = 0; i < copper.length; i++) {
    const a = copper[i], limit = minimum(high - low, a.layer, opts);
    for (let j = i + 1; j < copper.length; j++) {
      const b = copper[j];
      if (b.layer !== a.layer || b.left > a.right + limit) break;
      if (a.root === b.root) continue;
      const pairs = rails(a.root).flatMap(u => rails(b.root).filter(v => compared(u, a.root, v, b.root) && peakDifference(u, v) > HIGH_VOLTAGE).map(v => [u, v]));
      if (!pairs.length && !barrier) continue;
      const gap = copperGap(a, b, limit);
      if (barrier && gap === 0 && !accessible.has(a.root) && !accessible.has(b.root)) link(a.root, b.root, `${a.id} touching ${b.id} on ${a.layer}`);
      if (gap >= limit) continue;
      for (const [u, v] of pairs) {
        const peak = peakDifference(u, v);
        const required = minimum(peak, a.layer, opts);
        if (gap + 1e-12 >= required) continue; // floating point at exact equality
        const key = JSON.stringify([a.layer, ...[a.root, b.root].sort()]);
        // A divider's open-circuit peak is only an estimate within the circuit.
        // Require full clearance to accessible metal and across isolation.
        const uncertain = (u.transfer === Transfer.Resistive || v.transfer === Transfer.Resistive)
          && !secondaryOf(a.root) && !secondaryOf(b.root);
        const severity = uncertain ? "warning" : "error";
        const old = worst.get(key);
        if (old && (old.severity === severity ? old.requiredClearanceMm - old.clearanceMm >= required - gap : old.severity === "error")) continue;
        const why = [u, v].map(r => r.assumed === "low"
          ? accessible.has(r.name) ? ` ${r.name} is taken as accessible metal at 0 V.` : ` ${r.name} has no known voltage, so it is taken as low-voltage copper at 0 V.`
          : r.assumed === "primary" ? ` ${r.name.replace(/ \(.*$/, "")} is reached only from the primary side, so it is taken at ${hazard!.name}'s potential.` : "").join("");
        worst.set(key, {
          code: uncertain ? "ERC_HIGH_VOLTAGE_UNRATED" : "ERC_HIGH_VOLTAGE_CLEARANCE", severity, category: "high-voltage-clearance",
          board, layer: a.layer, nets: [u.name, v.name], features: [a.id, b.id],
          peakVoltageV: peak, clearanceMm: r6(gap), requiredClearanceMm: required,
          message: uncertain ? `${board}: ${u.name} to ${v.name} has ${r6(gap)} mm clearance. The voltage after a resistor is unknown. At full source voltage it would need ${r6(required)} mm.`
            : `${board}: ${u.name} (${a.id}) to ${v.name} (${b.id}) on ${a.layer} has ${r6(gap)} mm clearance at ${r6(peak)} V peak. IPC-2221B Table 6-1 requires ${r6(required)} mm.${why}`,
          fix: uncertain ? "Give the node after the resistor a working voltage or declare the isolation domains." : "Move or reroute the copper to meet the minimum edge-to-edge spacing."
            + ([u, v].some(r => r.assumed && !accessible.has(r.name)) ? " If that copper is not at low voltage, give its net a voltage (the board contract's electrical.netVoltages)." : ""),
        });
      }
    }
  }
  for (const d of worst.values()) (d.severity === "error" ? errors : warnings).push(d);
  warnUnrated();
  if (!barrier) return;

  // Walk from all primary nodes through ordinary components, including
  // unnamed intermediate nodes. A declared isolator only exempts its own
  // port-to-port path. A short on either side still joins the graph.
  const walk = [...primary].map(([root, name]) => ({ root, name, path: [] as string[] }));
  const seen = new Set(primary.keys());
  const reported = new Set<string>();
  for (const { root, name, path } of walk) {
    const target = secondary.get(root);
    if (target) {
      const key = JSON.stringify([root, path]);
      if (reported.has(key)) continue;
      reported.add(key);
      errors.push({
        code: "ERC_ISOLATION_BRIDGE", category: "isolation", severity: "error", board,
        nets: [name, target], features: path,
        component: path.length === 1 && components.has(path[0]) ? path[0] : undefined,
        message: `${board}: ${name} and ${target} cross the isolation barrier via ${path.join(" → ") || "a shared electrical node"}.`,
        fix: "Separate primary and secondary copper and use a rated isolation device across the barrier.",
      });
      continue;
    }
    for (const { to, via } of links.get(root) ?? []) {
      if (seen.has(to)) continue;
      if (!secondary.has(to)) seen.add(to); // retain independent bridges to the same terminal
      walk.push({ root: to, name, path: [...path, via] });
    }
  }
}
