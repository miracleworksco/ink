// Physical pinout: is each real part wired the way its datasheet numbers its pads?
//
// tscircuit's <mosfet> and <transistor> number their pins in symbol order when pinLabels is
// left out (mosfet: pin1=drain, pin2=source, pin3=gate; transistor: pin1=collector,
// pin2=base, pin3=emitter). No standard SOT-23 part is pinned that way, yet the board
// passes DRC and simulates, because nothing compares the pads to the part that will be
// soldered onto them. This does: for every component naming a part number (or LCSC number)
// in the table below, it reads which function each physical pad carries, from the pad's own
// number (pcb_smtpad / pcb_plated_hole port_hints, so a custom footprint that renumbers its
// pads is read as built) through its pcb_port to the source_port's name and hints, and
// compares that with the datasheet.
//
// Every row is a manufacturer datasheet's pinout for that package, and a row applies only on
// that package (footprinter string, or for a custom footprint its pad count when the part
// number fixes the package): 2N3904 in TO-92 is E-B-C, its SOT-23 cousin MMBT3904 is B-E-C.
// Parts whose pinout differs between makers or variants (P2N2222A is C-B-E, PN2222A E-B-C;
// TL431 in SOT-23) are left out rather than guessed. A part number not in the table is not
// checked; on a <mosfet> or <transistor> that is said as a warning.

import type { CircuitJson, El } from "./bridge.ts";
import { classifyNet } from "./erc/nets.ts";
import { parseFootprint } from "./packages.ts";

export type PinFn = "gate" | "drain" | "source" | "base" | "collector" | "emitter" | "vin" | "vout" | "gnd" | "adj" | "en" | "nc" | "byp" | "ref" | "cathode" | "anode";
/** Physical pad number -> the functions the datasheet allows there (the first is the one to suggest). */
export type PinMap = Record<number, PinFn[]>;
export type Pkg = "SOT-23" | "SOT-23-5" | "SOT-323" | "SOT-223" | "TO-92" | "TO-220";

export interface PinoutRule {
  /** The part family as messages name it. */
  part: string;
  /** Anchored, on the upper-cased part number. */
  mpn: RegExp;
  kind: "mosfet" | "bjt" | "regulator";
  polarity?: "n" | "p" | "npn" | "pnp";
  packages: Partial<Record<Pkg, PinMap>>;
  /** The part number fixes the package: on any other package it is the wrong part or the wrong footprint. */
  exclusive?: boolean;
  /** Whose datasheet the pinout is from. */
  source: string;
}

export interface PinoutReport {
  errors: { type: string; message: string }[];
  warnings: { type: string; message: string }[];
}

const ALIASES: Record<string, PinFn> = {
  g: "gate", gate: "gate", d: "drain", drain: "drain", s: "source", source: "source",
  b: "base", base: "base", c: "collector", collector: "collector", e: "emitter", emitter: "emitter",
  in: "vin", vin: "vin", vi: "vin", input: "vin",
  out: "vout", vout: "vout", vo: "vout", output: "vout",
  gnd: "gnd", ground: "gnd", vss: "gnd", com: "gnd", adj: "adj",
  en: "en", enable: "en", ce: "en", shdn: "en",
  nc: "nc", bp: "byp", byp: "byp", bypass: "byp",
  ref: "ref", vref: "ref", k: "cathode", cathode: "cathode", a: "anode", anode: "anode",
};

/**
 * The functions a pin label names (`GND/ADJ` names two; `VOUT_TAB` and `GND2` read as their
 * first word), or none for `pin1`, `3`, or an unknown label.
 */
export function pinFunctions(label: string): PinFn[] {
  const alias = (w: string | undefined) => (w && Object.hasOwn(ALIASES, w) ? ALIASES[w] : undefined);
  const one = (s: string) => {
    const w = s.toLowerCase();
    return alias(w.replace(/[^a-z0-9]/g, "")) ?? alias(w.split(/[^a-z0-9]/).find(Boolean)?.replace(/\d+$/, ""));
  };
  return label.split(/[/|]/).map(one).filter((f): f is PinFn => !!f);
}

// Packaging and grade suffixes a maker appends without a separator; anything after a separator is free.
const SUFFIX = "LT[137]G|T[137]G|TRG1|TRPBF|PBF|TR|E3|G";
const mpn = (base: string) => new RegExp(`^(?:${base})(?:${SUFFIX})?(?:[-_/,#.( ].*)?$`);
const exactMpn = (pattern: string) => new RegExp(`^(?:${pattern})$`);

const GSD: PinMap = { 1: ["gate"], 2: ["source"], 3: ["drain"] };
const BEC: PinMap = { 1: ["base"], 2: ["emitter"], 3: ["collector"] };
const EBC: PinMap = { 1: ["emitter"], 2: ["base"], 3: ["collector"] };
const LDO_1117_FIX: PinMap = { 1: ["gnd"], 2: ["vout"], 3: ["vin"], 4: ["vout"] };
const LDO_1117_ADJ: PinMap = { 1: ["adj"], 2: ["vout"], 3: ["vin"], 4: ["vout"] };
const LDO_1117_ANY: PinMap = { 1: ["gnd", "adj"], 2: ["vout"], 3: ["vin"], 4: ["vout"] };
const LDO_SOT25: PinMap = { 1: ["vin"], 2: ["gnd"], 3: ["en"], 4: ["nc"], 5: ["vout"] };
const LDO_SOT25_BYP: PinMap = { 1: ["vin"], 2: ["gnd"], 3: ["en"], 4: ["byp", "nc"], 5: ["vout"] };
const LDO_SOT25_ADJ: PinMap = { 1: ["vin"], 2: ["gnd"], 3: ["en"], 4: ["adj"], 5: ["vout"] };
const LDO_GND_OUT_IN: PinMap = { 1: ["gnd"], 2: ["vout"], 3: ["vin"] };
const LDO_IN_GND_OUT: PinMap = { 1: ["vin"], 2: ["gnd"], 3: ["vout"] };

const fet = (part: string, base: string, polarity: "n" | "p", source: string): PinoutRule =>
  ({ part, mpn: mpn(base), kind: "mosfet", polarity, packages: { "SOT-23": GSD }, exclusive: true, source });
const bjt = (part: string, base: string, polarity: "npn" | "pnp", source: string, exclusive = true): PinoutRule =>
  ({ part, mpn: mpn(base), kind: "bjt", polarity, packages: { "SOT-23": BEC }, exclusive, source });

const PINOUTS: PinoutRule[] = [
  // SOT-23 (TO-236) MOSFETs: 1 gate, 2 source, 3 drain.
  fet("AO3400A", "AO3400A?", "n", "Alpha & Omega AO3400A"),
  fet("AO3402", "AO3402", "n", "Alpha & Omega AO3402"),
  fet("2N7002", "2N7002K?", "n", "onsemi / Diodes 2N7002, 2N7002K"),
  { ...fet("2N7002W", "2N7002W", "n", "Diodes 2N7002W (SOT-323)"), packages: { "SOT-323": GSD } },
  fet("BSS138", "BSS138", "n", "onsemi BSS138"),
  fet("SI2302", "SI2302(?:C?DS)?", "n", "Vishay Si2302CDS"),
  fet("DMG2302U", "DMG2302U?", "n", "Diodes DMG2302U"),
  fet("IRLML2502", "IRLML2502", "n", "Infineon IRLML2502 (Micro3 = SOT-23)"),
  fet("AO3401A", "AO3401A?", "p", "Alpha & Omega AO3401A"),
  fet("BSS84", "BSS84", "p", "onsemi / Diodes BSS84"),
  fet("SI2301", "SI2301(?:C?DS)?", "p", "Vishay Si2301CDS"),
  fet("DMG3415U", "DMG3415U?", "p", "Diodes DMG3415U"),
  fet("IRLML6402", "IRLML6402", "p", "Infineon IRLML6402 (Micro3 = SOT-23)"),
  // SOT-23 BJTs: 1 base, 2 emitter, 3 collector.
  bjt("MMBT3904", "MMBT3904", "npn", "onsemi / Diodes MMBT3904"),
  bjt("MMBT2222A", "MMBT2222A?", "npn", "onsemi MMBT2222A"),
  bjt("BC846/BC847/BC848", "BC84[678][ABC]?", "npn", "Nexperia BC846/BC847/BC848"),
  bjt("MMBT3906", "MMBT3906", "pnp", "onsemi / Diodes MMBT3906"),
  bjt("MMBT2907A", "MMBT2907A?", "pnp", "onsemi MMBT2907A"),
  bjt("BC856/BC857/BC858", "BC85[678][ABC]?", "pnp", "Nexperia BC856/BC857/BC858"),
  // Also sold in TO-92 (pinned E-B-C there): only the SOT-23 pinout is known here.
  bjt("S8050", "S{1,2}8050", "npn", "JSCJ S8050 / SS8050 (SOT-23)", false),
  bjt("S8550", "S{1,2}8550", "pnp", "JSCJ S8550 / SS8550 (SOT-23)", false),
  // TO-92 BJTs: onsemi order codes only (bare 2N3904/2N3906 also shipped C-B-E from Philips, so left unverified).
  { part: "2N3904", mpn: exactMpn("2N3904(?:BU|TA|TAR|TF|TFR)"), kind: "bjt", polarity: "npn", packages: { "TO-92": EBC }, exclusive: true, source: "onsemi 2N3904 (TO-92)" },
  { part: "2N3906", mpn: exactMpn("2N3906(?:BU|TA|TAR|TF|TFR)"), kind: "bjt", polarity: "pnp", packages: { "TO-92": EBC }, exclusive: true, source: "onsemi 2N3906 (TO-92)" },
  // Regulators: fixed vs adjustable pin 1/4 distinguished; package-coded order suffixes matched explicitly.
  { part: "AMS1117", mpn: exactMpn("AMS1117-\\d\\.\\d(?:[-_/,#.( ].*)?"), kind: "regulator", packages: { "SOT-223": LDO_1117_FIX }, exclusive: true, source: "AMS AMS1117 fixed (SOT-223: tab = VOUT)" },
  { part: "AMS1117", mpn: exactMpn("AMS1117-ADJ(?:[-_/,#.( ].*)?"), kind: "regulator", packages: { "SOT-223": LDO_1117_ADJ }, exclusive: true, source: "AMS AMS1117-ADJ (SOT-223: tab = VOUT)" },
  { part: "AMS1117", mpn: exactMpn("AMS1117"), kind: "regulator", packages: { "SOT-223": LDO_1117_ANY }, exclusive: true, source: "AMS AMS1117 (SOT-223: tab = VOUT)" },
  { part: "LM1117", mpn: exactMpn("LM1117I?MPX?-\\d\\.\\d(?:[-_/,#.( ].*)?"), kind: "regulator", packages: { "SOT-223": LDO_1117_FIX }, exclusive: true, source: "TI LM1117 fixed (SOT-223: tab = VOUT)" },
  { part: "LM1117", mpn: exactMpn("LM1117I?MPX?-ADJ(?:[-_/,#.( ].*)?"), kind: "regulator", packages: { "SOT-223": LDO_1117_ADJ }, exclusive: true, source: "TI LM1117-ADJ (SOT-223: tab = VOUT)" },
  { part: "LM1117", mpn: exactMpn("LM1117I?MPX?"), kind: "regulator", packages: { "SOT-223": LDO_1117_ANY }, exclusive: true, source: "TI LM1117 (SOT-223: tab = VOUT)" },
  { part: "AP2112K", mpn: mpn("AP2112K"), kind: "regulator", packages: { "SOT-23-5": LDO_SOT25 }, exclusive: true, source: "Diodes AP2112 (SOT25)" },
  { part: "ME6211", mpn: mpn("ME6211[A-Z]\\d{2}M5G?"), kind: "regulator", packages: { "SOT-23-5": LDO_SOT25 }, exclusive: true, source: "Microne ME6211 (SOT-23-5)" },
  { part: "MIC5219", mpn: exactMpn("MIC5219-\\d\\.\\d[BY]?M5(?:[-_/,#.( ].*)?"), kind: "regulator", packages: { "SOT-23-5": LDO_SOT25_BYP }, exclusive: true, source: "Microchip MIC5219 fixed (SOT-23-5: pin 4 BYP)" },
  { part: "MIC5219", mpn: exactMpn("MIC5219[BY]?M5(?:[-_/,#.( ].*)?"), kind: "regulator", packages: { "SOT-23-5": LDO_SOT25_ADJ }, exclusive: true, source: "Microchip MIC5219 adjustable (SOT-23-5: pin 4 ADJ)" },
  { part: "RT9080", mpn: exactMpn("RT9080-\\d{2}GJ5(?:[-_/,#.( ].*)?"), kind: "regulator", packages: { "SOT-23-5": LDO_SOT25 }, exclusive: true, source: "Richtek RT9080-xxGJ5 (TSOT-23-5)" },
  { part: "RT9080", mpn: exactMpn("RT9080"), kind: "regulator", packages: { "SOT-23-5": LDO_SOT25 }, source: "Richtek RT9080 (TSOT-23-5)" },
  { part: "XC6206P", mpn: mpn("XC6206P\\d{3}MR"), kind: "regulator", packages: { "SOT-23": LDO_GND_OUT_IN }, exclusive: true, source: "Torex XC6206 (SOT-23, MR)" },
  { part: "MCP1700", mpn: exactMpn("MCP1700T?-\\d{4}E/TT(?:[-_,#.( ].*)?"), kind: "regulator", packages: { "SOT-23": LDO_GND_OUT_IN }, exclusive: true, source: "Microchip MCP1700 /TT (SOT-23)" },
  { part: "MCP1700", mpn: exactMpn("MCP1700"), kind: "regulator", packages: { "SOT-23": LDO_GND_OUT_IN }, source: "Microchip MCP1700 (SOT-23)" },
  { part: "78xx", mpn: mpn("(?:L|LM|MC|UA)78(?:0[5689]|1[0258]|24)(?:A?B?C?[TV]|CP)?"), kind: "regulator", packages: { "TO-220": LDO_IN_GND_OUT }, source: "ST L78 / TI LM7805 (TO-220)" },
];

/** LCSC numbers checked against their parts' LCSC listings, for boards that give only those. */
const LCSC: Record<string, string> = {
  C20917: "AO3400A", C15127: "AO3401A", C8545: "2N7002", C78284: "BSS138", C20526: "MMBT3904",
  C6186: "AMS1117-3.3", C51118: "AP2112K-3.3TRG1", C82942: "ME6211C33M5G-N", C5446: "XC6206P332MR-G",
};

const byMpn = (m: string) => PINOUTS.find((r) => r.mpn.test(m.trim().toUpperCase()));
/** Each LCSC code with the part number the table has for it. */
const lcscParts = (lcsc: string[]) => lcsc.flatMap((c) => {
  const id = c.trim().toUpperCase();
  return Object.hasOwn(LCSC, id) ? [{ id, name: LCSC[id] }] : [];
});

/** The table row for a part number, else for the first LCSC (or JLCPCB) number it knows. */
export function lookupPinout(partNumber?: string, lcsc: string[] = []): { rule: PinoutRule; mpn: string } | null {
  const m = partNumber?.trim();
  const r = m ? byMpn(m) : undefined;
  if (r) return { rule: r, mpn: m! };
  const [first] = lcscParts(lcsc);
  return first ? { rule: byMpn(first.name)!, mpn: `${first.name} (LCSC ${first.id})` } : null;
}

/** First LCSC/JLCPCB code in the table that resolves to a different part than `hit`. */
function lcscConflict(hit: { rule: PinoutRule; mpn: string }, lcsc: string[]): { code: string; name: string; rule: PinoutRule } | null {
  for (const { id, name } of lcscParts(lcsc)) {
    const rule = byMpn(name);
    if (rule && (rule.part !== hit.rule.part || rule.polarity !== hit.rule.polarity)) return { code: id, name, rule };
  }
  return null;
}

const FOOTPRINTER: Record<Pkg, string> = { "SOT-23": "sot23", "SOT-23-5": "sot23_5", "SOT-323": "sot323", "SOT-223": "sot223", "TO-92": "to92", "TO-220": "to220" };
const PADS: Record<Pkg, number[]> = { "SOT-23": [3], "SOT-23-5": [5], "SOT-323": [3], "SOT-223": [3, 4], "TO-92": [3], "TO-220": [3] };

/** The package a footprinter string draws (`SOT-23`, or the footprinter's own name for one not in the table), or null for a custom one. */
export function packageOf(footprint: string | undefined): string | null {
  const q = footprint ? parseFootprint(footprint) : null;
  if (!q) return null;
  const n = q.num_pins ?? 3;
  switch (q.fn) {
    case "sot23": return n === 3 ? "SOT-23" : n === 5 ? "SOT-23-5" : `SOT-23-${n}`;
    // The same three-lead package on wider lands, numbered the same way: what tscircuit's importer picks for LCSC SOT-23 parts (C20917).
    case "sot23w": return "SOT-23";
    case "sot25": return "SOT-23-5";
    case "sot323": return "SOT-323";
    case "sot223": return n === 3 || n === 4 ? "SOT-223" : `SOT-223-${n}`;
    case "to92": case "to92s": return "TO-92";
    case "to220": return "TO-220";
    default: return String(q.fn).toUpperCase();
  }
}

/** tscircuit's pin order for a <mosfet> / <transistor> without pinLabels. */
const DEFAULT_ORDER: Record<string, PinMap> = {
  simple_mosfet: { 1: ["drain"], 2: ["source"], 3: ["gate"] },
  simple_transistor: { 1: ["collector"], 2: ["base"], 3: ["emitter"] },
};

const show = (m: Map<number, PinFn[]> | PinMap) =>
  (m instanceof Map ? [...m] : Object.entries(m)).sort((a, b) => Number(a[0]) - Number(b[0])).map(([n, f]) => `pin${n}=${f.length ? f.join("/") : "?"}`).join(", ");

interface PadBinding { fns: PinFn[]; portIds: string[] }

/**
 * Every physical pad of a component -> the functions of the port wired to it (and its source_port_ids).
 * Authoritative sp.name wins over accumulated port_hints so a custom footprint adding conflicting aliases
 * cannot mask a real terminal swap; port_hints are used only when sp.name does not name a function.
 */
function physicalPins(sc: El, idx: Index): Map<number, PadBinding> {
  const pins = new Map<number, PadBinding>();
  for (const sp of idx.ports.get(sc.source_component_id) ?? []) {
    const fromName = typeof sp.name === "string" ? pinFunctions(sp.name) : [];
    const fromHints = (sp.port_hints ?? []).flatMap((h: unknown) => (typeof h === "string" ? pinFunctions(h) : []));
    const fns = [...new Set<PinFn>(fromName.length ? fromName : fromHints)];
    const pads = (idx.pcbPorts.get(sp.source_port_id) ?? []).flatMap((pp) => idx.pads.get(pp.pcb_port_id) ?? []);
    const numbers = pads.map(padNumber).filter((n): n is number => n !== null);
    for (const n of numbers.length ? numbers : typeof sp.pin_number === "number" ? [sp.pin_number] : []) {
      const prev = pins.get(n);
      const mergedFns = prev ? [...new Set([...prev.fns, ...fns])] : fns;
      const mergedIds = prev ? [...prev.portIds, sp.source_port_id] : [sp.source_port_id];
      pins.set(n, { fns: mergedFns, portIds: mergedIds });
    }
  }
  return pins;
}

function padNumber(pad: El): number | null {
  for (const h of pad.port_hints ?? []) {
    const m = /^(?:pin)?(\d+)$/i.exec(String(h));
    if (m) return Number(m[1]);
  }
  return null;
}

interface Index {
  ports: Map<string, El[]>;
  pcbPorts: Map<string, El[]>;
  pads: Map<string, El[]>;
  pcb: Map<string, El>;
  cad: Map<string, El>;
  padCount: Map<string, number>;
  netNames: Map<string, string>;
  portNets: Map<string, Set<string>>;
  portPeers: Map<string, Set<string>>;
  portConnKey: Map<string, string>;
  connNets: Map<string, Set<string>>;
}

function addSet<K, V>(m: Map<K, Set<V>>, k: K, v: V) {
  let s = m.get(k);
  if (!s) m.set(k, (s = new Set()));
  s.add(v);
}

function index(cj: CircuitJson): Index {
  const push = (m: Map<string, El[]>, k: unknown, v: El) => { if (typeof k === "string") m.set(k, [...(m.get(k) ?? []), v]); };
  const idx: Index = {
    ports: new Map(), pcbPorts: new Map(), pads: new Map(), pcb: new Map(), cad: new Map(), padCount: new Map(),
    netNames: new Map(), portNets: new Map(), portPeers: new Map(), portConnKey: new Map(), connNets: new Map(),
  };
  for (const e of cj) {
    if (e.type === "source_port") {
      push(idx.ports, e.source_component_id, e);
      if (typeof e.source_port_id === "string" && typeof e.subcircuit_connectivity_map_key === "string") {
        idx.portConnKey.set(e.source_port_id, e.subcircuit_connectivity_map_key);
      }
    } else if (e.type === "pcb_port") push(idx.pcbPorts, e.source_port_id, e);
    else if (e.type === "pcb_smtpad" || e.type === "pcb_plated_hole") {
      push(idx.pads, e.pcb_port_id, e);
      if (e.pcb_component_id) idx.padCount.set(e.pcb_component_id, (idx.padCount.get(e.pcb_component_id) ?? 0) + 1);
    } else if (e.type === "pcb_component") idx.pcb.set(e.source_component_id, e);
    else if (e.type === "cad_component") idx.cad.set(e.source_component_id, e);
    else if (e.type === "source_net" && typeof e.source_net_id === "string" && typeof e.name === "string") {
      idx.netNames.set(e.source_net_id, e.name);
      if (typeof e.subcircuit_connectivity_map_key === "string") addSet(idx.connNets, e.subcircuit_connectivity_map_key, e.source_net_id);
    } else if (e.type === "source_trace") {
      const ps: string[] = (e.connected_source_port_ids ?? []).filter((x: unknown): x is string => typeof x === "string");
      const ns: string[] = (e.connected_source_net_ids ?? []).filter((x: unknown): x is string => typeof x === "string");
      for (const p of ps) {
        for (const n of ns) addSet(idx.portNets, p, n);
        for (const q of ps) if (q !== p) addSet(idx.portPeers, p, q);
      }
      if (typeof e.subcircuit_connectivity_map_key === "string") {
        for (const n of ns) addSet(idx.connNets, e.subcircuit_connectivity_map_key, n);
      }
    }
  }
  return idx;
}

/** Which of the rule's packages a part is drawn in: its footprint's, or on a custom footprint the one its pad count fixes. */
function datasheetPackage(rule: PinoutRule, pkg: string | null, padCount: number): Pkg | undefined {
  const pkgs = Object.keys(rule.packages) as Pkg[];
  if (pkg) return pkgs.find((p) => p === pkg);
  return rule.exclusive ? pkgs.find((p) => PADS[p].includes(padCount)) : undefined;
}

/** How a part is drawn: its footprint, the package that names, and its pad count (`pins` when no pcb_component counts them). */
function drawnAs(sc: El, idx: Index, pins: number) {
  const pcb = idx.pcb.get(sc.source_component_id);
  const footprint: string | undefined = idx.cad.get(sc.source_component_id)?.footprinter_string ?? (typeof sc.footprint === "string" ? sc.footprint : undefined);
  return { footprint, pkg: packageOf(footprint), padCount: (pcb && idx.padCount.get(pcb.pcb_component_id)) || pins };
}

export const partNumbers = (sc: El) => {
  const spn = sc.supplier_part_numbers ?? {};
  const lcsc = [...(spn.lcsc ?? []), ...(spn.jlcpcb ?? [])].filter((c: unknown): c is string => typeof c === "string");
  const partNumber = typeof sc.manufacturer_part_number === "string" ? sc.manufacturer_part_number : undefined;
  return { lcsc, partNumber };
};

/** A MOSFET or BJT the table knows, and the source_port_id carrying each of its terminals. */
export interface Discrete {
  kind: "mosfet" | "bjt";
  polarity: "n" | "p" | "npn" | "pnp";
  /** The part number as found (`AO3400A (LCSC C20917)`). */
  mpn: string;
  terminals: Partial<Record<PinFn, string>>;
  /** Where the terminals were read: the datasheet's pads, or (on a package the table has no pinout for) the pin labels. */
  from: "datasheet" | "labels";
}

/**
 * Every component whose part number (or LCSC number) the table knows as a MOSFET or BJT, by
 * source_component_id, whatever element it is drawn as: an import writes them as a <chip>
 * labelled G/S/D or B/E/C. Each terminal is the port on the pad the datasheet puts it on (the
 * part that is soldered there decides, not the labels; a label that disagrees is a DRC error),
 * or where the footprint's package has no pinout in the table, the port its label names. A
 * part with a terminal on no port is left out.
 */
export function discreteParts(cj: CircuitJson): Map<string, Discrete> {
  const out = new Map<string, Discrete>();
  let idx: Index | undefined;
  for (const sc of cj) {
    if (sc.type !== "source_component") continue;
    const { lcsc, partNumber } = partNumbers(sc);
    if (!partNumber && !lcsc.length) continue;
    const hit = lookupPinout(partNumber, lcsc);
    if (!hit) continue;
    const { rule } = hit;
    if ((rule.kind !== "mosfet" && rule.kind !== "bjt") || !rule.polarity) continue;
    idx ??= index(cj);
    const bindings = physicalPins(sc, idx);
    const { pkg, padCount } = drawnAs(sc, idx, bindings.size);
    const use = datasheetPackage(rule, pkg, padCount);
    const terminals: Partial<Record<PinFn, string>> = {};
    if (use) {
      for (const [n, fns] of Object.entries(rule.packages[use]!)) {
        const id = bindings.get(Number(n))?.portIds[0];
        if (id) terminals[fns[0]] = id;
      }
    } else {
      for (const b of [...bindings].sort((x, y) => x[0] - y[0]).map(([, b]) => b)) {
        for (const f of b.fns) terminals[f] ??= b.portIds[0];
      }
    }
    const need: PinFn[] = rule.kind === "mosfet" ? ["gate", "drain", "source"] : ["base", "collector", "emitter"];
    if (!need.every((f) => terminals[f])) continue;
    out.set(sc.source_component_id, { kind: rule.kind, polarity: rule.polarity, mpn: hit.mpn, terminals, from: use ? "datasheet" : "labels" });
  }
  return out;
}

/**
 * The pads of tscircuit's `usbcmidmount`, left to right behind the mouth: 1 to 4 are the slots the metal shell is
 * soldered into, 5 to 16 the contacts, each name every contact its pad serves. The USB Type-C receptacle's
 * contact order, on lands as HRO's TYPE-C-31-M-12 has them (KiCad's USB_C_Receptacle_HRO_TYPE-C-31-M-12).
 */
const USB_C_PADS = ["shell", "shell", "shell", "shell", "GND", "VBUS", "SBU2", "CC1", "D-", "D+", "D-", "D+", "SBU1", "CC2", "VBUS", "GND"];
const USB_C_CONTACTS: Record<string, string> = {
  A1: "GND", B12: "GND", A12: "GND", B1: "GND", A4: "VBUS", B9: "VBUS", A9: "VBUS", B4: "VBUS",
  A5: "CC1", B5: "CC2", A6: "D+", B6: "D+", A7: "D-", B7: "D-", A8: "SBU1", B8: "SBU2",
};

/** What a USB-C receptacle's pin is by its label or its net's name, or undefined where the name does not say. */
function usbFunction(name: string): string | undefined {
  const n = name.trim().toUpperCase().replace(/^NET\./, "").replace(/^USBC?\d*[_-]/, "");
  const contact = /^([AB]\d{1,2})(?:[_-]?[AB]\d{1,2})?$/.exec(n)?.[1];
  if (contact) return USB_C_CONTACTS[contact];
  if (/^(?:SHELL|SHIELD|SHLD|CHASSIS)/.test(n)) return "shell";
  const line = /^(CC[12]|SBU[12])(?![0-9])/.exec(n)?.[1] ?? (/^D(?:P|\+)(?![A-Z])/.test(n) ? "D+" : /^D(?:M|N|-)(?![A-Z])/.test(n) ? "D-" : undefined);
  if (line) return line;
  const d = classifyNet(n);
  return d?.role === "ground" ? "GND" : d?.role === "power" ? "VBUS" : undefined;
}

/** A receptacle on tscircuit's USB-C footprint, each pad held to the contact or the shell it is. */
function usbReceptacle(sc: El, idx: Index, footprint: string | undefined): string | undefined {
  const q = footprint ? parseFootprint(footprint) : null;
  // Other options number or merge the contacts otherwise.
  if (q?.fn !== "usbcmidmount" || q.split || q.reverse || (q.pinstart ?? 1) !== 1) return undefined;
  const wrong: string[] = [], grounded = new Set<number>();
  const labelOf = new Map((idx.ports.get(sc.source_component_id) ?? []).map((sp) => [sp.source_port_id, String(sp.name ?? "")]));
  for (const [n, b] of physicalPins(sc, idx)) {
    const is = USB_C_PADS[n - 1];
    if (!is) continue;
    const labels = b.portIds.map((id) => labelOf.get(id) ?? "").filter((l) => l && !/^(?:pin)?\d+$/i.test(l));
    const nets = b.portIds.flatMap((id) => {
      const key = idx.portConnKey.get(id);
      return [...new Set([...(idx.portNets.get(id) ?? []), ...(key ? idx.connNets.get(key) ?? [] : [])])].map((net) => idx.netNames.get(net) ?? "").filter(Boolean);
    });
    if (nets.some((name) => usbFunction(name) === "GND")) grounded.add(n);
    // Either CC pad may have either pull-down, the shell may stand on ground, and a net may be called anything else.
    const fits = (f: string | undefined) => !f || f === is || (is === "shell" && f === "GND") || (/^CC/.test(is) && /^CC/.test(f));
    const bad = [...labels.map((l) => [l, usbFunction(l)]), ...nets.map((l) => [`net.${l}`, usbFunction(l)])].filter(([, f]) => !fits(f)).map(([l]) => l);
    if (bad.length) wrong.push(`pin${n} is ${is === "shell" ? "the metal shell" : is} and is wired as ${bad.join(", ")}`);
  }
  const onShell = [1, 2, 3, 4].some((n) => grounded.has(n));
  if (!wrong.length && onShell && !grounded.has(5) && !grounded.has(16)) wrong.push("only the metal shell is on ground: pin5 and pin16 are the GND contacts");
  if (!wrong.length) return undefined;
  const fix = USB_C_PADS.map((f, i) => `pin${i + 1}: "${f === "shell" ? `SHELL${i + 1}` : f === "GND" || f === "VBUS" ? `${f}${i < 8 ? 1 : 2}` : f === "D+" ? `DP${i < 10 ? 1 : 2}` : f === "D-" ? `DM${i < 10 ? 1 : 2}` : f}"`);
  return `${wrong.join("; ")}. On footprint="usbcmidmount" pins 1 to 4 are the shell's slots and 5 to 16 the contacts: set pinLabels={{ ${fix.join(", ")} }} on ${sc.name}, and leave off the contacts it does not use`;
}

const KIND_NAME = { mosfet: "MOSFET", bjt: "BJT", regulator: "regulator" };
const TAG = { mosfet: "mosfet", bjt: "transistor", regulator: "chip" };
const POLARITY_NAME = { n: "N-channel", p: "P-channel", npn: "NPN", pnp: "PNP" };
/** The article for the words above: "an" N-channel / NPN (en-), "a" everything else here. */
const an = (w: string) => (/^N/.test(w) ? "an" : "a");

/**
 * Check every component that names a part in the table against its datasheet pinout. Errors
 * (`pcb_pinout_mismatch_error`, `pcb_pinout_polarity_error`) fail DRC; a <mosfet> or
 * <transistor> whose part number is not in the table gets `pcb_pinout_unverified_warning`.
 */
export function validatePinouts(cj: CircuitJson): PinoutReport {
  const errors: PinoutReport["errors"] = [];
  const warnings: PinoutReport["warnings"] = [];
  const idx = index(cj);
  for (const sc of cj) {
    if (sc.type !== "source_component") continue;
    const { lcsc, partNumber } = partNumbers(sc);
    const usb = usbReceptacle(sc, idx, idx.cad.get(sc.source_component_id)?.footprinter_string ?? sc.footprint);
    if (usb) errors.push({ type: "pcb_pinout_mismatch_error", message: `${sc.name}: ${usb}` });
    if (!partNumber && !lcsc.length) continue;
    const name = sc.name ?? sc.source_component_id;
    const discrete = sc.ftype === "simple_mosfet" || sc.ftype === "simple_transistor";
    const bindings = physicalPins(sc, idx);
    const pins = new Map<number, PinFn[]>([...bindings].map(([n, b]) => [n, b.fns]));
    const { footprint, pkg, padCount } = drawnAs(sc, idx, pins.size);
    const label = partNumber ?? `LCSC ${lcsc[0]}`;
    const hit = lookupPinout(partNumber, lcsc);
    const isDefault = Object.hasOwn(DEFAULT_ORDER, sc.ftype) && show(pins) === show(DEFAULT_ORDER[sc.ftype]);
    const tag = sc.ftype === "simple_mosfet" ? "mosfet" : "transistor";
    const defaultNote = !isDefault ? "" : pkg === "SOT-23"
      ? ` That is tscircuit's default <${tag}> pin order (no pinLabels), which no standard SOT-23 part uses: SOT-23 ${tag === "mosfet" ? "MOSFETs are pin1=gate, pin2=source, pin3=drain" : "BJTs are pin1=base, pin2=emitter, pin3=collector"}.`
      : ` That is tscircuit's default <${tag}> pin order (no pinLabels), not a datasheet's.`;
    const unverified = (why: string) => warnings.push({
      type: "pcb_pinout_unverified_warning",
      message: `${name}: ${why}, so its pad order is not checked: it is wired ${show(pins)}.${defaultNote} Check the datasheet and set pinLabels on ${name} to match it.`,
    });
    if (!hit) {
      if (discrete) unverified(`${label} is not in ink's datasheet pinout table`);
      continue;
    }
    const conflict = partNumber ? lcscConflict(hit, lcsc) : null;
    if (conflict) {
      errors.push({
        type: "pcb_pinout_polarity_error",
        message: `${name}: ${hit.mpn} disagrees with LCSC ${conflict.code} (${conflict.name}): remove the conflicting part number so the BOM and schematic name the same device`,
      });
    }
    const { rule } = hit;
    const want = sc.ftype === "simple_mosfet" ? "mosfet" : sc.ftype === "simple_transistor" ? "bjt" : null;
    const declared = sc.channel_type ?? sc.transistor_type;
    const what = `${rule.polarity ? `${POLARITY_NAME[rule.polarity]} ` : ""}${KIND_NAME[rule.kind]}`;
    if (want && want !== rule.kind) {
      errors.push({ type: "pcb_pinout_polarity_error", message: `${name}: ${hit.mpn} is ${an(what)} ${what}, not a ${KIND_NAME[want]}: give it a ${KIND_NAME[want]}'s part number, or make it the <${TAG[rule.kind]}> it is` });
      continue;
    }
    if (rule.polarity && typeof declared === "string" && declared.toLowerCase() !== rule.polarity) {
      const prop = sc.ftype === "simple_mosfet" ? "channelType" : "type";
      const said = POLARITY_NAME[declared.toLowerCase() as keyof typeof POLARITY_NAME] ?? declared;
      errors.push({ type: "pcb_pinout_polarity_error", message: `${name}: ${hit.mpn} is ${an(what)} ${what} but the part says ${prop}="${declared}": use ${an(said)} ${said} part number, or ${prop}="${rule.polarity}"` });
    }
    const pkgs = Object.keys(rule.packages) as Pkg[];
    const options = pkgs.map((p) => `${p} (${show(rule.packages[p]!)})`).join(" or ");
    const use = datasheetPackage(rule, pkg, padCount);
    if (!use) {
      const has = pkg ? `its footprint is ${pkg}${footprint ? ` ("${footprint}")` : ""}` : `its custom footprint has ${padCount} pads`;
      if (rule.exclusive) {
        errors.push({ type: "pcb_pinout_mismatch_error", message: `${name}: ${hit.mpn} comes only in ${options} (${rule.source}) but ${has}: use footprint="${FOOTPRINTER[pkgs[0]]}", or the part number of the package you mean` });
      } else {
        unverified(`ink knows ${rule.part}'s pinout only in ${options} (${rule.source}) and ${has}`);
      }
      continue;
    }
    const expected = rule.packages[use]!;
    const resolved = [...pins].filter(([, f]) => f.length);
    if (!resolved.length) {
      warnings.push({ type: "pcb_pinout_unverified_warning", message: `${name}: none of ${hit.mpn}'s pin labels name a function ink knows (${show(pins)}), so its ${use} pinout (${show(expected)}, ${rule.source}) is not checked: label its pins by function` });
      continue;
    }
    // Check unlabeled pads that are wired to a net or sibling pin whose function conflicts (e.g. AMS1117 tab pin4 wired to GND).
    const portToPad = new Map<string, number>();
    const connToPads = new Map<string, Set<number>>();
    for (const [n, b] of bindings) {
      for (const pid of b.portIds) {
        portToPad.set(pid, n);
        const ck = idx.portConnKey.get(pid);
        if (ck) addSet(connToPads, ck, n);
      }
    }
    for (const [n, b] of bindings) {
      if (b.fns.length || !expected[n]) continue;
      const netFns: string[] = [];
      for (const pid of b.portIds) {
        const ck = idx.portConnKey.get(pid);
        const netIds = new Set<string>([...(idx.portNets.get(pid) ?? []), ...(ck ? idx.connNets.get(ck) ?? [] : [])]);
        for (const nid of netIds) {
          const nname = idx.netNames.get(nid);
          if (!nname) continue;
          const nfs = pinFunctions(nname);
          if (nfs.length && !nfs.every((x) => expected[n].includes(x))) netFns.push(`net.${nname}`);
        }
        const siblingPads = new Set<number>(ck ? connToPads.get(ck) ?? [] : []);
        for (const peer of idx.portPeers.get(pid) ?? []) {
          const pn = portToPad.get(peer);
          if (pn !== undefined) siblingPads.add(pn);
        }
        for (const pn of siblingPads) {
          if (pn !== n && expected[pn] && !expected[pn].some((x) => expected[n].includes(x))) {
            netFns.push(`pin${pn} (${expected[pn].join("/")})`);
          }
        }
      }
      if (netFns.length) {
        const wantFn = expected[n].join("/");
        errors.push({
          type: "pcb_pinout_mismatch_error",
          message: `${name}: ${hit.mpn} (${use}) has unlabeled pin${n} wired to ${[...new Set(netFns)].join(", ")}, but pin${n} is ${wantFn} (${rule.source}): connect pin${n} to ${wantFn} or leave it unconnected`,
        });
      }
    }
    const wrong = resolved.some(([n, f]) => !expected[n] || !f.every((x) => expected[n].includes(x)));
    if (!wrong) continue;
    const lab = (f: PinFn) => (discrete ? f : f.toUpperCase());
    const used = new Set<PinFn>();
    const fix = Object.entries(expected).flatMap(([n, f]) => {
      const pad = Number(n);
      const first = f[0];
      const keep = pins.has(pad) && (pins.get(pad)!.length > 0 || (first !== "nc" && !used.has(first)));
      used.add(first);
      return keep ? [`pin${n}: "${lab(first)}"`] : [];
    });
    errors.push({
      type: "pcb_pinout_mismatch_error",
      message: `${name}: ${hit.mpn} (${use}) is wired ${show(pins)} but its datasheet pinout is ${show(expected)} (${rule.source}).${isDefault ? ` ${show(pins)} is tscircuit's default order when pinLabels is left out.` : ""} Set pinLabels={{ ${fix.join(", ")} }} on ${name} (traces that name its pins by function, like .${name} > .${lab(expected[1][0])}, follow the labels)`,
    });
  }
  return { errors, warnings };
}
