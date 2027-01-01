// Which supplier part the lookup takes when a board writes no supplier number. tscircuit's parts engine lists a part by
// size, value and colour alone: it put another maker's LED, out of stock and with its pins the other way round, in place
// of the one a board named. Here a part named is that part or none, an LED is never chosen for its drawer, and what the
// lookup cannot settle it lists.
import type { El } from "./bridge/types.ts";
import { isAcVoltageSource, parseVolts } from "./circuit.ts";
import type { ElectricalOptions } from "./erc/types.ts";
import { isolationSide, potential } from "./erc/voltage.ts";

export type End = "anode" | "cathode";
type Port = { port_hints?: string[]; pin_number?: number; name?: string };
const PLUS = ["anode", "a", "pos", "positive", "+"], MINUS = ["cathode", "k", "c", "neg", "negative", "-"];
/** The end a pin's names say it is; "both" where they contradict each other. */
export function pinEnd(port: Port | undefined): End | "both" | undefined {
  const names = [port?.name, ...(port?.port_hints ?? [])].map((h) => String(h ?? "").trim().replace(/^_+/, "").toLowerCase());
  const [plus, minus] = [PLUS, MINUS].map((ends) => names.some((h) => ends.includes(h)));
  return plus && minus ? "both" : plus ? "anode" : minus ? "cathode" : undefined;
}
/** The end a two-ended part's pin 1 is, where its pins say so and neither contradicts it. */
export function pin1End(ports: Port[]): End | undefined {
  /** What every pin of that number says, together. */
  const numbered = (n: number) => {
    const exact = ports.filter((p) => p.pin_number === n), pins = exact.length ? exact : ports.filter((p) => p.pin_number === undefined && [p.name, ...(p.port_hints ?? [])].some((h) => new RegExp(`^(pin)?${n}$`, "i").test(h ?? "")));
    return pinEnd({ port_hints: pins.flatMap((p) => [p.name ?? "", ...(p.port_hints ?? [])]) });
  };
  const one = numbered(1), two = numbered(2);
  return one === undefined || one === "both" || two === "both" || two === one ? undefined : one;
}

type Engine = { findPart: (ask: any) => Promise<any>; fetchPartCircuitJson?: (ask: { supplierPartNumber: string }) => Promise<El[] | undefined> };
type Fetch = (url: string) => Promise<{ ok: boolean; json: () => Promise<any> }>;
const FOUND = 20, SHOWN = 5;
const JLC = "https://jlcsearch.tscircuit.com";
const NAME_IT = 'supplierPartNumbers={{ jlcpcb: ["C..."] }}';

/** A maker's number, however it is spaced or cased. Everything else is part of it: EL817(B)-F is neither EL817(C)-F nor EL817-F. */
const plain = (mpn: unknown) => String(mpn ?? "").replace(/\s+/g, "").toUpperCase();
/** A package that its name alone settles, as a footprint's name and as JLCPCB's: "sot23_5" and "SOT-23-5". Undefined for any other, which proves nothing. */
const drawnAs = (footprint: unknown) => /^(?:led|diode|res|cap)?(\d{4}|sot\d+(?:_\d+)?|sod\d+[a-z]*|sm[abc])(?:_|$)/.exec(String(footprint ?? "").toLowerCase())?.[1].replace("_", "");
const soldAs = (pack: unknown) => /^(\d{4}|SOT-?\d+(?:-\d+)?|SOD-?\d+[A-Z]*|SM[ABC])$/.exec(String(pack ?? "").toUpperCase())?.[1].replace(/-/g, "").toLowerCase();

const show = (cs: El[]) => cs.slice(0, SHOWN).map((c) => `C${c.lcsc} (${c.package}, ${c.stock} in stock)`).join(", ");
/** The one part of that name, sold in the package drawn, among those a search found; or why there is none. */
function exactly(named: string, footprint: unknown, found: El[]): string {
  const same = found.filter((c) => plain(c.mfr) === plain(named)), drawn = drawnAs(footprint);
  if (!same.length) throw new Error(`none of the ${found.length} parts JLCPCB's search gives for ${named} has exactly that name${found.length ? `: the nearest are ${found.slice(0, 3).map((c) => `${c.mfr} (C${c.lcsc})`).join(", ")}` : ""}. Name the one to order: ${NAME_IT}`);
  const fits = same.filter((c) => drawn && soldAs(c.package) === drawn);
  if (fits.length === 1) return `C${fits[0].lcsc}`;
  throw new Error(`JLCPCB sells ${named} as ${show(fits.length ? fits : same)}${fits.length ? "" : `, and nothing says that is the ${typeof footprint === "string" ? footprint : "footprint"} this board draws`}. Name the one to order: ${NAME_IT}`);
}

/** What a node of the board carries: AC, the DC volts said of it (every one of them), or nothing known. */
type Node = "ac" | number[];
/** The nodes a component's pins are on, and whether any net of its board is AC. */
export interface Nodes { pins: Node[]; ac: boolean }
/** What a board says of a part it does not name: what its author wrote on it, and what it is across. */
export interface Stated { props: Record<string, unknown>; across?: Nodes }

/** By the rules ERC judges copper by: net names, what the board's contract says of them, and what the pins on them provide. */
export function nodesOf(db: El[], component: string, said: Partial<ElectricalOptions> = {}): Nodes {
  const sources = new Set(db.filter((e) => e.type === "source_component" && isAcVoltageSource(e)).map((e) => e.source_component_id));
  const node = (key: string | undefined, own: El[]): Node => {
    const on = key ? db.filter((e) => e.subcircuit_connectivity_map_key === key) : own, dc: number[] = [];
    for (const e of on) {
      if (e.type === "source_port") {
        if (sources.has(e.source_component_id)) return "ac";
        if (typeof e.provides_voltage === "number") dc.push(e.provides_voltage);
      } else if (e.type === "source_net") {
        // What its name says and what the contract says are both kept: where they differ, the worse is the one to stand.
        const name = String(e.name ?? ""), read = [potential(name, {}), potential(name, said)].filter((v) => v !== undefined);
        if (read.some((v) => v.acPeak) || isolationSide(name, said.isolationDomains?.[name] ?? e.isolation_domain) === "primary") return "ac";
        dc.push(...read.map((v) => v.dc));
      }
    }
    return dc;
  };
  const keys = new Set(db.filter((e) => e.type === "source_net" || (e.type === "source_port" && sources.has(e.source_component_id))).map((e) => e.subcircuit_connectivity_map_key));
  const loose = db.filter((e) => e.type === "source_net" && !e.subcircuit_connectivity_map_key);
  return { pins: db.filter((e) => e.type === "source_port" && e.source_component_id === component).map((p) => node(p.subcircuit_connectivity_map_key, [p])), ac: sources.size > 0 || [...keys].some((k) => k && node(k, []) === "ac") || loose.some((e) => node(undefined, [e]) === "ac") };
}
/** The most volts DC a part can be across, by the worst pair of what is said of its two ends; undefined unless both are said. */
function worst(across: Nodes | undefined): number | undefined {
  const [a, b, more] = across?.pins ?? [];
  if (more !== undefined || !Array.isArray(a) || !Array.isArray(b) || !a.length || !b.length) return undefined;
  return Math.max(...a.flatMap((x) => b.map((y) => Math.abs(x - y))));
}

const share = (v: unknown) => { const m = /^±?\s*([\d.]+)\s*%$/.exec(String(v)); return typeof v === "number" ? v : m ? Number(m[1]) / 100 : NaN; };
const watts = (v: unknown) => { const m = /^([\d.]+)(?:\/([\d.]+))?\s*(m?)W$/i.exec(String(v).trim()); return typeof v === "number" ? v : m ? Number(m[1]) / Number(m[2] ?? 1) / (m[3] ? 1000 : 1) : NaN; };
const volts = (v: unknown) => parseVolts(v) ?? NaN;
/** A listed part's figures, from the words JLCPCB prints: its own number columns read "1/4W" as 1 and a momentary overload as the voltage. NaN where it does not say. */
function figures(row: El) {
  let says: Record<string, unknown> = {};
  try { says = JSON.parse(row.attributes ?? "{}"); } catch { /* says nothing */ }
  const rated = [says["Voltage Rated"], says["Voltage Rating"], says["Voltage-Supply(Max)"]].filter((v) => v !== undefined && v !== "-").map(volts);
  return { tolerance: share(says.Tolerance), power: watts(says["Power(Watts)"]), volts: rated.length ? Math.min(...rated) : NaN, dielectric: String(says["Temperature Coefficient"] ?? "").toUpperCase() };
}
/** What a board can state of a resistor or capacitor, by the names it goes by. */
const STATES = { tolerance: { names: ["tolerance"], read: share }, power: { names: ["powerRating", "power", "maxPower"], read: watts }, volts: { names: ["maxVoltageRating", "voltageRating", "voltage"], read: volts },
  dielectric: { names: ["dielectric", "temperatureCoefficient"], read: (v: unknown) => String(v).toUpperCase() } } as const;
const round = (v: number) => +v.toPrecision(3);

type List = (kind: string, params: Record<string, unknown>) => Promise<El[]>;
/** A resistor, ceramic capacitor or header with no name: one that meets all the board states and is surely fit for where it stands, or why none is chosen. */
async function byValue(part: El, footprint: unknown, { props, across }: Stated, list: List): Promise<{ jlcpcb: string[]; ink_picked?: string }> {
  const kind = part.ftype === "simple_resistor" ? "resistor" : part.ftype === "simple_capacitor" ? "capacitor" : "header", size = drawnAs(footprint);
  if (kind === "header") {
    const pitch = parseFloat(String(props.pitch ?? part.pitch ?? 2.54)), rows = props.doubleRow ? 2 : 1, gender = props.gender ?? "male", bent = Boolean(props.rightAngle);
    const fits = (await list("headers", { pitch, num_pins: part.pin_count, gender })).filter((r) => r.stock > 0 && r.num_rows === rows && r.is_right_angle === bent && r.gender === gender && !/surface|paste/i.test(r.mounting_style ?? ""));
    const what = `${part.pin_count}-pin ${pitch} mm ${gender} ${bent ? "right-angle" : "straight"} header${rows === 2 ? ", two rows" : ""}`;
    if (!fits.length) throw new Error(`JLCPCB lists no ${what} in stock. Name the one to order: ${NAME_IT}`);
    return { jlcpcb: fits.slice(0, 3).map((r) => `C${r.lcsc}`), ink_picked: `C${fits[0].lcsc} (${fits[0].mfr}) picked as a ${what}` };
  }
  const none = (why: string) => new Error(`${why}, so none is chosen. Name the one to order: ${NAME_IT}`);
  if (!size || !/^\d{4}$/.test(size)) throw none("nothing says what size it is");
  // Said twice, by two names, the stricter is meant.
  const said: { tolerance?: number; power?: number; volts?: number; dielectric?: string } = {};
  for (const [what, { names, read }] of Object.entries(STATES)) {
    const all = names.filter((n) => props[n] !== undefined).map((n) => ({ n, v: read(props[n]) })), unread = all.find(({ v }) => Number.isNaN(v));
    if (unread) throw none(`its ${unread.n} ${JSON.stringify(props[unread.n])} is not one that can be compared`);
    if (!all.length) continue;
    const values = all.map(({ v }) => v);
    if (what === "dielectric" && new Set(values).size > 1) throw none(`its dielectric is said to be ${values.join(" and ")}`);
    (said as Record<string, unknown>)[what] = what === "dielectric" ? values[0] : what === "tolerance" ? Math.min(...values as number[]) : Math.max(...values as number[]);
  }
  const dc = worst(across), ohms = part.resistance;
  if (across?.pins.includes("ac") || (across?.ac && dc === undefined)) throw none(`${across.pins.includes("ac") ? "it is on AC or a primary side" : "the board has AC, and nothing says what this is across"}. What rating and safety class it needs depend on what it does there`);
  if (kind === "resistor" && !ohms && dc) throw none(`it is a 0 Ω link across ${round(dc)} V`);
  // A ceramic at twice the volts it holds: that is room in its rating, not a promise of the capacitance it keeps there.
  const need = { volts: Math.max(said.volts ?? 0, kind === "capacitor" ? 2 * (dc ?? 0) : dc ?? 0), power: said.power ?? 0 };
  const spent = (tolerance: number) => (kind === "resistor" && dc ? dc * dc / (ohms * (1 - tolerance)) : 0);
  const rows = (await list(`${kind}s`, kind === "resistor" ? { resistance: ohms, package: size } : { capacitance: part.capacitance, package: size }))
    .filter((r) => r.stock > 0 && soldAs(r.package) === size && (kind === "resistor" ? !r.is_multi_resistor_chip && !r.is_potentiometer : r.capacitor_type === "ceramic" && !r.is_polarized)).map((row) => ({ row, has: figures(row) }))
    .filter(({ has }) => (said.tolerance === undefined || has.tolerance <= said.tolerance + 1e-9) && (said.dielectric === undefined || has.dielectric === said.dielectric));
  const fits = rows.filter(({ has }) => (!need.volts || has.volts >= need.volts) && (kind === "capacitor" || !(need.power || dc) || has.power >= Math.max(need.power, spent(has.tolerance)))).map(({ row }) => row).sort((a, b) => Number(b.is_basic ?? 0) - Number(a.is_basic ?? 0));
  const shown = rows.slice(0, SHOWN).map(({ row, has }) => `C${row.lcsc} (${[row.mfr, kind === "resistor" && has.power ? `${round(has.power)} W` : "", has.volts ? `${has.volts} V` : "", kind === "capacitor" ? has.dielectric : ""].filter(Boolean).join(", ")})`);
  const which = shown.length ? ` JLCPCB has in stock: ${shown.join(", ")}.` : "";
  if (kind === "capacitor" && dc === undefined) throw new Error(`nothing says what volts it is across, so none is chosen: look for a rating of at least twice them.${which} Name the one to order: ${NAME_IT}`);
  if (!fits.length) {
    const asks = [said.tolerance !== undefined ? `within ${round(said.tolerance * 100)}%` : "", said.dielectric ?? "", need.volts ? `rated ${round(need.volts)} V` : "", kind === "resistor" && (need.power || dc) ? `and ${round(Math.max(need.power, spent(said.tolerance ?? 0.05)))} W` : ""].filter(Boolean).join(" ");
    throw new Error(`JLCPCB lists no ${size} ${kind === "capacitor" ? "ceramic " : ""}${kind} of its value in stock${asks ? ` ${asks} or better` : ""}.${which} Name the one to order: ${NAME_IT}`);
  }
  return { jlcpcb: fits.slice(0, 3).map((r) => `C${r.lcsc}`) };
}

/** Adds to tscircuit's refusal of a named part numbered the other way round what to write. */
export function sayEnds(message: string): string {
  const said = /maps pin 1 to the (anode|cathode), but supplier part \w+:(C\d+)/.exec(message);
  if (!said) return message;
  const [, drawn, number] = said, other = drawn === "anode" ? "cathode" : "anode";
  return `${message} ${number}'s pin 1 is its ${other}: to use it, give the part pinLabels={{ pin1: "${other}", pin2: "${drawn}" }}.`;
}

/** Whether a parts engine is tscircuit's search of JLCPCB, which these rules are for. A project's own answers for itself. */
export const searchesJlcpcb = (engine: object) => "getJlcPartsCached" in engine;

/** The parts engine, asked for the part of a board that states this much of it. */
export function neverGuessing(engine: Engine, get: Fetch, stated: Stated = { props: {} }): Engine {
  if (!searchesJlcpcb(engine)) return engine;
  const answer = async (path: string) => {
    const r = await get(`${JLC}/${path}`);
    if (!r.ok) throw new Error("JLCPCB's parts search did not answer");
    return await r.json() ?? {};
  };
  const search = async (words: string): Promise<El[]> => (await answer(`api/search?limit=${FOUND}&q=${encodeURIComponent(words)}`)).components ?? [];
  const list: List = async (kind, params) => (await answer(`${kind}/list?${new URLSearchParams(Object.entries({ ...params, json: true }).map(([k, v]) => [k, String(v)]))}`))[kind] ?? [];
  return { ...engine, async findPart(ask) {
    const { sourceComponent: part, footprinterString } = ask, named = part?.manufacturer_part_number, led = part?.ftype === "simple_led";
    const polar = part?.ftype === "simple_capacitor" && part.are_pins_interchangeable === false;
    if (!named && !polar && /^simple_(resistor|capacitor|pin_header)$/.test(part?.ftype)) return await byValue(part, footprinterString, stated, list);
    // Any part named is looked up by its name, and where that does not settle it the numbers it goes by are listed to choose from.
    if (named) return { jlcpcb: [exactly(named, footprinterString, await search(named))] };
    const found = await engine.findPart(ask);
    // What the engine lists nothing for has no number, as before.
    if (!found?.jlcpcb?.length && !led && !polar) return found;
    // A diode, a transistor or a tantalum of the right size is any one of hundreds.
    if (!led) throw new Error(`it names no part, so none is chosen. Name the one to order: ${NAME_IT}`);
    const size = drawnAs(footprinterString), color = String(part.color ?? "").toLowerCase();
    if (!size) throw new Error(`it names no part, so none is chosen. Name the one to order: ${NAME_IT}`);
    const some = (await search(`${size} LED ${color}`.trim())).filter((c) => c.stock > 0 && soldAs(c.package) === size && String(c.description ?? "").toLowerCase().includes(color || "led")).sort((a, b) => b.stock - a.stock).slice(0, SHOWN);
    const shown = await Promise.all(some.map(async (c) => {
      const end = pin1End(((await engine.fetchPartCircuitJson?.({ supplierPartNumber: `C${c.lcsc}` }).catch(() => undefined)) ?? []).filter((e) => e.type === "source_port"));
      return `C${c.lcsc} (${c.mfr}, ${end ? `pin 1 is its ${end}` : "its record does not say which end pin 1 is"})`;
    }));
    throw new Error(`it names no part, so none is chosen.${shown.length ? ` JLCPCB has in stock: ${shown.join(", ")}.` : ""} Name the one to order, and its ends as it numbers them: ${NAME_IT}, pinLabels={{ pin1: "cathode", pin2: "anode" }}`);
  } };
}
