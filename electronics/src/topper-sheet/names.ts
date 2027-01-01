// What the wiring sheet calls things: nets, parts, values and holes in a builder's words,
// and which net is on which rail, which pins are + and −.

import type { GridEndpoint, RailId, TopperCheckResult, TopperSpec } from "../topper/types.ts";

/** Signal names a builder already knows; a net ending in one is called by it (`I2C_SCL` is `SCL`). */
const KNOWN_SIGNALS = new Set(["SCL", "SDA", "SCK", "SCLK", "MOSI", "MISO", "CS", "SS", "CLK", "PWM", "DIR", "STEP", "EN", "RX", "TX", "RST", "INT", "DC", "DIN", "DOUT", "CE", "IRQ", "LED"]);

/** A short human name for every net: the known signal it ends in when that is unambiguous, else the net with spaces. */
export function humanNetNames(nets: string[]): Map<string, string> {
  const short = (net: string) => {
    const last = net.split("_").at(-1)!.toUpperCase();
    return KNOWN_SIGNALS.has(last) ? last : null;
  };
  const taken = new Map<string, number>();
  for (const net of nets) {
    const s = short(net);
    if (s) taken.set(s, (taken.get(s) ?? 0) + 1);
  }
  return new Map(nets.map((net) => {
    const s = short(net);
    return [net, s && taken.get(s) === 1 ? s : net.replaceAll("_", " ")];
  }));
}

/** Resistance in ohms read from a name or label (`10k`, `4k7`, `220R`, `1M`), or null. */
export function parseOhms(text: string): number | null {
  const mult: Record<string, number> = { r: 1, k: 1e3, m: 1e6 };
  for (const tok of text.normalize("NFC").split(/[\s_/(),]+/)) {
    let m = /^(\d+)([RrkKM])(\d+)$/.exec(tok);
    if (m) return Number(`${m[1]}.${m[3]}`) * mult[m[2].toLowerCase()];
    m = /^(\d+(?:\.\d+)?)([kKM])(?:Ω|ohms?)?$/.exec(tok);
    if (m) return Number(m[1]) * mult[m[2].toLowerCase()];
    m = /^(\d+(?:\.\d+)?)(?:R|Ω|ohms?)$/.exec(tok);
    if (m) return Number(m[1]);
  }
  return null;
}

const BAND_DIGITS = ["black", "brown", "red", "orange", "yellow", "green", "blue", "violet", "grey", "white"];
export const BAND_HEX: Record<string, string> = {
  black: "#18181b", brown: "#8d5524", red: "#d63031", orange: "#e67e22", yellow: "#f1c40f", green: "#27ae60",
  blue: "#2980b9", violet: "#8e44ad", purple: "#8e44ad", grey: "#95a5a6", gray: "#95a5a6", white: "#f5f5f5", gold: "#c9a227", silver: "#b8bcc4",
};

/** The four color bands of a 5% resistor of `ohms` (two digits, multiplier, gold), or null outside 0.1 Ω..99 GΩ. */
export function resistorBands(ohms: number): [string, string, string, string] | null {
  if (!(ohms > 0)) return null;
  let exp = Math.floor(Math.log10(ohms)) - 1;
  let digits = Math.round(ohms / 10 ** exp);
  if (digits === 100) { digits = 10; exp += 1; }
  const mult = exp === -2 ? "silver" : exp === -1 ? "gold" : BAND_DIGITS[exp];
  if (!mult) return null;
  return [BAND_DIGITS[Math.floor(digits / 10)], BAND_DIGITS[digits % 10], mult, "gold"];
}

export const formatOhms = (ohms: number) => (ohms >= 1e6 ? `${ohms / 1e6}M` : ohms >= 1e3 ? `${ohms / 1e3}k` : `${ohms} Ω`);

/** A length as a builder reads it off the kit card (`7.6 mm`, `76 mm`), or to the 0.1 mm when it is cut from a spool. */
export const formatMm = (v: number, cut = false) => `${v < 10 || cut ? Number(v.toFixed(1)) : Math.round(v)} mm`;

/** The part's name as printed on it when its label spells that out (`ESP32_S3` + "ESP32-S3 DevKitC-1" is `ESP32-S3`), else the name with spaces. */
export function partName(name: string, label?: string): string {
  const norm = (s: string) => s.toLowerCase().replace(/[^a-z0-9]/g, "");
  const words = (label ?? "").split(/\s+/).filter(Boolean);
  for (let i = 0; i < words.length; i++) {
    for (let j = i + 1; j <= words.length; j++) {
      const run = words.slice(i, j).join(" ");
      if (norm(run) === norm(name)) return run;
    }
  }
  return name.replaceAll("_", " ");
}

/** A breadboard hole as printed on the board (`15j`), or the rail it is on. */
export const holeName = (ep: GridEndpoint) => (ep.rail ? `${ep.rail.endsWith("+") ? "+" : "−"} rail` : `${ep.col}${ep.row}`);

/** The sheet's heading: the title without a trailing parts list in parentheses (the parts are on the drawing). */
export const sheetTitle = (check: TopperCheckResult) => check.title.replace(/\s*\([^()]*\)\s*$/, "") || check.title;

// ---------------------------------------------------------------- power: which net is on which rail, which pins are + and −

export type Polarity = "pos" | "neg";

/** Which way power goes at a connector: as its name says, else its label. In a label "in" and "out" are mostly plain words ("fan in lid"),
 * so they count only at its end, or as "out to". */
export function powerWay(name: string, label = ""): "IN" | "OUT" | undefined {
  const one = (into: boolean, out: boolean) => into === out ? undefined : into ? "IN" as const : "OUT" as const;
  const words = name.replace(/([a-z])([A-Z])/g, "$1_$2").toLowerCase().split(/[^a-z]+/), has = (w: RegExp) => words.some((x) => w.test(x));
  const into = has(/^(?:v?in|input)$/), out = has(/^(?:v?out|output)$/);
  return into || out ? one(into, out) : one(/\binput\b|(?<=^|\s)in$/i.test(label.trim()), /\boutput\b|(?<=^|\s)out(?:$| to\b)/i.test(label.trim()));
}

/** Whether a connector's name says only that it is power ("PWR_IN", "VIN", "PWR12V", "DC_JACK"), so that its net says more. "DC_FAN" says more. */
export const namesOnlyPower = (name: string) => /^(?=.*(?:pwr|power|dc|v_?in|v_?out))(?:pwr|power|dc|v(?:in|out)?|in(?:put)?|out(?:put)?|jack|supply|barrel|\d+v?\d*|_|-)+$/i.test(name);

export const RAILS: RailId[] = ["top+", "top-", "bot+", "bot-"];
export const railPolarity = (rail: RailId): Polarity => (rail.endsWith("+") ? "pos" : "neg");

export interface Power { railNet: Map<RailId, string>; polarity: Map<string, Polarity> }

export function resolvePower(spec: TopperSpec, check: TopperCheckResult): Power {
  const railNet = new Map<RailId, string>();
  const put = (ep: GridEndpoint | undefined, net: string | undefined) => {
    if (ep?.rail && net && !railNet.has(ep.rail)) railNet.set(ep.rail, net);
  };
  for (const [net, pins] of Object.entries(spec.nets ?? {})) {
    for (const pin of pins) if (pin.startsWith("rail:")) put({ col: 1, rail: pin.slice(5) as RailId }, net);
  }
  for (const w of check.wires) { put(w.from, w.net); put(w.to, w.net); }
  for (const c of spec.connectors ?? []) for (const p of c.pins) put(p.at, p.net);
  const netOf = (pin: string) => Object.entries(spec.nets ?? {}).find(([, pins]) => pins.includes(pin))?.[0];
  for (const p of spec.passives ?? []) { put(p.pos, netOf(`${p.name}.pos`)); put(p.neg, netOf(`${p.name}.neg`)); }

  const polarity = new Map<string, Polarity>();
  for (const net of Object.keys(spec.nets ?? {})) {
    if (/^(?:[ADP]?GND\d*|VSS|0V)$/i.test(net)) polarity.set(net, "neg");
    else if (/^\+?\d+(?:\.\d+)?V\d*$|^V(?:CC|DD|IN|BUS|BAT|M|IO|SYS)$/i.test(net)) polarity.set(net, "pos");
  }
  for (const [rail, net] of railNet) polarity.set(net, railPolarity(rail));
  return { railNet, polarity };
}
