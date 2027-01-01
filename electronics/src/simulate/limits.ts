// What a solved board is held to: each supply, part and copper trace against what it is good
// for. A limit broken is a failure. A current or voltage that nothing gives a limit for is
// "not checked", said with what to pass, and never an ok.

import type { CircuitJson } from "../bridge.ts";
import { buildGraph } from "../erc/board.ts";
import { checkBoardCurrent } from "../erc/board-current.ts";
import { boardCopper } from "../erc/copper.ts";
import type { ErcDiagnostic } from "../erc/types.ts";
import { discreteParts, partNumbers } from "../pinout.ts";
import { resistorSize, type Board, type Port } from "./board.ts";
import { traceCurrents } from "./copper.ts";
import { edgesOf, r3, RESISTOR_MW, type Elem, type ElemOf, type PartLimit, type SimulateResult } from "./model.ts";

/** A part's continuous current, the volts across it (drain to source, collector to emitter, reverse), its gate, its base backwards and its power. */
export interface Rating { mA?: number; volts?: number; gateV?: number; baseV?: number; mW?: number }

// Absolute maximum ratings at 25 °C on a circuit board, steady where the sheet gives it, from the
// makers' datasheets: AOS, onsemi, Diodes, Vishay, Infineon, JSCJ (S8050, S8550), SeCoS (SS8050).
const RATINGS: [RegExp, Rating][] = [
  [/^AO3400/, { mA: 5700, volts: 30, gateV: 12, mW: 1400 }],
  [/^AO3401/, { mA: 4000, volts: 30, gateV: 12, mW: 1400 }],
  [/^AO3402/, { mA: 4000, volts: 30, gateV: 12, mW: 1400 }],
  [/^2N7002K/, { mA: 380, volts: 60, gateV: 20, mW: 420 }],
  [/^2N7002/, { mA: 115, volts: 60, gateV: 20, mW: 200 }],
  [/^BSS138/, { mA: 220, volts: 50, gateV: 20, mW: 360 }],
  [/^BSS84/, { mA: 130, volts: 50, gateV: 20, mW: 360 }],
  [/^SI2302/, { mA: 2600, volts: 20, gateV: 8, mW: 710 }],
  [/^SI2301/, { mA: 2300, volts: 20, gateV: 8, mW: 860 }],
  [/^DMG2302/, { mA: 4200, volts: 20, gateV: 8, mW: 1400 }],
  [/^DMG3415/, { mA: 4000, volts: 20, gateV: 8, mW: 900 }],
  [/^IRLML2502/, { mA: 4200, volts: 20, gateV: 12, mW: 1250 }],
  [/^IRLML6402/, { mA: 3700, volts: 20, gateV: 12, mW: 1300 }],
  [/^MMBT3904/, { mA: 200, volts: 40, baseV: 6, mW: 225 }],
  [/^MMBT3906/, { mA: 200, volts: 40, baseV: 5, mW: 225 }],
  [/^MMBT2222A/, { mA: 600, volts: 40, baseV: 6, mW: 225 }],
  [/^MMBT2222/, { mA: 600, volts: 30, baseV: 5, mW: 225 }],
  [/^MMBT2907A/, { mA: 600, volts: 60, baseV: 5, mW: 225 }],
  [/^BC846/, { mA: 100, volts: 65, baseV: 6, mW: 225 }],
  [/^BC847/, { mA: 100, volts: 45, baseV: 6, mW: 225 }],
  [/^BC856/, { mA: 100, volts: 65, baseV: 5, mW: 225 }],
  [/^BC857/, { mA: 100, volts: 45, baseV: 5, mW: 225 }],
  [/^BC8[45]8/, { mA: 100, volts: 30, baseV: 5, mW: 225 }],
  [/^SS8[05]50/, { mA: 1500, volts: 25, baseV: 5, mW: 300 }],
  [/^S8[05]50/, { mA: 500, volts: 25, baseV: 5, mW: 300 }],
  [/^2N3904/, { mA: 200, volts: 40, baseV: 6, mW: 625 }],
  [/^2N3906/, { mA: 200, volts: 40, baseV: 5, mW: 625 }],
  [/^1N4148/, { mA: 300, volts: 75 }],
  ...[50, 100, 200, 400, 600, 800, 1000].map((volts, i): [RegExp, Rating] => [new RegExp(`^1N400${i + 1}`), { mA: 1000, volts }]),
  ...[20, 30, 40].map((volts, i): [RegExp, Rating] => [new RegExp(`^1N581${7 + i}`), { mA: 1000, volts }]),
  ...[2, 3, 4, 5, 6].map((n): [RegExp, Rating] => [new RegExp(`^SS1${n}(?!\\d)`), { mA: 1000, volts: 10 * n }]),
  ...[2, 3, 4, 5, 6].map((n): [RegExp, Rating] => [new RegExp(`^SS3${n}(?!\\d)`), { mA: 3000, volts: 10 * n }]),
];

/** What a part number is good for, where the table knows it. */
export const ratingOf = (mpn: string | undefined): Rating | undefined => {
  const m = mpn?.trim().toUpperCase();
  return m ? RATINGS.find(([re]) => re.test(m))?.[1] : undefined;
};

/** A zener or a TVS: made to conduct backwards, which the diode model does not. */
const BREAKS_DOWN = /^(?:BZ[TXVG]|MMSZ|MMBZ|DDZ|PZU|TZX|1N(?:47[2-6]|52[2-8]|53[3-8]|59[1-5])\d|(?:1\.5)?SM[ABCDF]J|SMF\d|P[46]KE|P6SMB|P?ESD)/;

/** What a 0 ohm chip jumper carries, by its size (Yageo RC_L, rated current), mA. */
const JUMPER_MA: Record<string, number> = { "0201": 500, "0402": 1000, "0603": 1000, "0805": 2000, "1206": 2000, "1210": 2000, "2010": 2000, "2512": 2000 };

/** A supply that gives (or takes back) no more than this needs no limit: any logic output gives it. */
export const SUPPLY_FLOOR_MA = 1;
/** A part whose limit nobody gave is not asked after below these: the smallest of its kind bears them. */
const PART_FLOOR_MA = 50;
const TRANSISTOR_FLOOR_MW = 200;
const RESISTOR_FLOOR_MW = 50;
const VOLTS_FLOOR = { C: 6.3, D: 20, zener: 2, M: 12, Q: 25, gate: 8, base: 5 };
/** A resistor of no more than this is a way and not a load, unless half the supply's volts are across it. */
const WAY_OHMS = 1;

const list = (xs: string[]) => (xs.length < 2 ? xs.join("") : `${xs.slice(0, -1).join(", ")} and ${xs.at(-1)}`);

/** What was given for one name, in one entry or several. */
export function limitFor(limits: PartLimit[] | undefined, name: string): PartLimit | undefined {
  const own = (limits ?? []).filter((l) => l.name === name);
  return own.length ? Object.assign({}, ...own) : undefined;
}

/** A rating nothing here is held to is refused: one passed over would read as kept. */
export function refuseUnusedRatings(b: Board, supplies: string[], ratings: PartLimit[] = []) {
  const discrete = discreteParts(b.cj);
  const takes = (name: string): ("mA" | "V" | "W")[] => {
    const [, part, end] = /^(.*?)(?:\.(gate|base|in))?$/.exec(name)!;
    if (supplies.includes(part) && (!end || end === "in")) return ["mA"];
    const c = b.comps.get(part);
    if (!c) throw new Error(`rating: no part or supply named ${name}`);
    const polarity = discrete.get(c.source_component_id)?.polarity;
    const kind = c.ftype === "simple_mosfet" || polarity === "n" || polarity === "p" ? "mosfet" : c.ftype === "simple_transistor" || polarity ? "bjt" : c.ftype;
    if (end) return (end === "gate" && kind === "mosfet") || (end === "base" && kind === "bjt") ? ["V"] : [];
    switch (kind) {
      case "mosfet": case "bjt": return ["mA", "V", "W"];
      case "simple_diode": case "simple_led": return ["mA", "V"];
      case "simple_resistor": return c.resistance === 0 ? ["mA"] : ["mA", "W"];
      case "simple_fuse": return ["mA", "V"];
      case "simple_switch": case "simple_push_button": case "simple_inductor": return ["mA"];
      case "simple_capacitor": return ["V"];
      default: return [];
    }
  };
  for (const l of ratings) {
    const can = takes(l.name);
    for (const [unit, x] of [["mA", l.maxCurrentMa], ["V", l.maxVoltageV], ["W", l.maxPowerMw]] as const) {
      if (x === undefined) continue;
      if (!(Number.isFinite(x) && x >= 0)) throw new Error(`rating ${l.name}: give a finite, non-negative number`);
      if (!can.includes(unit)) throw new Error(`rating ${l.name}: ${can.length ? `it is held to ${list(can.map((u) => ({ mA: "a current", V: "a voltage", W: "a power" })[u]))}, not one in ${unit}` : "nothing here is held to a limit of its own (give a supply's, or a part's the current goes through)"}`);
    }
  }
}

export interface Solved {
  cj: CircuitJson; b: Board; active: Elem[]; ratings: PartLimit[];
  /** Parts with no model: no load says what they draw, the load given has no volts, or they are sources that are AC or say none. */
  notSimulated: { name: string; why: "unsaid" | "unpowered" | "source" }[];
  /** Every part with no model, accounted for or not. */
  unmodelled: Set<string>;
  /** Where each supply's and load's ends are on the board (a pin, or anywhere on a net), and the amps it puts in at `plus`. */
  outside: { amps: number; plus: Port | number; minus: Port | number }[];
  vAt(net: number): number;
  /** Amps through an element from its first net to its second (a to b, drain to source, collector to emitter; a supply's, out of its +). */
  currentOf(e: Elem): number;
  /** Amps from the base's net into a BJT. */
  baseOf(e: ElemOf<"Q">): number;
  netNames: string[];
}

/** Everything the solved circuit breaks, and everything nobody gave a limit for. */
export function checkLimits(s: Solved): { failures: string[]; notChecked: string[]; warnings: string[]; copper: SimulateResult["copper"]; shorted: string[] } {
  const { b, active, vAt, currentOf } = s;
  const failures: string[] = [], notChecked: string[] = [], warnings: string[] = [];
  const mA = (e: Elem) => Math.abs(currentOf(e)) * 1e3;
  const given = (name: string) => limitFor(s.ratings, name);

  const shorted = shorts(s);
  failures.push(...shorted.map((x) => x.message));

  // Unknown limits, gathered so ten capacitors on one rail are one line.
  const unknown = new Map<string, { names: string[]; most: number; say(names: string[], most: number): string }>();
  const over = (x: number, limit: number) => x > limit * (1 + 1e-6);
  /** One quantity of one part against its limit, or asked after where it has none and is past `floor`. */
  const hold = (name: string, x: number, limit: number | undefined, floor: number, from: string, says: string, unit: "MA" | "VOLTSV" | "WATTSW") => {
    const shown = { MA: "mA", VOLTSV: "V", WATTSW: "mW" }[unit];
    if (limit !== undefined) { if (over(x, limit)) failures.push(`${name}: ${r3(x)} ${shown}${says}, over the ${limit} ${shown} it is good for (${from})`); return; }
    if (!over(x, floor)) return;
    const u = unknown.get(says + unit) ?? {
      names: [], most: 0,
      say: (names: string[], most: number) => `${list(names)}: ${names.length > 1 ? "up to " : ""}${r3(most)} ${shown}${says}, and nothing says what ${names.length > 1 ? "they are" : "it is"} good for. Give it: ${names.map((n) => `--rating ${n}=${unit}`).join(" ")}`,
    };
    u.names.push(name);
    u.most = Math.max(u.most, x);
    unknown.set(says + unit, u);
  };
  const current = (name: string, x: number, limit: number | undefined, from: string) => hold(name, x, limit, PART_FLOOR_MA, from, " through it", "MA");

  const discrete = discreteParts(s.cj);
  const byPart = Map.groupBy(active.filter((e) => e.kind !== "V" && e.part !== undefined), (e) => e.part!);
  for (const [part, es] of byPart) {
    const user = given(part), c = b.comps.get(part)!;
    const mpn = discrete.get(c.source_component_id)?.mpn ?? partNumbers(c).partNumber;
    const sheet = ratingOf(mpn);
    const from = (own: number | undefined) => (own !== undefined ? "the limit given" : sheet ? `${mpn}'s datasheet` : "its rating on the board");
    for (const e of es) {
      if (e.kind === "M" || e.kind === "Q") {
        // A MOSFET's body diode carries what its channel does not.
        const body = es.find((x) => x.kind === "D"), base = e.kind === "Q" ? Math.abs(s.baseOf(e)) * 1e3 : 0;
        const ma = mA(e) + (body ? mA(body) : 0);
        const v = e.kind === "M" ? Math.abs(vAt(e.d) - vAt(e.s)) : Math.abs(vAt(e.c) - vAt(e.e));
        current(part, Math.max(ma, base), user?.maxCurrentMa ?? sheet?.mA, from(user?.maxCurrentMa));
        hold(part, v, user?.maxVoltageV ?? sheet?.volts, VOLTS_FLOOR[e.kind], from(user?.maxVoltageV), e.kind === "M" ? " from drain to source" : " from collector to emitter", "VOLTSV");
        const heat = ma * v + (e.kind === "Q" ? base * Math.abs(vAt(e.b) - vAt(e.e)) : 0);
        hold(part, heat, user?.maxPowerMw ?? sheet?.mW, TRANSISTOR_FLOOR_MW, from(user?.maxPowerMw), " of heat", "WATTSW");
        const own = given(`${part}.${e.kind === "M" ? "gate" : "base"}`)?.maxVoltageV;
        if (e.kind === "M") hold(`${part}.gate`, Math.abs(vAt(e.g) - vAt(e.s)), own ?? sheet?.gateV, VOLTS_FLOOR.gate, from(own), " from gate to source", "VOLTSV");
        else hold(`${part}.base`, (e.type === "npn" ? 1 : -1) * (vAt(e.e) - vAt(e.b)), own ?? sheet?.baseV, VOLTS_FLOOR.base, from(own), " backwards from emitter to base", "VOLTSV");
      } else if (e.kind === "D" && e.role === "diode") {
        const back = vAt(e.k) - vAt(e.a), user_v = user?.maxVoltageV;
        current(part, mA(e), user?.maxCurrentMa ?? sheet?.mA, from(user?.maxCurrentMa));
        if (BREAKS_DOWN.test((mpn ?? "").toUpperCase()) || /zener|tvs/i.test(b.symbols.get(c.source_component_id) ?? "")) {
          if (user_v === undefined && back > VOLTS_FLOOR.zener) notChecked.push(`${part} is a zener or a TVS, and has ${r3(back)} V backwards across it: nothing says at how many it conducts. Give it: --rating ${part}=VOLTSV`);
          else if (user_v !== undefined && back > 1.01 * user_v) notChecked.push(`${part} conducts backwards at ${user_v} V, and has ${r3(back)}: that is not simulated, so no current or voltage round it is right. Put what it holds its net at as a supply`);
        } else hold(part, back, user_v ?? sheet?.volts, VOLTS_FLOOR.D, from(user_v), " backwards across it", "VOLTSV");
      } else if (e.kind === "R" && e.role !== "resistor") {
        const rated = e.role !== "switch" ? (c.ftype === "simple_fuse" ? c.current_rating_amps : c.max_current_rating) : undefined;
        const limit = user?.maxCurrentMa ?? (Number.isFinite(rated) ? rated * 1e3 : undefined);
        // A coil given as a load is not asked after, as no load is.
        if (e.role !== "load" || limit !== undefined) current(part, mA(e), limit, from(user?.maxCurrentMa));
        const opens = c.ftype === "simple_fuse" ? user?.maxVoltageV ?? (Number.isFinite(c.voltage_rating_volts) ? c.voltage_rating_volts : undefined) : undefined;
        if (opens !== undefined) hold(part, Math.max(Math.abs(vAt(e.a)), Math.abs(vAt(e.b))), opens, 0, from(user?.maxVoltageV), " to break when it opens", "VOLTSV");
      } else if (e.kind === "R") {
        const size = resistorSize(b, c);
        if (e.nominalOhms === 0) current(part, mA(e), user?.maxCurrentMa ?? (size ? JUMPER_MA[size] : undefined), user?.maxCurrentMa !== undefined ? "the limit given" : "a 0 ohm jumper of its size");
        else if (user?.maxCurrentMa !== undefined) current(part, mA(e), user.maxCurrentMa, "the limit given");
        if (e.nominalOhms !== 0) hold(part, Math.abs((vAt(e.a) - vAt(e.b)) * currentOf(e)) * 1e3, user?.maxPowerMw ?? (size ? RESISTOR_MW[size] : undefined), RESISTOR_FLOOR_MW, user?.maxPowerMw !== undefined ? "the limit given" : "its size", " of heat", "WATTSW");
      }
    }
  }
  // Capacitors carry nothing at DC, and bear the volts between their nets.
  const live = new Set(active.flatMap(edgesOf));
  for (const [key, c] of b.comps) {
    if (c.ftype !== "simple_capacitor") continue;
    const [p, n] = b.portsOfComp(c).map((x) => b.net(x));
    if (!live.has(p) || !live.has(n)) continue;
    const user = given(key)?.maxVoltageV;
    hold(key, Math.abs(vAt(p) - vAt(n)), user ?? (Number.isFinite(c.max_voltage_rating) ? c.max_voltage_rating : undefined), VOLTS_FLOOR.C, user !== undefined ? "the limit given" : "its rating on the board", " across it", "VOLTSV");
  }
  for (const u of unknown.values()) notChecked.push(u.say(u.names, u.most));
  for (const { name, end, net } of undriven(s)) notChecked.push(`nothing simulated drives ${name}'s ${end} (${s.netNames[net]}), so its volts are not known: drive it, --supply ${pinOn(b, name, net)}:NEG:VOLTS:MAXMA`);
  for (const { name, why } of s.notSimulated) {
    const c = b.comps.get(name)!;
    notChecked.push(why === "unpowered" ? `${name} is not simulated, and its supply pins have no volts across them: nothing simulated powers it. Put what does as a supply (a regulator's output, --supply U1.VOUT:U1.GND:3.3:MAXMA), or say it is off here, --supply ${name}.PIN:${name}.PIN:0`
      : why === "source" ? `${name} is a source that is AC or says no volts, so it is not simulated: give what it does at DC, --supply ${b.portsOfComp(c).map((p) => p.label).slice(0, 2).join(":")}:VOLTS:MAXMA`
      : `${name} is not simulated, so what it draws is in none of these currents: give it as a load on its own supply pins, --load ${name}.PIN:${name}.PIN:OHMS:${name}`);
  }
  const copper = shorted.length ? { checked: false, note: "not checked: a supply is shorted" } : checkCopper(s, failures, warnings);
  return { failures, notChecked, warnings, copper, shorted: shorted.map((x) => x.supply) };
}

const pinOn = (b: Board, part: string, net: number) => b.portsOfComp(b.comps.get(part)!).find((p) => b.net(p) === net)?.label ?? b.netNames[net];

/** Gates no supply reaches through anything that conducts, and bases none does that a chip or a plug may drive:
 * the solver's leak to ground reads as off. */
function undriven(s: Solved): { name: string; end: "gate" | "base"; net: number }[] {
  const { vAt } = s;
  const driven = new Set(s.active.flatMap((e) => (e.kind === "V" ? [e.p, e.n] : [])));
  const ways: [number, number][] = [];
  for (const e of s.active) {
    if (e.kind === "R") ways.push([e.a, e.b]);
    else if (e.kind === "D" && vAt(e.a) > vAt(e.k)) ways.push([e.a, e.k]);
    else if (e.kind === "M") {
      const n = e.type === "n" ? 1 : -1;
      if (n * (vAt(e.g) - Math[n > 0 ? "min" : "max"](vAt(e.s), vAt(e.d)) - e.vto) > 0) ways.push([e.d, e.s]);
    } else if (e.kind === "Q") {
      const n = e.type === "npn" ? 1 : -1;
      if (n * (vAt(e.b) - vAt(e.e)) > 0.4) ways.push([e.c, e.e], [e.b, e.e]);
    }
  }
  for (let grew = true; grew;) {
    grew = false;
    for (const [a, z] of ways) if (driven.has(a) !== driven.has(z)) { driven.add(a); driven.add(z); grew = true; }
  }
  // A base left open is off, unless what is off the board or not simulated may drive it.
  const maybe = new Set<number>();
  for (const [name, c] of s.b.comps) {
    if (["simple_pin_header", "simple_connector"].includes(c.ftype) || s.unmodelled.has(name)) for (const p of s.b.portsOfComp(c)) maybe.add(s.b.net(p));
  }
  for (let grew = true; grew;) {
    grew = false;
    for (const [a, z] of ways) if (!driven.has(a) && maybe.has(a) !== maybe.has(z)) { maybe.add(a); maybe.add(z); grew = true; }
  }
  return s.active.flatMap((e): { name: string; end: "gate" | "base"; net: number }[] =>
    e.kind === "M" && !driven.has(e.g) ? [{ name: e.name, end: "gate", net: e.g }]
    : e.kind === "Q" && !driven.has(e.b) && maybe.has(e.b) ? [{ name: e.name, end: "base", net: e.b }] : []);
}

/** Supplies whose current runs from + to - with no load in its way: through switches, wires and parts alone. */
function shorts(s: Solved): { supply: string; message: string }[] {
  const out: { supply: string; message: string }[] = [];
  for (const v of s.active) {
    if (v.kind !== "V") continue;
    const i = s.currentOf(v);
    // Only a supply that gives current: one that another feeds backwards is told of by the other.
    if (!(i * v.volts > 0) || Math.abs(i) * 1e3 < PART_FLOOR_MA) continue;
    const [from, to] = i > 0 ? [v.p, v.n] : [v.n, v.p];
    const ways = new Map<number, { to: number; e: Elem }[]>();
    const way = (e: Elem, a: number, z: number, amps: number) => {
      // A way that takes a twentieth of the supply's current is one of the ways it is lost.
      if (Math.abs(amps) < Math.max(Math.abs(i) / 20, PART_FLOOR_MA / 1e3)) return;
      const [x, y] = amps > 0 ? [a, z] : [z, a];
      ways.set(x, [...(ways.get(x) ?? []), { to: y, e }]);
    };
    for (const e of s.active) {
      if (e === v || (e.kind === "D" && e.role === "led") || (e.kind === "R" && (e.role === "load" || (e.role === "resistor" && ((e.nominalOhms ?? e.ohms) > WAY_OHMS || (e.nominalOhms !== 0 && Math.abs(s.currentOf(e)) * e.ohms > Math.abs(v.volts) / 2)))))) continue;
      if (e.kind === "Q") { way(e, e.c, e.e, s.currentOf(e)); way(e, e.b, e.e, s.baseOf(e)); }
      else if (e.kind === "M") way(e, e.d, e.s, s.currentOf(e));
      else if (e.kind === "V") way(e, e.n, e.p, s.currentOf(e));
      else { const [a, z] = edgesOf(e); way(e, a, z, s.currentOf(e)); }
    }
    const came = new Map<number, { at: number; e: Elem } | null>([[from, null]]);
    const queue = [from];
    for (const at of queue) for (const w of ways.get(at) ?? []) if (!came.has(w.to)) { came.set(w.to, { at, e: w.e }); queue.push(w.to); }
    if (!came.has(to)) continue;
    const through: Elem[] = [];
    for (let at = came.get(to); at; at = came.get(at.at)) through.unshift(at.e);
    // One supply filling another is a charger until it is a fight.
    if (through.some((e) => e.kind === "V") && Math.abs(v.volts / i) > WAY_OHMS) continue;
    const names = [...new Set(through.map((e) => e.part ?? e.name))];
    const coils = names.filter((n) => s.b.comps.get(n)?.ftype === "simple_inductor");
    const coil = coils.length ? `. ${list(coils)} counts as a wire: if it is a coil, give what its winding measures, ${coils.map((n) => `--load ${s.b.portsOfComp(s.b.comps.get(n)!).map((p) => p.label).slice(0, 2).join(":")}:OHMS:${n}`).join(" ")}` : "";
    out.push({ supply: v.name, message: `supply ${v.name} is shorted: ${r3(Math.abs(i) * 1e3)} mA from ${s.netNames[from]} to ${s.netNames[to]} ${names.length ? `through ${list(names)}, with no load in the way` : "with nothing in the way"}${coil}` });
  }
  return out;
}

/** The board's routed copper, held by the ERC's own ampacity rules to the current solved in each trace. */
function checkCopper(s: Solved, failures: string[], warnings: string[]): SimulateResult["copper"] {
  if (!s.cj.some((e) => e.type === "pcb_trace" && (e.route?.length ?? 0) > 1)) {
    return { checked: false, note: "not checked: this board has no routed copper. Simulate the .circuit.json that build writes" };
  }
  const { b } = s;
  // The amps each part, and each supply's and load's pin, puts into each net.
  const byPart = new Map<number, Map<string, number>>(), byPin = new Map<number, Map<string, number>>();
  const through = new Map<number, number>(), open = new Set<number>();
  const into = (net: number, amps: number) => through.set(net, (through.get(net) ?? 0) + Math.abs(amps) / 2);
  const put = (m: Map<number, Map<string, number>>, net: number, who: string, amps: number) => {
    const at = m.get(net) ?? new Map<string, number>();
    m.set(net, at.set(who, (at.get(who) ?? 0) + amps));
    into(net, amps);
  };
  // A switch's poles are apart: each contact is between two pins of its own, which their net names.
  for (const e of s.active) {
    if (e.kind === "V" || e.part === undefined || (e.kind === "R" && e.role === "load")) continue;
    const amps = s.currentOf(e);
    if (e.kind === "Q") {
      const base = s.baseOf(e);
      put(byPart, e.c, e.part, -amps); put(byPart, e.b, e.part, -base); put(byPart, e.e, e.part, amps + base);
    } else {
      const [x, y] = e.kind === "M" ? [e.d, e.s] : edgesOf(e);
      put(byPart, x, e.pins?.[0] ?? e.part, -amps); put(byPart, y, e.pins?.[1] ?? e.part, amps);
    }
  }
  for (const o of s.outside) {
    for (const [end, amps] of [[o.plus, o.amps], [o.minus, -o.amps]] as const) {
      if (typeof end !== "number") put(byPin, b.net(end), end.id, amps);
      else { into(end, amps); if (Math.abs(amps) * 1e3 > PART_FLOOR_MA) open.add(end); }
    }
  }
  const g = buildGraph(s.cj);
  // The budget is what was solved, not what the board declares.
  for (const [id, n] of g.netById) g.netById.set(id, { ...n, continuous_current_a: undefined, current_a: undefined });
  // Pins a part ties together inside: copper may come in at one and go on from the other.
  const inside: string[][] = s.cj.flatMap((e) => (e.type === "source_component_internal_connection" ? [e.source_port_ids ?? []]
    : e.type === "source_component" && Array.isArray(e.internally_connected_source_port_ids) ? e.internally_connected_source_port_ids.filter(Array.isArray) : []));
  const roots = new Map(), byRoot = Map.groupBy(boardCopper(s.cj, g, roots), (c) => c.root);
  const solved = new Map<string, number>();
  const held: number[] = [], unnamed: string[] = [], unjoined: string[] = [];
  for (const [net, amps] of through) {
    const ports = b.netPorts[net];
    if (ports.length < 2 || amps * 1e3 < PART_FLOOR_MA) continue;
    if (open.has(net)) { unnamed.push(b.netNames[net]); continue; }
    const pins: { port: string; amps: number; joined?: string }[] = [...(byPin.get(net) ?? [])].map(([port, x]) => ({ port, amps: x }));
    // A part's pins on one net are one lead to it: a switch's two tied pins, a transistor's three drain pins.
    for (const [who, x] of byPart.get(net) ?? []) {
      const own = ports.filter((p) => p.id === who || b.keyById.get(p.comp.source_component_id) === who);
      own.forEach((p, i) => pins.push({ port: p.id, amps: i ? 0 : x, ...(i ? { joined: own[0].id } : {}) }));
    }
    for (const tied of inside) {
      const own = tied.filter((id) => ports.some((p) => p.id === id));
      own.slice(1).forEach((port) => pins.push({ port, amps: 0, joined: own[0] }));
    }
    const root = g.uf.find(`p:${ports[0].id}`);
    const most = traceCurrents(s.cj, byRoot.get(root) ?? [], pins);
    if (!most) { unjoined.push(b.netNames[net]); continue; }
    for (const [node, x] of most) solved.set(node, x);
    held.push(net);
    const id = `solved ${net}`;
    g.netById.set(id, { type: "source_net", source_net_id: id, name: b.netNames[net], continuous_current_a: r3(amps) });
    g.uf.union(root, `n:${id}`);
    if (!g.nodeNets.has(root)) g.nodeNets.set(root, [b.netNames[net]]);
  }
  const cj = s.cj.map((e) => (e.type === "pcb_board" ? { ...e, net_currents_a: undefined } : e));
  const errs: ErcDiagnostic[] = [], warns: ErcDiagnostic[] = [];
  if (held.length) checkBoardCurrent(cj, g, "board", {}, errs, warns, [...byRoot.values()].flat(), roots, solved);
  const said = (d: ErcDiagnostic) => `copper: ${d.message.replace(/^board: /, "")} ${d.fix ?? ""}`.trim();
  // What a trace or a via carries is solved. A plated hole and a pour's neck are asked at all their net carries.
  const known = (d: ErcDiagnostic) => d.code.startsWith("ERC_TRACE_") || (d.code.startsWith("ERC_VIA_") && !!d.features?.every((id) => solved.has(id)));
  failures.push(...errs.filter(known).map(said));
  warnings.push(...warns.filter(known).map(said), ...[...errs, ...warns].filter((d) => !known(d)).map((d) => `${said(d)} That is if all its net's current goes through it`));
  const not = [
    ...(unnamed.length ? [`${list(unnamed)} (name the pins its supplies and loads are at, J1.pin1, in place of the net)`] : []),
    ...(unjoined.length ? [`${list(unjoined)} (its copper does not join every pin that carries current)`] : []),
  ];
  return { checked: !not.length, note: not.length ? `not checked: ${not.join("; ")}` : `each trace and via is held to the current solved in it; no net under ${PART_FLOOR_MA} mA is asked after` };
}
