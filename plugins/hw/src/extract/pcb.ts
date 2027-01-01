// Electrical contract extraction: MCU/rail identification, topology-based signal inference,
// override application, and DC operating-point pin current measurement.

import { isAcVoltageSource, parseVolts } from "@electronics/circuit.ts";
import type { Supply } from "@electronics/simulate.ts";
import { findPin, loadBoardCatalog, type BoardCatalog, type BoardMeta } from "../catalog.ts";
import { fieldWire, isCanSignal, isRs485Signal } from "../differential.ts";
import type { SignalOverride } from "../ink/index.ts";
import type {
  ActivePolarity,
  BoardTarget,
  IndicatorSpec,
  PolaritySource,
  PowerRail,
  SignalBinding,
  SignalDirection,
  SignalRole,
} from "../schema.ts";
import {
  GPIO_PIN,
  GROUND_NAME,
  Netlist,
  attachments,
  findBoardPowerSources,
  ftype,
  hasHint,
  isAdcReference,
  isBjt,
  isConnectorLike,
  isGroundName,
  isLed,
  isResistor,
  isMcuSupplyPin,
  isMosfet,
  isNonConnectorPart,
  isPowerName,
  isSwitch,
  ledsOnNet,
  otherRails,
  parseGpioNumber,
  railVoltageFromName,
  resistorToRail,
  round3,
  toUpperSnake,
  type CircuitJson,
  type El,
  type NPort,
  type RailKind,
} from "./netlist.ts";

export interface SwitchMapping {
  component: string;
  signal: string;
  normallyClosed: boolean;
}

export interface PcbExtractOptions {
  mcuRef?: string;
  header?: string;
  boardId?: string;
  logicVoltageV?: number;
  ecosystem?: string;
  /** Rail voltages the board itself cannot tell (VIN, V_MOTOR), by net name. */
  railVoltages?: Record<string, number>;
  /** Declared signal facts that override (or rename) what topology inferred, keyed by signal name or MCU pin. */
  signalOverrides?: SignalOverride[];
  catalog?: BoardCatalog;
}

export interface PcbContract {
  board: BoardTarget;
  rails: PowerRail[];
  signals: SignalBinding[];
  indicators: IndicatorSpec[];
  switches: SwitchMapping[];
  warnings: string[];
}

export interface ExtractedPcbInternal {
  pcb: PcbContract;
  nl: Netlist;
  mcu: El;
  railMap: ReturnType<typeof findRails>;
}

/** Explicit directions and polarities set by applyOverrides, keyed by signal object identity so renames keep them. */
export const declaredDirection = new WeakMap<SignalBinding, SignalDirection>();
export const declaredPolarity = new WeakMap<SignalBinding, ActivePolarity>();

/** Recognizes common stepper and motor driver IC / carrier part numbers. */
export const DRIVER_PART_RE =
  /(?:^|[^A-Z0-9])(?:A4988|DRV8\d{3}|TMC(?:2130|2160|22\d\d|2660|51[36]0)|POLOLU[_-]?(?:1182|1183|2128|2133)|STEPSTICK|TB6612|ULN2[08]0[34]|L29[38]|L6470|MP6500|STSPIN\d+)(?:[^A-Z0-9]|$)/i;

function isMotorDriverPart(comp: El, pins: NPort[]): boolean {
  if (isNonConnectorPart(comp) || isSwitch(comp)) return false;
  const mpn = String(comp.manufacturer_part_number ?? "");
  if (mpn && DRIVER_PART_RE.test(mpn)) return true;
  const labels = new Set(pins.flatMap((p) => [p.name, ...p.hints]).map((s) => s.trim().toUpperCase()));
  const hasStep = labels.has("STEP") || labels.has("STP");
  const hasDir = labels.has("DIR");
  const hasVmot = labels.has("VMOT") || labels.has("VMOTOR");
  if (hasStep && hasDir) return true;
  if (hasVmot && (hasStep || hasDir || labels.has("EN") || labels.has("ENABLE") || labels.has("IN1") || labels.has("AIN1") || labels.has("PWMA"))) {
    return true;
  }
  return false;
}

const BUS_RULES: [RegExp, SignalDirection, SignalRole | undefined][] = [
  [/(?:^|_)(?:I2C|SDA|SCL)(?:_|$|\d)/, "i2c", "bus"],
  [/(?:^|_)(?:SPI|MOSI|MISO|SCK|SCLK|COPI|CIPO|NSS|CS|SS)(?:_|$|\d)/, "spi", "bus"],
  [/(?:^|_)(?:(?:FD)?CAN\d*_(?:TX|RX|H|L|HIGH|LOW|P|N|BUS)|TWAI(?:_(?:TX|RX))?|(?:FD)?CANTX\d*|(?:FD)?CANRX\d*|CANH\d*|CANL\d*)(?:_|$)/, "can", "bus"],
  [/(?:^|_)(?:RS485|RS_485|MODBUS)\d*(?:_|$)/, "rs485", "bus"],
  [/(?:^|_)(?:UART|TXD?|RXD?)(?:_|$|\d)/, "uart", "bus"],
  [/(?:^|_)PWM/, "pwm", undefined],
  [/(?:^|_)(?:ADC|SENSE|AIN|ANALOG|VSENSE)/, "adc", "sensor"],
  [/(?:^|_)(?:STEP|DIR)(?:_|$|\d)/, "step-dir", undefined],
];

function motorRole(name: string): SignalRole | undefined {
  if (/(?:^|_)(?:FWD|FORWARD|OPEN_DRIVE|IN1|AIN1)(?:_|$)/.test(name)) return "motor-fwd";
  if (/(?:^|_)(?:REV|REVERSE|BACK|IN2|AIN2)(?:_|$)/.test(name)) return "motor-rev";
  if (/MOTOR|MOT_|^MOT|^M\d_/.test(name) && /PWM/.test(name)) return "motor-pwm";
  if (/MOTOR|MOT_|^MOT|^M\d_/.test(name) && /(?:^|_)(?:EN|ENABLE)(?:_|$)/.test(name)) return "motor-en";
  return undefined;
}

function uartPortDirection(label: string): "tx" | "rx" | undefined {
  const u = label.trim().toUpperCase();
  const isTx = /^(?:(?:UART|USART|U|SERIAL|MCU|HOST|CONSOLE)\d*_?)?TXD?\d*$/.test(u);
  const isRx = /^(?:(?:UART|USART|U|SERIAL|MCU|HOST|CONSOLE)\d*_?)?RXD?\d*$/.test(u);
  if (isTx && !isRx) return "tx";
  if (isRx && !isTx) return "rx";
  return undefined;
}

function pinMetaUartDirection(boardMeta: BoardMeta | undefined, pinName: string): "tx" | "rx" | undefined {
  const pm = boardMeta ? findPin(boardMeta, pinName) : undefined;
  if (!pm) return undefined;
  const text = [pm.notes ?? "", ...pm.capabilities].join(" ");
  const hasTx = /\b(?:u\d*txd?|usart\d*_tx|uart\d*_?txd?|txd\d*|tx)\b/i.test(text);
  const hasRx = /\b(?:u\d*rxd?|usart\d*_rx|uart\d*_?rxd?|rxd\d*|rx)\b/i.test(text);
  if (hasTx && !hasRx) return "tx";
  if (hasRx && !hasTx) return "rx";
  return undefined;
}

/** Pick the MCU: the named component, else the chip / pin header with the most GPIO-like pins. */
function findMcu(nl: Netlist, mcuRef?: string): El {
  if (mcuRef) {
    const c = nl.compByName.get(mcuRef);
    if (!c) throw new Error(`MCU ${mcuRef} is not on the board (components: ${[...nl.compByName.keys()].join(", ")})`);
    return c;
  }
  let best: El | undefined, bestScore = 0;
  for (const c of nl.comps) {
    if (ftype(c) !== "simple_chip" && ftype(c) !== "simple_pin_header") continue;
    const score = nl.ports(c).filter((p) => GPIO_PIN.test(p.name)).length;
    if (score > bestScore) { best = c; bestScore = score; }
  }
  if (!best) throw new Error("no MCU found: no chip or pin header has GPIO-like pins (GPIO4, GP12, D7, PA5); pass mcuRef");
  return best;
}

/** Every rail on the board, with its voltage when the board, its name or the caller tells it. */
function findRails(nl: Netlist, mcu: El, logicV: number | undefined, given: Record<string, number>, warnings: string[]) {
  const kind = new Map<number, RailKind>();
  const volts = new Map<number, number>();
  const givenUpper = new Map(Object.entries(given).map(([k, v]) => [k.toUpperCase(), v]));
  for (let i = 0; i < nl.netPorts.length; i++) {
    const name = nl.netName[i];
    if (nl.netGround[i] || (name && isGroundName(name))) { kind.set(i, "ground"); volts.set(i, 0); continue; }
    if (name && (isPowerName(name) || givenUpper.has(name.toUpperCase()))) kind.set(i, "power");
  }
  for (const p of nl.ports(mcu)) {
    const n = nl.net(p);
    if (n < 0) continue;
    if (GROUND_NAME.test(p.name)) { kind.set(n, "ground"); volts.set(n, 0); continue; }
    if (!(isPowerName(p.name) || /^(3V3|3\.3V|5V|VIN|VBUS|VCC|VDD|VDDA|VSYS|VBAT|V3V3)$/i.test(p.name))) continue;
    if (nl.netPorts[n].length < 2 && !nl.netName[n]) continue;
    kind.set(n, "power");
    const v = railVoltageFromName(p.name) ?? (/^(VCC|VDD|V3V3)$/i.test(p.name) ? logicV : undefined);
    if (v !== undefined && !volts.has(n)) volts.set(n, v);
  }
  // Compare net identities before treating each supply negative as a local
  // zero. Two different zero-volt nets do not establish a shared reference.
  const grounds = new Set(nl.ports(mcu).filter(p => isGroundName(p.name)).map(p => nl.net(p)));
  if (!grounds.size) {
    for (const [n, k] of kind) if (k === "ground") grounds.add(n);
  }
  // A 0 Ω link or ferrite bead joins a split ground at DC.
  for (let grew = true; grew;) {
    grew = false;
    for (const c of nl.comps) {
      if (!(isResistor(c) && Number(c.resistance) === 0) && ftype(c) !== "simple_inductor") continue;
      const ends = nl.ports(c).map(p => nl.net(p));
      if (ends.length !== 2 || ends.some(n => n < 0) || grounds.has(ends[0]) === grounds.has(ends[1])) continue;
      for (const n of ends) grounds.add(n);
      grew = true;
    }
  }
  const shared = (n: number) => grounds.has(n);
  const returns = new Map<number, boolean>();
  const isolatedRails = new Set<number>();
  const boardVolts = new Map<number, number>();
  for (const e of nl.cj) {
    let pos: number | undefined, neg: number | undefined, v: number | undefined;
    if (e.type === "source_component" && (ftype(e) === "simple_power_source" || ftype(e) === "simple_voltage_source" || ftype(e) === "simple_battery")) {
      const ps = nl.ports(e);
      const pp = ps.find((p) => hasHint(p, "pos") || hasHint(p, "positive") || hasHint(p, "pin1")) ?? ps[0];
      const np = ps.find((p) => p !== pp);
      pos = pp ? nl.net(pp) : undefined;
      neg = np ? nl.net(np) : undefined;
      v = parseVolts(e.voltage);
    } else if (e.type === "simulation_voltage_source" && !isAcVoltageSource(e)) {
      const id = e.positive_source_port_id ?? e.positive_source_net_id ?? e.terminal1_source_port_id;
      const nid = e.negative_source_port_id ?? e.negative_source_net_id ?? e.terminal2_source_port_id;
      pos = id ? nl.netOf.get(id) : undefined;
      neg = nid ? nl.netOf.get(nid) : undefined;
      v = parseVolts(e.voltage);
    }
    // A negative supply puts its positive terminal on MCU ground.
    if (pos !== undefined && neg !== undefined && neg >= 0 && v !== undefined && shared(pos) && kind.get(neg) !== "ground") {
      [pos, neg, v] = [neg, pos, -v];
    }
    if (pos !== undefined && pos >= 0 && v !== undefined) {
      kind.set(pos, "power");
      volts.set(pos, v);
      boardVolts.set(pos, v);
      if (e.isolated === true || e.is_isolated === true) isolatedRails.add(pos);
      returns.set(pos, returns.get(pos) !== false && neg !== undefined && shared(neg));
      if (neg !== undefined && neg >= 0 && !kind.has(neg)) { kind.set(neg, "ground"); volts.set(neg, 0); }
    }
  }
  // A two-pin power inlet has a supply and a return. A general signal
  // header can carry any combination of nets and is not evidence of either.
  for (const c of nl.comps) {
    if (!isConnectorLike(c) || !/^J_(?:PWR|POWER|VIN)(?:_|$)/i.test(c.name)) continue;
    const pins = nl.ports(c).map(p => nl.net(p));
    if (pins.length !== 2 || pins.filter(n => kind.get(n) === "power").length !== 1) continue;
    const [pos, neg] = kind.get(pins[0]) === "power" ? pins : [pins[1], pins[0]];
    if (c.isolated === true || c.is_isolated === true) isolatedRails.add(pos);
    if (!shared(neg)) returns.set(pos, false);
  }
  const allNetNames = nl.allNetNames();
  for (const [n, k] of kind) {
    if (k !== "power") continue;
    const names = allNetNames.get(n) ?? (nl.netName[n] ? [nl.netName[n]!] : []);
    const matched = names.map((nm) => [nm, givenUpper.get(nm.toUpperCase())] as const).filter((x): x is readonly [string, number] => x[1] !== undefined);
    if (matched.length) {
      const bv = boardVolts.get(n);
      for (const [nm, g] of matched) {
        if (bv !== undefined && Math.abs(bv - g) > 1e-6) throw new Error(`rail ${nm}: declared ${g} V disagrees with board-native voltage source (${bv} V)`);
        if (Math.abs(matched[0][1] - g) > 1e-6) throw new Error(`rail ${nm}: declared ${g} V disagrees with aliased rail ${matched[0][0]} (${matched[0][1]} V)`);
      }
      volts.set(n, matched[0][1]);
      continue;
    }
    if (volts.has(n)) continue;
    const name = nl.netName[n];
    const fromName = name ? railVoltageFromName(name) : undefined;
    if (fromName !== undefined) volts.set(n, fromName);
    else if (name && /^(VCC|VDD|VIO)(_|$)/i.test(name) && logicV !== undefined) volts.set(n, logicV);
  }
  const rails: PowerRail[] = [];
  const seen = new Set<string>();
  for (const [n, k] of [...kind].sort((a, b) => a[0] - b[0])) {
    const name = nl.label(n);
    if (seen.has(name)) continue;
    const v = volts.get(n);
    if (v === undefined) { warnings.push(`rail ${name}: voltage unknown (declare it in the .ink: (rail ${name} 12))`); continue; }
    seen.add(name);
    const rail: PowerRail = { name, voltageV: k === "ground" ? 0 : v };
    if (isolatedRails.has(n)) rail.isolated = true;
    if (returns.has(n)) rail.commonGround = returns.get(n);
    rails.push(rail);
  }
  rails.sort((a, b) => a.name.localeCompare(b.name));
  return { kind, volts, rails, shared };
}

interface VoltageRange { min: number; max: number }

/** Reduce the passive network to legs from the pad to fixed rails and source
 * outputs. Conductances are nonnegative, so driving every source to its low
 * (high) endpoint gives the lowest (highest) voltage at the pad. */
function adcRange(nl: Netlist, pad: number, mcu: El, rails: ReturnType<typeof findRails>, withSources: boolean) {
  const edges = new Map<number, Map<number, number>>();
  const terminals = new Map<number, VoltageRange>();
  const pending = new Set([pad]);
  const seen = new Set<El>();
  const connect = (a: number, b: number, g: number) => {
    const row = edges.get(a) ?? new Map<number, number>();
    row.set(b, (row.get(b) ?? 0) + g);
    edges.set(a, row);
  };
  let hard = false, hasSource = false, hasSupply = false;
  for (const n of pending) {
    if (rails.kind.has(n)) {
      const v = rails.volts.get(n);
      if (v === undefined) throw new Error(`rail ${nl.label(n)} sets the voltage of ${nl.label(pad)}, but its voltage is unknown`);
      if (rails.kind.get(n) === "ground" && !rails.shared(n)) {
        // An open return cannot make a rail monitor safe.
        if (!withSources) hard = true;
        continue;
      }
      terminals.set(n, { min: v, max: v });
      if (v !== 0) hasSupply = true;
      continue;
    }
    for (const p of nl.netPorts[n]) {
      if (p.comp === mcu) continue;
      if (isResistor(p.comp)) {
        if (seen.has(p.comp)) continue;
        seen.add(p.comp);
        const other = nl.ports(p.comp).find(q => q !== p);
        if (!other) continue;
        const peer = nl.net(other);
        if (peer < 0 || peer === n) continue;
        const g = 1 / Number(p.comp.resistance);
        if (!Number.isFinite(g) || g <= 0) hard = true;
        connect(n, peer, g);
        connect(peer, n, g);
        pending.add(peer);
        continue;
      }
      if (!withSources) continue;
      const supply = otherRails(nl, p.comp, n, r => rails.kind.get(r) === "power")
        .map(r => rails.volts.get(r)).filter(v => v !== undefined);
      if (!supply.length) continue;
      hasSource = true;
      const prev = terminals.get(n);
      terminals.set(n, { min: Math.min(prev?.min ?? 0, ...supply), max: Math.max(prev?.max ?? 0, ...supply) });
    }
  }
  if (withSources ? !hasSource : !hasSupply) return;
  // Never credit attenuation through an unknown or shorted leg.
  if (hard || terminals.has(pad)) {
    const ends = [...terminals.values()];
    return { min: Math.min(...ends.map(t => t.min)), max: Math.max(...ends.map(t => t.max)) };
  }
  // Star-mesh reduction leaves one conductance per terminal, even for
  // cascaded dividers, parallel branches, or a shared bias resistor.
  for (const [n, row] of edges) {
    if (n === pad || terminals.has(n)) continue;
    const total = [...row.values()].reduce((sum, g) => sum + g, 0);
    for (const [a, ga] of row) {
      edges.get(a)!.delete(n);
      for (const [b, gb] of row) if (a !== b) connect(a, b, ga * gb / total);
    }
  }
  let sum = 0, low = 0, high = 0;
  for (const [n, g] of edges.get(pad) ?? []) {
    const t = terminals.get(n)!;
    sum += g;
    low += g * t.min;
    high += g * t.max;
  }
  // Remove binary roundoff at the input limits without rounding to millivolts.
  if (sum > 0) return { min: Number((low / sum).toPrecision(15)), max: Number((high / sum).toPrecision(15)) };
}

/** Apply declared signal facts: match by name, then by MCU pin; a pin match may also rename the signal. */
function applyOverrides(signals: SignalBinding[], overrides: SignalOverride[], switches: SwitchMapping[], indicators: IndicatorSpec[]) {
  const limits = new Map<SignalBinding, Partial<VoltageRange>>();
  const termOverrides = new Map<SignalBinding, { terminators?: { ref: string; ohms: number }[]; terminationNone?: boolean }>();
  const declared = new Set<SignalBinding>();
  for (const o of overrides) {
    const byName = signals.find((x) => x.name === o.name);
    if (byName && o.mcuPin && byName.mcuPin.toUpperCase() !== o.mcuPin.toUpperCase()) {
      throw new Error(`signal ${o.name}: .ink declares pin ${o.mcuPin} but the PCB wires ${o.name} to ${byName.mcuPin}`);
    }
    const s = byName ?? (o.mcuPin ? signals.find((x) => x.mcuPin.toUpperCase() === o.mcuPin!.toUpperCase()) : undefined);
    if (!s) throw new Error(`signal ${o.name}${o.mcuPin ? ` (${o.mcuPin})` : ""} is declared in the .ink but no MCU pin on the board carries it`);
    // A rename alone may follow an earlier declaration. A second set of
    // facts for the same pad must not overwrite it through a pin alias.
    if (Object.keys(o).some(k => k !== "name" && k !== "mcuPin")) {
      if (declared.has(s)) throw new Error(`signal ${o.name}: duplicate declaration for ${s.mcuPin}`);
      declared.add(s);
    }
    if (s.name !== o.name) {
      if (signals.some((x) => x !== s && x.name === o.name)) throw new Error(`signal ${o.name}: name already used by another pin`);
      for (const w of switches) if (w.signal === s.name) w.signal = o.name;
      for (const i of indicators) if (i.signal === s.name) i.signal = o.name;
      s.name = o.name;
    }
    if (o.polarity) {
      declaredPolarity.set(s, o.polarity);
      if (o.polarity !== s.polarity) {
        s.notes = [s.notes, `declared ${o.polarity} overrides topology (${s.polaritySource} said ${s.polarity})`].filter(Boolean).join("; ");
        s.polarity = o.polarity;
        s.polaritySource = "declared";
      }
    }
    if (o.direction) { s.direction = o.direction; declaredDirection.set(s, o.direction); }
    if (o.voltageV !== undefined || o.minVoltageV !== undefined) {
      if (s.direction !== "adc") throw new Error(`signal ${s.name}: voltage requires ADC direction`);
      const range = limits.get(s) ?? {};
      if (o.voltageV !== undefined) range.max = Math.max(range.max ?? -Infinity, o.voltageV);
      if (o.minVoltageV !== undefined) range.min = Math.min(range.min ?? Infinity, o.minVoltageV);
      if (range.min !== undefined && range.max !== undefined && range.min > range.max) {
        throw new Error(`signal ${s.name}: min-voltage exceeds voltage`);
      }
      limits.set(s, range);
    }
    if (o.role) s.role = o.role;
    // A declaration cannot conceal or reverse a resistor the wiring has.
    if (s.pullOhms !== undefined && ((o.pull && o.pull !== s.pull) || (o.pullOhms !== undefined && o.pullOhms !== s.pullOhms))) {
      throw new Error(`signal ${s.name}: declared pull conflicts with PCB resistance`);
    }
    if (o.pull) s.pull = o.pull;
    if (o.pullOhms !== undefined) s.pullOhms = o.pullOhms;
    if (o.i2cFrequencyHz !== undefined) s.i2cFrequencyHz = o.i2cFrequencyHz;
    if (o.i2cCapacitancePf !== undefined) s.i2cCapacitancePf = o.i2cCapacitancePf;
    if (o.driveMode) s.driveMode = o.driveMode;
    for (const k of ["vihMinV", "vilMaxV", "vohMinV", "volMaxV"] as const) {
      if (o[k] !== undefined) s[k] = o[k];
    }
    if (o.maxCurrentMa !== undefined) s.maxCurrentMa = o.maxCurrentMa;
    if (o.supplyRail !== undefined) s.supplyRail = o.supplyRail;
    for (const fact of o.componentFacts ?? []) {
      if (!s.connectedComponents.includes(fact.ref)) throw new Error(`signal ${s.name}: ${fact.ref} is not connected`);
      const found = s.componentFacts?.find(c => c.ref === fact.ref);
      if (found) Object.assign(found, fact);
      else (s.componentFacts ??= []).push({ ...fact });
    }
    if (o.terminators || o.terminationNone) {
      if (!isCanSignal(s) && !isRs485Signal(s)) {
        throw new Error(`signal ${s.name}: terminator declarations require a CAN or RS-485 signal`);
      }
      termOverrides.set(s, { terminators: o.terminators, terminationNone: o.terminationNone });
    }
    if (o.notes) s.notes = [s.notes, o.notes].filter(Boolean).join("; ");
  }
  return { limits, termOverrides };
}

/** From here a resistor is no match for the pull inside an MCU, some 30 to 80 kΩ. */
export const WEAK_PULL_OHMS = 1e6;

/** Extract the electrical half of the contract from a board's Circuit JSON. */
export function extractPcbContract(cj: CircuitJson, opts: PcbExtractOptions = {}): PcbContract {
  return extractPcbContractInternal(cj, opts).pcb;
}

export function extractPcbContractInternal(cj: CircuitJson, opts: PcbExtractOptions = {}): ExtractedPcbInternal {
  const warnings: string[] = [];
  const nl = new Netlist(cj);
  const mcu = findMcu(nl, opts.mcuRef);
  const mcuName = String(mcu.name);
  const catalog = opts.catalog ?? loadBoardCatalog();
  const boardMeta: BoardMeta | undefined = opts.boardId ? catalog.resolve(opts.boardId) : undefined;
  const mcuPins = nl.ports(mcu);
  const hasSupplyV = (v: number) => mcuPins.some((p) => isMcuSupplyPin(p.name) && railVoltageFromName(p.name) === v && nl.netPorts[nl.net(p)]?.length > 1);
  const logicV = opts.logicVoltageV ?? boardMeta?.logicVoltageV ?? (hasSupplyV(3.3) ? 3.3 : hasSupplyV(5) ? 5 : undefined);
  if (logicV === undefined) throw new Error(`cannot tell ${mcuName}'s logic voltage: pass logicVoltageV or a boardId from the catalog`);

  const railMap = findRails(nl, mcu, logicV, opts.railVoltages ?? {}, warnings);
  const { kind, volts, rails } = railMap;
  const isRail = (n: number) => kind.has(n);
  const isGnd = (n: number) => kind.get(n) === "ground";
  const isPwr = (n: number) => kind.get(n) === "power";
  const needRailV = (n: number, pinName: string) => {
    const v = volts.get(n);
    if (v === undefined) {
      const label = nl.label(n);
      throw new Error(`rail ${label} sets the voltage of ${mcuName}.${pinName}, but its voltage is unknown (declare it in the .ink: (rail ${label} 5))`);
    }
    return v;
  };

  const signals: SignalBinding[] = [];
  const indicators: IndicatorSpec[] = [];
  const switches: SwitchMapping[] = [];
  const usedNames = new Set<string>();
  const uniqueName = (base: string) => {
    let n = base;
    for (let k = 2; usedNames.has(n); k++) n = `${base}_${k}`;
    usedNames.add(n);
    return n;
  };
  const netSignals = new Map<number, SignalBinding>();
  const inputs = new Map<SignalBinding, { net: number; directV?: number }>();
  const railAdc = (p: NPort, net: number) => isPwr(net) && (
    (boardMeta && findPin(boardMeta, p.name)?.capabilities.includes("adc"))
    || opts.signalOverrides?.some(o => o.direction === "adc" && o.mcuPin?.toUpperCase() === p.name.toUpperCase())
  );
  const candidates = mcuPins
    .filter((p) => !isMcuSupplyPin(p.name))
    .map((p) => ({ p, net: nl.net(p) }))
    .filter(({ p, net }) => net >= 0 && (!isRail(net) || railAdc(p, net)) && (nl.netPorts[net].some((q) => q.comp !== mcu) || nl.netName[net]))
    .sort((a, b) => Number(!nl.netName[a.net]) - Number(!nl.netName[b.net]) || a.p.pin - b.p.pin);

  for (const { p, net } of candidates) {
    // Do not mistake every load on a directly monitored supply for a
    // peripheral on the ADC input, or a pull-down for a voltage divider.
    const { direct, pulls: rawPulls } = isPwr(net) ? { direct: [], pulls: [] } : attachments(nl, net, mcu, isRail);
    const pulls = rawPulls.map((r) => ({ ...r, dir: (isGnd(r.rail) ? "down" : "up") as "up" | "down" }));
    const pullUp = pulls.find((r) => r.dir === "up"), pullDown = pulls.find((r) => r.dir === "down");
    const comps = new Set<string>();
    for (const a of direct) { comps.add(a.port.compName); if (a.via) comps.add(String(a.via.name)); }
    for (const r of pulls) comps.add(String(r.resistor.name));

    let direction: SignalDirection | undefined, polarity: ActivePolarity = "active-high", polaritySource: PolaritySource | undefined;
    let stuckAt: "high" | "low" | undefined;
    let pull: "up" | "down" | "none" | undefined, pullOhms: number | undefined, railVoltageV = logicV, directRailV = false;
    let role: SignalRole | undefined, fallbackName: string | undefined;
    const notes: string[] = [];
    if (isPwr(net)) {
      direction = "adc";
      role = "sensor";
      railVoltageV = needRailV(net, p.name);
      directRailV = true;
    }

    // 1. A switch: an input.
    const sw = direct.find((a) => isSwitch(a.port.comp));
    if (sw) {
      const c = sw.port.comp, rs = otherRails(nl, c, sw.net, isRail);
      const toGnd = rs.some(isGnd), toPwr = rs.find(isPwr), nc = c.is_normally_closed === true;
      // A pull to the switch's own side leaves the pin there for good, unless something else drives it. One that the MCU's own
      // pull outweighs does not count.
      const wrong = toGnd && toPwr === undefined && !pullUp ? pullDown : toPwr !== undefined && !toGnd && !pullDown ? pullUp : undefined;
      const same = wrong && wrong.ohms < WEAK_PULL_OHMS ? wrong : undefined;
      if (same && direct.every((a) => a.port.comp === c)) stuckAt = same.dir === "up" ? "high" : "low";
      if (toGnd || (toPwr === undefined && pullUp)) {
        direction = "input"; polarity = nc ? "active-high" : "active-low"; polaritySource = "inferred-pullup";
        pull = pullUp ? "up" : "none"; pullOhms = pullUp?.ohms;
        if (!pullUp && !same) notes.push("switch to GND with no external pull-up: relies on the MCU's internal pull-up");
      } else if (toPwr !== undefined || pullDown) {
        direction = "input"; polarity = nc ? "active-low" : "active-high"; polaritySource = "inferred-pulldown";
        pull = pullDown ? "down" : "none"; pullOhms = pullDown?.ohms;
        railVoltageV = toPwr !== undefined ? needRailV(toPwr, p.name) : logicV;
        if (toPwr !== undefined) directRailV = true;
        if (!pullDown && !same) notes.push("switch to VCC with no external pull-down: relies on the MCU's internal pull-down");
      }
      if (direction) {
        if (same) {
          pull = same.dir; pullOhms = same.ohms;
          if (!stuckAt) notes.push(`${same.resistor.name} pulls the same way as ${c.name}: the switch does nothing but against what else drives the pin`);
        }
        if (nc && !stuckAt) notes.push(`${c.name} is normally closed: the pin reads ${polarity === "active-high" ? "high" : "low"} when it is actuated`);
        role = "button"; fallbackName = String(c.name);
        switches.push({ component: String(c.name), signal: "", normallyClosed: nc });
      }
    }

    // 2. An LED: an output that sources or sinks it.
    if (!direction) {
      for (const a of direct) {
        if (!isLed(a.port.comp)) continue;
        const led = a.port.comp, anode = nl.port(led, "anode"), cathode = nl.port(led, "cathode");
        if (!anode || !cathode) continue;
        if (a.port === anode) {
          const k = nl.net(cathode), kR = isRail(k) ? undefined : resistorToRail(nl, k, isGnd);
          if (!isGnd(k) && !kR) continue;
          direction = "output"; polarity = "active-high"; polaritySource = "inferred-led-source";
          if (!(a.viaOhms ?? kR?.ohms)) notes.push(`${led.name} has no series resistor: its current is limited only by the pin`);
          if (kR) comps.add(String(kR.resistor.name));
        } else if (a.port === cathode) {
          const an = nl.net(anode), aR = isRail(an) ? undefined : resistorToRail(nl, an, isPwr);
          const supply = isPwr(an) ? an : aR?.rail;
          if (supply === undefined) continue;
          direction = "output"; polarity = "active-low"; polaritySource = "inferred-led-sink";
          railVoltageV = needRailV(supply, p.name); directRailV = true;
          if (!(a.viaOhms ?? aR?.ohms)) notes.push(`${led.name} has no series resistor: its current is limited only by the pin`);
          if (aR) comps.add(String(aR.resistor.name));
        } else continue;
        role = "led"; fallbackName = String(led.name);
        indicators.push({ name: String(led.name), signal: "", pcbComponent: String(led.name), ...(led.color ? { color: String(led.color) } : {}) });
        break;
      }
    }

    // 3. Transistor control terminals: an output. Every stage on the pin counts.
    if (!direction) {
      const polarities = new Set<ActivePolarity>();
      for (const a of direct) {
        const c = a.port.comp;
        let pType: boolean, switched: NPort | undefined;
        if (isMosfet(c) && hasHint(a.port, "gate")) {
          pType = String(c.channel_type ?? "n").toLowerCase() === "p"; switched = nl.port(c, "drain");
        } else if (isBjt(c) && hasHint(a.port, "base")) {
          pType = String(c.transistor_type ?? "npn").toLowerCase() === "pnp"; switched = nl.port(c, "collector");
          if (!pType && !a.viaOhms) notes.push(`${c.name}'s base has no series resistor`);
        } else continue;
        const pol: ActivePolarity = pType ? "active-low" : "active-high";
        polarities.add(pol);
        if (!direction) { direction = "output"; polarity = pol; polaritySource = "inferred-transistor"; fallbackName = String(c.name); }
        if (pType) {
          const es = nl.port(c, isBjt(c) ? "emitter" : "source");
          const ev = es && isPwr(nl.net(es)) ? needRailV(nl.net(es), p.name) : es ? volts.get(nl.net(es)) : undefined;
          if (ev !== undefined && ev > railVoltageV) { railVoltageV = ev; directRailV = true; }
        }
        if (switched) {
          const sn = nl.net(switched), leds = sn >= 0 ? ledsOnNet(nl, sn, isRail) : [];
          for (const led of leds) {
            indicators.push({ name: String(led.name), signal: "", pcbComponent: String(led.name), ...(led.color ? { color: String(led.color) } : {}) });
            comps.add(String(led.name));
          }
          if (leds.length) role = "led";
          else if (!role && sn >= 0 && nl.netPorts[sn].some((q) => q.comp !== c && (ftype(q.comp) === "simple_pin_header" || /^M\d|MOTOR/i.test(q.compName)))) role = "motor-en";
        }
      }
      if (polarities.size > 1) notes.push("drives both n- and p-type stages: polarity is the first stage's");
    }

    // 4. Only a pull (or resistive divider): an input idling at the pull's level.
    if (!direction && pullUp && !pullDown) {
      direction = "input"; polarity = "active-low"; polaritySource = "inferred-pullup"; pull = "up"; pullOhms = pullUp.ohms;
    } else if (!direction && pullDown && !pullUp) {
      direction = "input"; polarity = "active-high"; polaritySource = "inferred-pulldown"; pull = "down"; pullOhms = pullDown.ohms;
    }

    // Combine all pull resistors by Millman's theorem.
    const openReturns = pulls.filter(r => r.dir === "down" && !railMap.shared(r.rail));
    const directV = directRailV ? railVoltageV : undefined;
    const pullUps = pulls.filter((r) => r.dir === "up");
    if (pullUps.length) {
      const upVolts = pullUps.map((r) => needRailV(r.rail, p.name));
      let effV: number;
      if (pulls.every((r) => Number.isFinite(r.ohms) && r.ohms > 0)) {
        let gSum = 0, gvSum = 0;
        for (const r of pulls) { const g = 1 / r.ohms; gSum += g; gvSum += g * (r.dir === "up" ? needRailV(r.rail, p.name) : 0); }
        effV = round3(gvSum / gSum);
      } else effV = Math.max(...upVolts);
      railVoltageV = directRailV ? Math.max(railVoltageV, effV) : effV;
    }
    if (direction === "output" && !pull) {
      const any = pullDown ?? pullUp;
      if (any) { pull = any === pullDown ? "down" : "up"; pullOhms = any.ohms; }
    }

    let name = toUpperSnake(nl.netName[net] ?? fallbackName ?? p.name);
    for (const [re, dir, r] of BUS_RULES) {
      if (!re.test(name)) continue;
      if (dir === "adc" && role === "button") break;
      if (dir !== "pwm") direction = dir;
      else if (direction !== "input") direction = "pwm";
      if (r && !role) role = r;
      break;
    }
    const mr = motorRole(name);
    if (mr && (direction === undefined || direction === "output" || direction === "pwm")) {
      role = mr;
      if (!direction) direction = mr === "motor-pwm" ? "pwm" : "output";
    }
    if (direction === "uart") {
      const mcuUartDir = uartPortDirection(p.name) ?? pinMetaUartDirection(boardMeta, p.name) ?? uartPortDirection(name);
      if (mcuUartDir) {
        for (const a of direct) {
          if (ftype(a.port.comp) !== "simple_chip") continue;
          const peerDir = uartPortDirection(a.port.name) ?? a.port.hints.map(uartPortDirection).find(Boolean);
          if (peerDir && peerDir === mcuUartDir) {
            const pair = mcuUartDir === "tx" ? "TX-to-TX" : "RX-to-RX";
            notes.push(`possible ${pair} wiring (connected to ${a.port.compName}.${a.port.name})`);
          }
        }
      }
    }
    if (role === "button" && /LIMIT|ENDSTOP|END_STOP|HOME/.test(name)) role = "endstop";
    if (!polaritySource) { polaritySource = "declared"; notes.push("no polarity-setting topology found: active-high by default"); }
    if (!direction) { direction = "bidirectional"; notes.push("no direction-setting topology found"); }
    name = uniqueName(name);
    for (const s of switches) if (s.signal === "") s.signal = name;
    for (const i of indicators) if (i.signal === "") i.signal = name;
    comps.delete(mcuName);
    const sig: SignalBinding = { name, mcuPin: p.name, net: nl.label(net), direction, polarity, polaritySource, railVoltageV, ...(stuckAt && { stuckAt }), connectedComponents: [...comps].sort() };
    inputs.set(sig, { net, directV });
    for (const r of openReturns) (sig.componentFacts ??= []).push({ ref: String(r.resistor.name), commonGround: false });
    for (const comp of new Set(direct.map(a => a.port.comp))) {
      const ref = String(comp.name ?? comp.source_component_id);
      const pins = nl.ports(comp);
      const grounds = pins.filter(p => isGroundName(p.name));
      const powered = pins.some(p => isPowerName(p.name) && isPwr(nl.net(p)));
      const checkReturn = comp.external === true || (powered && (grounds.length > 0 || isConnectorLike(comp)));
      const returns = grounds.length ? grounds : pins;
      const floating = checkReturn && !returns.some(p => railMap.shared(nl.net(p)));
      const explicitDriver = typeof comp.integrated_driver === "boolean"
        ? comp.integrated_driver
        : typeof comp.coil_driver === "boolean"
          ? comp.coil_driver
          : undefined;
      const integratedDriver = explicitDriver ?? (isMotorDriverPart(comp, pins) ? true : undefined);
      const isolated = comp.isolated === true || comp.is_isolated === true;
      const inductive = typeof comp.inductive === "boolean" ? comp.inductive : undefined;
      const connectorPins = isConnectorLike(comp)
        ? [...new Set(direct.filter(a => a.port.comp === comp && a.port.pin > 0).map(a => a.port.pin))].sort((a, b) => a - b)
        : [];
      if (floating || integratedDriver !== undefined || isolated || inductive !== undefined || connectorPins.length) {
        (sig.componentFacts ??= []).push({
          ref,
          ...(connectorPins.length && { connectorPins }),
          ...(floating && { commonGround: false }),
          ...(integratedDriver !== undefined && { integratedDriver }),
          ...(isolated && { isolated }),
          ...(inductive !== undefined && { inductive }),
        });
      }
    }
    if (direction === "i2c") {
      // Only an explicit I/O supply specifies the logic domain. A device's
      // main supply can differ (e.g. a 5 V sensor with a 3.3 V interface).
      for (const comp of new Set(direct.map(a => a.port.comp))) {
        const io = nl.port(comp, "VIO") ?? nl.port(comp, "VDDIO") ?? nl.port(comp, "VDD_IO");
        const voltageV = io && volts.get(nl.net(io));
        if (voltageV) (sig.i2cDevices ??= []).push({ ref: String(comp.name ?? comp.source_component_id), voltageV });
      }
      sig.i2cDevices?.sort((a, b) => a.ref.localeCompare(b.ref));
      if (pullDown) { pull = "down"; pullOhms = pullDown.ohms; }
      else if (pullUps.length > 1) {
        // One unvalued resistor leaves the parallel resistance unknown, never the other's.
        pull = "up";
        pullOhms = pullUps.every(r => r.ohms > 0) ? Number((1 / pullUps.reduce((sum, r) => sum + 1 / r.ohms, 0)).toPrecision(15)) : undefined;
      }
    }
    if (p.pin) sig.physicalPin = p.pin;
    const gpio = (boardMeta && findPin(boardMeta, p.name)?.gpio) ?? parseGpioNumber(p.name);
    if (gpio !== undefined) sig.gpioNumber = gpio;
    if (pull) sig.pull = pull;
    if (pullOhms !== undefined && Number.isFinite(pullOhms)) sig.pullOhms = pullOhms;
    if (role) sig.role = role;
    if (notes.length) sig.notes = notes.join("; ");
    signals.push(sig);
    netSignals.set(net, sig);
  }

  const { limits, termOverrides } = applyOverrides(signals, opts.signalOverrides ?? [], switches, indicators);
  for (const [s, { net, directV }] of inputs) {
    if (s.direction !== "adc") continue;
    // Each declaration replaces only the corresponding inferred endpoint.
    // A declaration cannot conceal a voltage established by the wiring.
    const wired = adcRange(nl, net, mcu, railMap, false);
    const source = adcRange(nl, net, mcu, railMap, true);
    const declared = limits.get(s);
    const peak = declared?.max ?? source?.max;
    const low = declared?.min ?? source?.min;
    const max = Math.max(directV ?? -Infinity, wired?.max ?? -Infinity, peak ?? -Infinity);
    if (max !== -Infinity) s.railVoltageV = max;
    const min = Math.min(directV ?? Infinity, wired?.min ?? Infinity, low ?? Infinity, peak ?? Infinity);
    if (min < 0 || declared?.min !== undefined || (source && min > 0)) s.minVoltageV = min;
  }
  // Keep actual resistor values and identity for exposed differential pairs,
  // even for anonymous R1/R2 parts. Only credit a bridge to the opposite wire.
  for (const [net, s] of netSignals) {
    const wire = fieldWire(s);
    if (!wire) continue;
    s.terminators = [];
    for (const port of nl.netPorts[net]) {
      if (ftype(port.comp) !== "simple_resistor") continue;
      const other = nl.ports(port.comp).find(q => q !== port);
      const peer = other && netSignals.get(nl.net(other));
      const mate = peer && fieldWire(peer);
      if (!mate || mate.bus !== wire.bus || mate.line === wire.line) continue;
      const ohms = Number(port.comp.resistance);
      if (Number.isFinite(ohms)) s.terminators.push({ ref: port.compName, ohms });
    }
    s.terminators.sort((a, b) => a.ref.localeCompare(b.ref));
  }
  // Merge declared Ink terminators without hiding or contradicting wired PCB resistors.
  for (const [s, ov] of termOverrides) {
    if (ov.terminationNone) {
      if (s.terminators && s.terminators.length > 0) {
        throw new Error(`signal ${s.name}: declared (termination none) conflicts with wired PCB terminator ${s.terminators.map(t => t.ref).join(", ")}`);
      }
      s.terminators = [];
    }
    if (ov.terminators) {
      s.terminators ??= [];
      for (const { ref, ohms } of ov.terminators) {
        const wired = s.terminators.find(t => t.ref === ref);
        if (wired) {
          if (Math.abs(wired.ohms - ohms) > 1e-6) {
            throw new Error(`signal ${s.name}: declared terminator ${ref} (${ohms} Ω) conflicts with PCB resistance (${wired.ohms} Ω)`);
          }
        } else {
          s.terminators.push({ ref, ohms });
        }
      }
      s.terminators.sort((a, b) => a.ref.localeCompare(b.ref));
    }
  }
  signals.sort((a, b) => a.name.localeCompare(b.name));
  indicators.sort((a, b) => a.name.localeCompare(b.name));
  switches.sort((a, b) => a.component.localeCompare(b.component));

  const board: BoardTarget = { mcuRef: mcuName, ...(opts.header ? { header: opts.header } : {}), boardId: opts.boardId ?? String(mcu.manufacturer_part_number ?? mcuName), logicVoltageV: logicV, ...(opts.ecosystem ? { ecosystem: opts.ecosystem } : {}) };
  for (const pin of mcuPins) {
    const v = volts.get(nl.net(pin));
    if (isAdcReference(pin.name) && v !== undefined && v > 0) board.adcReferenceV = Math.min(board.adcReferenceV ?? v, v);
  }
  // Legacy single-row carriers may omit (header J1). Recognize only a
  // complete catalog row, never a subset, mixed rows or bare labels like D2.
  if (!board.header && boardMeta && isConnectorLike(mcu)) {
    const pins = new Set(mcuPins.map(p => findPin(boardMeta, p.name)));
    const rows = new Set([...pins].map(p => p?.headerPin?.match(/^(\w+)\.\d+$/)?.[1]).filter(Boolean));
    const [row] = rows;
    if (rows.size === 1 && boardMeta.pins.every(p => !p.headerPin?.startsWith(row + ".") || pins.has(p))) board.header = row;
  }
  return { pcb: { board, rails, signals, indicators, switches, warnings }, nl, mcu, railMap };
}

/** The signal drives its pin (its current is the pin's to supply). */
export const drivesPin = (s: SignalBinding) => s.direction === "output" || s.direction === "pwm" || s.direction === "step-dir" || s.role === "led" || !!s.role?.startsWith("motor-");

/** Set each driven signal's maxCurrentMa to its worst-case DC operating-point current (rounded up to 0.001 mA; <10 µA left unset). */
export async function measurePinCurrents(cj: CircuitJson, pcb: Pick<PcbContract, "board" | "rails" | "signals">, existingNl?: Netlist): Promise<string[]> {
  const warnings: string[] = [];
  const gnd = pcb.rails.find((r) => r.voltageV === 0);
  if (!gnd) return ["no ground rail: pin currents not measured"];
  const boardSources = findBoardPowerSources(cj, existingNl);
  const ref = (name: string) => (name.includes(".") ? name : `net.${name}`);
  const rails: Supply[] = pcb.rails
    .filter((r) => r.voltageV > 0 && !boardSources.has(r.name.replace(/^net\./i, "").toLowerCase()))
    .map((r) => ({ name: `rail ${r.name}`, positive: ref(r.name), negative: ref(gnd.name), voltage: r.voltageV }));
  const driven = pcb.signals.filter(drivesPin);
  if (!driven.length) return warnings;
  const pin = (s: SignalBinding, active: boolean): Supply => ({
    name: `pin ${s.name}`,
    positive: `${pcb.board.mcuRef}.${s.mcuPin}`,
    negative: ref(gnd.name),
    voltage: (s.polarity === "active-high") === active ? pcb.board.logicVoltageV : 0,
  });
  // Linting saved contracts also imports this module, even before the PCB dependencies are installed.
  const { simulate } = await import("@electronics/simulate.ts");
  const inactiveMa = new Map<string, number>();
  try {
    const r0 = await simulate(cj, { solveOnly: true, supplies: [...rails, ...driven.map((o) => pin(o, false))] });
    if (!r0.errors.length) {
      for (const s of driven) inactiveMa.set(s.name, Math.abs(r0.supplies.find((x) => x.name === `pin ${s.name}`)?.currentMa ?? 0));
    }
  } catch { /* per-pin active solve below reports any failure */ }
  for (const s of driven) {
    if (s.maxCurrentMa !== undefined) continue;
    try {
      const r = await simulate(cj, { solveOnly: true, supplies: [...rails, ...driven.map((o) => pin(o, o === s))] });
      if (r.errors.length) { warnings.push(`${s.name}: pin current not measured (${r.errors.join("; ")})`); continue; }
      const activeMa = Math.abs(r.supplies.find((x) => x.name === `pin ${s.name}`)?.currentMa ?? 0);
      const ma = Math.max(activeMa, inactiveMa.get(s.name) ?? 0);
      if (ma >= 0.01) s.maxCurrentMa = Math.ceil(ma * 1000 - 1e-9) / 1000;
    } catch (e) {
      warnings.push(`${s.name}: pin current not measured (${(e as Error).message})`);
    }
  }
  return warnings;
}
