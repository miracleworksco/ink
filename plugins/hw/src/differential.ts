import type { SignalBinding } from "./schema.ts";

type CanLine = "tx" | "rx" | "canh" | "canl" | "other";
type Rs485Line = "tx" | "rx" | "de" | "a" | "b" | "other";

const CAN_NAME_RE = /(?:^|_)(?:(?:FD)?CAN\d*_(?:TX|RX|H|L|HIGH|LOW|P|N)|TWAI_(?:TX|RX)|(?:FD)?CANTX\d*|(?:FD)?CANRX\d*|CANH\d*|CANL\d*)(?:_|$)/i;
const RS485_NAME_RE = /(?:^|_)(?:RS485|RS_485|MODBUS)\d*(?:_|$)/i;

export function isCanSignal(s: SignalBinding): boolean {
  if (s.direction === "rs485") return false;
  if (s.direction === "can") return true;
  return CAN_NAME_RE.test(s.name) || (s.role === "bus" && CAN_NAME_RE.test(s.net));
}

export function parseCanSignal(s: SignalBinding): { bus: string; line: CanLine; side: "mcu" | "field" | "other" } {
  const tryParse = (raw: string): { bus: string; line: CanLine; side: "mcu" | "field" | "other" } | undefined => {
    const u = raw.toUpperCase();
    // Matches: CAN_TX, CAN0_TX, FDCAN1_TX, CANTX, CANTX0, TWAI_TX, MOTOR_CAN_TX, CAN_H, CANH, CAN0_H, CAN_HIGH, CANL, etc.
    const m = u.match(/^(.*?)(?:^|_)(FDCAN|CAN|TWAI)(\d*)_?(?:CAN)?(TXD?|RXD?|HIGH|LOW|H|L|P|N)(\d+)?(?:_.*)?$/);
    if (!m) return undefined;
    const rawPrefix = (m[1] ?? "").replace(/_+$/, "");
    const proto = m[2];
    const idx = m[3] || m[5] || "";
    const tok = m[4];
    let line: CanLine;
    let side: "mcu" | "field" | "other";
    if (tok === "TX" || tok === "TXD") { line = "tx"; side = "mcu"; }
    else if (tok === "RX" || tok === "RXD") { line = "rx"; side = "mcu"; }
    else if (tok === "H" || tok === "HIGH" || tok === "P") { line = "canh"; side = "field"; }
    else if (tok === "L" || tok === "LOW" || tok === "N") { line = "canl"; side = "field"; }
    else { line = "other"; side = "other"; }
    const base = `${proto}${idx}`;
    const bus = rawPrefix ? `${rawPrefix}_${base}` : base;
    return { bus, line, side };
  };
  return tryParse(s.name) ?? tryParse(s.net) ?? { bus: "CAN", line: "other", side: "other" };
}

export function isRs485Signal(s: SignalBinding): boolean {
  if (s.direction === "can") return false;
  if (s.direction === "rs485") return true;
  return RS485_NAME_RE.test(s.name) || (s.role === "bus" && RS485_NAME_RE.test(s.net));
}

// A trailing index on any line ("RS485_A1", "RS485_1_A", "RS4851_A") names the
// bus, as "CAN_H1" does for CAN, so two transceivers on one board stay apart.
const RS485_LINES: [Rs485Line, RegExp][] = [
  ["de", /^(?:DE_?RE|RE_?DE|DE|RE|DIR|TX_?EN|RTS)(\d*)(?:_|$)/],
  ["tx", /^(?:TXD?|DI)(\d*)(?:_|$)/],
  ["rx", /^(?:RXD?|RO)(\d*)(?:_|$)/],
  ["a", /^(?:A(?:_(?:P|POS|PLUS|N|NEG|MINUS))?|D_?P|DATA_?P|PLUS|POS)(\d*)(?:_|$)/],
  ["b", /^(?:B(?:_(?:N|NEG|MINUS|P|POS|PLUS))?|D_?N|DATA_?N|MINUS|NEG)(\d*)(?:_|$)/],
];

export function parseRs485Signal(s: SignalBinding): { bus: string; line: Rs485Line } {
  const tryParse = (raw: string): { bus: string; line: Rs485Line } | undefined => {
    const m = raw.toUpperCase().match(/^(.*?)(?:^|_)(RS_?485|MODBUS)(\d*)(?:_(\d+))?(?:_(.*))?$/);
    if (!m) return undefined;
    const rawPrefix = (m[1] ?? "").replace(/_+$/, "");
    const tail = m[5] ?? "";
    let line: Rs485Line = "other";
    let idx = m[3] || m[4] || "";
    for (const [name, re] of RS485_LINES) {
      const hit = tail.match(re);
      if (hit) { line = name; idx ||= hit[1]; break; }
    }
    const base = `${m[2].replace("_", "")}${idx}`;
    return { bus: rawPrefix ? `${rawPrefix}_${base}` : base, line };
  };
  return tryParse(s.name) ?? tryParse(s.net) ?? { bus: "RS485", line: "other" };
}

const TERM_REF = /^(?:R_?(?:(?:FD)?CAN\d*_?|RS_?485\d*_?)?(?:TERM(?:INATION)?|120R?)\d*|RT\d*|TERM\d*)(?:_.*)?$/i;
/** One half of a split (60 Ω + 60 Ω) terminator: two halves make one termination. */
const SPLIT_REF = /^R_?(?:(?:FD)?CAN\d*_?|RS_?485\d*_?)?SPLIT\d*(?:_.*)?$/i;
/** ISO 11898-2 allows 100–130 Ω per end; TIA-485 terminates 100–120 Ω cable at its impedance. */
export const terminationOk = (ohms: number) => ohms >= 100 && ohms <= 130;
/** ISO 11898-2 minimum DC differential load (two 120 Ω ends = 60 Ω nominal; three = 40 Ω overloads driver). */
export const TERM_OVERLOAD_OHMS = 45;
/** Effective bus resistance above 150 Ω leaves a 120 Ω twisted pair under-terminated. */
export const TERM_UNDER_OHMS = 150;
const round2 = (x: number) => Math.round(x * 100) / 100;
/** Resistance written plainly or as an RKM code, where the letter is the decimal point ("4k7", "120R"). */
const rkm = (digits: string, k: string | undefined, frac: string | undefined) =>
  Number(frac ? `${digits}.${frac}` : digits) * (k ? 1000 : 1);
const TRANSCEIVER = /(?:TJA10\d\d|TCAN10\d\d|SN65HVD\d+|MCP2551|MCP256[12]|ADM305\d|ISO1042|MAX48[357]|MAX348[35]|SP48[15]|(?:CAN|RS_?485)_?(?:XCVR|TRANSCEIVER))/i;

/** Interpret a whole segment once. A resistor appears on both wires, and the
 * same installation note is often repeated on both TX and RX. Neither adds a load. */
export function termination(lines: SignalBinding[]) {
  const can = isCanSignal(lines[0]);
  const protocol = can ? "CAN" : "RS-485";
  const field = lines.filter(fieldWire);
  const byRef = new Map<string, number>();
  for (const s of lines) {
    for (const t of s.terminators ?? []) {
      byRef.set(t.ref, t.ohms);
    }
  }
  // An empty list on either wire says the bus has none, whatever a part on the other is called.
  const none = byRef.size === 0 && lines.some(s => s.terminators?.length === 0);
  const listed = lines.flatMap(s => s.terminators || none ? [] : s.connectedComponents);
  const refOnly = new Set(listed.filter(r => TERM_REF.test(r) && !byRef.has(r)));
  const splitRefs = new Set(listed.filter(r => SPLIT_REF.test(r) && !byRef.has(r)));
  const noteValues: number[] = [];
  const legacyValues: number[] = [];
  let noteCount = 0;
  let notedTerminated = false;
  let missing = false;
  for (const s of lines) {
    const note = s.notes ?? "";
    if (/\b(?:no[\s_-]*term(?:ination)?|un-?terminated|not[\s_-]+terminated|missing[\s_-]*term(?:ination)?|term(?:ination)?\s*[:=]\s*(?:none|0|false|off))\b/i.test(note)) missing = true;
    const explicitCount = note.match(/\b(?:terminators?\s*[:=]\s*(\d+)|(\d+)\s*(?:terminators?\b|[x×]\s*120(?:r|Ω|\b)))/i);
    if (explicitCount) {
      const n = Number(explicitCount[1] ?? explicitCount[2]);
      if (/[x×]\s*120(?!\s*[km]|\.?\d)/i.test(note)) noteValues.push(120);
      noteCount = Math.max(noteCount, n);
      if (!n) missing = true;
    }
    if (/\bterminated\b/i.test(note)) notedTerminated = true;
    // Two halves in a row are one terminator.
    if (/\b60\s*(?:Ω|ohms?|r)\s*\+\s*60(?!\d)/i.test(note) || (/\bsplit\b/i.test(note) && /\b60\s*\+\s*60(?!\d)/.test(note))) { noteValues.push(120); continue; }
    const match = note.match(/\bterm(?:ination)?\s*[:=]?\s*(\d+(?:\.\d+)?)(?:\s*(k)|\s*r)?(\d*)/i)
      ?? note.match(/\b(\d+(?:\.\d+)?)(?:\s*(k)|r(?=\d))?(\d*)\s*(?:ohms?\b|Ω|r\b)(?=\s*(?:term|diff|split|$))/i);
    if (match) {
      const ohms = rkm(match[1], match[2], match[3]);
      if (Number.isFinite(ohms)) noteValues.push(ohms === 60 && /\bsplit\b/i.test(note) ? 120 : ohms);
    }
  }
  // Legacy field bindings used pullOhms for a differential resistor. A
  // pull explicitly wired to a rail is bias, never differential termination.
  for (const s of field) {
    if (s.pullOhms !== undefined && s.pull !== "up" && s.pull !== "down") legacyValues.push(s.pullOhms);
  }
  const effectivelyMissing = missing && byRef.size === 0;
  const named = [...refOnly, ...splitRefs], said = [...new Set([...noteValues, ...legacyValues])];
  // Where they disagree the lowest is the one that could overload the bus.
  const stated = said.length ? Math.min(...said) : undefined;
  const count = effectivelyMissing ? 0
    : Math.max(byRef.size + refOnly.size + Math.ceil(splitRefs.size / 2), noteCount, notedTerminated || stated !== undefined ? 1 : 0);
  // A terminator is of the value its part or a note gives. A name like R_TERM gives none, nor says it is fitted or where.
  const values = effectivelyMissing ? [] : [...byRef.values(), ...(stated === undefined ? [] : Array<number>(count - byRef.size).fill(stated))];
  const unvalued = count - values.length, onNames = unvalued > 0 && named.length > 0 && !noteCount && !notedTerminated;
  const conflict = said.length > 1 && values.length > byRef.size;
  const modeled = lines.some(s => s.terminators !== undefined || s.connectedComponents.some(c => TRANSCEIVER.test(c)))
    || field.some(s => can || s.connectedComponents.length > 0);
  if (!modeled && !missing && !count) return undefined;
  const parallel = (ohms: number[]) => ohms.some(r => r <= 0) ? 0 : Number((1 / ohms.reduce((g, r) => g + 1 / r, 0)).toPrecision(12));
  const effectiveOhms = count > 0 && !unvalued ? parallel(values) : undefined;
  // What the bus would carry with 120 Ω wherever no value is given: too much then is too much to leave unsaid.
  const known = values.length ? parallel(values) : Infinity, sure = !unvalued || known <= TERM_OVERLOAD_OHMS;
  const likelyOhms = sure ? known : parallel([...values, ...Array<number>(unvalued).fill(120)]);
  const at = `${round2(likelyOhms)} Ω effective${!sure ? `, if ${unvalued === count ? "each" : "each without a value"} is 120 Ω` : unvalued ? " from those of known value" : ""}`;
  const wrong = [...new Set([...values, ...(conflict ? said : [])].filter(v => !terminationOk(v)))];
  let severity: "error" | "warning" | undefined;
  let issue: string | undefined;
  let fix = "Fit 120 Ω across the pair at each end only";
  if (!count) {
    severity = "warning";
    issue = "has no 120 Ω differential termination modeled";
  } else if (likelyOhms <= TERM_OVERLOAD_OHMS) {
    severity = "error";
    issue = count > 2
      ? `is over-terminated with ${count} terminators (${at}, maximum 2 / minimum ${TERM_OVERLOAD_OHMS} Ω)`
      : `is over-terminated at ${at} (minimum ${TERM_OVERLOAD_OHMS} Ω to stay within transceiver drive current)`;
  } else if (count > 2) {
    severity = "warning";
    issue = `has ${count} terminators on one segment (${at}, maximum 2)`;
  } else if (effectiveOhms !== undefined && effectiveOhms > TERM_UNDER_OHMS) {
    severity = "warning";
    issue = count === 1
      ? `is under-terminated: models ${round2(effectiveOhms)} Ω termination instead of 120 Ω (above ${TERM_UNDER_OHMS} Ω)`
      : `is under-terminated at ${round2(effectiveOhms)} Ω effective across ${count} terminators (above ${TERM_UNDER_OHMS} Ω)`;
  } else if (wrong.length) {
    severity = "warning";
    issue = `models ${wrong.join(" Ω and ")} Ω termination instead of 120 Ω`;
  } else if (conflict) {
    severity = "warning";
    issue = `has notes that disagree on its termination: ${said.join(" Ω and ")} Ω`;
  } else if (onNames) {
    severity = "warning";
    issue = `has ${named.join(", ")} only by name: nothing gives a value, or says it is fitted across the pair`;
    fix = (refOnly.size ? `Give (terminator ${[...refOnly][0]} OHMS) for each that is` : "Where they are the two halves of one, say so in the note: split 60 Ω + 60 Ω") + ", or give (termination none)";
  } else if (unvalued) {
    severity = "warning";
    issue = `is said to be terminated, but nothing gives the value${values.length ? ` of ${unvalued} of its ${count} terminators` : ""}`;
    fix = "Give it in the note, such as 120 ohm termination, or as (terminator REF OHMS)";
  } else if (can && count === 1 && byRef.size === 1) {
    // Count actual parts, not an assumed count inferred from a label or note.
    severity = "warning";
    issue = field.length
      ? `has only one ${effectiveOhms} Ω termination across CANH/CANL. A complete high-speed segment needs both ends terminated`
      : `has one end modeled (${effectiveOhms} Ω), verify the far end of the high-speed bus`;
  }
  /** `values`: of each terminator that has one. `listed`: of the parts among them. `said`: what notes that disagree give for the rest. `unvalued`: how many have none, `onNames` where only their names say there are any. */
  return { protocol, count, values, listed: [...byRef.values()], said: conflict ? said : [], unvalued, onNames, effectiveOhms, severity, issue, fix };
}

/** Pair identity for matching PCB resistors. TX/RX, DE and bias rails are not field wires. */
export function fieldWire(s: SignalBinding) {
  if (isCanSignal(s)) {
    const { bus, line, side } = parseCanSignal(s);
    if (side === "field") return { bus, line };
  } else if (isRs485Signal(s)) {
    const { bus, line } = parseRs485Signal(s);
    if (line === "a" || line === "b") return { bus, line };
  }
}
