import { classifyNet } from "./nets.ts";
import type { ElectricalOptions, ErcOptions } from "./types.ts";

export const HIGH_VOLTAGE = 30;
export interface Potential { dc: number; acPeak: number }

function positiveVoltage(value: number, label: string): number {
  if (!Number.isFinite(value) || value <= 0) throw new Error(`${label} must be a positive finite voltage`);
  return value;
}

/**
 * A mains conductor by its name, and which one when the name says: AC_L, AC_N_120VAC, MAINS_LINE,
 * 120VAC_L, 230V_L, L_230V, AC_230V, ACL, VAC_IN, AC_IN, LIVE_FUSED, and the bare L, N, LINE, LIVE,
 * NEUTRAL and HOT. rmsV is the RMS a token states (120VAC, 230V); a bare name states none.
 */
export function mainsName(name: string): { conductor?: "line" | "neutral"; rmsV?: number } | undefined {
  const tokens = name.replace(/^net\./i, "").split(/[_-]+/).filter(Boolean).map(t => t.toUpperCase());
  const conductor = (t?: string) => t === "L" || t === "LINE" || t === "LIVE" || t === "HOT" || t === "ACL" ? "line" as const
    : t === "N" || t === "NEUTRAL" || t === "ACN" ? "neutral" as const : undefined;
  // A whole name that is only a conductor's word is that conductor.
  if (tokens.length === 1 && ["L", "N", "LINE", "LIVE", "NEUTRAL", "HOT"].includes(tokens[0])) return { conductor: conductor(tokens[0]) };
  let mains = false, which: "line" | "neutral" | undefined, rmsV: number | undefined;
  for (const [i, t] of tokens.entries()) {
    const prev = tokens[i - 1], next = tokens[i + 1];
    const vac = /^(\d+(?:\.\d+)?)VAC$/.exec(t), volts = /^(\d+(?:\.\d+)?)V$/.exec(t);
    // A voltage beside AC or a conductor's word (230V_L, L_230V, AC_230V, 24V_AC) is an RMS. Beside
    // L or N it takes 50 V or more, so a logic rail's suffix is not read as mains.
    const beside = (o?: string) => o === "AC" || o === "MAINS" || o === "LIVE" || o === "NEUTRAL"
      || (!!volts && (o === "L" || o === "N" || o === "LINE") && Number(volts[1]) >= 50);
    const rated = vac ?? (volts && (beside(prev) || beside(next)) ? volts : null);
    if (rated) rmsV ??= Number(rated[1]);
    if (rated || t === "MAINS" || t === "ACL" || t === "ACN" || /^VAC\d*$/.test(t)
      || (t === "AC" && (conductor(next) || next === "IN" || next === "OUT"))
      || (i === 0 && (t === "LIVE" || t === "NEUTRAL"))) mains = true;
    // The conductor: the word after the AC word or rated voltage (AC_L, 120VAC_N, MAINS_LINE, 230V_L),
    // before a rated voltage (L_230V), or the word itself (ACL, LIVE_FUSED).
    if (t === "AC" || t === "MAINS" || rated) which ??= conductor(next) ?? (rated ? conductor(prev) : undefined);
    if (t === "ACL" || t === "ACN" || (i === 0 && (t === "LIVE" || t === "NEUTRAL"))) which ??= conductor(t);
  }
  return mains ? { conductor: which, rmsV } : undefined;
}

// Treat both line and neutral as live relative to accessible circuitry. A
// reversible single-phase plug puts either conductor at the full line peak.
export function potential(name: string, opts: ErcOptions, voltageV?: number): Potential | undefined {
  const net = name.replace(/^net\./i, "");
  const rms = opts.netAcRmsV?.[name] ?? opts.netAcRmsV?.[net];
  const declared = voltageV ?? opts.netVoltages?.[name] ?? opts.netVoltages?.[net];
  const ac = mainsName(net);
  if (rms !== undefined || ac) {
    const v = rms ?? declared ?? ac?.rmsV ?? (classifyNet(net)?.voltageV || (opts.mainsRmsV ?? 240));
    return { dc: 0, acPeak: positiveVoltage(v, net) * Math.SQRT2 };
  }
  const dc = declared ?? classifyNet(net)?.voltageV;
  if (dc != null && !Number.isFinite(dc)) throw new Error(`${net} needs a finite DC voltage`);
  return dc == null ? undefined : { dc, acPeak: 0 };
}

// Single-phase working envelope. On the opposite half cycle the DC offset
// adds to the AC peak. Line-to-neutral sees one full peak, not two.
export function peakDifference(a: Potential, b: Potential): number {
  return Math.abs(a.dc - b.dc) + Math.max(a.acPeak, b.acPeak);
}

// Joined nets have no separate copper edges to compare. AC labels can
// otherwise look like signals to the ordinary DC domain check.
export function acShort(a: string, b: string, opts: ErcOptions) {
  const u = potential(a, opts), v = potential(b, opts);
  if (!u || !v || (!u.acPeak && !v.acPeak) || peakDifference(u, v) <= HIGH_VOLTAGE) return null;
  if (u.acPeak && v.acPeak) {
    const x = mainsName(a)?.conductor, y = mainsName(b)?.conductor;
    if (!(x && y && x !== y)) return null;
  }
  return { kind: "voltage-mismatch", detail: `incompatible AC supply connection between ${a} and ${b}` } as const;
}

export function isolationSide(name: string, declared?: string): "primary" | "secondary" | undefined {
  const net = declared ?? name.replace(/^net\./i, "");
  if (/(?:^|[_-])(?:SELV|LOGIC|SECONDARY)(?:[_-]|$)/i.test(net)) return "secondary";
  if (mainsName(net) || /(?:^|[_-])(?:PRIMARY|HV)(?:[_-]|$)/i.test(net)) return "primary";
}

const DOMAINS = ["PRIMARY", "HV", "MAINS", "SECONDARY", "SELV", "LOGIC"];

/** Check a board contract's `electrical` block; throws naming the first bad entry. */
export function validateElectrical(o: ElectricalOptions) {
  if (!o || typeof o !== "object" || Array.isArray(o)) throw new Error("electrical must be an object");
  const map = (key: string, value: unknown, ok: (v: unknown) => boolean, want: string) => {
    if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error(`electrical.${key} must map net names to ${want}`);
    for (const [name, v] of Object.entries(value)) if (!name.trim() || !ok(v)) throw new Error(`electrical.${key}[${name}] must be ${want}`);
  };
  const finite = (v: unknown) => typeof v === "number" && Number.isFinite(v);
  const positive = (v: unknown) => finite(v) && (v as number) > 0;
  for (const [key, value] of Object.entries(o)) {
    if (key === "netVoltages") map(key, value, finite, "finite volts");
    else if (key === "netAcRmsV") map(key, value, positive, "positive RMS volts");
    else if (key === "isolationDomains") map(key, value, v => DOMAINS.includes(v as string), DOMAINS.join(", "));
    else if (key === "mainsRmsV") { if (!positive(value)) throw new Error("electrical.mainsRmsV must be positive RMS volts"); }
    else if (key === "altitudeM") { if (!finite(value) || (value as number) < 0) throw new Error("electrical.altitudeM must be a finite height of 0 m or more"); }
    else if (key === "externalCoating") {
      if (!["uncoated", "permanent-polymer", "conformal"].includes(value as string)) throw new Error('electrical.externalCoating must be "uncoated", "permanent-polymer" or "conformal"');
    } else if (key === "accessibleMetal") {
      if (!Array.isArray(value) || value.some(v => typeof v !== "string" || !v.trim())) throw new Error("electrical.accessibleMetal must list feature names");
    } else if (key === "isolationDevices") {
      if (!Array.isArray(value) || value.some(v => typeof v !== "string" || !v.trim())) throw new Error("electrical.isolationDevices must list reference designators");
    } else throw new Error(`unknown electrical setting "${key}"`);
  }
}
