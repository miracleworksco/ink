// A board's connectors as Ink ports (IR.md, Ports): where each pin is, and what the board's own data says it does.
// Nothing is guessed: what the nets and declarations leave open, or can be read two ways, is listed as unsaid.

import { centroid, cross, dot, len, r6, sub, uniqueName, unit, type Pt2, type Vec3 } from "../geom.ts";
import { buildGraph, CONNECTOR_FTYPES, nodeDomain, parseResistanceOhms } from "../erc/board.ts";
import { pinKeys } from "../erc/branch-current.ts";
import { mainsName } from "../erc/voltage.ts";
import { classifyBusNet, classifyNet, pinElectricalRole } from "../erc/nets.ts";
import type { ErcOptions, NetDomain } from "../erc/types.ts";
import { byType, CONNECTOR_ROLES, num, type CircuitJson, type El, type Part, type Port } from "./types.ts";

/** A bus's lines as the catalog's parts name them, however the board's net spells them; I2C's are sda and scl. */
const BUS_NAMES: Record<string, string> = { "can-high": "can-h", "can-low": "can-l", "rs485-high": "rs485-a", "rs485-low": "rs485-b" };

interface Contact { port: string; name: string; label: string; root: string; el: El; at: Vec3 }

export interface BoardWiring {
  /** The `(port ...)` clauses, the `(states ...)` and the facts across ports, for the board's body. */
  clauses: string[];
  /** Pins on a net of which the board's data does not say what it carries. */
  unsaid: string[];
}

/** Whether a wire or a plug goes on a part: a connector, a header, or what the contract calls one. */
export const isConnector = (p: Part, role?: string) => CONNECTOR_FTYPES.has(p.ftype) || CONNECTOR_ROLES.includes(role ?? "");

/** A name as the catalog writes a maker's label: `CAN_L` is can-l. A sign is part of it (`PUL-`, `-12V`), and so is a bar (`~RST`, `RST#`: not-rst). */
export function wireName(label: string): string {
  const barred = /^\s*[~!\/]|[#*]\s*$/.test(label);
  const name = label.toLowerCase().replace(/^[^a-z0-9+.-]+|[^a-z0-9+.-]+$/g, "").replace(/[^a-z0-9+.-]+/g, "-") || "pin";
  return barred ? `not-${name}` : name;
}

/** A pin's name as Ink reads it: bare where it is a word or a whole number, else in quotes. */
const word = (name: string) => (/^([a-z][a-z0-9+.-]*|\d+)(\/([a-z][a-z0-9+.-]*|\d+))?$/.test(name) ? name : `"${name}"`);

/** `(at ...)` of a frame at o with z along out (level or plumb) and x along `x`. */
function frameAt(o: Vec3, out: Vec3, x: Vec3): string {
  const deg = (a: number, b: number) => ((r6((Math.atan2(b, a) * 180) / Math.PI) % 360) + 360) % 360;
  const turn = (a: number) => (a ? ` (rot-z ${num(a)})` : "");
  const move = ` (move ${o.map((v) => num(r6(v))).join(" ")})`;
  if (out[2]) return `(at${out[2] < 0 ? " (rot-x 180)" : ""}${turn(deg(x[0], x[1]))}${move})`;
  // rot-x 90 turns z to -y: x is then a quarter turn on from out, or half a turn from that.
  const back = -out[1] * x[0] + out[0] * x[1] < 0;
  return `(at${back ? " (rot-z 180)" : ""} (rot-x 90)${turn(deg(-out[1], out[0]))}${move})`;
}

/** The rows points stand in, as `(pitch ...)` and `(rows ...)` fill them in order, or null where they are no such grid. */
function grid(ps: Vec3[], out: Vec3): { x: Vec3; how: string } | null {
  if (ps.length === 1) return { x: out[2] ? [1, 0, 0] : [-out[1], out[0], 0], how: "" };
  const mid = centroid(ps);
  for (const far of ps.slice(1)) {
    const d = sub(far, ps[0]);
    if (len(d) < 1e-6) return null;
    const x = unit(d), y = cross(out, x);
    const uv = ps.map((p) => [dot(sub(p, mid), x), dot(sub(p, mid), y)]);
    for (let n = 1; n <= ps.length / 2; n++) {
      if (ps.length % n) continue;
      const cols = ps.length / n;
      for (const byRow of n === 1 ? [true] : [true, false]) {
        const pitch = uv[byRow ? 1 : n][0] - uv[0][0], apart = n > 1 ? uv[byRow ? cols : 1][1] - uv[0][1] : 0;
        if (pitch < 1e-3 || (n > 1 && apart < 1e-3)) continue;
        const fits = uv.every(([u, v], k) => {
          const [i, j] = byRow ? [k % cols, Math.floor(k / cols)] : [Math.floor(k / n), k % n];
          return Math.hypot(u - (i - (cols - 1) / 2) * pitch, v - (j - (n - 1) / 2) * apart) < 2e-3;
        });
        const mm = (v: number) => num(Math.round(v * 1e4) / 1e4);
        if (fits) return { x, how: ` (pitch ${mm(pitch)}mm)${n > 1 ? ` (rows ${n} ${mm(apart)}mm ${byRow ? "row" : "column"}-major)` : ""}` };
      }
    }
  }
  return null;
}

/** Where each pad's contact is at the connector's mouth. */
function contactsAt(pads: Pt2[], q: Port, top: boolean): Vec3[] {
  const o = q.origin, out = q.outward;
  if (out[2]) return pads.map((p) => [p.x, p.y, o[2]]);
  const depth = pads.map((p) => (p.x - o[0]) * out[0] + (p.y - o[1]) * out[1]);
  const at = pads.map((p, i): Vec3 => [p.x - depth[i] * out[0], p.y - depth[i] * out[1], o[2]]);
  // Bent pins of two rows: the row whose pads are nearer the mouth is the one nearer the board, by as much.
  const near = Math.max(...depth), far = Math.min(...depth), mean = (near + far) / 2;
  const on = (d: number) => depth.filter((v) => Math.abs(v - d) < 0.05).length;
  return near - far > 0.5 && on(near) === on(far) && 2 * on(near) === depth.length ? at.map(([x, y, z], i) => [x, y, z + (top ? 1 : -1) * (mean - depth[i])]) : at;
}

/** How deep in the mouth the tips of these upright pins are, all alike, and 0 where they are not in the model: a wire ends on
 * its pin, and goes straight from there to the mouth. */
function depthOf(tips: Vec3[], pads: Pt2[], q: Port): number {
  if (!q.outward[2]) return 0;
  const deep = pads.map((p) => tips.filter((t) => Math.hypot(t[0] - p.x, t[1] - p.y) < 0.3).map((t) => (q.origin[2] - t[2]) * q.outward[2]));
  const at = deep.map((d) => Math.min(...d));
  return at.every((d) => Number.isFinite(d) && d > 1e-3 && Math.abs(d - at[0]) < 0.01) ? r6(at[0]) : 0;
}

/** The ports of the connectors `on`, each with its mouth and the tips of its pins, and what their pins do; `taken` the body's own frame names. */
export function boardWiring(cj: CircuitJson, on: { part: Part; mouth: Port; tips?: Vec3[] }[], opts: ErcOptions, taken: Set<string>): BoardWiring {
  const g = buildGraph(cj);
  const pads = new Map(byType(cj, "pcb_port").map((p) => [`${p.pcb_component_id} ${p.source_port_id}`, p]));
  // A part that is not fitted does nothing, and nothing plugs into it. The records' order says nothing either.
  const unfitted = new Set(byType(cj, "pcb_component").filter((p) => p.do_not_place).map((p) => p.source_component_id));
  const fitted = (id: string) => !g.compById.get(id)?.do_not_place && !unfitted.has(id);
  const byName = (a: string, b: string) => a.localeCompare(b, "en", { numeric: true });
  const parts = [...g.compById].filter(([id]) => fitted(id)).sort(([, a], [, b]) => byName(String(a.name), String(b.name)));
  const ports: { name: string; mouth: Port; part: string; pins: Contact[]; row: Contact[]; rows: ReturnType<typeof grid>; deep: number }[] = [];
  for (const { part, mouth, tips } of on.filter(({ part }) => fitted(part.sourceId ?? "")).sort((a, b) => byName(a.part.name, b.part.name))) {
    const pins = (g.compPortNodes.get(part.sourceId ?? "") ?? [])
      .map((n) => ({ ...n, pad: pads.get(`${part.id} ${n.port.source_port_id}`) }))
      .filter((n) => n.pad)
      .sort((a, b) => (a.port.pin_number ?? 0) - (b.port.pin_number ?? 0) || byName(String(a.port.name), String(b.port.name)));
    if (!pins.length) continue;
    const spots = pins.map((n) => n.pad as unknown as Pt2), deep = depthOf(tips ?? [], spots, mouth);
    const at = contactsAt(spots, mouth, part.layer === "top").map(([x, y, z]): Vec3 => [x, y, r6(z - deep * mouth.outward[2])]);
    const name = uniqueName(wireName(part.name), (s) => taken.has(s), "-");
    taken.add(name);
    const all: Contact[] = [];
    pins.forEach(({ port: el, root }, i) => {
      const label = !el.name || /^pin\d+$/i.test(el.name) ? `${el.pin_number ?? i + 1}` : String(el.name);
      all.push({ port: name, name: uniqueName(wireName(label), (s) => all.some((p) => p.name === s), "-"), label, root, el, at: at[i] });
    });
    // The longest run of its pins that stands in rows. Off it, a shield's or a shell's tab holds the socket down: no wire goes there.
    let row: Contact[] = [], rows: ReturnType<typeof grid> = null;
    for (let n = all.length; n > all.length / 2 && !rows; n--) {
      for (let k = 0; k + n <= all.length && !rows; k++) rows = grid((row = all.slice(k, k + n)).map((c) => c.at), mouth.outward);
    }
    if (!rows) row = [];
    const tab = (c: Contact) => !row.includes(c) && /^(?:SHLD|SHIELD|SHELL|MP|MNT|MOUNT|TAB)_?\d*$/i.test(c.label);
    ports.push({ name, mouth, part: part.name, pins: all.filter((c) => !tab(c)), row, rows, deep });
  }

  // Each net, by what the board's data says of it: its connector pins, and the pins of the parts fitted on it.
  const contacts = ports.flatMap((p) => p.pins);
  const connectors = new Set(on.map(({ part }) => part.sourceId));
  const nets = new Map<string, Contact[]>();
  for (const c of contacts) nets.set(c.root, [...(nets.get(c.root) ?? []), c]);
  const named = (root: string) => g.nodeNets.get(root) ?? [];
  const onBoard = (root: string) => (g.nodePorts.get(root) ?? []).filter((p) => fitted(p.source_component_id) && !connectors.has(p.source_component_id));
  /** The one value all of them agree on. */
  const agreed = <T>(values: T[]): T | undefined => (new Set(values).size === 1 ? values[0] : undefined);
  const domains = new Map<string, NetDomain | null>();
  const domain = (root: string) => {
    if (domains.has(root)) return domains.get(root)!;
    let d = nodeDomain(named(root), opts);
    // A net with no telling name is what its connectors' pins are labelled, as the board's own electrical check has it.
    if (!d || d.role === "signal") {
      const labels = (nets.get(root) ?? []).filter((c) => ["ground", "power"].includes(pinElectricalRole(c.label))).map((c) => classifyNet(c.label)!);
      if (agreed(labels.map((l) => `${l.role} ${l.voltageV}`))) d = labels[0];
    }
    domains.set(root, d);
    return d;
  };
  const ground = (root: string) => domain(root)?.role === "ground";
  const called = (root: string, what: RegExp) => [...named(root), ...(nets.get(root) ?? []).map((c) => c.label)].some((n) => what.test(n));
  const earth = (root: string) => called(root, /^(?:PE|EARTH|PROTECTIVE_?EARTH)$/i);
  /** Whose mains it is, where the board says volts for it: rms. */
  const mains = (root: string) => {
    for (const name of [...named(root), ...(nets.get(root) ?? []).map((c) => c.label)]) {
      const m = mainsName(name), rms = opts.netAcRmsV?.[name] ?? m?.rmsV ?? (m ? opts.mainsRmsV : undefined);
      if (rms !== undefined) return { conductor: m?.conductor, rms };
    }
  };
  const volts = (root: string): number | undefined => {
    const said = [...(g.nodePorts.get(root) ?? []).filter((p) => fitted(p.source_component_id)).map((p) => p.provides_voltage), ...named(root).map((n) => opts.netVoltages?.[n])]
      .filter((v) => Number.isFinite(v)) as number[];
    // A bare VBUS is 5 V only by habit.
    const v = said.length ? agreed(said) : /^(?:USB_)?VBUS$/i.test(domain(root)?.label ?? "") ? undefined : domain(root)?.voltageV;
    return v || undefined;
  };
  const rail = (root: string) => domain(root)?.role === "power" || Boolean(mains(root)) || onBoard(root).some((p) => p.provides_power) || (nets.get(root) ?? []).some((c) => c.el.provides_power);

  const said = new Set<string>();
  const inside = new Map<string, string[]>(ports.map((p) => [p.name, []])), across: string[] = [];
  /** A fact: in the port all its pins are of, by their bare names, else on the part. */
  const fact = (pins: Contact[], write: (pin: (c: Contact) => string) => string) => {
    const one = pins.every((p) => p.port === pins[0].port);
    (one ? inside.get(pins[0].port)! : across).push(write((c) => word(one ? c.name : `${c.port}/${c.name}`)));
  };
  for (const [root, pins] of nets) {
    if (pins.length > 1) fact(pins, (pin) => `(joins ${pins.map(pin).join(" ")})`);
    if (ground(root) || earth(root)) said.add(root);
    if (earth(root)) for (const c of pins) fact([c], (pin) => `(earth ${pin(c)})`);
  }

  // What a rail's current comes back by: the ground its connector's pins declare, else the only ground that a chip fed
  // by the rail stands on. Earth is no return, and a ground nothing on the rail uses is not shown to be one.
  const returnOf = (root: string, from: Contact[]): [Contact, Contact] | undefined => {
    const grounds = [...nets].filter(([r]) => ground(r) && !earth(r) && !called(r, /^(?:FG|SHIELD|SHLD|CHASSIS(?:_?GND)?)$/i));
    const declared = grounds.filter(([, pins]) => pins.some((p) => (p.el.provides_ground || p.el.requires_ground) && from.some((c) => c.port === p.port)));
    const chips = onBoard(root).filter((p) => g.compById.get(p.source_component_id)?.ftype === "simple_chip").map((p) => p.source_component_id);
    const used = declared.length ? declared : grounds.filter(([r]) => onBoard(r).some((p) => chips.includes(p.source_component_id)));
    if (used.length !== 1) return undefined;
    const pins = used[0][1];
    for (const c of from) {
      const near = pins.find((p) => p.port === c.port);
      if (near) return [c, near];
    }
    return [from[0], pins[0]];
  };
  const supply = (what: "takes" | "gives", root: string, from: Contact[], more = ""): Contact[] | undefined => {
    const ac = mains(root);
    let pair: Contact[] | undefined, v: number | undefined;
    if (ac) {
      const others = (which: string) => ports.find((p) => p.name === from[0].port)!.pins.filter((c) => mains(c.root)?.conductor === which);
      const [line, neutral] = [others("line"), others("neutral")];
      if (ac.conductor !== "line" || line.length !== 1 || neutral.length !== 1) return undefined;
      pair = [line[0], neutral[0]];
      v = agreed(pair.map((c) => mains(c.root)!.rms));
    } else {
      pair = returnOf(root, from);
      v = volts(root);
    }
    if (!pair) return undefined;
    for (const c of pair) said.add(c.root);
    // + before -: a negative rail is the - of its pair.
    if (v !== undefined && v < 0) pair = [...pair].reverse();
    const both = pair;
    fact(both, (pin) => `(${what} (${both.map(pin).join(" ")})${v === undefined ? "" : ` ${num(Math.abs(v))}V`}${more}${ac ? " ac" : ""})`);
    return both;
  };

  // A connector's pin that providesPower brings it onto the board, which takes it there. What a part of the board
  // provides, the board gives. One net with both may be either.
  const provided = (root: string) => onBoard(root).some((p) => p.provides_power);
  const entering = [...nets].filter(([root, pins]) => !ground(root) && pins.some((c) => c.el.provides_power));
  const entered = entering.map(([root, pins]) => {
    if (provided(root)) return undefined;
    const from = pins.filter((c) => c.el.provides_power);
    // What the contract says each of these pins draws. A copper budget is no load.
    const draws = from.map((c) => pinKeys(ports.find((p) => p.name === c.port)!.part, c.el).map((k) => opts.pinCurrentsA?.[k]).find((a) => a !== undefined));
    const all = draws.every((a) => a !== undefined) ? r6(draws.reduce((a, b) => a! + b!, 0)!) : 0;
    return supply("takes", root, from, all ? ` ${num(all)}A` : "");
  });
  // Only where all that could feed the board is that one load does what it gives go when that goes.
  const unknown = [...nets.keys()].some((root) => rail(root) && !ground(root) && !said.has(root) && !provided(root));
  const only = entered.length === 1 && !unknown ? entered[0] : undefined;
  for (const [root, pins] of nets) {
    if (ground(root) || said.has(root) || !provided(root) || pins.some((c) => c.el.provides_power)) continue;
    supply("gives", root, pins, only ? ` (when (powered ${only.map((c) => word(`${c.port}/${c.name}`)).join(" ")}))` : "");
  }

  // What stands between two nets: a fuse; a resistor; a transistor that the board says is on or off as it runs.
  const end = (id: string, hint: string) => g.compPortNodes.get(id)?.find(({ port }) => [port.name, ...(port.port_hints ?? [])].some((h) => String(h).toLowerCase() === hint))?.root;
  const pulls = new Map<string, { up: boolean; volts?: number }[]>();
  const states: string[] = [], links: [string, string][] = [];
  for (const [id, sc] of parts) {
    const pair = (a: string, b: string, how: string) => {
      const p = nets.get(a)?.[0], q = nets.get(b)?.[0];
      if (!p || !q || a === b) return false;
      fact([p, q], (pin) => `(joins ${pin(p)} ${pin(q)}${how})`);
      return true;
    };
    if (sc.ftype === "simple_mosfet" || sc.ftype === "simple_transistor") {
      const [a, b] = (sc.ftype === "simple_mosfet" ? ["drain", "source"] : ["collector", "emitter"]).map((h) => end(id, h));
      if (sc.ink_runs === undefined || !a || !b) continue;
      if (sc.ink_runs !== "on" && sc.ink_runs !== "off") throw new Error(`${sc.name}: data-ink-runs must be "on" or "off"`);
      const [as, other] = [sc.ink_runs, sc.ink_runs === "on" ? "off" : "on"].map((s) => word(`${wireName(sc.name)}-${s}`));
      if (pair(a, b, ` (when ${sc.ink_runs === "on" ? as : other})`)) {
        states.push(`  (states ${as} ${other})`);
        links.push([a, b]);
      }
      continue;
    }
    const ends = (g.compPortNodes.get(id) ?? []).map((e) => e.root);
    if (ends.length !== 2) continue;
    const [a, b] = nets.get(ends[0]) && nets.get(ends[1]) && contacts.indexOf(nets.get(ends[1])![0]) < contacts.indexOf(nets.get(ends[0])![0]) ? [ends[1], ends[0]] : ends;
    if (sc.ftype === "simple_fuse") {
      const rated = [sc.current_rating_amps ? ` (hold ${num(sc.current_rating_amps)}A)` : "", sc.voltage_rating_volts ? ` ${num(sc.voltage_rating_volts)}V` : ""].join("");
      if (pair(a, b, ` (opens${rated})`)) links.push([a, b]);
    }
    const ohms = sc.ftype === "simple_resistor" ? parseResistanceOhms(sc) : null;
    if (ohms === null) continue;
    const fixed = [a, b].filter((r) => ground(r) || rail(r));
    if (fixed.length === 1) {
      const line = fixed[0] === a ? b : a;
      pulls.set(line, [...(pulls.get(line) ?? []), { up: !ground(fixed[0]), volts: volts(fixed[0]) }]);
    } else if (!fixed.length) pair(a, b, ` (ohms ${num(ohms)})`);
  }
  // What is known of one end of a fuse or a contact is known of the other through it.
  for (let more = true; more;) {
    more = false;
    for (const [a, b] of links) if (said.has(a) !== said.has(b)) { said.add(a); said.add(b); more = true; }
  }

  // Signals: which way, from the connector's own pin (one that isOutput drives the board, so it is an in there), the pins
  // of the board's parts, or a bus that goes both ways by its name.
  const ways = (p: El) => [p.is_input && "in", p.is_output && "out", p.is_bidirectional && "both"].filter((w): w is string => !!w);
  /** What volts a part works its pin at: its own, or those of the one supply it has. */
  const worksAt = (p: El) => {
    if (Number.isFinite(p.provides_voltage ?? p.requires_voltage)) return (p.provides_voltage ?? p.requires_voltage) as number;
    return agreed((g.compPortNodes.get(p.source_component_id) ?? []).filter((n) => n.port.requires_power).map((n) => volts(n.root)));
  };
  for (const [root, pins] of nets) {
    if (said.has(root) || rail(root)) continue;
    const parts = onBoard(root), telling = parts.filter((p) => ways(p).length);
    const bus = agreed(named(root).map(classifyBusNet).filter((b) => b).map((b) => (b!.kind === "i2c" ? b!.line : BUS_NAMES[`${b!.kind}-${b!.line}`])));
    const outs = telling.filter((p) => p.is_output || p.is_bidirectional);
    // Seen from outside: what the board's parts do with the net. A chip whose pin says nothing might drive it.
    const silent = parts.some((p) => !ways(p).length && g.compById.get(p.source_component_id)?.ftype === "simple_chip");
    const board = bus || telling.some((p) => ways(p).length > 1 || p.is_bidirectional) ? "both" : outs.length ? "out" : telling.length && !silent ? "in" : undefined;
    const theirs = pins.map((c) => ways(c.el).map((w) => (w === "in" ? "out" : w === "out" ? "in" : w)));
    const way = pins.map((_, i) => (theirs[i].length ? agreed(theirs[i]) : board));
    // Driven from the board and from outside at once, or two readings of one pin.
    const clash = theirs.some((w) => w.length > 1) || (board !== "both" && outs.length > 0 && theirs.some((w) => w[0] === "in"));
    const pull = pulls.get(root) ?? [];
    const open = (p: El) => p.is_using_open_drain || p.is_using_open_collector, up = (p: El) => p.is_using_open_emitter;
    const sinks = outs.length > 0 && outs.every(open), sources = outs.length > 0 && outs.every(up);
    const mixed = !sinks && !sources && outs.some((p) => open(p) || up(p));
    if (clash || mixed || way.some((w) => w === undefined)) continue;
    said.add(root);
    // The high of the line: what the parts that push it or read it work at, and what pulls it up, where all agree.
    const divided = pull.some((q) => q.up) && pull.some((q) => !q.up);
    const highs = [...telling.filter((p) => !open(p)).map(worksAt), ...pull.filter((q) => q.up).map((q) => q.volts)];
    const level = divided ? undefined : agreed(highs);
    const inner = parts.flatMap((p) => [...(p.is_using_internal_pullup ? [true] : []), ...(p.is_using_internal_pulldown ? [false] : [])]);
    const pulled = agreed([...pull.map((q) => q.up), ...inner]);
    const net = agreed(named(root).map(wireName)), name = bus ?? net;
    pins.forEach((c, i) => {
      const more = [
        level ? ` ${num(level)}V` : "", name ? ` ${word(name)}` : "",
        way[i] === "in" ? "" : sinks ? " (sinks)" : sources ? " (sources)" : "",
        way[i] === "out" || pulled === undefined ? "" : pulled ? " (pulled-up)" : " (pulled-down)",
      ].join("");
      fact([c], (pin) => `(signal ${pin(c)} ${way[i]}${more})`);
    });
  }

  const bare = (c: Contact) => c.el.do_not_connect || ((g.nodePorts.get(c.root) ?? []).length === 1 && !g.nodeNets.has(c.root));
  const unsaid = contacts.filter((c) => !said.has(c.root) && !bare(c) && (rail(c.root) || (g.nodePorts.get(c.root) ?? []).some((p) => !connectors.has(p.source_component_id))))
    .map((c) => `${c.port}/${c.name}${g.nodeNets.has(c.root) ? ` (net ${g.nodeNets.get(c.root)!.join(", ")})` : ""}`);
  const clauses = ports.map((p) => {
    const open = p.pins.filter(bare);
    if (open.length) inside.get(p.name)!.push(`(unused ${open.map((c) => word(c.name)).join(" ")})`);
    const { row, rows } = p;
    const x = rows?.x ?? grid([p.pins[0].at], p.mouth.outward)!.x;
    const pin = (c: Contact) => (row.includes(c) ? word(c.name) : `(pin ${word(c.name)} ${frameAt(c.at, p.mouth.outward, x)})`);
    const facts = inside.get(p.name)!.map((f) => `\n    ${f}`).join("");
    return `  (port ${word(p.name)} ${frameAt(centroid((row.length ? row : p.pins).map((c) => c.at)), p.mouth.outward, x)} (pins${p.pins.map((c) => (row.includes(c) ? " " : "\n      ") + pin(c)).join("")})${rows?.how ?? ""}${p.deep ? ` (lead ${num(p.deep)}mm)` : ""}${facts})`;
  });
  return { clauses: [...clauses, ...states, ...across.map((f) => `  ${f}`)], unsaid };
}
