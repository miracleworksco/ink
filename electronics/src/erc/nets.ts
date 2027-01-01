// Deterministic net, rail-voltage, bus, and pin electrical role classification.

import type { NetDomain } from "./types.ts";

// Supply pins of multi-rail ICs (VDDA, VCCIO, VCCB, VCCINT, IOVDD and their VSSA returns)
// are supplies too: each needs its own decoupling and connection checks.
const GROUND_RE = /^(?:GNDADC_\d+|GNDA_MIPI|[ADPS]?GND(?:_[A-Z0-9]+)?|GND\d*|GROUND|CHASSIS_?GND|EARTH|PE|FG|[AD]?VSS(?:_?(?:A|IO|PLL|USB))?\d*|0V|COM|RTN|RETURN|NEG_?PWR)$/i;
// AMD 7-series package files and Efinix Trion/Titanium pinouts. The digits in
// VCCO_14, VCCIO1B_1C and VCCIO33_BR identify banks, never a voltage.
const FPGA_SUPPLY = /^VCC(?:O(?:_(?:DDR|MIO[01]))?_?\d*|(?:INT|AUX|BRAM|PINT|PAUX|ADC)_?\d*|IO_?(?:DDR|\d+[A-E]?(?:_(?:\d+[A-E]|[TB][LR]))*)|A_(?:[TB][LR]|PLL)|(?:12|25)A_MIPI[01](?:_[RT]X)?)$/i;
const GENERIC_POWER_RE = /^(?:(?:[ADP]|IO)?V(?:CC|DD)(?:_?(?:A|B|IO|Q|INT|AUX|CORE|PLL|USB))?\d*|V_?CORE|V_?IN\d*|PV_?IN|V_?OUT\d*|V_?BUS\d*|V_?BAT\d*|V_?MOT\d*|V_?PWR\d*|V_?RAW\d*|V_?SYS\d*|V_?SUP\d*|V_?EXT\d*|V_?AUX\d*|V_?LOGIC|PWR_?[A-Z0-9]*|VS|V\+|\+V)$/i;
/** What a chip's exposed pad is called. */
export const EXPOSED_PAD = /(?<![a-z0-9])(?:EP(?:AD)?\d*|(?:EXPOSED|THERMAL)[_ -]?PAD|HEAT[_ -]?SLUG)(?![a-z0-9])/i;
const NEG_POWER_RE = /^(?:VEE|VNEG|V_?NEG|-\d+(?:\.\d+)?V?)$/i;
const NC_RE = /^(?:NC|N\/C|DNC|NO_?CONN|UNUSED|TP\d*|TEST\d*)$/i;

/**
 * Parse a nominal DC voltage from a rail name such as:
 *   "24V", "+24V", "V24", "24V_IN", "VCC_24V", "24VDC", "PWR_24V", "24V_ESTOP",
 *   "5V", "5V0", "VCC_5V", "+5V_OUT", "VBUS_5V",
 *   "3V3", "+3V3", "3.3V", "VDD_3V3", "V3V3", "1V8", "1.8V", "12V", "-12V", "48V".
 * Returns null when the name does not encode a voltage.
 */
export function parseVoltageFromNetName(rawName: string): number | null {
  const s = rawName.trim().replace(/^net\./i, "");
  if (!s) return null;
  if (GROUND_RE.test(s)) return 0;

  // Negative rails like "-12V", "-5V", "VNEG_12V", "NEG_5V"
  const negDirect = /^-\s*(\d+(?:\.\d+)?)\s*V(?:DC)?(?:$|[_-])/i.exec(s);
  if (negDirect) return -Number(negDirect[1]);
  // Keep the sign through every spelling below, including VNEG_V5 and
  // MINUS_3V3DC. A negative prefix also permits a bare number of volts.
  const unsigned = s.replace(/^(?:V?NEG|MINUS)(?=[_0-9-])[_-]?/i, "");
  const negative = unsigned !== s;
  if (negative && /^\d+(?:[V.]\d+)?V?$/i.test(unsigned)) {
    const volts = Number(unsigned.replace(/V$/i, "").replace(/V/i, "."));
    return Number.isFinite(volts) ? -volts : null;
  }

  // Tokenize on `_` or `-` (keeping `+` prefix), then test each token for voltage notation. A `-` right
  // after `_` is the token's sign, not a separator: "VEE_-12V" is -12 V, not +12 V.
  const tokens = unsigned.split(/_+/).flatMap((part) => part.split(/-+/).filter(Boolean).map((tok, i) => ({ tok, sign: negative || (i === 0 && part.startsWith("-")) ? -1 : 1 })));
  for (const { tok, sign } of tokens) {
    // 3V3, +3V3, V3V3, 5V0, 1V8, 2V5
    const xVy = /^[+V]?(\d+)V(\d+)(?:DC)?$/i.exec(tok);
    if (xVy) {
      const v = Number(`${xVy[1]}.${xVy[2]}`);
      if (Number.isFinite(v) && v >= 0.5) return sign * v;
    }
    // 24V, +24V, 3.3V, 5V, 24VDC
    const numV = /^\+?(\d+(?:\.\d+)?)V(?:DC)?$/i.exec(tok);
    if (numV) {
      const v = Number(numV[1]);
      if (Number.isFinite(v) && v >= 0.5) return sign * v;
    }
    // V24, V12, V5, V33 (only exact V33? avoid ambiguous V33; allow V24/V12/V5/V15/V48/V36/V9/V3)
    const vNum = /^V(\d+(?:\.\d+)?)$/i.exec(tok);
    if (vNum) {
      const v = Number(vNum[1]);
      if (Number.isFinite(v) && [1.2, 1.5, 1.8, 2.5, 3, 3.3, 5, 6, 9, 12, 15, 18, 24, 28, 36, 48].includes(v)) return sign * v;
    }
  }
  // VBUS defaults to 5 V USB standard when no other voltage token is present.
  if (/^(?:USB_)?VBUS$/i.test(s)) return 5;
  return null;
}

/** Classify a net name (plus optional explicit voltage override) into an electrical NetDomain. */
export function classifyNet(netName?: string, explicitVoltageV?: number): NetDomain | null {
  const clean = netName?.trim().replace(/^net\./i, "");
  if (explicitVoltageV !== undefined && Number.isFinite(explicitVoltageV)) {
    if (Math.abs(explicitVoltageV) < 1e-6) {
      return { role: "ground", voltageV: 0, label: clean || "GND" };
    }
    return { role: "power", voltageV: explicitVoltageV, label: clean || `${explicitVoltageV}V` };
  }
  if (!clean) return null;
  if (GROUND_RE.test(clean)) return { role: "ground", voltageV: 0, label: clean };
  // Check if any token is GND with a rail qualifier like "GND_24V" or "24V_GND" (ground return, NOT +24V!)
  const tokens = clean.split(/[_-]+/).filter(Boolean);
  if (tokens.some((t) => /^(?:[ADPS]?GND|VSS|RTN|RETURN|COM)$/i.test(t))) {
    return { role: "ground", voltageV: 0, label: clean };
  }
  // Exclude clearly signal names that merely mention a voltage domain as a qualifier (e.g. "24V_PG", "5V_EN", "3V3_LED", "ESTOP_24V_SENSE", "24V_OK")
  const signalSuffix = tokens.length > 1 && /^(?:EN|ENABLE|PG|PGOOD|OK|STAT|STATUS|LED|SENSE|SENS|MON|FB|FAULT|FLT|FLAG|INT|IRQ|RST|RESET|BTN|SW|DET|DETECT|CTRL|PWM|DRV|GATE|SIG|IN_SIG|OUT_SIG|ESTOP|STOP)$/i.test(tokens[tokens.length - 1]);
  const parsedV = signalSuffix ? null : parseVoltageFromNetName(clean);
  if (parsedV !== null) {
    return { role: parsedV === 0 ? "ground" : "power", voltageV: parsedV, label: clean };
  }
  if (!signalSuffix && (FPGA_SUPPLY.test(clean) || GENERIC_POWER_RE.test(clean) || NEG_POWER_RE.test(clean))) {
    return { role: "power", voltageV: null, label: clean };
  }
  return { role: "signal", voltageV: null, label: clean };
}

/** Whether two electrical domains conflict if shorted together. */
export function domainsConflict(
  a: NetDomain | null,
  b: NetDomain | null,
  voltageTolV = 0.15,
): { kind: "power-ground" | "voltage-mismatch"; detail: string } | null {
  if (!a || !b) return null;
  if ((a.role === "power" && b.role === "ground") || (a.role === "ground" && b.role === "power")) {
    const pwr = a.role === "power" ? a : b;
    const gnd = a.role === "ground" ? a : b;
    const vStr = pwr.voltageV !== null ? ` (${pwr.voltageV} V)` : "";
    return { kind: "power-ground", detail: `power rail ${pwr.label}${vStr} shorted to ground ${gnd.label} (0 V)` };
  }
  if (a.role === "power" && b.role === "power" && a.voltageV !== null && b.voltageV !== null) {
    if (Math.abs(a.voltageV - b.voltageV) > voltageTolV) {
      return {
        kind: "voltage-mismatch",
        detail: `incompatible voltage domains ${a.label} (${a.voltageV} V) and ${b.label} (${b.voltageV} V)`,
      };
    }
  }
  return null;
}

/** Classify a component pin's electrical role from its name and hints. */
export function pinElectricalRole(pinName: string, hints: string[] = []): "power" | "ground" | "nc" | "signal" {
  const candidates = [pinName, ...hints].map((s) => s.trim()).filter(Boolean);
  for (const c of candidates) {
    if (NC_RE.test(c)) return "nc";
  }
  // An exposed pad is ground unless another of its labels, or the rest of its own, says otherwise: some are VIN or VOUT.
  const pad = candidates.some((c) => EXPOSED_PAD.test(c));
  // Authoritative pin name first (avoid generic pin1/pin2 hints overriding explicit names)
  const check = (name: string): "power" | "ground" | null => {
    const label = name.replace(EXPOSED_PAD, "").replace(/[_/| -]{2,}\d*$/, "").replace(/^[_/| -]+|[_/| -]+$/g, "");
    if (/^pin\d+$/i.test(label) || /^\d+$/.test(label)) return null;
    if (GROUND_RE.test(label)) return "ground";
    const toks = label.split(/[_/|-]+/).filter(Boolean);
    if (toks.some((t) => /^(?:[ADPS]?GND|VSS)$/i.test(t))) return "ground";
    // Explicit power pins (excluding signal-qualified pins like VIN_SENSE, VOUT_FB, EN)
    const last = toks[toks.length - 1] ?? "";
    if (toks.length > 1 && /^(?:EN|PG|OK|FB|SENSE|SENS|MON|FLT|STAT|CTRL|ADJ|REF|BYP)$/i.test(last)) return null;
    if (FPGA_SUPPLY.test(label) || GENERIC_POWER_RE.test(label) || NEG_POWER_RE.test(label)) return "power";
    const v = parseVoltageFromNetName(label);
    if (v !== null) return v === 0 ? "ground" : "power";
    return null;
  };
  const fromName = check(pinName);
  if (fromName) return fromName;
  for (const h of hints) {
    const r = check(h);
    if (r) return r;
  }
  return pad ? "ground" : "signal";
}

// The strongest supply and ground pin names: a pin so named belongs on a rail of that polarity.
// Not returns (COM, RTN, PE: a ULN2003's COM sits on its motor supply), exposed pads (some are VIN
// or VOUT), or pins tied low when unused (VBAT, VBUS) or that float on a switch node (VS).
const STRICT_GROUND_TOKEN = /^(?:GNDADC|GNDA|[ADPS]?GND\d*|GROUND|[AD]?VSS(?:_?(?:A|IO|PLL|USB))?\d*)$/i;
const STRICT_SUPPLY = /^(?:(?:[ADP]|IO)?V(?:CC|DD)(?:_?(?:A|B|IO|Q|INT|AUX|CORE|PLL|USB))?\d*|V_?IN\d*|PV_?IN|V_?MOT\d*|V\+|\+V)$/i;

/** Whether a component pin is named as a positive supply or as ground, strictly enough that the other rail is a miswire. */
export function supplyPinPolarity(pinName: string, hints: string[] = []): "positive" | "ground" | null {
  for (const label of [pinName, ...hints].map((s) => s.trim()).filter((s) => s && !/^(?:pin)?\d+$/i.test(s))) {
    const role = pinElectricalRole(label);
    if (role === "nc") return null;
    if (role === "ground") return label.split(/[_/|-]+/).some((t) => STRICT_GROUND_TOKEN.test(t)) ? "ground" : null;
    if (role !== "power") continue;
    if (FPGA_SUPPLY.test(label) || STRICT_SUPPLY.test(label)) return "positive";
    const v = parseVoltageFromNetName(label);
    return v !== null && v > 0 && !NEG_POWER_RE.test(label) && !/^V_?(?:BAT|BUS)/i.test(label) ? "positive" : null;
  }
  return null;
}

/** A rail of positive (or unstated, but not negative-named) supply voltage. */
export const positiveRail = (d: NetDomain | null): boolean =>
  d?.role === "power" && (d.voltageV === null ? !NEG_POWER_RE.test(d.label) : d.voltageV > 0);

export interface BusNetMatch {
  kind: "can" | "rs485" | "i2c";
  busId: string;
  line: "high" | "low" | "sda" | "scl";
}

/** Detect differential/serial bus nets that require termination or pull-ups (CAN, RS485, I2C). */
export function classifyBusNet(netName: string): BusNetMatch | null {
  const s = netName.trim().replace(/^net\./i, "");
  // CAN: CANH, CAN_H, CAN_P, CAN+, CAN1_H, CAN1H, CANL, CAN_L, CAN_N, CAN-, CAN1_L, CAN1L
  const canH = /^(CAN\d*)[_-]?(?:H|HI|HIGH|P|\+)$/i.exec(s);
  if (canH) return { kind: "can", busId: canH[1].toUpperCase(), line: "high" };
  const canL = /^(CAN\d*)[_-]?(?:L|LO|LOW|N|-)$/i.exec(s);
  if (canL) return { kind: "can", busId: canL[1].toUpperCase(), line: "low" };

  // RS485: RS485_A / RS485_B / RS485_P / RS485_N
  const rsA = /^(RS485\d*|UART485\d*)[_-]?(?:A|P|\+)$/i.exec(s);
  if (rsA) return { kind: "rs485", busId: rsA[1].toUpperCase(), line: "high" };
  const rsB = /^(RS485\d*|UART485\d*)[_-]?(?:B|N|-)$/i.exec(s);
  if (rsB) return { kind: "rs485", busId: rsB[1].toUpperCase(), line: "low" };

  // I2C: SDA, I2C_SDA, I2C1_SDA / SCL, I2C_SCL, I2C1_SCL
  const sda = /^(?:(I2C\d*)[_-])?SDA$/i.exec(s);
  if (sda) return { kind: "i2c", busId: (sda[1] ?? "I2C").toUpperCase(), line: "sda" };
  const scl = /^(?:(I2C\d*)[_-])?SCL$/i.exec(s);
  if (scl) return { kind: "i2c", busId: (scl[1] ?? "I2C").toUpperCase(), line: "scl" };

  return null;
}
