// Deterministic, XSS-safe shop-floor pinout & harness wiring documentation
// export (SVG diagram + GitHub-Flavored Markdown table) generated directly
// from a verified HardwareContract, board catalog metadata, and lint report.

import type { BoardCatalog, BoardMeta, PinMeta } from "./catalog.ts";
import { isCanSignal, isRs485Signal, parseCanSignal, parseRs485Signal, termination } from "./differential.ts";
import { analyzeContract, boardPullup, type LintReport } from "./lint.ts";
import { railsFor, type LdoHeat } from "./power.ts";
import type { EndstopSpec, HardwareContract, IndicatorSpec, LogicLevels, PowerRail, SignalBinding } from "./schema.ts";

export type DiagramFormat = "svg" | "md";

export interface DiagramOptions {
  catalog?: BoardCatalog;
  /** Optional title override; defaults to contract.name. */
  title?: string;
}

export type SignalCategory = "estop" | "bus" | "actuator" | "endstop" | "indicator" | "sensor" | "gpio";

export interface WiringRow {
  signal: SignalBinding;
  mcuPin: string;
  headerPin: string;
  group: string;
  category: SignalCategory;
  directionLabel: string;
  railLabel: string;
  voltageV: number;
  currentMa?: number;
  currentLabel: string;
  pullTermLabel: string;
  targetLabel: string;
  /** "unchecked" where the catalog has no such board, so that no rule for its pins ran. */
  lintStatus: "ok" | "warn" | "error" | "unchecked";
  lintCodes: string[];
}

/** An input whose name, net or note says e-stop. That it is one, or stops anything, is not known. */
export interface EstopInput { signal: string; mcuPin: string; headerPin: string; source: string; detail: string }

export interface RailBudgetRow {
  name: string;
  voltageV: number;
  budgetMa?: number;
  isOnboard3v3: boolean;
  continuousMa: number;
  peakStallMa: number;
  ldo?: LdoHeat;
  stages?: { label: string; status: "ok" | "warn" | "error" }[];
  currentStatus?: "ok" | "warn" | "error";
  utilizationPct?: number;
  minHeadroomPct: number;
  headroomMa?: number;
  loads: string[];
  supplyMode: string;
  /** The loads on it, or on what it feeds, whose draw nobody says, or that may be on another rail: `continuousMa` is the least. */
  unknown?: string[];
  unknownPeak?: boolean;
  /** "unspecified": it states nothing to hold it to. */
  status: "ok" | "warn" | "error" | "unspecified";
}

export interface GpioBankBudgetRow {
  name: string;
  usedMa: number;
  maxMa: number;
  utilizationPct: number;
  /** Driven pins that state a current, and those that do not. */
  pinCount: number;
  unstated: number;
  /** "incomplete": within the limit as far as the pins say. */
  status: "ok" | "warn" | "error" | "incomplete";
}

export interface WiringModel {
  title: string;
  contract: HardwareContract;
  board?: BoardMeta;
  lint: LintReport;
  rows: WiringRow[];
  estopInputs: EstopInput[];
  railBudgets: RailBudgetRow[];
  gpioBanks: GpioBankBudgetRow[];
  busCount: number;
}

// ---------------------------------------------------------------------------
// Strict XML / SVG & Markdown escaping (XSS-safe, deterministic)

/** Strip characters invalid in XML 1.0 (C0 controls, the U+FFFE/U+FFFF noncharacters, unpaired
 *  surrogates) and escape all XML special chars. */
export function escapeXml(raw: string): string {
  const clean = raw.replace(/[\x00-\x08\x0B\x0C\x0E-\x1F\x7F\uFFFE\uFFFF]|[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/g, "");
  return clean
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

/** Escape a string for safe inclusion inside a single GFM table cell (no raw HTML or broken pipes/newlines). */
export function escapeMarkdownCell(raw: string): string {
  const clean = raw
    .replace(/[\x00-\x08\x0B\x0C\x0E-\x1F\x7F]/g, "")
    .replace(/[\r\n]+/g, " ")
    .trim();
  return clean
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/\|/g, "\\|")
    .replace(/`/g, "\\`");
}

const round2 = (x: number) => Math.round(x * 100) / 100;
const round1 = (x: number) => Math.round(x * 10) / 10;

function formatOhms(ohms: number): string {
  if (ohms >= 1_000_000) return `${round2(ohms / 1_000_000)} MΩ`;
  if (ohms >= 1_000) return `${round2(ohms / 1_000)} kΩ`;
  return `${round2(ohms)} Ω`;
}

/** Over its limit by however little, a bank is seen to be. */
const formatUsed = (b: GpioBankBudgetRow) => b.status === "error" && b.usedMa < 1000 ? `${Number(b.usedMa.toPrecision(6))} mA` : formatCurrent(b.usedMa);

function formatCurrent(ma: number | undefined): string {
  if (ma === undefined) return "—";
  if (ma > 0 && ma < 0.01) return `${Number((ma * 1000).toPrecision(3))} µA`;
  if (ma >= 1000) return `${round2(ma / 1000)} A`;
  return `${round2(ma)} mA`;
}

const displayWatts = (watts: number) => Number(watts.toPrecision(4));

/** A sum with something unknown left out of it. */
const atLeast = (ma: number, unknown: unknown) => `${unknown ? "≥ " : ""}${formatCurrent(ma)}`;

function heatLabel(h: LdoHeat, unknown?: boolean): string {
  const note = h.severity === "error" ? ` · over ${h.limitW} W` : h.severity === "warning" ? " · check cooling" : "";
  return `LDO heat ${unknown ? "≥ " : ""}${displayWatts(h.watts)} W${note}`;
}

function headroomLabel(r: RailBudgetRow): string {
  if (r.unknown && r.budgetMa !== undefined && r.headroomMa === undefined) return "unknown";
  if (!r.loads.length || r.headroomMa === undefined) return "—";
  return r.headroomMa < 0 ? `${atLeast(Math.abs(r.headroomMa), r.unknown)} over` : `${formatCurrent(r.headroomMa)} free`;
}

function formatVolts(v: number): string {
  return `${round2(v)} V`;
}

/** Truncate by code point, so a cut never splits a surrogate pair (an emoji) in half. */
function truncateText(text: string, maxChars: number): string {
  const chars = Array.from(text);
  if (maxChars <= 1) return chars.slice(0, Math.max(0, maxChars)).join("");
  if (chars.length <= maxChars) return text;
  return `${chars.slice(0, maxChars - 1).join("")}…`;
}

// ---------------------------------------------------------------------------
// Classification & wiring model assembly

const ESTOP_RE = /(?:^|_)(?:E_?STOP|EMERGENCY_STOP)(?:_|$|\d)/i;
// A contract holds pins and nets: neither the power path past the MCU nor what the firmware does.
const STOP_UNVERIFIED = "Not verified: that it is a working stop, what it cuts, or how soon. This sheet shows its input wiring only. Check the loop and the power path, and test the firmware.";
const NC_NOTE_RE = /^(?:NC|normally[ -]closed) \w*(?:switch|contact)\b/i;
const PASSIVE_REF_RE = /^(?:R|RN|RP|C|L|FB|D|TVS|ESD|TP|F)(?:\d|_|$)/i;
function isEstopInput(s: SignalBinding): boolean {
  return s.direction === "input" && (ESTOP_RE.test(s.name) || ESTOP_RE.test(s.net) || /\be-?stop\b/i.test(s.notes ?? ""));
}

function inferBusGroup(s: SignalBinding): string | undefined {
  const u = s.name.toUpperCase();
  if (s.direction === "i2c") {
    const m = u.match(/^(.*?)(?:^|_)(SDA|SCL)(\d+)?/);
    const pre = (m?.[1] ?? "").replace(/_+$/, "");
    const idx = m?.[3] ?? "";
    const bus = pre ? (idx && !pre.endsWith(idx) ? `${pre}_${idx}` : pre) : (idx ? `I2C${idx}` : "I2C");
    return `BUS: ${bus}`;
  }
  if (isCanSignal(s)) return `BUS: ${parseCanSignal(s).bus}`;
  if (isRs485Signal(s)) return `BUS: ${parseRs485Signal(s).bus}`;
  if (s.direction === "spi") {
    const m = u.match(/^(.*?)(?:^|_)(MOSI|MISO|COPI|CIPO|SCLK|SCK|NSS|CSN|CS|SS|CE)(\d+)?/);
    const pre = (m?.[1] ?? "").replace(/_+$/, "");
    return `BUS: ${pre || "SPI"}`;
  }
  if (s.direction === "uart") {
    const m = u.match(/^(.*?)(?:^|_)(?:U(\d+))?(TXD?|RXD?)(\d+)?/);
    const pre = (m?.[1] ?? "").replace(/_+$/, "");
    const idx = m?.[2] ?? m?.[4] ?? "";
    return `BUS: ${pre || (idx ? `UART${idx}` : "UART")}`;
  }
  return undefined;
}

function classifySignal(
  s: SignalBinding,
  actuator: string | undefined,
  endstop: EndstopSpec | undefined,
  indicator: IndicatorSpec | undefined,
): { category: SignalCategory; group: string } {
  if (isEstopInput(s)) return { category: "estop", group: "SAFETY / E-STOP" };
  const bus = inferBusGroup(s);
  if (bus) return { category: "bus", group: bus };
  if (actuator) return { category: "actuator", group: `ACTUATOR: ${actuator}` };
  if (s.role?.startsWith("motor-") || s.direction === "pwm" || s.direction === "step-dir") {
    return { category: "actuator", group: /FAN/i.test(s.name) ? "COOLING / PWM" : "ACTUATOR / PWM" };
  }
  if (endstop || s.role === "endstop") return { category: "endstop", group: "ENDSTOPS" };
  if (indicator || s.role === "led") return { category: "indicator", group: "INDICATORS" };
  if (s.direction === "adc" || s.role === "sensor" || /TACH|SENSE|TEMP/i.test(s.name)) return { category: "sensor", group: "SENSORS" };
  return { category: "gpio", group: "GPIO" };
}

const CATEGORY_ORDER: Record<SignalCategory, number> = {
  estop: 0,
  actuator: 1,
  bus: 2,
  endstop: 3,
  sensor: 4,
  indicator: 5,
  gpio: 6,
};

function formatDirection(s: SignalBinding, isNc: boolean): string {
  const dirMap: Record<string, string> = {
    input: "IN",
    output: "OUT",
    bidirectional: "BIDIR",
    pwm: "PWM",
    adc: "ADC",
    i2c: "I2C",
    spi: "SPI",
    uart: "UART",
    can: "CAN",
    rs485: "RS-485",
    "step-dir": "STEP/DIR",
  };
  const d = dirMap[s.direction] ?? s.direction.toUpperCase();
  if (s.direction === "i2c") return `I2C · ${s.driveMode ?? "open-drain"}`;
  if (s.direction === "can") return "CAN · bus";
  if (s.direction === "rs485") return "RS-485 · bus";
  if (s.direction === "spi" || s.direction === "uart") return `${d} · ${s.polarity === "active-low" ? "act-low" : "push-pull"}`;
  if (s.stuckAt) return `${d} · always ${s.stuckAt} (!)`;
  const pol = s.polarity === "active-low" ? "active-low" : "active-high";
  return isNc ? `${d} · ${pol} (NC)` : `${d} · ${pol}`;
}

function formatPullOrTerm(s: SignalBinding, pinMeta: PinMeta | undefined, sharedPull: boolean, term: ReturnType<typeof termination>): string {
  if (s.direction === "i2c") {
    if (s.pull === "up") return s.pullOhms ? `${formatOhms(s.pullOhms)} PU` : "PU";
    if (s.pull === "down") return s.pullOhms ? `${formatOhms(s.pullOhms)} PD (!)` : "PD (!)";
    const fixed = boardPullup(pinMeta);
    return fixed ? `${fixed} on-board PU` : sharedPull ? "shared PU" : "no PU (!)";
  }
  if (term) {
    if (!term.count) return "no 120 Ω term (!)";
    const mark = term.issue ? " (!)" : "";
    if (!term.values.length) return term.onNames ? `term value not given${mark}` : `terminated, no value${mark}`;
    const each = [...Map.groupBy(term.said.length ? term.listed : term.values, v => v)].map(([v, same]) => `${same.length > 1 ? same.length + " × " : ""}${formatOhms(v)}`);
    if (term.said.length) each.push(term.said.map(formatOhms).join(" or "));
    return `${each.join(" + ")} diff term${term.unvalued ? ` + ${term.unvalued} unknown` : ""}${mark}`;
  }
  if (s.pull === "up") return s.pullOhms ? `${formatOhms(s.pullOhms)} PU` : "ext PU";
  if (s.pull === "down") return s.pullOhms ? `${formatOhms(s.pullOhms)} PD` : "ext PD";
  if (s.pull === "none" && s.direction === "input") return "internal/none";
  return "—";
}

function levels(p?: LogicLevels): string {
  if (!p) return "";
  return [["VIH≥", p.vihMinV], ["VIL≤", p.vilMaxV], ["VOH≥", p.vohMinV], ["VOL≤", p.volMaxV]]
    .map(([label, v]) => v === undefined ? "" : ` ${label}${v}V`).join("");
}

function formatTargets(s: SignalBinding, extraRefs: string[]): string {
  const all = [...new Set([...extraRefs, ...s.connectedComponents].filter(Boolean))];
  const primary = all.filter((c) => !PASSIVE_REF_RE.test(c)).sort();
  const passive = all.filter((c) => PASSIVE_REF_RE.test(c)).sort();
  const ordered = [...primary, ...passive];
  const labels = ordered.map(ref => {
    const c = s.componentFacts?.find(f => f.ref === ref);
    const target = c?.connectorPins?.map(n => `${ref}.${n}`).join(", ") ?? ref;
    return target + (c?.driveMode ? " " + c.driveMode : "") + levels(c)
      + (c?.maxInputV !== undefined ? ` IN≤${c.maxInputV}V` : "")
      + (c?.outputMaxV !== undefined ? ` OUT≤${c.outputMaxV}V` : "");
  });
  const mcu = levels(s);
  if (mcu) labels.unshift(s.mcuPin + mcu);
  return labels.join(", ") || "—";
}

function domainLabel(contract: HardwareContract, rails: PowerRail[], s: SignalBinding): string {
  // The board's own 3.3 V is named only as the other choice: it is on no list a reader could look it up in.
  const on = railsFor(railsFor(contract.rails, s.railVoltageV).length ? rails : [], s.railVoltageV, s.supplyRail).map(r => r.name);
  const volts = formatVolts(s.railVoltageV);
  return !on.length ? volts : on.length === 1 ? `${on[0]} (${volts})` : `${volts} (rail not given: ${on.join(" or ")})`;
}

/** Build the deterministic structured wiring model used by both SVG and Markdown exports. */
export function buildWiringModel(contract: HardwareContract, opts: DiagramOptions = {}): WiringModel {
  const { lint, board, resolvedPins, banks, rails } = analyzeContract(contract, opts);
  const supplied = rails.map(({ name, voltageV }) => ({ name, voltageV }));

  const actuatorBySig = new Map<string, string>();
  for (const a of contract.actuators) {
    for (const sigName of Object.values(a.driveSignals)) {
      if (sigName) actuatorBySig.set(sigName, a.name);
    }
  }
  const endstopBySig = new Map(contract.endstops.map(e => [e.signal, e]));
  const indicatorBySig = new Map(contract.indicators.map(i => [i.signal, i]));
  const pulledUp = new Set(contract.signals.filter(s => s.pull === "up" || boardPullup(resolvedPins.get(s))).map(s => s.net));
  const segments = Map.groupBy(contract.signals.filter(s => isCanSignal(s) || isRs485Signal(s)), inferBusGroup);
  const terms = new Map(Array.from(segments, ([group, lines]) => [group, termination(lines)]));
  const diagsBySig = Map.groupBy(lint.diagnostics.filter(d => d.signal), d => d.signal);

  const rows: WiringRow[] = contract.signals.map((s) => {
    const pinMeta = resolvedPins.get(s);
    const headerPin =
      pinMeta?.headerPin
      ?? (contract.board.header && s.physicalPin !== undefined
        ? `${contract.board.header}.${s.physicalPin}`
        : s.physicalPin !== undefined
          ? `P${s.physicalPin}`
          : "—");
    const es = endstopBySig.get(s.name);
    const ind = indicatorBySig.get(s.name);
    const { category, group } = classifySignal(s, actuatorBySig.get(s.name), es, ind);
    // For a switch that is no endstop only a note tells: the extractor's (extract/pcb.ts), or one that opens by naming the contact.
    const isNc = es?.normallyClosed ?? (NC_NOTE_RE.test(s.notes ?? "")
      || s.connectedComponents.some((c) => s.notes?.includes(`${c} is normally closed: the pin reads `)));
    const extraRefs: string[] = [];
    if (es?.pcbSwitch) extraRefs.push(es.pcbSwitch);
    if (ind?.pcbComponent) extraRefs.push(ind.pcbComponent);
    const sigDiags = diagsBySig.get(s.name) ?? [];
    const lintStatus: WiringRow["lintStatus"] = sigDiags.some((d) => d.severity === "error")
      ? "error"
      : sigDiags.some((d) => d.severity === "warning")
        ? "warn"
        : board ? "ok" : "unchecked";
    const pullIssue = sigDiags.some(d => d.code === "i2c-pullup-strong") ? " · strong"
      : sigDiags.some(d => d.code === "i2c-pullup-weak") ? " · weak" : "";

    return {
      signal: s,
      mcuPin: s.mcuPin,
      headerPin,
      group,
      category,
      directionLabel: formatDirection(s, isNc),
      railLabel: domainLabel(contract, supplied, s),
      voltageV: s.railVoltageV,
      currentMa: s.maxCurrentMa,
      currentLabel: formatCurrent(s.maxCurrentMa),
      pullTermLabel: formatPullOrTerm(s, pinMeta, pulledUp.has(s.net), terms.get(group)) + pullIssue,
      targetLabel: formatTargets(s, extraRefs),
      lintStatus,
      lintCodes: [...new Set(sigDiags.map((d) => d.code))],
    };
  });

  rows.sort((a, b) =>
    CATEGORY_ORDER[a.category] - CATEGORY_ORDER[b.category]
    || a.group.localeCompare(b.group)
    || (a.signal.gpioNumber ?? 9999) - (b.signal.gpioNumber ?? 9999)
    || a.signal.name.localeCompare(b.signal.name),
  );

  const estopInputs = rows.filter((r) => r.category === "estop").map((r) => ({
    signal: r.signal.name,
    mcuPin: r.mcuPin,
    headerPin: r.headerPin,
    source: r.targetLabel,
    detail: `${r.directionLabel.replace("IN · ", "")} · ${r.pullTermLabel}`,
  }));

  const railBudgets: RailBudgetRow[] = rails.map(b => {
    const currentStatus = b.overloaded ? "error"
      : b.lowHeadroom || b.stallOver || b.unchecked.length ? "warn" : "ok";
    const stages: NonNullable<RailBudgetRow["stages"]> = [];
    // What carries the whole rail is not settled by part of its load.
    const asked = b.unknown.length ? "warn" : "ok";
    const d = b.blocker;
    if (d) {
      const kind = { schottky: "Schottky", "p-fet": "P-FET", "ideal-diode": "ideal diode" }[d.kind];
      const gate = d.kind === "p-fet" ? ` · Vgs ${d.gateV} V${d.gateClampV !== undefined && d.gateClampV < d.volts ? " clamped" : ""} / ${d.vgsMaxV} V max` : "";
      stages.push({
        label: `Reverse polarity · ${kind} · rated ${d.reverseVoltageV} V / ${d.maxCurrentMa} mA · need ≥ ${d.volts} V / ${round2(b.continuousMa)} mA${b.unknown.length ? " and what is unknown" : ""}`,
        status: d.underVoltage || d.underCurrent ? "error" : asked,
      }, {
        label: `${kind} loss ${b.unknown.length ? "≥ " : ""}${displayWatts(d.watts)} W / ${d.maxPowerW} W${gate}`,
        status: d.overheated || d.gateOverstress ? "error" : asked,
      });
    }
    for (const p of b.protections) {
      const device = { fuse: "Fuse", breaker: "Breaker", ptc: "PTC", efuse: "eFuse" }[p.kind];
      const path = p.ampacityMa === undefined ? "" : ` · path ${p.ampacityMa} mA`;
      stages.push({
        label: `${p.load ? p.load + " · " : ""}${device} ${p.voltageRatingV} V · hold ${p.holdMa} mA · trip ${p.tripMa} mA${path}`,
        status: p.undersized || p.overAmpacity || p.underVoltage ? "error" : p.overSource || p.upstream || p.ampacityUnknown ? "warn" : p.load ? "ok" : asked,
      });
    }
    // What was looked at and found without a fault; nothing here calls the wiring safe.
    for (const w of b.wires) {
      const p = w.protector, r = w.rating;
      stages.push({
        label: r ? `${w.wire} · ${r.size} · ${w.ma === undefined ? "load unknown" : `${round2(w.ma)} mA`} / ${Math.floor(r.ampacityMa)} mA at ${r.ambientC} °C, ${r.conductors} together · ${p ? `trips by ${p.tripMa} mA${p.devices.length > 1 ? `, ${p.devices.length} devices together` : ""}` : "unprotected"}`
          : `${w.wire} · size unknown`,
        status: w.overloaded || w.overTrip ? "error" : p && r && w.ma !== undefined ? "ok" : "warn",
      });
    }
    for (const d of b.drops) stages.push({
      label: `${d.load} · ${d.dropPct === undefined ? "drop unknown" : `drops ${d.dropPct}% / ${d.maxDropPct}%`} over ${round2(d.lengthMm)} mm there and back`,
      status: d.overDrop ? "error" : d.dropPct === undefined ? "warn" : "ok",
    });
    for (const f of b.unknownFuses) stages.push({ label: `Fuse ${f} · rating unknown`, status: "warn" });
    for (const sw of b.switches) {
      const kind = sw.topology ? ` · ${sw.topology} ${sw.channel === "p-ch" ? "P" : "N"}-ch` : "";
      const off = sw.offV !== undefined && sw.offV > 0 ? ` · off ${sw.offV} V` : "";
      const gate = sw.peakV === undefined ? "gate at full output" : "gate";
      const peak = sw.peakV === undefined ? "unknown" : `${sw.peakV} V`;
      const oxide = sw.vgsMaxV === undefined ? "" : ` · Vgs peak ${peak} / ${sw.vgsMaxV} V max`;
      stages.push({
        label: `${sw.load}${kind} · ${gate} ${sw.driveV} V / ${sw.vgsOnV} V min${off}${oxide} · fully on ${displayWatts(sw.watts)} W / ${sw.maxPowerW} W`,
        status: sw.underDriven || sw.overheated || sw.overStressed || sw.stuckOn ? "error" : sw.leaky ? "warn" : "ok",
      });
      const { vds, flyback } = sw;
      if (vds) stages.push({
        label: `${sw.load} · Vds max ${vds.maxV} V · rail ${Math.abs(b.voltageV)} V${flyback ? ` · target ≥ ${vds.targetV} V` : ""}`,
        status: vds.belowRail ? "error" : vds.lowMargin ? "warn" : "ok",
      });
      if (flyback === "integrated") stages.push({ label: `${sw.load} · integrated flyback clamp`, status: "ok" });
      const need = ` · need ≥ ${Math.abs(b.voltageV)} V / ${sw.ma} mA`;
      if (flyback === "missing") stages.push({ label: `${sw.load} · missing flyback diode${need}`, status: "error" });
      if (typeof flyback === "object") {
        const undersized = flyback.underVoltage || flyback.underCurrent, d = flyback.diode;
        // Green only when the board proves the band is on the positive terminal.
        const band = flyback.reversed ? `REVERSED${d ? ` (${d.ref} anode on ${d.anodeNet})` : ""}`
          : flyback.misdeclared ? `positive on board (${d!.ref}), declared negative`
          : d ? `positive (${d.ref} on ${d.cathodeNet})` : `${flyback.cathode ? "positive " : ""}UNVERIFIED`;
        stages.push({
          label: `${sw.load} · flyback Vr ${flyback.reverseVoltageV} V / If ${flyback.forwardCurrentMa} mA · cathode ${band}${undersized ? need : ""}`,
          status: undersized || flyback.reversed || flyback.misdeclared ? "error" : flyback.unverified ? "warn" : "ok",
        });
      }
    }
    return {
      name: b.name,
      voltageV: b.voltageV,
      budgetMa: b.budgetMa,
      isOnboard3v3: b.isOnboard3v3,
      continuousMa: b.continuousMa,
      peakStallMa: b.peakStallMa,
      // With a draw unknown, both stand only as proof that it is too much.
      utilizationPct: b.unknown.length && !b.overloaded ? undefined : b.utilizationPct,
      minHeadroomPct: b.minHeadroomPct,
      headroomMa: !b.entries.length || b.budgetMa === undefined || (b.unknown.length > 0 && !b.overloaded) ? undefined : Number((b.budgetMa - b.continuousMa).toPrecision(12)),
      loads: b.entries.map(e => `${e.name} (${e.unplacedMa !== undefined ? `${formatCurrent(e.unplacedMa)}, rail not given` : e.unknown?.[0] === e.name ? "unknown" : atLeast(e.ma, e.unknown)}${e.unknownPeak && !e.unknown ? ", stall unknown" : ""})`),
      ...(b.unknown.length && { unknown: b.unknown }), ...(b.unknownPeak && { unknownPeak: true }),
      supplyMode: b.supplyMode,
      ...(b.heat && { ldo: b.heat, currentStatus }),
      ...(stages.length && { stages, currentStatus }),
      status: b.heat?.severity === "error" || currentStatus === "error" || stages.some(s => s.status === "error") ? "error"
        : b.heat?.severity === "warning" || stages.some(s => s.status === "warn") ? "warn"
        : currentStatus === "ok" && b.budgetMa === undefined && (b.unknown.length || (!b.heat && !stages.length)) ? "unspecified" : currentStatus,
    };
  });

  // GPIO package & bank current budgets.
  const gpioBanks: GpioBankBudgetRow[] = banks.map((b) => {
    const pct = round1((b.ma / b.maxMa) * 100);
    return { name: b.name, usedMa: b.ma, maxMa: b.maxMa, utilizationPct: pct, pinCount: b.entries.length, unstated: b.unstated.length,
      status: b.ma > b.maxMa ? "error" : pct > 80 ? "warn" : b.unstated.length ? "incomplete" : "ok" };
  });

  const busCount = new Set(rows.filter((r) => r.category === "bus").map((r) => r.group)).size;

  return {
    title: opts.title ?? contract.name,
    contract,
    board,
    lint,
    rows,
    estopInputs,
    railBudgets,
    gpioBanks,
    busCount,
  };
}

// ---------------------------------------------------------------------------
// Markdown Pinout & Harness Wiring Table Export

function renderMarkdown(m: WiringModel): string {
  const { contract } = m;
  const ec = escapeMarkdownCell;
  const L: string[] = [];

  L.push(`# ${ec(m.title)} — Pinout & Harness Wiring Sheet`);
  L.push("");
  L.push("Signal connections only. Field wiring beyond the listed devices is not shown.", "");
  L.push(`- **Board:** ${ec(contract.board.boardId)}${m.board?.mcu ? ` (${ec(m.board.mcu)})` : ""}`);
  L.push(`- **MCU Ref:** ${ec(contract.board.mcuRef)} · **Logic Domain:** ${formatVolts(contract.board.logicVoltageV)}`);
  L.push(`- **Contract Hash:** \`${ec(contract.contractHash)}\``);
  L.push(`- **Pin-Safety & Bus Lint:** ${m.lint.ok ? "PASS" : "FAIL"} (${m.lint.errors.length} error(s), ${m.lint.warnings.length} warning(s))`);
  L.push("");

  if (m.estopInputs.length) {
    L.push("## Inputs Labelled E-Stop");
    L.push("");
    for (const inp of m.estopInputs) {
      L.push(`- **Input:** ${ec(inp.signal)} via ${ec(inp.source)} -> \`${ec(inp.mcuPin)}\` (${ec(inp.headerPin)}) · ${ec(inp.detail)}`);
    }
    L.push(`- **${STOP_UNVERIFIED.replace(": ", ":** ")}`);
    L.push("");
  }

  L.push("## Pinout & Bus Wiring Table");
  L.push("");
  L.push("| MCU Pin | Header | Signal | Bus / Group | Direction & Polarity | Voltage Domain | Current | Pull / Termination | Target Connector / Devices | Lint |");
  L.push("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |");
  for (const r of m.rows) {
    const status = r.lintStatus === "ok" ? "OK" : r.lintStatus === "unchecked" ? "UNCHECKED" : r.lintStatus === "warn" ? `WARN (${r.lintCodes.join(", ")})` : `ERR (${r.lintCodes.join(", ")})`;
    L.push(
      `| ${ec(r.mcuPin)} | ${ec(r.headerPin)} | ${ec(r.signal.name)} | ${ec(r.group)} | ${ec(r.directionLabel)} | ${ec(r.railLabel)} | ${ec(r.currentLabel)} | ${ec(r.pullTermLabel)} | ${ec(r.targetLabel)} | ${ec(status)} |`,
    );
  }
  L.push("");

  if (m.railBudgets.length || m.gpioBanks.length) {
    L.push("## Power Rail & GPIO Bank Budgets");
    L.push("");
    if (m.railBudgets.length) {
      L.push("| Rail | Voltage | Continuous | Peak Stall | Budget | Utilization | Headroom | Mode | Status | Loads |");
      L.push("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |");
      for (const r of m.railBudgets) {
        let budget = r.budgetMa !== undefined ? `${formatCurrent(r.budgetMa)}${r.isOnboard3v3 ? " (LDO)" : ""}` : "unspecified";
        if (r.ldo) budget += ` · ${heatLabel(r.ldo, !!r.unknown)}`;
        for (const stage of r.stages ?? []) budget += ` · ${stage.label}`;
        const util = r.utilizationPct !== undefined ? `${r.unknown ? "≥ " : ""}${r.utilizationPct}%` : "—";
        const loads = r.loads.length ? r.loads.join(", ") : "—";
        L.push(
          `| ${ec(r.name)} | ${formatVolts(r.voltageV)} | ${atLeast(r.continuousMa, r.unknown)} | ${atLeast(r.peakStallMa, r.unknownPeak)} | ${ec(budget)} | ${util} | ${headroomLabel(r)} | ${ec(r.supplyMode)} | ${r.status === "unspecified" ? "—" : r.status.toUpperCase()} | ${ec(loads)} |`,
        );
      }
      L.push("");
    }
    if (m.gpioBanks.length) {
      L.push("| GPIO Bank | Driven Pins | Combined Current | Limit | Utilization | Status |");
      L.push("| --- | --- | --- | --- | --- | --- |");
      for (const b of m.gpioBanks) {
        L.push(`| ${ec(b.name)} | ${b.pinCount + b.unstated}${b.unstated ? ` (${b.unstated} with no current stated)` : ""} | ${b.unstated ? "≥ " : ""}${formatUsed(b)} | ${formatCurrent(b.maxMa)} | ${b.unstated ? "≥ " : ""}${b.utilizationPct}% | ${b.status.toUpperCase()} |`);
      }
      L.push("");
    }
  }

  if (m.lint.diagnostics.length) {
    L.push("## Lint Diagnostics");
    L.push("");
    for (const d of [...m.lint.errors, ...m.lint.warnings]) {
      L.push(`- **${d.severity.toUpperCase()}** \`[${ec(d.code)}]\`: ${ec(d.message)}`);
    }
    L.push("");
  }

  return `${L.join("\n")}\n`;
}

// ---------------------------------------------------------------------------
// Shop-Floor SVG Pinout & Harness Wiring Diagram Export

interface Palette {
  stroke: string;
  fill: string;
  text: string;
  badgeFill: string;
}

const CATEGORY_PALETTE: Record<SignalCategory, Palette> = {
  estop:     { stroke: "#DC2626", fill: "#FEF2F2", text: "#991B1B", badgeFill: "#FEE2E2" },
  actuator:  { stroke: "#D97706", fill: "#FFFBEB", text: "#92400E", badgeFill: "#FEF3C7" },
  bus:       { stroke: "#2563EB", fill: "#EFF6FF", text: "#1E40AF", badgeFill: "#DBEAFE" },
  endstop:   { stroke: "#0D9488", fill: "#F0FDFA", text: "#115E59", badgeFill: "#CCFBF1" },
  sensor:    { stroke: "#7C3AED", fill: "#F5F3FF", text: "#5B21B6", badgeFill: "#EDE9FE" },
  indicator: { stroke: "#059669", fill: "#ECFDF5", text: "#065F46", badgeFill: "#D1FAE5" },
  gpio:      { stroke: "#475569", fill: "#F8FAFC", text: "#334155", badgeFill: "#E2E8F0" },
};

const FONT_SANS = "'Liberation Sans', 'Inter', Arial, sans-serif";
const FONT_MONO = "'Liberation Mono', 'DejaVu Sans Mono', monospace";

// Wrap at word boundaries where possible, preserving long part numbers and
// splitting only between code points. Size rows from the exact lines drawn.
function wrapLabel(text: string, limit: number): string[] {
  const chars = Array.from(text);
  const lines: string[] = [];
  for (let start = 0; start < chars.length;) {
    let end = Math.min(start + limit, chars.length);
    if (end < chars.length) {
      const chunk = chars.slice(start, end + 1);
      const comma = chunk.lastIndexOf(",");
      const space = comma >= 0 && comma < limit ? comma + 1 : chunk.lastIndexOf(" ");
      if (space > 0) end = start + space;
    }
    lines.push(chars.slice(start, end).join(""));
    start = end + Number(chars[end] === " ");
  }
  return lines;
}

/** Break between " · " fields first so a rating never splits from its unit. */
function wrapFields(text: string, limit: number): string[] {
  const lines: string[] = [];
  for (const field of text.split(" · ")) {
    const joined = lines.length ? `${lines[lines.length - 1]} · ${field}` : "";
    if (joined && Array.from(joined).length <= limit) lines[lines.length - 1] = joined;
    else lines.push(...wrapLabel(field, limit));
  }
  return lines;
}

function spans(lines: string[], x: number, y: number): string {
  return lines.map((line, i) => `<tspan x="${x}" y="${y + i * 14}">${escapeXml(line)}</tspan>`).join("");
}

function voltageColor(v: number): string {
  if (v <= 1.8) return "#5B21B6";
  if (v <= 3.3) return "#1E40AF";
  if (v <= 5) return "#115E59";
  if (v <= 12) return "#92400E";
  return "#991B1B";
}

function renderSvg(m: WiringModel): string {
  const { contract } = m;
  const W = 1400;
  const M = 28;
  const CONTENT_W = W - 2 * M; // 1344

  // Compute section heights deterministically before opening <svg> so height is exact.
  const HEADER_H = 88;
  const GAP = 20;
  const boxes = m.estopInputs.length ? [
    { w: 320, top: "INPUT", sub: m.estopInputs.map(i => `${i.signal} (${i.source}) · ${i.detail}`).join(", ") },
    { w: 226, top: `MCU · ${contract.board.mcuRef}`, sub: m.estopInputs.map(i => `${i.mcuPin} · header ${i.headerPin}`).join(", ") },
    { w: 696, top: "WHAT IT STOPS", sub: STOP_UNVERIFIED },
  ].map(b => ({ ...b, lines: wrapLabel(b.sub, Math.floor((b.w - 20) / 6.5)) })) : [];
  const boxH = 26 + 14 * Math.max(1, ...boxes.map(b => b.lines.length));
  const ESTOP_H = m.estopInputs.length ? boxH + 42 : 0;

  const SCHEM_TITLE_H = 28;
  const SCHEM_HEADER_H = 34;
  let routeHeight = 0;
  const routes = m.rows.map(r => {
    const group = wrapLabel(r.group.replace(/^ACTUATOR: /, ""), 18);
    const targets = wrapLabel(r.targetLabel, 31);
    const height = Math.max(36, 12 + 14 * Math.max(group.length, targets.length));
    const top = routeHeight;
    routeHeight += height;
    return { top, height, group, targets };
  });
  const schemBodyH = Math.max(36, routeHeight) + 16;
  const SCHEM_H = SCHEM_TITLE_H + SCHEM_HEADER_H + schemBodyH;

  const cols: { label: string; x: number; w: number; maxCh: number; mono?: boolean }[] = [
    { label: "MCU PIN",     x: M + 0,    w: 94,  maxCh: 10, mono: true },
    { label: "HEADER",      x: M + 94,   w: 72,  maxCh: 8,  mono: true },
    { label: "SIGNAL",      x: M + 166,  w: 176, maxCh: 21, mono: true },
    { label: "BUS / GROUP", x: M + 342,  w: 156, maxCh: 18 },
    { label: "DIR & POLARITY", x: M + 498, w: 168, maxCh: 22 },
    { label: "RAIL V",      x: M + 666,  w: 74,  maxCh: 8,  mono: true },
    { label: "CURRENT",     x: M + 740,  w: 82,  maxCh: 9,  mono: true },
    { label: "PULL / TERM", x: M + 822,  w: 164, maxCh: 20, mono: true },
    { label: "TARGET CONNECTOR / DEVICES", x: M + 986, w: 274, maxCh: 34, mono: true },
    { label: "STATUS",      x: M + 1260, w: 84,  maxCh: 10 },
  ];

  const TABLE_TITLE_H = 28;
  const TABLE_HDR_H = 30;
  let tableHeight = TABLE_HDR_H;
  const table = m.rows.map(r => {
    const cells = [
      r.mcuPin, r.headerPin, r.signal.name, r.group.replace(/^ACTUATOR: /, ""), r.directionLabel,
      formatVolts(r.voltageV), r.currentLabel, r.pullTermLabel, r.targetLabel,
      r.lintStatus === "ok" ? "PASS" : r.lintStatus.toUpperCase(),
    ].map((v, i) => wrapLabel(v, cols[i].maxCh));
    const height = 13 + 14 * Math.max(...cells.map(c => c.length));
    const top = tableHeight;
    tableHeight += height;
    return { top, height, cells };
  });
  const tblBoxH = Math.max(TABLE_HDR_H + 27, tableHeight) + 6;
  const TABLE_H = TABLE_TITLE_H + tblBoxH;

  const BUDGET_TITLE_H = 28;
  let railHeight = 42;
  const railRows = [...m.railBudgets].sort((a, b) => a.voltageV - b.voltageV).map(rb => {
    const loads = wrapLabel(rb.loads.join(", ") || "No declared loads", 92);
    const limit = rb.budgetMa === undefined ? "limit unspecified" : `${formatCurrent(rb.budgetMa)}${rb.isOnboard3v3 ? " LDO" : ""}`;
    const detail = !rb.loads.length ? limit : rb.budgetMa === undefined ? `${atLeast(rb.continuousMa, rb.unknown)} · ${limit}`
      : `${atLeast(rb.continuousMa, rb.unknown)} / ${limit} · ${rb.utilizationPct === undefined ? "" : `${rb.unknown ? "≥ " : ""}${rb.utilizationPct}% used · `}${headroomLabel(rb) === "unknown" ? "headroom unknown" : headroomLabel(rb)}`;
    const metrics = wrapLabel(detail, 52);
    const heat = rb.ldo ? wrapLabel(heatLabel(rb.ldo, !!rb.unknown), 52) : [];
    if (rb.peakStallMa > rb.continuousMa) {
      const over = rb.budgetMa !== undefined && rb.peakStallMa > rb.budgetMa;
      metrics.push(`Stall peak ${atLeast(rb.peakStallMa, rb.unknownPeak)}${over ? " exceeds limit" : ""}`);
    }
    const names = wrapLabel(`${rb.name} (${formatVolts(rb.voltageV)})`, 32);
    const top = railHeight;
    const lines = Math.max(names.length, metrics.length + heat.length);
    const stages = (rb.stages ?? []).flatMap(s => wrapFields(s.label, 88).map(line => ({ line, status: s.status })));
    railHeight += 44 + 14 * (loads.length + stages.length + lines - 1);
    return { rb, top, loads, names, metrics, heat, lines, stages };
  });
  const diagnosticTop = Math.max(90, m.gpioBanks.length * 44 + 66);
  let rightHeight = diagnosticTop;
  const diagnostics = [...m.lint.errors, ...m.lint.warnings].map(d => {
    const top = rightHeight;
    const lines = wrapLabel(d.message, 92);
    rightHeight += 32 + 14 * lines.length;
    return { d, top, lines };
  });
  const budgetCardH = Math.max(railHeight, rightHeight + 16, 120);
  const BUDGET_H = BUDGET_TITLE_H + budgetCardH;

  const FOOTER_H = 34;

  const totalH =
    HEADER_H
    + GAP
    + (ESTOP_H ? ESTOP_H + GAP : 0)
    + SCHEM_H
    + GAP
    + TABLE_H
    + GAP
    + BUDGET_H
    + GAP
    + FOOTER_H;

  const S: string[] = [];
  const x = escapeXml;

  S.push(`<?xml version="1.0" encoding="UTF-8"?>`);
  S.push(`<svg xmlns="http://www.w3.org/2000/svg" width="${W}" height="${totalH}" viewBox="0 0 ${W} ${totalH}" style="max-width:100%;height:auto" preserveAspectRatio="xMinYMin meet" role="img" aria-label="${x(m.title)} Pinout and Wiring Diagram">`);
  S.push(`<title>${x(m.title)} — Hardware Contract Pinout &amp; Wiring Sheet</title>`);
  S.push(`<desc>Deterministic shop-floor wiring diagram generated from ${x(m.title)} (contract ${x(contract.contractHash.slice(0, 12))})</desc>`);
  S.push(`<defs>`);
  S.push(`  <marker id="arrow-estop" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="7" markerHeight="7" orient="auto">`);
  S.push(`    <path d="M 0 1 L 10 5 L 0 9 z" fill="#DC2626"/>`);
  S.push(`  </marker>`);
  S.push(`</defs>`);
  S.push(`<rect x="0" y="0" width="${W}" height="${totalH}" fill="#F8FAFC"/>`);

  // --- 1. Header Banner ---
  S.push(`<rect x="0" y="0" width="${W}" height="${HEADER_H}" fill="#0F172A"/>`);
  S.push(`<rect x="0" y="${HEADER_H - 3}" width="${W}" height="3" fill="${m.lint.ok ? "#10B981" : "#EF4444"}"/>`);
  S.push(`<text x="${M}" y="35" font-family="${FONT_SANS}" font-size="22" font-weight="700" fill="#FFFFFF">${x(truncateText(m.title, 48))} — Pinout &amp; Harness Wiring Sheet</text>`);
  const count = (n: number, noun: string, plural = noun + "s") => `${n} ${n === 1 ? noun : plural}`;
  const subtitle = [
    contract.board.boardId, `MCU ${contract.board.mcuRef}`, `${formatVolts(contract.board.logicVoltageV)} logic`,
    count(m.rows.length, "signal"), count(m.railBudgets.length, "rail"), count(m.busCount, "bus", "buses"),
  ].join("  ·  ");
  S.push(`<text x="${M}" y="62" font-family="${FONT_SANS}" font-size="13" fill="#CBD5E1">${x(truncateText(subtitle, 124))}</text>`);

  // Right-side status badges in header
  const lintFill = m.lint.ok ? "#065F46" : "#991B1B";
  const lintStroke = m.lint.ok ? "#34D399" : "#F87171";
  const lintText = m.lint.ok
    ? `LINT PASS (${m.lint.warnings.length} warn)`
    : `LINT FAIL (${m.lint.errors.length} err, ${m.lint.warnings.length} warn)`;
  S.push(`<rect x="${W - M - 220}" y="14" width="220" height="26" rx="13" fill="${lintFill}" stroke="${lintStroke}" stroke-width="1.2"/>`);
  S.push(`<text x="${W - M - 110}" y="31" text-anchor="middle" font-family="${FONT_SANS}" font-size="12" font-weight="700" fill="#FFFFFF">${x(lintText)}</text>`);
  S.push(`<rect x="${W - M - 220}" y="48" width="220" height="24" rx="6" fill="#1E293B" stroke="#334155" stroke-width="1"/>`);
  S.push(`<text x="${W - M - 110}" y="64" text-anchor="middle" font-family="${FONT_MONO}" font-size="11.5" fill="#E2E8F0">SHA ${x(contract.contractHash.slice(0, 12))}</text>`);

  let y = HEADER_H + GAP;

  // --- 2. Inputs Labelled E-Stop Banner (conditional) ---
  if (m.estopInputs.length) {
    S.push(`<rect x="${M}" y="${y}" width="${CONTENT_W}" height="${ESTOP_H}" rx="8" fill="#FEF2F2" stroke="#DC2626" stroke-width="1.5"/>`);
    S.push(`<rect x="${M}" y="${y}" width="8" height="${ESTOP_H}" rx="4" fill="#DC2626"/>`);
    S.push(`<text x="${M + 22}" y="${y + 21}" font-family="${FONT_SANS}" font-size="12" font-weight="700" fill="#991B1B" letter-spacing="0.6">INPUTS LABELLED E-STOP</text>`);

    const boxY = y + 30;
    let bx = M + 22;
    for (const b of boxes) {
      S.push(`<rect x="${bx}" y="${boxY}" width="${b.w}" height="${boxH}" rx="6" fill="#FFFFFF" stroke="#FCA5A5" stroke-width="1.2"/>`);
      S.push(`<text x="${bx + 10}" y="${boxY + 16}" font-family="${FONT_SANS}" font-size="11" font-weight="700" fill="#991B1B">${x(truncateText(b.top, 28))}</text>`);
      S.push(`<text font-family="${FONT_MONO}" font-size="10.5" fill="#7F1D1D">${spans(b.lines, bx + 10, boxY + 32)}</text>`);
      bx += b.w + 30;
      if (b === boxes[0]) { // only the input's way to the MCU is wiring this sheet knows
        const ay = boxY + boxH / 2;
        S.push(`<line x1="${bx - 27}" y1="${ay}" x2="${bx - 5}" y2="${ay}" stroke="#DC2626" stroke-width="2" marker-end="url(#arrow-estop)"/>`);
      }
    }
    y += ESTOP_H + GAP;
  }

  // --- 3. Visual Harness Routing Schematic (Zero-Crossing Left-to-Right Flow) ---
  S.push(`<text x="${M}" y="${y + 18}" font-family="${FONT_SANS}" font-size="14" font-weight="700" fill="#0F172A">1. SIGNAL CONNECTIONS ONLY · FIELD WIRING BEYOND LISTED DEVICES IS NOT SHOWN</text>`);
  // Compact color legend right-aligned on the section header line
  const legendItems: { cat: SignalCategory; label: string }[] = [
    { cat: "estop", label: "E-Stop" },
    { cat: "actuator", label: "Actuator/PWM" },
    { cat: "bus", label: "Bus" },
    { cat: "endstop", label: "Endstop" },
    { cat: "sensor", label: "Sensor" },
    { cat: "indicator", label: "Indicator" },
    { cat: "gpio", label: "GPIO" },
  ];
  let lx = W - M;
  for (let i = legendItems.length - 1; i >= 0; i--) {
    const it = legendItems[i];
    if (!m.rows.some(r => r.category === it.cat)) continue;
    const pal = CATEGORY_PALETTE[it.cat];
    const itemW = it.label.length * 6.5 + 24;
    lx -= itemW;
    S.push(`<rect x="${lx}" y="${y + 5}" width="10" height="10" rx="2" fill="${pal.stroke}"/>`);
    S.push(`<text x="${lx + 14}" y="${y + 14}" font-family="${FONT_SANS}" font-size="11" fill="#475569">${x(it.label)}</text>`);
    lx -= 8;
  }

  const schemY = y + SCHEM_TITLE_H;
  const schemFrameH = SCHEM_HEADER_H + schemBodyH;

  // Left MCU block frame
  const MCU_X = M;
  const MCU_W = 216;
  const WIRE_X1 = MCU_X + MCU_W;
  const WIRE_X2 = M + 858;
  const TARGET_X = WIRE_X2;
  const TARGET_W = CONTENT_W - (TARGET_X - M); // 486

  S.push(`<rect x="${MCU_X}" y="${schemY}" width="${MCU_W}" height="${schemFrameH}" rx="8" fill="#FFFFFF" stroke="#94A3B8" stroke-width="1.4"/>`);
  S.push(`<path d="M ${MCU_X + 8} ${schemY} H ${MCU_X + MCU_W - 8} Q ${MCU_X + MCU_W} ${schemY} ${MCU_X + MCU_W} ${schemY + 8} V ${schemY + SCHEM_HEADER_H} H ${MCU_X} V ${schemY + 8} Q ${MCU_X} ${schemY} ${MCU_X + 8} ${schemY} Z" fill="#1E293B"/>`);
  S.push(`<text x="${MCU_X + 12}" y="${schemY + 22}" font-family="${FONT_SANS}" font-size="12" font-weight="700" fill="#FFFFFF">HEADER  /  MCU PIN</text>`);

  // Right Target Endpoints panel frame
  S.push(`<rect x="${TARGET_X}" y="${schemY}" width="${TARGET_W}" height="${schemFrameH}" rx="8" fill="#FFFFFF" stroke="#94A3B8" stroke-width="1.4"/>`);
  S.push(`<path d="M ${TARGET_X + 8} ${schemY} H ${TARGET_X + TARGET_W - 8} Q ${TARGET_X + TARGET_W} ${schemY} ${TARGET_X + TARGET_W} ${schemY + 8} V ${schemY + SCHEM_HEADER_H} H ${TARGET_X} V ${schemY + 8} Q ${TARGET_X} ${schemY} ${TARGET_X + 8} ${schemY} Z" fill="#1E293B"/>`);
  S.push(`<text x="${TARGET_X + 14}" y="${schemY + 22}" font-family="${FONT_SANS}" font-size="12" font-weight="700" fill="#FFFFFF">TARGET CONNECTORS, BUSES &amp; LOADS</text>`);
  S.push(`<text x="${TARGET_X + TARGET_W - 14}" y="${schemY + 22}" text-anchor="end" font-family="${FONT_SANS}" font-size="11" fill="#CBD5E1">CURRENT / LINT</text>`);

  // Middle routing corridor header labels
  S.push(`<text x="${WIRE_X1 + 112}" y="${schemY + 22}" text-anchor="middle" font-family="${FONT_SANS}" font-size="11" font-weight="700" fill="#64748B">SIGNAL NET</text>`);
  S.push(`<text x="${WIRE_X1 + 306}" y="${schemY + 22}" text-anchor="middle" font-family="${FONT_SANS}" font-size="11" font-weight="700" fill="#64748B">DIR &amp; POLARITY</text>`);
  S.push(`<text x="${WIRE_X1 + 514}" y="${schemY + 22}" text-anchor="middle" font-family="${FONT_SANS}" font-size="11" font-weight="700" fill="#64748B">DOMAIN &amp; PULL / TERM</text>`);

  // Draw grouped accent bars on target side
  const rowTop0 = schemY + SCHEM_HEADER_H + 8;
  let gi = 0;
  while (gi < m.rows.length) {
    const grp = m.rows[gi].group;
    let gj = gi;
    while (gj + 1 < m.rows.length && m.rows[gj + 1].group === grp) gj++;
    const pal = CATEGORY_PALETTE[m.rows[gi].category];
    const gy = rowTop0 + routes[gi].top + 2;
    const gh = routes[gj].top + routes[gj].height - routes[gi].top - 4;
    S.push(`<rect x="${TARGET_X + 6}" y="${gy}" width="${TARGET_W - 12}" height="${gh}" rx="6" fill="${pal.fill}" stroke="${pal.stroke}" stroke-opacity="0.35" stroke-width="1"/>`);
    S.push(`<rect x="${TARGET_X + 6}" y="${gy}" width="4" height="${gh}" rx="2" fill="${pal.stroke}"/>`);
    gi = gj + 1;
  }

  // Draw every signal row (MCU pin -> wire + 3 non-overlapping pills -> Target block)
  for (let i = 0; i < m.rows.length; i++) {
    const r = m.rows[i];
    const pal = CATEGORY_PALETTE[r.category];
    const { top, height, group, targets } = routes[i];
    const ry = rowTop0 + top;
    const cy = ry + height / 2;

    // Subtle row separator inside MCU block
    if (i > 0) {
      S.push(`<line x1="${MCU_X + 8}" y1="${ry}" x2="${MCU_X + MCU_W - 8}" y2="${ry}" stroke="#E2E8F0" stroke-width="1"/>`);
    }

    // MCU Header badge + Pin name
    S.push(`<rect x="${MCU_X + 10}" y="${cy - 10}" width="66" height="20" rx="4" fill="#F1F5F9" stroke="#CBD5E1" stroke-width="1"/>`);
    S.push(`<text x="${MCU_X + 43}" y="${cy + 4}" text-anchor="middle" font-family="${FONT_MONO}" font-size="10.5" fill="#475569">${x(truncateText(r.headerPin, 8))}</text>`);
    S.push(`<text x="${MCU_X + 86}" y="${cy + 4}" font-family="${FONT_MONO}" font-size="12" font-weight="700" fill="#0F172A">${x(truncateText(r.mcuPin, 14))}</text>`);

    // Straight horizontal harness wire (zero crossings)
    S.push(`<line x1="${WIRE_X1}" y1="${cy}" x2="${WIRE_X2}" y2="${cy}" stroke="${pal.stroke}" stroke-width="${r.category === "estop" ? "2.6" : "1.8"}"/>`);
    S.push(`<circle cx="${WIRE_X1}" cy="${cy}" r="3.5" fill="${pal.stroke}" stroke="#FFFFFF" stroke-width="1.2"/>`);
    S.push(`<circle cx="${WIRE_X2}" cy="${cy}" r="3.5" fill="${pal.stroke}" stroke="#FFFFFF" stroke-width="1.2"/>`);

    // Pill 1: Signal Name (x = WIRE_X1 + 14, w = 196)
    const p1x = WIRE_X1 + 14, p1w = 196;
    S.push(`<rect x="${p1x}" y="${cy - 11}" width="${p1w}" height="22" rx="5" fill="${pal.badgeFill}" stroke="${pal.stroke}" stroke-width="1.1"/>`);
    S.push(`<text x="${p1x + p1w / 2}" y="${cy + 4}" text-anchor="middle" font-family="${FONT_MONO}" font-size="11" font-weight="700" fill="${pal.text}">${x(truncateText(r.signal.name, 22))}</text>`);

    // Pill 2: Direction & Polarity (x = WIRE_X1 + 224, w = 164)
    const p2x = WIRE_X1 + 224, p2w = 164;
    S.push(`<rect x="${p2x}" y="${cy - 11}" width="${p2w}" height="22" rx="5" fill="#FFFFFF" stroke="#CBD5E1" stroke-width="1"/>`);
    S.push(`<text x="${p2x + p2w / 2}" y="${cy + 4}" text-anchor="middle" font-family="${FONT_SANS}" font-size="10.5" fill="#334155">${x(truncateText(r.directionLabel, 22))}</text>`);

    // Pill 3: Voltage Domain & Pull/Termination (x = WIRE_X1 + 402, w = 224)
    const p3x = WIRE_X1 + 402, p3w = 224;
    const fit = (t: string) => t.length > 43 && t.endsWith(" (!)") ? truncateText(t.slice(0, -4), 39) + " (!)" : truncateText(t, 43);
    const domText = r.pullTermLabel !== "—" ? `${formatVolts(r.voltageV)} · ${r.pullTermLabel}` : formatVolts(r.voltageV);
    S.push(`<rect x="${p3x}" y="${cy - 11}" width="${p3w}" height="22" rx="5" fill="#FFFFFF" stroke="#CBD5E1" stroke-width="1"/>`);
    S.push(`<text x="${p3x + p3w / 2}" y="${cy + 4}" text-anchor="middle" font-family="${FONT_MONO}" font-size="${Math.min(10.5, round2(10.5 * 33 / Math.min(43, domText.length)))}" font-weight="700" fill="${voltageColor(r.voltageV)}">${x(fit(domText))}</text>`);

    // Target panel content: Group chip + Target devices + Current + Lint dot
    S.push(`<text x="${TARGET_X + 18}" y="${cy + 4}" font-family="${FONT_SANS}" font-size="10.5" font-weight="700" fill="${pal.text}">${spans(group, TARGET_X + 18, cy + 4 - 7 * (group.length - 1))}</text>`);
    S.push(`<text x="${TARGET_X + 162}" y="${cy + 4}" font-family="${FONT_MONO}" font-size="11" fill="#0F172A">${spans(targets, TARGET_X + 162, cy + 4 - 7 * (targets.length - 1))}</text>`);
    S.push(`<text x="${TARGET_X + TARGET_W - 34}" y="${cy + 4}" text-anchor="end" font-family="${FONT_MONO}" font-size="10.5" fill="#475569">${x(r.currentLabel)}</text>`);
    const dotColor = r.lintStatus === "error" ? "#DC2626" : r.lintStatus === "warn" ? "#D97706" : r.lintStatus === "unchecked" ? "#94A3B8" : "#10B981";
    S.push(`<circle cx="${TARGET_X + TARGET_W - 18}" cy="${cy}" r="4.5" fill="${dotColor}"/>`);
  }

  y = schemY + schemFrameH + GAP;

  // --- 4. Shop-Floor Pinout & Wiring Table ---
  S.push(`<text x="${M}" y="${y + 18}" font-family="${FONT_SANS}" font-size="14" font-weight="700" fill="#0F172A">2. SHOP-FLOOR PINOUT &amp; HARNESS WIRING TABLE</text>`);
  const domains = [...new Set([...m.rows.map(r => r.voltageV), ...railRows.map(r => r.rb.voltageV)])].sort((a, b) => a - b);
  const domainWidth = domains.map(v => formatVolts(v).length * 7 + 32);
  let dx = W - M - domainWidth.reduce((a, b) => a + b, 0);
  if (domains.length && dx > M + 500) {
    S.push(`<text x="${dx - 12}" y="${y + 17}" text-anchor="end" font-family="${FONT_SANS}" font-size="11" fill="#475569">VOLTAGE DOMAINS</text>`);
    for (const [i, v] of domains.entries()) {
      S.push(`<circle cx="${dx + 5}" cy="${y + 13}" r="4" fill="${voltageColor(v)}"/>`);
      S.push(`<text x="${dx + 16}" y="${y + 17}" font-family="${FONT_MONO}" font-size="11" font-weight="700" fill="${voltageColor(v)}">${formatVolts(v)}</text>`);
      dx += domainWidth[i];
    }
  }
  const tblY = y + TABLE_TITLE_H;
  S.push(`<rect x="${M}" y="${tblY}" width="${CONTENT_W}" height="${tblBoxH}" rx="8" fill="#FFFFFF" stroke="#94A3B8" stroke-width="1.2"/>`);
  S.push(`<path d="M ${M + 8} ${tblY} H ${M + CONTENT_W - 8} Q ${M + CONTENT_W} ${tblY} ${M + CONTENT_W} ${tblY + 8} V ${tblY + TABLE_HDR_H} H ${M} V ${tblY + 8} Q ${M} ${tblY} ${M + 8} ${tblY} Z" fill="#1E293B"/>`);

  for (const col of cols) {
    S.push(`<text x="${col.x + 10}" y="${tblY + 19}" font-family="${FONT_SANS}" font-size="10.5" font-weight="700" fill="#F8FAFC">${x(col.label)}</text>`);
  }

  for (let i = 0; i < m.rows.length; i++) {
    const r = m.rows[i];
    const { top, height, cells } = table[i];
    const ry = tblY + top;
    const bg = r.category === "estop" ? "#FEF2F2" : i % 2 === 1 ? "#F8FAFC" : "#FFFFFF";
    S.push(`<rect x="${M + 1}" y="${ry}" width="${CONTENT_W - 2}" height="${height}" fill="${bg}"/>`);
    S.push(`<line x1="${M + 1}" y1="${ry}" x2="${M + CONTENT_W - 1}" y2="${ry}" stroke="#E2E8F0" stroke-width="1"/>`);

    const statusColor = r.lintStatus === "ok" ? "#065F46" : r.lintStatus === "unchecked" ? "#475569" : r.lintStatus === "warn" ? "#92400E" : "#B91C1C";
    for (let c = 0; c < cols.length; c++) {
      const col = cols[c];
      const fill = c === 9 ? statusColor : c === 5 ? voltageColor(r.voltageV) : c === 2 && r.category === "estop" ? "#991B1B" : "#1E293B";
      const weight = c === 0 || c === 2 || c === 9 ? "700" : "400";
      S.push(`<text x="${col.x + 10}" y="${ry + 17.5}" font-family="${col.mono ? FONT_MONO : FONT_SANS}" font-size="11" font-weight="${weight}" fill="${fill}">${spans(cells[c], col.x + 10, ry + 17.5)}</text>`);
    }
  }

  y = tblY + tblBoxH + GAP;

  // --- 5. Power Rail & GPIO Bank Budget Cards ---
  S.push(`<text x="${M}" y="${y + 18}" font-family="${FONT_SANS}" font-size="14" font-weight="700" fill="#0F172A">3. POWER RAIL &amp; GPIO BANK BUDGETS</text>`);
  const bY = y + BUDGET_TITLE_H;
  const leftW = 662;
  const rightX = M + leftW + 20;
  const rightW = CONTENT_W - leftW - 20;

  // Left card: Power Rails
  S.push(`<rect x="${M}" y="${bY}" width="${leftW}" height="${budgetCardH}" rx="8" fill="#FFFFFF" stroke="#94A3B8" stroke-width="1.2"/>`);
  S.push(`<text x="${M + 16}" y="${bY + 24}" font-family="${FONT_SANS}" font-size="12" font-weight="700" fill="#0F172A">POWER RAIL CURRENT BUDGETS</text>`);
  if (m.railBudgets.some(r => r.budgetMa)) {
    S.push(`<text x="${M + leftW - 16}" y="${bY + 24}" text-anchor="end" font-family="${FONT_SANS}" font-size="11" fill="#475569">Line = headroom target · Gold = stall peak</text>`);
  }
  if (!m.railBudgets.length) {
    S.push(`<text x="${M + 16}" y="${bY + 52}" font-family="${FONT_SANS}" font-size="12" fill="#64748B">No power rails declared in contract.</text>`);
  } else {
    for (const { rb, top, loads, names, metrics, heat, lines, stages } of railRows) {
      const ry = bY + top + 14 * (lines - 1);
      const barX = M + 16;
      const barW = leftW - 32;
      const current = rb.currentStatus ?? rb.status;
      const barColor = !rb.loads.length || rb.budgetMa === undefined ? "#475569" : current === "error" ? "#B91C1C" : current === "warn" ? "#92400E" : "#047857";
      S.push(`<text x="${barX}" y="${ry + 12}" font-family="${FONT_SANS}" font-size="11.5" font-weight="700" fill="${voltageColor(rb.voltageV)}">${spans(names, barX, bY + top + 12)}</text>`);
      S.push(`<text x="${barX + barW}" y="${ry + 12}" text-anchor="end" font-family="${FONT_MONO}" font-size="11" fill="${barColor}">${spans(metrics, barX + barW, bY + top + 12)}</text>`);
      if (rb.ldo) {
        const color = rb.ldo.severity === "error" ? "#B91C1C" : rb.ldo.severity === "warning" ? "#92400E" : "#475569";
        S.push(`<text text-anchor="end" font-family="${FONT_MONO}" font-size="11" font-weight="700" fill="${color}">${spans(heat, barX + barW, bY + top + 12 + 14 * metrics.length)}</text>`);
      }
      S.push(`<rect x="${barX}" y="${ry + 18}" width="${barW}" height="10" rx="5" fill="#E2E8F0"/>`);
      if (rb.budgetMa && rb.budgetMa > 0) {
        const peakFrac = Math.min(1, rb.peakStallMa / rb.budgetMa);
        const contFrac = Math.min(1, rb.continuousMa / rb.budgetMa);
        if (rb.peakStallMa > rb.continuousMa) {
          S.push(`<rect x="${barX}" y="${ry + 18}" width="${Math.max(10, Math.round(barW * peakFrac))}" height="10" rx="5" fill="#FCD34D"/>`);
        }
        if (rb.continuousMa > 0) {
          S.push(`<rect x="${barX}" y="${ry + 18}" width="${Math.max(10, Math.round(barW * contFrac))}" height="10" rx="5" fill="${barColor}"/>`);
        }
      }
      if (rb.budgetMa && rb.minHeadroomPct > 0 && rb.minHeadroomPct < 100) {
        const threshold = barX + barW * (1 - rb.minHeadroomPct / 100);
        S.push(`<path d="M ${threshold} ${ry + 16} v14" stroke="#334155" stroke-width="1.5"><title>${rb.minHeadroomPct}% minimum headroom</title></path>`);
      }
      S.push(`<text x="${barX}" y="${ry + 40}" font-family="${FONT_MONO}" font-size="10.5" fill="#475569">${spans(loads, barX, ry + 42)}</text>`);
      stages.forEach(({ line, status }, i) => {
        const color = status === "error" ? "#B91C1C" : status === "warn" ? "#92400E" : "#334155";
        S.push(`<text x="${barX}" y="${ry + 42 + 14 * (loads.length + i)}" font-family="${FONT_MONO}" font-size="10.5" font-weight="700" fill="${color}">${escapeXml(line)}</text>`);
      });
    }
  }

  // Right card: GPIO Banks & Board Limits
  S.push(`<rect x="${rightX}" y="${bY}" width="${rightW}" height="${budgetCardH}" rx="8" fill="#FFFFFF" stroke="#94A3B8" stroke-width="1.2"/>`);
  S.push(`<text x="${rightX + 16}" y="${bY + 24}" font-family="${FONT_SANS}" font-size="12" font-weight="700" fill="#0F172A">MCU GPIO BANK BUDGETS &amp; BOARD LIMITS</text>`);
  const boardFacts = m.board
    ? `Logic: ${formatVolts(m.board.logicVoltageV)}  ·  5V-Tol: ${m.board.fiveVoltTolerant ? "Yes" : "No (per-pin checked)"}  ·  Pin Max: ${formatCurrent(m.board.maxPinCurrentMa)}  ·  Rec: ${formatCurrent(m.board.recommendedPinCurrentMa)}`
    : `Board metadata not found in catalog (lint errors: ${m.lint.errors.length})`;
  S.push(`<text x="${rightX + 16}" y="${bY + 44}" font-family="${FONT_MONO}" font-size="10.5" fill="#475569">${x(truncateText(boardFacts, 82))}</text>`);

  if (!m.gpioBanks.length) {
    S.push(`<text x="${rightX + 16}" y="${bY + 74}" font-family="${FONT_SANS}" font-size="11.5" fill="#64748B">${!m.board ? "Pin limits unknown: no pin of this board was checked." : m.board.maxPinCurrentMa === undefined ? "No current limit is known for this board's pins." : "Per-pin current limits active; no package-wide bank ceiling defined for this board."}</text>`);
  } else {
    for (let i = 0; i < m.gpioBanks.length; i++) {
      const gb = m.gpioBanks[i];
      const ry = bY + 60 + i * 44;
      const barX = rightX + 16;
      const barW = rightW - 32;
      const barColor = gb.status === "error" ? "#DC2626" : gb.status === "warn" ? "#D97706" : gb.status === "incomplete" ? "#475569" : "#2563EB";
      S.push(`<text x="${barX}" y="${ry + 12}" font-family="${FONT_SANS}" font-size="11.5" font-weight="700" fill="#1E293B">${x(gb.name)} (${count(gb.pinCount, "pin")} with current data${gb.unstated ? `, ${gb.unstated} without` : ""})</text>`);
      S.push(`<text x="${barX + barW}" y="${ry + 12}" text-anchor="end" font-family="${FONT_MONO}" font-size="11" fill="${barColor}">${gb.unstated ? "≥ " : ""}${formatUsed(gb)} / ${formatCurrent(gb.maxMa)} · ${gb.unstated ? "≥ " : ""}${gb.utilizationPct}%</text>`);
      S.push(`<rect x="${barX}" y="${ry + 18}" width="${barW}" height="10" rx="5" fill="#E2E8F0"/>`);
      if (gb.usedMa > 0) {
        const frac = Math.min(1, gb.usedMa / gb.maxMa);
        S.push(`<rect x="${barX}" y="${ry + 18}" width="${Math.max(4, Math.round(barW * frac))}" height="10" rx="5" fill="${barColor}"/>`);
      }
    }
  }

  if (diagnostics.length) {
    const left = rightX + 16;
    S.push(`<line x1="${left}" y1="${bY + diagnosticTop}" x2="${rightX + rightW - 16}" y2="${bY + diagnosticTop}" stroke="#CBD5E1"/>`);
    for (const { d, top, lines } of diagnostics) {
      const color = d.severity === "error" ? "#B91C1C" : "#92400E";
      const y = bY + top + 20;
      S.push(`<text x="${left}" y="${y}" font-family="${FONT_SANS}" font-size="12" font-weight="700" fill="${color}">${d.severity.toUpperCase()} · ${x(d.code)}</text>`);
      S.push(`<text x="${left}" y="${y + 16}" font-family="${FONT_MONO}" font-size="11" fill="#1E293B">${spans(lines, left, y + 16)}</text>`);
    }
  }

  // --- 6. Footer ---
  const footY = totalH - FOOTER_H;
  S.push(`<rect x="0" y="${footY}" width="${W}" height="${FOOTER_H}" fill="#F1F5F9"/>`);
  S.push(`<line x1="0" y1="${footY}" x2="${W}" y2="${footY}" stroke="#CBD5E1" stroke-width="1"/>`);
  S.push(`<text x="${M}" y="${footY + 21}" font-family="${FONT_SANS}" font-size="11" fill="#475569">hw-contract  ·  PU = pull-up  ·  PD = pull-down  ·  — = unspecified</text>`);
  S.push(`<text x="${W - M}" y="${footY + 21}" text-anchor="end" font-family="${FONT_MONO}" font-size="10.5" fill="#475569">CONTRACT_HASH ${x(contract.contractHash)}</text>`);
  S.push(`</svg>`);

  return `${S.join("\n")}\n`;
}

export function renderDiagram(model: WiringModel, format: DiagramFormat): string {
  return format === "md" ? renderMarkdown(model) : renderSvg(model);
}

export function generateDiagram(contract: HardwareContract, format: DiagramFormat, opts: DiagramOptions = {}): string {
  return renderDiagram(buildWiringModel(contract, opts), format);
}

export function generatePinoutMarkdown(contract: HardwareContract, opts: DiagramOptions = {}): string {
  return generateDiagram(contract, "md", opts);
}

export function generatePinoutSvg(contract: HardwareContract, opts: DiagramOptions = {}): string {
  return generateDiagram(contract, "svg", opts);
}

export function parseDiagramFormat(raw: string | undefined, outPath?: string): "svg" | "md" | "both" {
  if (!raw) {
    if (outPath?.toLowerCase().endsWith(".md")) return "md";
    return "svg";
  }
  const v = raw.trim().toLowerCase();
  if (v === "svg") return "svg";
  if (v === "md" || v === "markdown") return "md";
  if (v === "both" || v === "all") return "both";
  throw new Error(`unknown diagram format "${raw}" (expected svg, md, or both)`);
}
