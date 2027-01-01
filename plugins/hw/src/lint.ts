// Pin-safety and bus-level hardware linter: check every signal, power rail,
// GPIO bank, and bus in a contract against its board's pin metadata (flash /
// PSRAM wiring, input-only pins, boot strapping, voltage tolerance including
// analog-mode limits, pin and peripheral capabilities, per-pin source/sink,
// GPIO-bank and power-rail current budgets, silicon errata, and I2C / SPI /
// UART / CAN / RS-485 bus safety) before anything is soldered.

import { findPin, loadBoardCatalog, type BoardCatalog, type BoardMeta, type PinMeta } from "./catalog.ts";
import { DRIVER_PART_RE, drivesPin as drives } from "./extract/pcb.ts";
import { isAdcReference, isExternalRail, isGroundName } from "./extract/netlist.ts";
import { isCanSignal, isRs485Signal, parseCanSignal, parseRs485Signal, termination } from "./differential.ts";
import type { WireRating } from "./wire.ts";
import { LDO_SOT223_C_PER_W, needsSupplyRail, railBudgets, total, type WireCheck } from "./power.ts";
import type { HardwareContract, LogicLevels, SignalBinding } from "./schema.ts";

export type LintSeverity = "error" | "warning";

export type LintCode =
  | "unknown-board"
  | "unknown-pin"
  | "pin-conflict"
  | "physical-pin"
  | "flash-reserved"
  | "psram-reserved"
  | "input-only"
  | "boot-strapping"
  | "voltage-mismatch"
  | "drive-contention"
  | "open-drain-pullup"
  | "logic-high"
  | "logic-low"
  | "capability-mismatch"
  | "adc2-wifi-conflict"
  | "boot-glitch"
  | "no-internal-pull"
  | "switch-stuck"
  | "pulldown-errata"
  | "uart0-console"
  | "usb-jtag-shared"
  | "onboard-shared"
  | "over-current"
  | "gpio-bank-overcurrent"
  | "rail-overcurrent"
  | "rail-headroom"
  | "rail-load-unknown"
  | "ldo-dissipation"
  | "protection-hold"
  | "protection-ampacity"
  | "protection-ampacity-unknown"
  | "wire-ampacity"
  | "wire-unprotected"
  | "wire-voltage-drop"
  | "wire-size-unknown"
  | "wire-load-unknown"
  | "protection-rating-unknown"
  | "protection-source"
  | "protection-voltage"
  | "protection-coordination"
  | "reverse-polarity-voltage"
  | "reverse-polarity-current"
  | "reverse-polarity-gate"
  | "reverse-polarity-dissipation"
  | "switch-gate-drive"
  | "switch-gate-oxide"
  | "switch-gate-off"
  | "switch-dissipation"
  | "switch-vds"
  | "flyback-missing"
  | "flyback-voltage"
  | "flyback-current"
  | "flyback-polarity"
  | "flyback-unverified"
  | "actuator-supply-missing"
  | "actuator-supply-voltage"
  | "actuator-current-limit"
  | "power-entry-protection"
  | "port-esd-protection"
  | "i2c-unpaired"
  | "i2c-pullup"
  | "i2c-pullup-strong"
  | "i2c-pullup-weak"
  | "i2c-drive"
  | "inductive-load"
  | "missing-common-ground"
  | "rs485-termination"
  | "bus-voltage-mismatch"
  | "spi-missing-clock"
  | "spi-cs-conflict"
  | "uart-miswired"
  | "uart-mismatch"
  | "can-unpaired"
  | "can-termination"
  | "rs485-missing-de"
  | "rs485-polarity";

export interface LintDiagnostic {
  severity: LintSeverity;
  code: LintCode;
  signal?: string;
  pin?: string;
  message: string;
}

export interface LintReport {
  ok: boolean;
  boardId: string;
  errors: LintDiagnostic[];
  warnings: LintDiagnostic[];
  diagnostics: LintDiagnostic[];
}

const isMotor = (s: SignalBinding) => !!s.role?.startsWith("motor-");
const isSinkingOutput = (s: SignalBinding) => drives(s) && (s.polarity === "active-low" || s.polaritySource === "inferred-led-sink");
const isSourcingOutput = (s: SignalBinding) => drives(s) && (s.polarity === "active-high" || s.polaritySource === "inferred-led-source");

function minDefined(a: number | undefined, b: number | undefined): number | undefined {
  if (a === undefined) return b;
  if (b === undefined) return a;
  return Math.min(a, b);
}

// ---------------------------------------------------------------------------
// Bus classification helpers (I2C, SPI, UART, CAN, RS-485)

type I2cLine = "sda" | "scl" | "other";
type SpiLine = "sck" | "mosi" | "miso" | "cs" | "other";
type UartLine = "tx" | "rx" | "other";
function parseI2cSignal(s: SignalBinding): { bus: string; line: I2cLine } {
  const match = (raw: string) => raw.toUpperCase().match(/^(.*?)(?:^|_)(SDA|SCL)(\d+)?(?:_(\d+))?(?:_.*)?$/);
  const m = match(s.name) ?? match(s.net);
  if (!m) return { bus: "I2C", line: "other" };
  const rawPrefix = (m[1] ?? "").replace(/_+$/, "");
  const idx = m[3] ?? m[4] ?? "";
  const line: I2cLine = m[2] === "SDA" ? "sda" : "scl";
  const bus = rawPrefix
    ? (idx && !rawPrefix.endsWith(idx) ? `${rawPrefix}_${idx}` : rawPrefix)
    : (idx ? `I2C${idx}` : "I2C");
  return { bus, line };
}

function parseSpiSignal(s: SignalBinding): { bus: string; line: SpiLine } {
  const match = (raw: string) =>
    raw.toUpperCase().match(/^(.*?)(?:^|_)(MOSI|MISO|COPI|CIPO|SCLK|SCK|SPICLK|CLK|NSS|CSN|SSN|CS|SS|CE)(\d+)?(?:_.*)?$/);
  const m = match(s.name) ?? match(s.net);
  if (!m) return { bus: "SPI", line: "other" };
  const rawPrefix = (m[1] ?? "").replace(/_+$/, "");
  const tok = m[2];
  const idx = m[3] ?? "";
  let line: SpiLine;
  if (tok === "SCK" || tok === "SCLK" || tok === "SPICLK" || tok === "CLK") line = "sck";
  else if (tok === "MOSI" || tok === "COPI") line = "mosi";
  else if (tok === "MISO" || tok === "CIPO") line = "miso";
  else line = "cs";
  let bus: string;
  if (line === "cs") {
    // Trailing digits on CS0/CS1/SS0 identify separate slaves on the same SPI bus.
    bus = rawPrefix || "SPI";
  } else if (rawPrefix) {
    bus = idx && !rawPrefix.endsWith(idx) ? `${rawPrefix}_${idx}` : rawPrefix;
  } else {
    bus = idx ? `SPI${idx}` : "SPI";
  }
  return { bus, line };
}

function isSpiSignal(s: SignalBinding): boolean {
  if (s.direction === "spi") return true;
  if (s.direction === "output" && /(?:^|_)SPI\d*_(?:CS|SS|NSS|CE|CSN|SSN)(?:_|$|\d)/i.test(s.name)) return true;
  return false;
}

function parseUartSignal(s: SignalBinding): { bus: string; line: UartLine; mcuSide: boolean } {
  const match = (raw: string) => raw.toUpperCase().match(/^(.*?)(?:^|_)(?:U(\d+))?(TXD?|RXD?)(\d+)?(?:_.*)?$/);
  const m = match(s.name) ?? match(s.net);
  if (!m) return { bus: "UART", line: "other", mcuSide: false };
  const rawPrefix = (m[1] ?? "").replace(/_+$/, "");
  const idx = m[2] ?? m[4] ?? "";
  const line: UartLine = m[3].startsWith("TX") ? "tx" : "rx";
  const bus = rawPrefix
    ? (idx && !rawPrefix.endsWith(idx) ? `${rawPrefix}_${idx}` : rawPrefix)
    : (idx ? `UART${idx}` : "UART");
  const mcuSide = rawPrefix === "" || /^(?:UART|USART|U|SERIAL|MCU|HOST|CONSOLE)\d*$/.test(rawPrefix);
  return { bus, line, mcuSide };
}

function pinFixedUartDirection(pin: PinMeta): "tx" | "rx" | undefined {
  const text = [pin.notes ?? "", ...pin.capabilities].join(" ");
  const hasTx = /\b(?:u\d*txd?|usart\d*_tx|uart\d*_?txd?|txd\d*|tx)\b/i.test(text);
  const hasRx = /\b(?:u\d*rxd?|usart\d*_rx|uart\d*_?rxd?|rxd\d*|rx)\b/i.test(text);
  if (hasTx && !hasRx) return "tx";
  if (hasRx && !hasTx) return "rx";
  return undefined;
}

const STANDARD_BAUDS = new Set([
  300, 1200, 2400, 4800, 9600, 14400, 19200, 28800, 38400, 57600,
  74880, 115200, 230400, 250000, 460800, 500000, 921600, 1000000, 2000000,
]);

function parseBaudRate(s: SignalBinding): number | undefined {
  if (s.notes) {
    const m = s.notes.match(/\b(?:baud(?:rate)?\s*[:=]?\s*(\d{3,7})|(\d{3,7})\s*(?:baud|bps))\b/i);
    if (m) {
      const n = Number(m[1] ?? m[2]);
      if (Number.isFinite(n) && n > 0) return n;
    }
  }
  for (const text of [s.name, s.net]) {
    for (const m of text.matchAll(/(?:^|_)(\d{3,7})(?:_|$)/g)) {
      const n = Number(m[1]);
      if (STANDARD_BAUDS.has(n)) return n;
    }
  }
  return undefined;
}

function isPassiveRef(ref: string): boolean {
  const r = ref.trim().toUpperCase();
  return /^(?:R|RN|RP|C|L|FB|D|TVS|ESD|TP|F|LED)(?:\d|_|$)/.test(r);
}

function busDrivesPin(s: SignalBinding): boolean {
  if (s.direction === "i2c") return true;
  if (s.direction === "spi") {
    const { line } = parseSpiSignal(s);
    return line !== "miso";
  }
  if (s.direction === "uart") {
    const { line, mcuSide } = parseUartSignal(s);
    return mcuSide && line === "tx";
  }
  if (isCanSignal(s)) {
    const { line } = parseCanSignal(s);
    return line === "tx";
  }
  if (isRs485Signal(s)) {
    const { line } = parseRs485Signal(s);
    return line === "tx" || line === "de";
  }
  return false;
}

// A module or driver IC's logic input protects only that device. A bare coil
// in parallel on the same GPIO still needs its own switched path.
function isDriverModule(ref: string, s: SignalBinding, driverRefs?: Set<string>): boolean {
  const fact = s.componentFacts?.find(c => c.ref === ref);
  // Explicit integratedDriver always wins over isolation, step/dir, and part-number inference.
  if (fact?.integratedDriver !== undefined) return fact.integratedDriver;
  if (fact?.isolated === true) return true;
  if (driverRefs?.has(ref)) return true;
  const name = ref.toUpperCase().replace(/[ -]+/g, "_");
  if (/^(?:U_)?(?:SSR|SOLID_STATE_RELAY|RELAY_(?:MODULE|COIL_DRIVER)|RELAY_(?:BOARD_)?OPTO(?:_?ISOLATED)?|OPTO(?:_?ISOLATED|COUPLED)?_RELAY)\d*(?:_|$)/.test(name)) {
    return true;
  }
  if (/^(?:U_)?(?:(?:MOTOR_|RELAY_|SOLENOID_|FAN_|PUMP_|VALVE_)?(?:DRV|DRIVER)|H_?BRIDGE|ULN2[08]0[34]|TB6612|L29[38])/.test(name)) {
    return true;
  }
  return DRIVER_PART_RE.test(ref);
}

/** References conventional for windings: relays (K, RL, RLY), motors (M), solenoids,
 * fans, pumps, valves, magnetic buzzers (BZ) and loudspeakers (LS). A piezo
 * buzzer or a fan's logic-level PWM input needs a declared fact to be exempt. */
const WINDING_REF = /^(?:[KM]\d+|RLY?\d+|SOL\d+|BZ\d+|LS\d+|(?:RELAY|SOLENOID|MOTOR|COIL|FAN|PUMP|VALVE|BUZZER|SPEAKER)\d*|[KM]_\w+)(?:_|$)/i;

function isSwitchStage(ref: string, s: SignalBinding): boolean {
  const fact = s.componentFacts?.find(c => c.ref === ref);
  if (fact?.integratedDriver === false) return false;
  return /^(?:Q(?:\d|_|$)|(?:U_)?(?:MOSFET|BJT|TRANSISTOR))/i.test(ref);
}

interface LintContext {
  adcMaxV: number;
  boardHasCap: Set<string>;
  actuatorPwmSignals: Set<string>;
  motorRefs: Set<string>;
  driverRefs: Set<string>;
}

function padLimit(s: SignalBinding, board: BoardMeta, pin: PinMeta | undefined, adcMaxV: number) {
  if (s.direction === "adc" || (s.role as string | undefined) === "adc") return adcMaxV;
  // Avoid a binary addition making the 3.6 V boundary fail on 3.3 V pins.
  return (pin?.fiveVoltTolerant ?? board.fiveVoltTolerant) ? 5.3 : Number((board.logicVoltageV + 0.3).toPrecision(15));
}

function lintSignal(
  s: SignalBinding,
  board: BoardMeta,
  pin: PinMeta,
  logicV: number,
  ctx: LintContext,
  push: (d: Omit<LintDiagnostic, "signal" | "pin">) => void,
) {
  const f = new Set(pin.flags);
  const caps = new Set(pin.capabilities);
  const at = `${s.name} on ${s.mcuPin}`;
  if (f.has("flash-reserved")) push({ severity: "error", code: "flash-reserved", message: `${at}: pin is wired to the module's SPI flash; using it crashes the chip` });
  if (f.has("psram-reserved")) push({ severity: "error", code: "psram-reserved", message: `${at}: pin is wired to the module's PSRAM` });
  if (f.has("input-only") && (drives(s) || s.direction === "bidirectional" || busDrivesPin(s))) {
    push({ severity: "error", code: "input-only", message: `${at}: pin is input-only but the signal drives it (${s.direction}${s.role ? `, ${s.role}` : ""})` });
  }
  if (f.has("boot-strapping")) {
    if (isMotor(s)) push({ severity: "error", code: "boot-strapping", message: `${at}: boot-strapping pin drives a motor; its level at reset can pick a boot mode or twitch the motor` });
    else if (s.direction === "input" && s.polarity === "active-low") push({ severity: "error", code: "boot-strapping", message: `${at}: active-low input on a boot-strapping pin; held active at reset it changes the boot mode` });
    else if (drives(s)) push({ severity: "error", code: "boot-strapping", message: `${at}: output on a boot-strapping pin; the load can hold the strap at the wrong level at reset` });
    else if (s.direction === "input") push({ severity: "warning", code: "boot-strapping", message: `${at}: input on a boot-strapping pin; make sure it is idle at the strap's boot level during reset` });
    else push({ severity: "warning", code: "boot-strapping", message: `${at}: ${s.direction} signal on a boot-strapping pin; make sure external pulls or attached devices hold the strap at its boot level during reset` });
  }
  const needsPwm =
    s.direction === "pwm"
    || s.role === "motor-pwm"
    || (s.role as string | undefined) === "pwm"
    || ctx.actuatorPwmSignals.has(s.name);
  const needsAdc = s.direction === "adc" || (s.role as string | undefined) === "adc";
  const spiInfo = s.direction === "spi" ? parseSpiSignal(s) : undefined;
  const isSpiMiso = spiInfo?.line === "miso";

  // The digital clamp margin is outside the ADC conversion range.
  const pin5vTolerant = pin.fiveVoltTolerant ?? board.fiveVoltTolerant;
  const maxSafeV = padLimit(s, board, pin, ctx.adcMaxV);
  if (s.railVoltageV > maxSafeV) {
    const label = isSpiMiso ? "SPI MISO input" : "signal";
    push({
      severity: "error",
      code: "voltage-mismatch",
      message: needsAdc
        ? `${at}: analog signal reaches ${s.railVoltageV} V. ADC inputs on ${board.boardId} are limited to ${maxSafeV} V by Vref/VDDA. Check the divider at maximum input voltage or declare the source's peak (voltage)`
        : pin5vTolerant
          ? `${at}: ${label} swings to ${s.railVoltageV} V, over the 5 V-tolerant pin's 5.3 V limit`
          : `${at}: ${label} swings to ${s.railVoltageV} V but ${board.boardId} is ${logicV} V logic and not 5 V tolerant (max ${round(logicV + 0.3)} V)`,
    });
  }
  const minV = Math.min(s.railVoltageV, s.minVoltageV ?? s.railVoltageV);
  if (minV < -0.3) {
    push({
      severity: "error",
      code: "voltage-mismatch",
      message: `${at}: signal rail is ${minV} V, below the pin's -0.3 V minimum`,
    });
  } else if (isSpiMiso && s.vihMinV === undefined && s.railVoltageV > 0 && s.railVoltageV < logicV * 0.6) {
    push({
      severity: "warning",
      code: "voltage-mismatch",
      message: `${at}: SPI MISO input swings only to ${s.railVoltageV} V on a ${logicV} V MCU (below ~${round(logicV * 0.6)} V logic-high threshold; add a level shifter)`,
    });
  }
  if (needsPwm && !caps.has("pwm")) push({ severity: "error", code: "capability-mismatch", message: `${at}: PWM signal on a pin without PWM` });
  if (needsAdc && !caps.has("adc")) push({ severity: "error", code: "capability-mismatch", message: `${at}: analog signal on a pin without an ADC` });
  if (drives(s) && !caps.has("output") && !f.has("input-only")) push({ severity: "error", code: "capability-mismatch", message: `${at}: output signal on a pin that cannot drive` });

  // Hardware peripheral checks for I2C / SPI (non-CS) / UART / CAN / RS-485 when the board defines peripheral pins.
  if (s.direction === "i2c" && ctx.boardHasCap.has("i2c") && !caps.has("i2c") && !f.has("flash-reserved") && !f.has("psram-reserved") && !f.has("input-only")) {
    push({ severity: "warning", code: "capability-mismatch", message: `${at}: pin has no hardware I2C peripheral on ${board.boardId} (requires software bit-banging or a hardware I2C pin)` });
  }
  if (s.direction === "spi" && spiInfo?.line !== "cs" && ctx.boardHasCap.has("spi") && !caps.has("spi") && !f.has("flash-reserved") && !f.has("psram-reserved") && !f.has("input-only")) {
    push({ severity: "warning", code: "capability-mismatch", message: `${at}: pin has no hardware SPI peripheral on ${board.boardId} (requires software bit-banged SPI or a hardware SPI pin)` });
  }
  if (s.direction === "uart" && ctx.boardHasCap.has("uart") && !caps.has("uart") && !f.has("flash-reserved") && !f.has("psram-reserved")) {
    push({ severity: "warning", code: "capability-mismatch", message: `${at}: pin has no hardware UART peripheral on ${board.boardId} (requires software UART or a hardware UART pin)` });
  }
  if (isCanSignal(s) && ctx.boardHasCap.has("can") && !caps.has("can") && !f.has("flash-reserved") && !f.has("psram-reserved") && !f.has("input-only")) {
    push({ severity: "warning", code: "capability-mismatch", message: `${at}: pin has no hardware CAN/TWAI peripheral on ${board.boardId} (use a hardware CAN-capable pin)` });
  }
  if (s.direction === "rs485" && ctx.boardHasCap.has("uart") && !caps.has("uart") && !f.has("flash-reserved") && !f.has("psram-reserved")) {
    const { line } = parseRs485Signal(s);
    if (line === "tx" || line === "rx") {
      push({ severity: "warning", code: "capability-mismatch", message: `${at}: pin has no hardware UART peripheral on ${board.boardId} for RS-485 ${line.toUpperCase()} (use a hardware UART pin)` });
    }
  }

  if (f.has("adc2-wifi-conflict") && needsAdc) push({ severity: "warning", code: "adc2-wifi-conflict", message: `${at}: ADC2 channel; readings fail while Wi-Fi is on` });
  if (f.has("boot-glitch") && isMotor(s)) push({ severity: "warning", code: "boot-glitch", message: `${at}: pin toggles during boot; the motor may twitch at power-up` });
  if (s.stuckAt) push({ severity: "error", code: "switch-stuck",
    message: `${at}: the switch on it and its pull-${s.stuckAt === "high" ? "up" : "down"} both go to ${s.stuckAt === "high" ? "the supply" : "GND"}, so the pin reads ${s.stuckAt} whether the switch is open or closed. Take one of the two to ${s.stuckAt === "high" ? "GND" : "the supply"}` });
  if (f.has("no-internal-pull") && s.direction === "input" && s.pull !== "up" && s.pull !== "down") push({ severity: "warning", code: "no-internal-pull", message: `${at}: pin has no internal pull and the board has no external one; the input floats` });
  if (f.has("pulldown-errata") && s.direction === "input") {
    const weakOrInternalPulldown =
      (s.pull === "down" && (s.pullOhms === undefined || s.pullOhms > 8200))
      || (s.pull === "none" && s.polarity === "active-high");
    if (weakOrInternalPulldown) {
      push({
        severity: "warning",
        code: "pulldown-errata",
        message: `${at}: RP2350-E9 erratum (A2 stepping) causes inputs relying on internal or weak (>8.2 kΩ) pull-downs to latch near 2.1 V; use an external <=8.2 kΩ pull-down or active-low pull-up`,
      });
    }
  }
  if (f.has("uart0-console")) push({ severity: "warning", code: "uart0-console", message: `${at}: pin is the serial console; boot messages and flashing share it` });
  if (f.has("usb-jtag-shared")) push({ severity: "warning", code: "usb-jtag-shared", message: `${at}: pin is the native USB / JTAG; using it loses USB flashing and logging` });
  if (f.has("onboard-shared")) push({ severity: "warning", code: "onboard-shared", message: `${at}: pin is shared with an on-board part${pin.notes ? ` (${pin.notes})` : ""}` });

  // A PWM/enable role alone describes logic, not a winding. Check each
  // attached load per component: a driver IC/module on the logic net exempts
  // only its own logic input, while a separate winding requires a switched path.
  // A declared inductive fact settles a reference either way.
  if (drives(s)) {
    const modules = new Set(s.connectedComponents.filter(ref => isDriverModule(ref, s, ctx.driverRefs)));
    const declared = (c: string) => s.componentFacts?.find(f => f.ref === c)?.inductive;
    const load = s.connectedComponents.find(c => declared(c) ?? (!modules.has(c) && (ctx.motorRefs.has(c) || WINDING_REF.test(c))));
    // A coil-like net name stands in only when no attached part says what it is.
    const named = !modules.size && !s.connectedComponents.some(c => declared(c) !== undefined);
    const coilNet = /^(?:RELAY|SOLENOID|MOTOR|COIL|FAN|PUMP|VALVE|BUZZER|SPEAKER)\d*(?:_(?:COIL|DIRECT|OUT))?$/i;
    const switched = s.polaritySource === "inferred-transistor"
      || s.connectedComponents.some(c => isSwitchStage(c, s));
    if (!switched && (load || (named && (coilNet.test(s.name) || coilNet.test(s.net))))) {
      push({
        severity: "error",
        code: "inductive-load",
        message: `${at}: ${load ?? s.net} appears to drive an inductive load directly. Use a rated transistor or motor driver with flyback protection`,
      });
    }
  }

  if (f.has("no-current-source") && isSourcingOutput(s)) {
    const sinkCap = pin.maxSinkCurrentMa ?? pin.maxCurrentMa ?? 3;
    push({
      severity: "error",
      code: "over-current",
      message: `${at}: backup-domain pin cannot source current (sink-only, max ${sinkCap} mA; use active-low sink or another GPIO)`,
    });
  } else if (s.maxCurrentMa !== undefined) {
    const symmetricMaxMa = pin.maxCurrentMa ?? board.maxPinCurrentMa;
    const sinkLimitMa = isSinkingOutput(s) ? (pin.maxSinkCurrentMa ?? board.maxSinkCurrentMa) : undefined;
    const sourceLimitMa = isSourcingOutput(s) ? (pin.maxSourceCurrentMa ?? board.maxSourceCurrentMa) : undefined;
    const maxMa = minDefined(sinkLimitMa ?? sourceLimitMa, symmetricMaxMa);
    const recMa = pin.maxCurrentMa !== undefined ? undefined : board.recommendedPinCurrentMa;
    if (maxMa !== undefined && s.maxCurrentMa > maxMa) {
      const sinkTighter = sinkLimitMa !== undefined && (symmetricMaxMa === undefined || sinkLimitMa < symmetricMaxMa);
      push({
        severity: "error",
        code: "over-current",
        message: sinkTighter
          ? `${at}: sinks ${round(s.maxCurrentMa)} mA, over the pin's ${maxMa} mA maximum sink current`
          : `${at}: draws ${round(s.maxCurrentMa)} mA, over the pin's ${maxMa} mA maximum`,
      });
    } else if (recMa !== undefined && s.maxCurrentMa > recMa) {
      push({ severity: "warning", code: "over-current", message: `${at}: draws ${round(s.maxCurrentMa)} mA, over the recommended ${recMa} mA` });
    }
  }
}

export function boardPullup(pin?: PinMeta): string | undefined {
  if (!pin?.capabilities.includes("i2c")) return;
  const m = pin.notes?.match(/(?:fixed\s+([\d.]+\s*k(?:ohm|Ω))\s+pull-?ups?|\b([\d.]+\s*k(?:ohm|Ω))\s+pull-?ups?\s+(?:on\s+board|to\s+\d))/i);
  return m ? (m[1] ?? m[2]).replace(/kohm/i, "kΩ") : undefined;
}

/** Standard/Fast-mode sink current at VOL = 0.4 V and 30–70% RC rise time (UM10204). */
function lintI2cPullups(lines: SignalBinding[], diagnostics: LintDiagnostic[]) {
  let hz = 0;
  const capacitance = new Map<string, number>();
  for (const s of lines) {
    hz = Math.max(hz, s.i2cFrequencyHz ?? 0);
    if (s.i2cCapacitancePf !== undefined) capacitance.set(s.net, Math.max(capacitance.get(s.net) ?? 0, s.i2cCapacitancePf));
  }
  hz ||= 100_000;
  const fast = hz > 100_000;
  const limitNs = fast ? 300 : 1000;
  for (const s of lines) {
    const ohms = s.pullOhms;
    if (s.pull !== "up" || ohms === undefined) continue;
    const at = `${s.name} on ${s.mcuPin}: ${ohms} Ω I2C pull-up`;
    const lowV = Math.min(0.4, s.railVoltageV / 5);
    const minOhms = (s.railVoltageV - lowV) * 1000 / 3;
    const pf = capacitance.get(s.net);
    // Without measured capacitance, flag unusual values for review only.
    const maxOhms = pf === undefined ? (fast ? 4700 : 10000) : limitNs * 1000 / (0.8473 * pf);
    const conflict = pf !== undefined && minOhms > maxOhms;
    const remedy = "Reduce line capacitance or slow the bus to meet both limits";
    if (ohms < minOhms) diagnostics.push({
      severity: "error", code: "i2c-pullup-strong", signal: s.name, pin: s.mcuPin,
      message: `${at} exceeds the 3 mA sink limit at ${lowV} V low. ${conflict ? remedy : `Use at least ${Math.ceil(minOhms)} Ω`}`,
    });
    if (ohms > maxOhms) diagnostics.push({
      severity: pf === undefined ? "warning" : "error", code: "i2c-pullup-weak", signal: s.name, pin: s.mcuPin,
      message: pf === undefined
        ? `${at} is weak for ${hz / 1000} kHz. Verify rise time ≤ ${limitNs} ns or declare line capacitance`
        : `${at} at ${pf} pF exceeds the ${limitNs} ns rise time limit at ${hz / 1000} kHz. ${conflict ? remedy : `Use at most ${Math.floor(maxOhms)} Ω`}`,
    });
  }
}

interface Pad extends LogicLevels {
  turnaround?: boolean;
  /** A MISO output that drives only while its own chip select is asserted. */
  selected?: boolean;
  signal: SignalBinding;
  ref: string;
  maxInputV?: number;
  outputMaxV?: number;
}

/** Compare pads on the same copper, never across a level shifter. */
function lintWire(
  peers: SignalBinding[], i2c: boolean, pins: Map<SignalBinding, PinMeta | undefined>,
  board: BoardMeta, adcMaxV: number, chipSelects: Map<string, Set<string>>, diagnostics: LintDiagnostic[],
) {
  const pads: Pad[] = [];
  const pulls = new Set<number>();
  for (const s of peers) {
    const pin = pins.get(s);
    const turnaround = s.direction === "bidirectional" && !s.driveMode && !i2c;
    const output = drives(s) || busDrivesPin(s) || turnaround || s.vohMinV !== undefined || s.volMaxV !== undefined;
    const limit = padLimit(s, board, pin, adcMaxV);
    const driveMode = s.driveMode ?? (s.direction === "i2c" ? "open-drain" : output ? "push-pull" : undefined);
    pads.push({
      signal: s, ref: s.mcuPin, driveMode, turnaround, outputMaxV: board.logicVoltageV,
      // lintSignal already reports this pin if its own rail is too high.
      maxInputV: s.railVoltageV <= limit ? limit : undefined,
      vihMinV: s.vihMinV, vilMaxV: s.vilMaxV, vohMinV: s.vohMinV, volMaxV: s.volMaxV,
    });
    const spi = isSpiSignal(s) ? parseSpiSignal(s) : undefined;
    const selects = spi?.line === "miso" ? chipSelects.get(spi.bus) : undefined;
    for (const c of s.componentFacts ?? []) pads.push({ ...c, signal: s, selected: c.driveMode === "push-pull" && !!selects?.has(c.ref) });
    if (s.pull === "up") pulls.add(s.railVoltageV);
    if (boardPullup(pin)) pulls.add(board.logicVoltageV);
  }
  const report = (s: SignalBinding, code: LintCode, detail: string, severity: LintSeverity = "error") => {
    diagnostics.push({ severity, code, signal: s.name, pin: s.mcuPin, message: `${s.net}: ${detail}` });
  };
  const drivers = pads.filter(p => p.driveMode);
  // An unspecified bidirectional pad can release the line during the
  // peer's turn. Check its output levels without assuming continuous drive.
  // Chip-selected MISO outputs take turns with each other, never with a
  // continuous driver. A shared chip select is reported as spi-cs-conflict.
  const pushes = drivers.filter(p => p.driveMode === "push-pull" && !p.turnaround);
  const [push, second] = [...pushes.filter(p => !p.selected), ...pushes.filter(p => p.selected).slice(0, 1)];
  const sink = drivers.find(p => p.driveMode === "open-drain");
  const other = sink ?? second;
  if (!i2c && push && other) {
    report(push.signal, "drive-contention", `push-pull ${push.ref} can short against ${other.driveMode} ${other.ref}. Use one driver or open-drain outputs with a pull-up`);
  }
  if (!i2c && sink) {
    const down = peers.find(s => s.pull === "down");
    if (down) report(down, "open-drain-pullup", "a pull-down holds this open-drain net low. Use a pull-up");
    else if (!pulls.size) report(sink.signal, "open-drain-pullup", "open-drain outputs release high. Verify a pull-up is fitted", "warning");
  }

  // Every pad sees the highest swing anywhere on this wire, including
  // a rail declared on another MCU pin. OD sinks never source their VDD.
  const sources = peers.map(s => ({ ref: s.name, v: s.railVoltageV }));
  for (const d of drivers) {
    if (d.driveMode === "push-pull" && d.outputMaxV !== undefined) sources.push({ ref: d.ref, v: d.outputMaxV });
  }
  for (const v of pulls) sources.push({ ref: "pull-up", v });
  const peak = sources.reduce((a, b) => a.v >= b.v ? a : b);
  for (const input of pads) {
    const s = input.signal;
    const { vihMinV, vilMaxV, maxInputV } = input;
    if (maxInputV !== undefined && peak.v > maxInputV) {
      report(s, "voltage-mismatch", `${peak.ref} can reach ${peak.v} V, above ${input.ref}'s ${maxInputV} V limit. Use a level shifter`);
    }
    // The wire's peak is an upper bound, never a guaranteed VOH. A pull-up
    // sets the released level even when the sinking device runs at 1.8 V.
    function high(ref: string, ceiling: number, guaranteed?: number) {
      const v = Math.min(guaranteed ?? ceiling, ceiling);
      if (vihMinV !== undefined && v < vihMinV) {
        const label = guaranteed !== undefined && guaranteed <= ceiling ? "VOH min" : "high at most";
        report(s, "logic-high", `${ref} ${label} ${v} V is below ${input.ref} VIH min ${vihMinV} V. Use a level shifter`);
      }
    }
    let drivenHigh = false;
    for (const driver of drivers) {
      if (driver === input) continue;
      if (driver.driveMode === "push-pull") {
        high(driver.ref, driver.outputMaxV ?? driver.signal.railVoltageV, driver.vohMinV);
        drivenHigh = true;
      }
      if (vilMaxV !== undefined && driver.volMaxV !== undefined && driver.volMaxV > vilMaxV) {
        report(s, "logic-low", `${driver.ref} VOL max ${driver.volMaxV} V exceeds ${input.ref} VIL max ${vilMaxV} V. Check sink current or level-shift`);
      }
    }
    if (sink || i2c) {
      for (const v of pulls) high("pull-up", v);
    } else if (!drivenHigh && (!input.driveMode || input.turnaround)) {
      high("signal", s.railVoltageV);
    }
  }
}

function lintBuses(
  signals: SignalBinding[],
  resolvedPins: Map<SignalBinding, PinMeta | undefined>,
  board: BoardMeta,
  adcMaxV: number,
  diagnostics: LintDiagnostic[],
) {
  const logicV = board.logicVoltageV;
  // --- 1. I2C bus validation ---
  const i2cBuses = new Map<string, { sda: SignalBinding[]; scl: SignalBinding[]; all: SignalBinding[] }>();
  // Pull-ups belong to nets, while drive modes and voltage limits belong
  // to individual endpoints. Include GPIO aliases sharing an I2C wire.
  const wires = new Map<string, SignalBinding[]>();
  const chipSelects = new Map<string, Set<string>>();
  for (const s of signals) {
    const spi = isSpiSignal(s) ? parseSpiSignal(s) : undefined;
    if (spi?.line === "cs") chipSelects.set(spi.bus, new Set([...chipSelects.get(spi.bus) ?? [], ...s.connectedComponents]));
    const peers = wires.get(s.net) ?? [];
    peers.push(s);
    wires.set(s.net, peers);
  }
  for (const peers of wires.values()) {
    const anchor = peers.find(s => s.direction === "i2c") ?? peers.find(s => s.i2cDevices?.length)
      ?? peers.find(s => [s.name, s.net].some(n => /(?:^|_)I2C\d*_(?:SDA|SCL)(?:_|$)|^(?:SDA|SCL)\d*$/i.test(n)));
    lintWire(peers, !!anchor, resolvedPins, board, adcMaxV, chipSelects, diagnostics);
    if (!anchor) continue;
    const { bus, line } = parseI2cSignal(anchor);
    let group = i2cBuses.get(bus);
    if (!group) {
      group = { sda: [], scl: [], all: [] };
      i2cBuses.set(bus, group);
    }
    group.all.push(...peers);
    if (line !== "other") group[line].push(anchor);
    for (const s of peers) {
      const at = `${s.name} on ${s.mcuPin}`;
      const output = drives(s) || (s.direction !== "i2c" && busDrivesPin(s));
      const peerDriver = s.i2cDevices?.find(d => d.driveMode === "push-pull")
        ?? s.componentFacts?.find(d => d.driveMode === "push-pull");
      if (peerDriver || s.driveMode === "push-pull" || (output && s.driveMode !== "open-drain")) {
        diagnostics.push({
          severity: "error", code: "i2c-drive", signal: s.name, pin: s.mcuPin,
          message: `${at}: push-pull driver ${peerDriver?.ref ?? s.mcuPin} on I2C net ${s.net} can contend with a low level. Configure open-drain`,
        });
      }
      if (s.pull === "down") {
        diagnostics.push({
          severity: "error", code: "i2c-pullup", signal: s.name, pin: s.mcuPin,
          message: `${at}: I2C open-drain line has a pull-down resistor instead of a pull-up; the bus will be held low`,
        });
      }
    }
    if (!peers.some(s => s.pull === "up" || s.pull === "down" || boardPullup(resolvedPins.get(s)))) {
      diagnostics.push({
        severity: "warning", code: "i2c-pullup", signal: anchor.name, pin: anchor.mcuPin,
        message: `${anchor.name} on ${anchor.mcuPin}: I2C net ${anchor.net} needs a pull-up to the bus rail`,
      });
    }
  }
  for (const [bus, g] of i2cBuses) {
    lintI2cPullups(g.all, diagnostics);
    if (g.sda.length > 0 && g.scl.length === 0) {
      for (const s of g.sda) {
        diagnostics.push({
          severity: "warning",
          code: "i2c-unpaired",
          signal: s.name,
          pin: s.mcuPin,
          message: `${s.name} on ${s.mcuPin}: I2C bus ${bus} declares SDA without a matching SCL signal`,
        });
      }
    } else if (g.scl.length > 0 && g.sda.length === 0) {
      for (const s of g.scl) {
        diagnostics.push({
          severity: "warning",
          code: "i2c-unpaired",
          signal: s.name,
          pin: s.mcuPin,
          message: `${s.name} on ${s.mcuPin}: I2C bus ${bus} declares SCL without a matching SDA signal`,
        });
      }
    }
    const domains = g.all.flatMap(s => [
      { s, ref: s.name, v: s.railVoltageV },
      ...(s.i2cDevices ?? []).flatMap(d => d.voltageV === undefined ? [] : [{ s, ref: d.ref, v: d.voltageV }]),
    ]);
    // An open drain does not source the MCU supply onto the bus. The
    // pull-ups must still agree with each other and the peer I/O domains.
    const tolerant = g.all.every(s => s.railVoltageV > logicV && s.railVoltageV <= padLimit(s, board, resolvedPins.get(s), adcMaxV)
      && (resolvedPins.get(s)?.fiveVoltTolerant ?? board.fiveVoltTolerant) && !boardPullup(resolvedPins.get(s)));
    const volts = domains.map(d => d.v);
    if (!tolerant) volts.push(logicV);
    if (Math.max(...volts) - Math.min(...volts) > 0.05) {
      const offender = (domains.find(d => Math.abs(d.v - logicV) > 0.05) ?? domains[0]).s;
      const summary = domains.map(d => `${d.ref}=${round(d.v)} V`).join(", ");
      diagnostics.push({
        severity: "error",
        code: "bus-voltage-mismatch",
        signal: offender.name,
        pin: offender.mcuPin,
        message: `${offender.name} on ${offender.mcuPin}: I2C bus ${bus} has mismatched rail voltages (MCU=${logicV} V, ${summary}); shared I2C lines must pull up to the same rail`,
      });
    }
  }

  // --- 2. SPI bus validation ---
  const spiBuses = new Map<string, { sck: SignalBinding[]; mosi: SignalBinding[]; miso: SignalBinding[]; cs: SignalBinding[] }>();
  const csByPin = new Map<PinMeta, SignalBinding>();
  for (const s of signals) {
    if (!isSpiSignal(s)) continue;
    const { bus, line } = parseSpiSignal(s);
    let group = spiBuses.get(bus);
    if (!group) {
      group = { sck: [], mosi: [], miso: [], cs: [] };
      spiBuses.set(bus, group);
    }
    if (line === "sck") group.sck.push(s);
    else if (line === "mosi") group.mosi.push(s);
    else if (line === "miso") group.miso.push(s);
    else if (line === "cs") {
      group.cs.push(s);
      const pin = resolvedPins.get(s);
      if (pin) {
        const prev = csByPin.get(pin);
        if (prev) {
          diagnostics.push({
            severity: "error",
            code: "spi-cs-conflict",
            signal: s.name,
            pin: s.mcuPin,
            message: `${s.name} on ${s.mcuPin}: SPI chip-select conflicts with ${prev.name} on ${prev.mcuPin} (both map to ${pin.name})`,
          });
        } else {
          csByPin.set(pin, s);
        }
      }
      const activeDevs = s.connectedComponents.filter((c) => !isPassiveRef(c));
      if (activeDevs.length >= 2) {
        diagnostics.push({
          severity: "error",
          code: "spi-cs-conflict",
          signal: s.name,
          pin: s.mcuPin,
          message: `${s.name} on ${s.mcuPin}: SPI chip-select is shared across multiple devices (${activeDevs.join(", ")}); each SPI slave requires an independent CS pin to prevent MISO bus contention`,
        });
      }
    }
  }
  for (const [bus, g] of spiBuses) {
    const dataSigs = [...g.mosi, ...g.miso];
    if (dataSigs.length > 0 && g.sck.length === 0) {
      const roles = [g.mosi.length ? "MOSI" : "", g.miso.length ? "MISO" : ""].filter(Boolean).join("/");
      const first = dataSigs[0];
      diagnostics.push({
        severity: "error",
        code: "spi-missing-clock",
        signal: first.name,
        pin: first.mcuPin,
        message: `${first.name} on ${first.mcuPin}: SPI bus ${bus} declares ${roles} without a clock (SCK/SCLK) signal`,
      });
    }
  }

  // --- 3. UART bus validation ---
  const uartBuses = new Map<string, { tx: SignalBinding[]; rx: SignalBinding[]; all: SignalBinding[] }>();
  for (const s of signals) {
    if (s.direction !== "uart" || isRs485Signal(s)) continue;
    const { bus, line, mcuSide } = parseUartSignal(s);
    let group = uartBuses.get(bus);
    if (!group) {
      group = { tx: [], rx: [], all: [] };
      uartBuses.set(bus, group);
    }
    group.all.push(s);
    if (line === "tx") group.tx.push(s);
    else if (line === "rx") group.rx.push(s);

    const at = `${s.name} on ${s.mcuPin}`;
    const combined = `${s.name} ${s.net} ${s.notes ?? ""}`;
    const explicitMiswire = combined.match(/(?:^|[^A-Za-z0-9])(tx[\s_-]*(?:to[\s_-]*)?tx|rx[\s_-]*(?:to[\s_-]*)?rx)(?:$|[^A-Za-z0-9])/i);
    if (explicitMiswire) {
      const kind = explicitMiswire[1].toUpperCase().startsWith("TX") ? "TX-to-TX" : "RX-to-RX";
      diagnostics.push({
        severity: "warning",
        code: "uart-miswired",
        signal: s.name,
        pin: s.mcuPin,
        message: `${at}: possible ${kind} miswiring detected${s.notes ? ` (${s.notes})` : ""}; UART requires TX-to-RX crossover`,
      });
    } else if (mcuSide && (line === "tx" || line === "rx")) {
      const pin = resolvedPins.get(s);
      const pinDir = pin ? pinFixedUartDirection(pin) : undefined;
      if (pinDir && pinDir !== line) {
        diagnostics.push({
          severity: "warning",
          code: "uart-miswired",
          signal: s.name,
          pin: s.mcuPin,
          message: `${at}: ${s.name} (${line.toUpperCase()}) is assigned to hardware ${pinDir.toUpperCase()} pin ${pin!.name}; check for TX-to-TX / RX-to-RX swap`,
        });
      }
    }
  }
  for (const [bus, g] of uartBuses) {
    if (g.tx.length >= 2 && g.rx.length === 0) {
      const target = g.tx[1];
      diagnostics.push({
        severity: "warning",
        code: "uart-miswired",
        signal: target.name,
        pin: target.mcuPin,
        message: `${target.name} on ${target.mcuPin}: UART bus ${bus} declares ${g.tx.length} TX signals (${g.tx.map((x) => x.name).join(", ")}) without RX; check for TX-to-TX miswiring`,
      });
    } else if (g.rx.length >= 2 && g.tx.length === 0) {
      const target = g.rx[1];
      diagnostics.push({
        severity: "warning",
        code: "uart-miswired",
        signal: target.name,
        pin: target.mcuPin,
        message: `${target.name} on ${target.mcuPin}: UART bus ${bus} declares ${g.rx.length} RX signals (${g.rx.map((x) => x.name).join(", ")}) without TX; check for RX-to-RX miswiring`,
      });
    }
    if (g.all.length >= 2) {
      const volts = g.all.map((s) => s.railVoltageV);
      if (Math.max(...volts) - Math.min(...volts) > 0.05) {
        const offender =
          g.all.find((s) => Math.abs(s.railVoltageV - logicV) > 0.05)
          ?? g.all.reduce((a, b) => (b.railVoltageV > a.railVoltageV ? b : a));
        const summary = g.all.map((s) => `${s.name}=${round(s.railVoltageV)} V`).join(", ");
        diagnostics.push({
          severity: "warning",
          code: "uart-mismatch",
          signal: offender.name,
          pin: offender.mcuPin,
          message: `${offender.name} on ${offender.mcuPin}: UART bus ${bus} has mismatched rail voltages (${summary}); TX and RX should share a voltage domain or use a level shifter`,
        });
      }
      const bauds = g.all
        .map((s) => ({ s, baud: parseBaudRate(s) }))
        .filter((x): x is { s: SignalBinding; baud: number } => x.baud !== undefined);
      if (bauds.length >= 2 && new Set(bauds.map((x) => x.baud)).size > 1) {
        const summary = bauds.map((x) => `${x.s.name}=${x.baud}`).join(", ");
        const first = bauds[0].s;
        diagnostics.push({
          severity: "warning",
          code: "uart-mismatch",
          signal: first.name,
          pin: first.mcuPin,
          message: `${first.name} on ${first.mcuPin}: UART bus ${bus} has mismatched baud rates (${summary})`,
        });
      }
    }
  }

  // --- 4. CAN / TWAI bus validation ---
  const canBuses = new Map<string, { tx: SignalBinding[]; rx: SignalBinding[]; canh: SignalBinding[]; canl: SignalBinding[]; all: SignalBinding[] }>();
  for (const s of signals) {
    if (!isCanSignal(s)) continue;
    const { bus, line } = parseCanSignal(s);
    let group = canBuses.get(bus);
    if (!group) {
      group = { tx: [], rx: [], canh: [], canl: [], all: [] };
      canBuses.set(bus, group);
    }
    group.all.push(s);
    if (line === "tx") group.tx.push(s);
    else if (line === "rx") group.rx.push(s);
    else if (line === "canh") group.canh.push(s);
    else if (line === "canl") group.canl.push(s);
  }
  for (const [bus, g] of canBuses) {
    if (g.tx.length > 0 && g.rx.length === 0) {
      for (const s of g.tx) {
        diagnostics.push({
          severity: "error",
          code: "can-unpaired",
          signal: s.name,
          pin: s.mcuPin,
          message: `${s.name} on ${s.mcuPin}: CAN bus ${bus} declares TX without a matching RX signal`,
        });
      }
    } else if (g.rx.length > 0 && g.tx.length === 0) {
      for (const s of g.rx) {
        diagnostics.push({
          severity: "error",
          code: "can-unpaired",
          signal: s.name,
          pin: s.mcuPin,
          message: `${s.name} on ${s.mcuPin}: CAN bus ${bus} declares RX without a matching TX signal`,
        });
      }
    }
    if (g.canh.length > 0 && g.canl.length === 0) {
      for (const s of g.canh) {
        diagnostics.push({
          severity: "error",
          code: "can-unpaired",
          signal: s.name,
          pin: s.mcuPin,
          message: `${s.name} on ${s.mcuPin}: CAN bus ${bus} declares CANH without a matching CANL signal`,
        });
      }
    } else if (g.canl.length > 0 && g.canh.length === 0) {
      for (const s of g.canl) {
        diagnostics.push({
          severity: "error",
          code: "can-unpaired",
          signal: s.name,
          pin: s.mcuPin,
          message: `${s.name} on ${s.mcuPin}: CAN bus ${bus} declares CANL without a matching CANH signal`,
        });
      }
    }
    const mcuSigs = [...g.tx, ...g.rx];
    if (mcuSigs.length >= 2) {
      const volts = mcuSigs.map((s) => s.railVoltageV);
      if (Math.max(...volts) - Math.min(...volts) > 0.05) {
        const offender =
          mcuSigs.find((s) => Math.abs(s.railVoltageV - logicV) > 0.05)
          ?? mcuSigs.reduce((a, b) => (b.railVoltageV > a.railVoltageV ? b : a));
        const summary = mcuSigs.map((s) => `${s.name}=${round(s.railVoltageV)} V`).join(", ");
        diagnostics.push({
          severity: "error",
          code: "bus-voltage-mismatch",
          signal: offender.name,
          pin: offender.mcuPin,
          message: `${offender.name} on ${offender.mcuPin}: CAN bus ${bus} has mismatched rail voltages (${summary}); TX and RX must share a voltage domain`,
        });
      }
    }

    lintTermination(bus, g.all, g.canh[0] ?? g.canl[0] ?? g.tx[0] ?? g.all[0]);
  }

  // --- 5. RS-485 half-duplex bus validation ---
  const rs485Buses = new Map<string, { tx: SignalBinding[]; rx: SignalBinding[]; de: SignalBinding[]; a: SignalBinding[]; b: SignalBinding[]; all: SignalBinding[] }>();
  for (const s of signals) {
    if (!isRs485Signal(s)) continue;
    const { bus, line } = parseRs485Signal(s);
    let group = rs485Buses.get(bus);
    if (!group) {
      group = { tx: [], rx: [], de: [], a: [], b: [], all: [] };
      rs485Buses.set(bus, group);
    }
    group.all.push(s);
    if (line === "tx") group.tx.push(s);
    else if (line === "rx") group.rx.push(s);
    else if (line === "de") group.de.push(s);
    else if (line === "a") group.a.push(s);
    else if (line === "b") group.b.push(s);
  }
  for (const [bus, g] of rs485Buses) {
    const allNotes = g.all.map((s) => s.notes ?? "").join(" ");
    const exemptDe = /\b(?:full[\s_-]*duplex|4[\s_-]*wire|auto[\s_-]*(?:dir(?:ection)?|de))\b/i.test(allNotes);
    if (!exemptDe && (g.tx.length > 0 || g.rx.length > 0) && g.de.length === 0) {
      const anchor = g.tx[0] ?? g.rx[0];
      diagnostics.push({
        severity: "error",
        code: "rs485-missing-de",
        signal: anchor.name,
        pin: anchor.mcuPin,
        message: `${anchor.name} on ${anchor.mcuPin}: half-duplex RS-485 bus ${bus} declares TX/RX without a DE/RE direction-enable signal (add a DE/RE output GPIO or note "auto-direction"/"full-duplex")`,
      });
    }
    for (const deSig of g.de) {
      if (deSig.direction === "input") {
        diagnostics.push({
          severity: "error",
          code: "rs485-missing-de",
          signal: deSig.name,
          pin: deSig.mcuPin,
          message: `${deSig.name} on ${deSig.mcuPin}: RS-485 bus ${bus} DE/RE direction-enable signal is configured as an input; it must be a driven output`,
        });
      }
    }
    if (g.tx.length > 0 && g.rx.length === 0) {
      diagnostics.push({
        severity: "warning",
        code: "uart-miswired",
        signal: g.tx[0].name,
        pin: g.tx[0].mcuPin,
        message: `${g.tx[0].name} on ${g.tx[0].mcuPin}: RS-485 bus ${bus} declares TX without a matching RX signal`,
      });
    } else if (g.rx.length > 0 && g.tx.length === 0) {
      diagnostics.push({
        severity: "warning",
        code: "uart-miswired",
        signal: g.rx[0].name,
        pin: g.rx[0].mcuPin,
        message: `${g.rx[0].name} on ${g.rx[0].mcuPin}: RS-485 bus ${bus} declares RX without a matching TX signal`,
      });
    }
    const mcuSigs = [...g.tx, ...g.rx];
    if (mcuSigs.length >= 2) {
      const volts = mcuSigs.map((s) => s.railVoltageV);
      if (Math.max(...volts) - Math.min(...volts) > 0.05) {
        const offender =
          mcuSigs.find((s) => Math.abs(s.railVoltageV - logicV) > 0.05)
          ?? mcuSigs.reduce((a, b) => (b.railVoltageV > a.railVoltageV ? b : a));
        const summary = mcuSigs.map((s) => `${s.name}=${round(s.railVoltageV)} V`).join(", ");
        diagnostics.push({
          severity: "warning",
          code: "uart-mismatch",
          signal: offender.name,
          pin: offender.mcuPin,
          message: `${offender.name} on ${offender.mcuPin}: RS-485 bus ${bus} has mismatched rail voltages (${summary}); TX and RX should share a voltage domain`,
        });
      }
      const bauds = mcuSigs
        .map((s) => ({ s, baud: parseBaudRate(s) }))
        .filter((x): x is { s: SignalBinding; baud: number } => x.baud !== undefined);
      if (bauds.length >= 2 && new Set(bauds.map((x) => x.baud)).size > 1) {
        const summary = bauds.map((x) => `${x.s.name}=${x.baud}`).join(", ");
        const first = bauds[0].s;
        diagnostics.push({
          severity: "warning",
          code: "uart-mismatch",
          signal: first.name,
          pin: first.mcuPin,
          message: `${first.name} on ${first.mcuPin}: RS-485 bus ${bus} has mismatched baud rates (${summary})`,
        });
      }
    }

    // Differential A/B pairing & polarity consistency (TIA/EIA-485: A = non-inverting D+, B = inverting D-).
    if (g.a.length > 0 && g.b.length === 0) {
      for (const s of g.a) {
        diagnostics.push({
          severity: "error",
          code: "rs485-polarity",
          signal: s.name,
          pin: s.mcuPin,
          message: `${s.name} on ${s.mcuPin}: RS-485 bus ${bus} declares differential line A without a matching line B`,
        });
      }
    } else if (g.b.length > 0 && g.a.length === 0) {
      for (const s of g.b) {
        diagnostics.push({
          severity: "error",
          code: "rs485-polarity",
          signal: s.name,
          pin: s.mcuPin,
          message: `${s.name} on ${s.mcuPin}: RS-485 bus ${bus} declares differential line B without a matching line A`,
        });
      }
    } else if (g.a.length > 0 && g.b.length > 0) {
      const aSig = g.a[0];
      const bSig = g.b[0];
      const aText = `${aSig.name} ${aSig.net} ${aSig.notes ?? ""}`;
      const bText = `${bSig.name} ${bSig.net} ${bSig.notes ?? ""}`;
      const aInverted =
        /(?:A[\s_-]*(?:to[\s_-]*)?B|A_(?:NEG|MINUS|N)(?:_|$)|\bA\s*\(-\)|\bD-(?![A-Za-z0-9]))/i.test(aText)
        || (/(?<!non[-_\s])\binverting\b/i.test(aSig.notes ?? ""));
      const bInverted =
        /(?:B[\s_-]*(?:to[\s_-]*)?A|B_(?:POS|PLUS|P)(?:_|$)|\bB\s*\(\+\)|\bD\+(?![A-Za-z0-9]))/i.test(bText)
        || /\bnon[-_\s]?inverting\b/i.test(bSig.notes ?? "");
      if ((aSig.polarity === "active-low" && bSig.polarity === "active-high") || aInverted || bInverted) {
        diagnostics.push({
          severity: "error",
          code: "rs485-polarity",
          signal: aSig.name,
          pin: aSig.mcuPin,
          message: `${aSig.name} on ${aSig.mcuPin}: RS-485 bus ${bus} differential A/B polarity is inverted or swapped (${aSig.name} vs ${bSig.name}); verify A=D+ (non-inverting) and B=D- (inverting)`,
        });
      }
      const diffVolts = [...g.a, ...g.b].map((s) => s.railVoltageV);
      if (Math.max(...diffVolts) - Math.min(...diffVolts) > 0.05) {
        const summary = [...g.a, ...g.b].map((s) => `${s.name}=${round(s.railVoltageV)} V`).join(", ");
        diagnostics.push({
          severity: "error",
          code: "bus-voltage-mismatch",
          signal: aSig.name,
          pin: aSig.mcuPin,
          message: `${aSig.name} on ${aSig.mcuPin}: RS-485 bus ${bus} differential A/B pair has mismatched reference voltages (${summary})`,
        });
      }
    }
    lintTermination(bus, g.all, g.a[0] ?? g.b[0] ?? g.tx[0] ?? g.all[0]);
  }

  function lintTermination(bus: string, lines: SignalBinding[], anchor: SignalBinding) {
    const term = termination(lines);
    if (!term?.issue) return;
    diagnostics.push({
      severity: term.severity ?? "warning",
      code: term.protocol === "CAN" ? "can-termination" : "rs485-termination",
      signal: anchor.name,
      pin: anchor.mcuPin,
      message: `${anchor.name} on ${anchor.mcuPin}: ${term.protocol} bus ${bus} ${term.issue}. ${term.fix}`,
    });
  }
}

const round = (x: number) => Math.round(x * 100) / 100;

function formatCurrentBreakdown(entries: { name: string; ma: number }[]): string {
  const limit = 12;
  const shown = entries.slice(0, limit).map((e) => `${e.name}=${round(e.ma)} mA`);
  if (entries.length > limit) shown.push(`+${entries.length - limit} more`);
  return shown.join(", ");
}

/** The board's limits on its driven pins together, the package's first, each with the pins under it that state a current and
 * those that do not: `ma` is what the first draw, and the least that all do. */
export function pinBudgets(contract: HardwareContract, board: BoardMeta) {
  return analyzePins(contract, board).banks;
}

function analyzePins(contract: HardwareContract, board: BoardMeta | undefined) {
  const resolvedPins = new Map<SignalBinding, PinMeta | undefined>();
  if (!board) return { resolvedPins, banks: [] };
  const stated: { name: string; pin: PinMeta; ma: number }[] = [], unstated: { name: string; pin: PinMeta }[] = [];
  for (const s of contract.signals) {
    const pin = findPin(board, s.mcuPin, s.gpioNumber);
    resolvedPins.set(s, pin);
    if (!pin || !(drives(s) || busDrivesPin(s))) continue;
    if (s.maxCurrentMa === undefined) unstated.push({ name: s.name, pin });
    else stated.push({ name: s.name, pin, ma: s.maxCurrentMa });
  }
  const budget = (name: string, maxMa: number, has: (pin: PinMeta) => boolean, whole = false) => {
    const entries = stated.filter((e) => has(e.pin));
    return { name, maxMa, whole, entries, unstated: unstated.filter((e) => has(e.pin)).map((e) => e.name), ma: total(entries.reduce((sum, e) => sum + e.ma, 0)) };
  };
  const banks = [
    ...(board.maxTotalCurrentMa === undefined ? [] : [budget("Package I/O Total", board.maxTotalCurrentMa, () => true, true)]),
    ...(board.gpioBanks ?? []).map((bank) => {
      const pins = new Set(bank.pins?.map((p) => p.toUpperCase()));
      return budget(bank.name, bank.maxCurrentMa, (p) => pins.has(p.name.toUpperCase())
        || (bank.gpioRange !== undefined && p.gpio !== undefined && p.gpio >= bank.gpioRange[0] && p.gpio <= bank.gpioRange[1]));
    }),
  ];
  return { resolvedPins, banks };
}

function lintBanks(banks: ReturnType<typeof pinBudgets>, board: BoardMeta, diagnostics: LintDiagnostic[]) {
  for (const b of banks) if (b.ma > b.maxMa) diagnostics.push({
    severity: "error",
    code: "gpio-bank-overcurrent",
    message: `${b.whole ? "total driven GPIO" : `GPIO bank "${b.name}" driven`} current is ${round(b.ma)} mA across ${b.entries.filter((e) => e.ma > 0).length} pin(s) (${formatCurrentBreakdown(b.entries.filter((e) => e.ma > 0))}), over ${board.boardId}'s ${b.maxMa} mA ${b.whole ? "package I/O" : "bank"} maximum`,
  });
}

const sig3 = (v: number) => Number(v.toPrecision(3));
/** A rating is never shown above what was computed. */
const ratedMa = (r: WireRating) => Math.floor(r.ampacityMa);

/** "Its 26 AWG conductor is rated 3040 mA: 4 A free-air (UL1007, 30 °C) × 0.8944 at 40 °C for 80 °C insulation × 0.85 for 2 conductors together" */
function wireBasis(r: WireRating) {
  const factors = [`${r.tableA} A ${r.basis}`];
  if (r.ambientFactor < 1) factors.push(`${r.ambientFactor} at ${r.ambientC} °C for ${r.insulationC} °C insulation`);
  if (r.bundleFactor === undefined) factors.push(`0, no grouping factor for ${r.conductors} conductors together`);
  else if (r.bundleFactor < 1) factors.push(`${r.bundleFactor} for ${r.conductors} conductors together`);
  return `Its ${r.size} conductor is rated ${ratedMa(r)} mA: ${factors.join(" × ")}`;
}

function lintFeedWire(w: WireCheck, at: string, diagnostics: LintDiagnostic[]) {
  const wire = `wire ${w.wire} to ${w.load} on ${at}`, r = w.rating;
  if (!r) return diagnostics.push({ severity: "warning", code: "wire-size-unknown", message: `${wire} has no size, so neither its rating nor its drop is checked. Lay it of a make that says its gauge` });
  if (w.ma === undefined) diagnostics.push({ severity: "warning", code: "wire-load-unknown",
    message: `nothing says all that goes through ${wire}, so its load and drop are not checked. Give the amps of every load on it in the parts' (takes ...)` });
  if (w.overloaded) diagnostics.push({ severity: "error", code: "wire-ampacity",
    message: `${wire} carries ${round(w.ma!)} mA continuously. ${wireBasis(r)}. Use heavier wire or a cooler, less crowded way` });
  const p = w.protector;
  if (!p && w.unknown.length) diagnostics.push({ severity: "warning", code: "wire-unprotected",
    message: `${wire} is also on the way of ${w.unknown.map(u => `(${u})`).join(" and ")}, which this contract does not name, so nothing here shows what opens before it overheats. ${wireBasis(r)}. Name each load by its (pins ...)` });
  else if (!p) diagnostics.push({ severity: "warning", code: "wire-unprotected",
    message: `${wire} has no fuse, PTC, breaker or eFuse of known trip ahead of it, so a short draws whatever the source delivers. ${wireBasis(r)}. Fit protection that trips by ${ratedMa(r)} mA, or verify the source limits fault current below that` });
  else if (w.overTrip) diagnostics.push({ severity: "error", code: "protection-ampacity",
    message: p.devices.length > 1
      ? `${p.devices.map(d => `${d.kind}${d.name ? ` ${d.name}` : ""} (${d.tripMa} mA)`).join(" and ")} open one by one, and together let ${p.tripMa} mA through ${wire}. ${wireBasis(r)}, so it can overheat with none of them open. Fit protection ahead of them all that trips by ${ratedMa(r)} mA, a return for each load, or heavier wire`
      : `${p.devices[0].kind}${p.devices[0].name ? ` ${p.devices[0].name}` : ""} trips at ${p.tripMa} mA, the lowest trip ahead of ${wire}. ${wireBasis(r)}, so a fault between the two overheats the wire indefinitely. Fit protection that trips by ${ratedMa(r)} mA or heavier wire` });
}

function lintPower(contract: HardwareContract, board: BoardMeta | undefined, budgets: ReturnType<typeof railBudgets>, diagnostics: LintDiagnostic[]) {
  // What may be on any of several rails is too much for certain where it is too much for each, or all of it for all of them.
  const placed = Map.groupBy(new Map(budgets.flatMap(b => b.unplaced.map(u => [u.name, u] as const))).values(), u => u.rails.join());
  for (const loads of placed.values()) {
    const on = budgets.filter(b => loads[0].rails.includes(b.name)), names = on.map(b => b.name).join(" and ");
    if (on.some(b => b.budgetMa === undefined)) continue;
    const left = on.map(b => b.budgetMa! - b.continuousMa), known = loads.filter(u => u.ma !== undefined);
    const sum = total(known.reduce((t, u) => t + u.ma!, 0));
    const over = known.filter(u => u.ma! > total(Math.max(...left)));
    const why = over.length ? over.map(u => `${u.name} (${round(u.ma!)} mA) is more than any of ${names} has left`)
      : sum > total(left.reduce((t, ma) => t + Math.max(0, ma), 0)) ? [`${known.map(u => u.name).join(", ")} together draw ${round(sum)} mA, more than ${names} have left between them`] : [];
    for (const w of why) diagnostics.push({ severity: "error", code: "rail-overcurrent", message: `${w} (${on.map((b, i) => `${b.name} ${round(Math.max(0, left[i]))} of ${b.budgetMa} mA`).join(", ")}), whichever it is on` });
  }
  for (const b of budgets) {
    const at = `rail ${b.name} (${b.voltageV} V)`;
    const d = b.blocker;
    if (d) {
      const device = `${d.kind} reverse-polarity protection on ${at}`;
      if (d.underVoltage) diagnostics.push({ severity: "error", code: "reverse-polarity-voltage",
        message: `${device} blocks only ${d.reverseVoltageV} V. Need at least ${d.volts} V` });
      if (d.underCurrent) diagnostics.push({ severity: "error", code: "reverse-polarity-current",
        message: `${device} is rated for ${d.maxCurrentMa} mA, below the ${b.continuousMa} mA continuous load` });
      if (d.kind === "p-fet" && d.gateOverstress) diagnostics.push({ severity: "error", code: "reverse-polarity-gate",
        message: `${device} exposes the gate to ${d.gateV} V, above the ${d.vgsMaxV} V Vgs limit. Clamp the gate or use a higher-rated part` });
      if (d.overheated) diagnostics.push({ severity: "error", code: "reverse-polarity-dissipation",
        message: `${device} dissipates ${d.watts} W at ${b.continuousMa} mA, over its ${d.maxPowerW} W rating` });
    }
    for (const p of b.protections) {
      const device = `${p.kind}${p.name ? ` ${p.name}` : ""} on ${at}${p.load ? ` branch ${p.load}` : ""}`;
      const trip = (otherMa: number) => otherMa
        ? `${device} trips at ${p.tripMa} mA. With ${otherMa} mA from other loads, total rail current is`
        : `${device} trips at ${p.tripMa} mA,`;
      if (p.undersized) diagnostics.push({ severity: "error", code: "protection-hold",
        message: `${device} holds ${p.holdMa} mA, below the ${p.ma} mA continuous load` });
      if (p.overAmpacity) diagnostics.push({ severity: "error", code: "protection-ampacity",
        message: `${device} trips at ${p.tripMa} mA, above the protected path's ${p.ampacityMa} mA ampacity` });
      if (p.ampacityUnknown) diagnostics.push({ severity: "warning", code: "protection-ampacity-unknown",
        message: `${device} trips at ${p.tripMa} mA, but nothing says what the wiring behind it carries, so nothing shows that it survives a fault below the trip. Wire the load in the model and name its (pins ...), or declare the ampacity` });
      if (p.overSource) diagnostics.push({ severity: "warning", code: "protection-source",
        message: `${trip(p.sourceOtherMa)} above the ${b.budgetMa} mA source rating. Verify available fault current and clearing time` });
      if (p.underVoltage) diagnostics.push({ severity: "error", code: "protection-voltage",
        message: `${device} is rated for only ${p.voltageRatingV} V DC` });
      if (p.upstream) diagnostics.push({ severity: "warning", code: "protection-coordination",
        message: `${trip(p.upstreamOtherMa)} above the ${p.upstream.holdMa} mA hold of the upstream ${p.upstream.kind}, which may open first on a fault` });
    }
    // One that rails share is on the sheet of each, and told of once.
    for (const w of b.wires) if (w.firstOn === b.name) lintFeedWire(w, at, diagnostics);
    for (const f of b.unknownFuses) diagnostics.push({ severity: "warning", code: "protection-rating-unknown",
      message: `fuse ${f} on ${at} does not say what it holds, trips at and breaks, so it counts as no protection. Give the part's (opens (hold A) (trip A) V)` });
    for (const d of b.drops) if (d.overDrop) diagnostics.push({ severity: "error", code: "wire-voltage-drop",
      message: `the wiring of ${d.load} on ${at} drops ${sig3(d.dropV!)} V (${d.dropPct}%) at ${round(d.ma)} mA over ${round(d.lengthMm)} mm, there and back, over the ${d.maxDropPct}% limit` });
    for (const sw of b.switches) {
      const device = `${sw.topology ? `${sw.topology} ${sw.channel} ` : ""}${sw.load} switch on ${at}`;
      const direct = sw.topology && sw.gateDriveV === "mcu" ? ` from direct ${board?.logicVoltageV ?? contract.board.logicVoltageV} V MCU drive` : "";
      if (sw.underDriven) diagnostics.push({ severity: "error", code: "switch-gate-drive",
        message: `${device}${sw.peakV === undefined ? " at full output" : ""} gets ${sw.driveV} V gate drive${direct} but needs ${sw.vgsOnV} V for the specified on-resistance${
          sw.topology === "high-side" && sw.channel === "n-ch" && direct ? ". To bring the source to the rail, use a gate driver or bootstrap supply above the rail" : ""}` });
      if (sw.overStressed) diagnostics.push({ severity: "error", code: "switch-gate-oxide",
        message: `${device} puts ${sw.peakV} V across the gate${direct}, over its ${sw.vgsMaxV} V gate-source maximum. Clamp or divide the gate drive` });
      if (sw.stuckOn || sw.leaky) diagnostics.push({ severity: sw.stuckOn ? "error" : "warning", code: "switch-gate-off",
        message: `${device} still has ${sw.offV} V gate drive when off${direct}, ${sw.stuckOn ? `at least the drive for the specified on-resistance, so it cannot turn off. Level-shift the gate drive to the source` : "so verify its threshold stays above that across temperature"}` });
      if (sw.overheated) diagnostics.push({ severity: "error", code: "switch-dissipation",
        message: `${device} dissipates ${sw.watts} W at ${sw.ma} mA and ${sw.rdsOnOhms} Ω even fully on, over its ${sw.maxPowerW} W limit` });
      const { vds, flyback } = sw;
      if (vds?.belowRail) diagnostics.push({ severity: "error", code: "switch-vds",
        message: `${device} has a Vds maximum of ${vds.maxV} V, below the rail magnitude` });
      if (vds?.lowMargin) diagnostics.push({ severity: "warning", code: "switch-vds",
        message: `${device} has a Vds maximum of ${vds.maxV} V. Allow at least ${vds.targetV} V for 25% inductive headroom` });
      if (flyback === "missing") diagnostics.push({ severity: "error", code: "flyback-missing",
        message: `${device} lacks flyback protection. Turn-off spikes can destroy the switch. Fit a diode across the winding rated for at least ${Math.abs(b.voltageV)} V and ${sw.ma} mA` });
      if (typeof flyback === "object") {
        if (flyback.underVoltage) diagnostics.push({ severity: "error", code: "flyback-voltage",
          message: `${device} has a flyback diode rated for only ${flyback.reverseVoltageV} V reverse voltage` });
        if (flyback.underCurrent) diagnostics.push({ severity: "error", code: "flyback-current",
          message: `${device} has a flyback diode rated for ${flyback.forwardCurrentMa} mA forward current, below the ${sw.ma} mA winding current` });
        const d = flyback.diode;
        if (flyback.reversed) diagnostics.push({ severity: "error", code: "flyback-polarity",
          message: d
            ? `${device} shorts the supply through ${d.ref} when on: the board puts its anode on ${d.anodeNet}, the winding's positive terminal, and its cathode on ${d.cathodeNet}. Swap ${d.ref} so its cathode is on ${d.anodeNet}`
            : `${device} shorts the supply through the reversed flyback diode when on. Connect the cathode to the winding's positive terminal` });
        if (flyback.misdeclared) diagnostics.push({ severity: "error", code: "flyback-polarity",
          message: `${device} declares its flyback cathode negative, but the board puts ${d!.ref}'s cathode on ${d!.cathodeNet}, the winding's positive terminal. Declare it positive` });
        if (flyback.unverified) diagnostics.push({ severity: "warning", code: "flyback-unverified",
          message: flyback.unbound
            ? `${device} names board diode ${flyback.unbound}, but extraction did not bind it (its diode has no stamp, or the stamp no longer matches), so its flyback polarity is unverified. Extract from the board rather than writing flyback.diode by hand`
            : `${device} has no board diode bound to its winding, so its flyback polarity is unverified. Extract from the board with the diode across the winding, or check its cathode faces the winding's positive terminal` });
      }
    }
    const h = b.heat;
    if (h?.severity) {
      const reason = h.declared ? `exceeding its ${h.limitW} W rating`
        : h.severity === "error" ? `above the default ${h.limitW} W limit`
        : `about ${Math.round(h.watts * LDO_SOT223_C_PER_W)} °C above ambient in a SOT-223 (${LDO_SOT223_C_PER_W} °C/W): verify cooling or declare max-power-w`;
      diagnostics.push({ severity: h.severity, code: "ldo-dissipation",
        message: `LDO feeding ${at} dissipates ${h.watts} W from ${h.inputV} V at ${b.continuousMa} mA, ${reason}` });
    }
    const mute = b.unknown.filter(n => !b.unplaced.some(u => u.name === n));
    const says = [mute.length ? `what ${mute.join(", ")} draw${mute.length > 1 ? "" : "s"}` : "",
      ...b.unplaced.map(u => `which of ${u.rails.join(" and ")} ${u.name} is on`)].filter(Boolean).join(", or ");
    // The board's own 3.3 V has to be a rail of the contract to be named.
    const undeclared = new Set(b.unplaced.flatMap(u => u.rails).filter(n => !contract.rails.some(r => r.name === n)));
    const give = [b.unplaced.length ? `supply-rail for ${b.unplaced.map(u => u.name).join(", ")}${undeclared.size ? ` (declare ${[...undeclared].join(", ")} to name it)` : ""}` : "",
      mute.length ? "supply-current, or continuous-current for a motor that runs at its rail's voltage" : ""].filter(Boolean).join(", and ");
    if (b.unchecked.length) diagnostics.push({ severity: "warning", code: "rail-load-unknown",
      message: `nothing says ${says}, so ${at} is not checked: its ${b.unchecked.join(", ").replace(/, ([^,]*)$/, " and $1")} ${b.unchecked.length > 1 ? "are" : "is"} held only to the ${round(b.continuousMa)} mA of the rest. Give ${give}` });
    if (b.budgetMa === undefined) continue;
    const limit = b.isOnboard3v3
      ? `${board?.boardId}'s ${b.budgetMa} mA onboard 3.3 V regulator budget`
      : `its ${b.budgetMa} mA current limit`;
    // Preserve small excesses that would disappear at display precision.
    const display = (ma: number) => round(ma) === b.budgetMa && ma !== b.budgetMa ? ma : round(ma);
    const least = b.unknown.length ? "at least " : "";
    if (b.overloaded) {
      diagnostics.push({ severity: "error", code: "rail-overcurrent",
        message: `${at} load is ${least}${display(b.continuousMa)} mA (${formatCurrentBreakdown(b.entries.filter(e => e.ma > 0))}), over ${limit}` });
    }
    if (b.stallOver) {
      const peaks = b.entries.filter(e => e.peakMa > 0).map(e => ({ name: e.peakMa > e.ma ? `${e.name} (stall)` : e.name, ma: e.peakMa }));
      diagnostics.push({ severity: "warning", code: "rail-overcurrent",
        message: `${at} peak stall load is ${b.unknownPeak ? "at least " : ""}${display(b.peakStallMa)} mA (${formatCurrentBreakdown(peaks)}), over ${limit} (${b.unknown.length ? "the continuous load is not known" : `continuous load ${display(b.continuousMa)} mA fits`})` });
    }
    if (b.lowHeadroom) {
      diagnostics.push({ severity: "warning", code: "rail-headroom",
        message: `${at} uses ${least}${display(b.continuousMa)} of ${b.budgetMa} mA (${b.utilizationPct}%). Allow at least ${b.minHeadroomPct}% headroom` });
    }
  }

  for (const a of contract.actuators) {
    const supply = contract.rails.find(r => r.name === a.supplyRail);
    if (supply) {
      for (const [device, min, max] of [["driver", a.driverMinVoltageV, a.driverMaxVoltageV], ["motor", a.motorMinVoltageV, a.motorMaxVoltageV]] as const) {
        const outside = min !== undefined && supply.voltageV < min ? `below the ${min} V minimum`
          : max !== undefined && supply.voltageV > max ? `above the ${max} V maximum` : undefined;
        if (outside) diagnostics.push({ severity: "error", code: "actuator-supply-voltage",
          message: `${a.name} ${device} on ${supply.name} receives ${supply.voltageV} V, ${outside}` });
      }
    } else if (needsSupplyRail(contract, a, board)) {
      diagnostics.push({ severity: "warning", code: "actuator-supply-missing",
        message: `${a.name}: declare supply-rail to check the driver supply and budget its input current` });
    }
    const current = a.currentLimitMa ?? a.continuousCurrentMa;
    if (current !== undefined && a.driverMaxCurrentMa !== undefined && current > a.driverMaxCurrentMa) {
      diagnostics.push({ severity: "error", code: "actuator-current-limit",
        message: `${a.name}: ${current} mA ${a.currentLimitMa === undefined ? "continuous current" : "current limit"} exceeds the driver's ${a.driverMaxCurrentMa} mA rating` });
    }
    if (a.currentLimitMa !== undefined && a.continuousCurrentMa !== undefined && a.currentLimitMa > a.continuousCurrentMa) {
      diagnostics.push({ severity: "error", code: "actuator-current-limit",
        message: `${a.name}: ${a.currentLimitMa} mA current limit exceeds the motor's ${a.continuousCurrentMa} mA continuous rating` });
    }
  }

  for (const p of contract.externalPorts ?? []) {
    if (p.kind === "dc-input") {
      const missing = [!p.overcurrentProtected && "a fuse or overcurrent protection", !p.reversePolarityProtected && "reverse-polarity protection"].filter(Boolean);
      if (missing.length) diagnostics.push({ severity: "warning", code: "power-entry-protection",
        message: `External DC input ${p.name}: verify and declare ${missing.join(" and ")}` });
    } else if (!p.esdProtected) {
      diagnostics.push({ severity: "warning", code: "port-esd-protection",
        message: `External ${p.kind} port ${p.name}: verify and declare ESD protection such as a TVS at the connector` });
    }
  }
}

function lintGrounds(contract: HardwareContract, diagnostics: LintDiagnostic[]) {
  const hasGround = contract.rails.some(r => r.voltageV === 0 && !r.isolated && isGroundName(r.name.replace(/^net\./i, "")));
  const report = (name: string) => diagnostics.push({
    severity: "error", code: "missing-common-ground",
    message: `${name} has no common ground return to ${contract.board.mcuRef}. Connect the grounds or declare an isolated interface`,
  });
  for (const rail of contract.rails) {
    if (rail.voltageV === 0 || rail.isolated) continue;
    const external = rail.external ?? isExternalRail(rail.name);
    if (rail.commonGround === false || (external && !(rail.commonGround ?? hasGround))) report(`rail ${rail.name}`);
  }
  const reported = new Set<string>();
  for (const s of contract.signals) {
    for (const c of s.componentFacts ?? []) {
      if (c.commonGround !== false || c.isolated || reported.has(c.ref)) continue;
      report(`${c.ref} on ${s.name}`);
      reported.add(c.ref);
    }
  }
}

/** Lint a contract's pin assignments, power budgets, and bus wiring against its board. */
export function lintContract(contract: HardwareContract, opts: { catalog?: BoardCatalog } = {}): LintReport {
  return analyzeContract(contract, opts).lint;
}

/** Keep the pin assignments and budgets behind the diagnostics for the wiring sheet. */
export function analyzeContract(contract: HardwareContract, opts: { catalog?: BoardCatalog } = {}) {
  const catalog = opts.catalog ?? loadBoardCatalog();
  const boardId = contract.board.boardId;
  const diagnostics: LintDiagnostic[] = [];
  const board = catalog.resolve(boardId);
  const { resolvedPins, banks } = analyzePins(contract, board);
  const rails = railBudgets(contract, board);
  if (!board) {
    diagnostics.push({ severity: "error", code: "unknown-board", message: `board ${boardId} has no pin metadata in the catalog (known: ${catalog.boards.map((b) => b.boardId).join(", ")}); pin checks unavailable` });
    lintPower(contract, board, rails, diagnostics);
  } else {
    // The board's own logic voltage is the truth; the contract's may be a guess from a 3V3 pin.
    const logicV = board.logicVoltageV;
    const boardHasCap = new Set<string>();
    for (const p of board.pins) {
      for (const c of p.capabilities) boardHasCap.add(c);
    }
    const actuatorPwmSignals = new Set(
      contract.actuators.map((a) => a.driveSignals.pwm).filter((x): x is string => !!x),
    );
    const isStepDirStepper = (a: HardwareContract["actuators"][number]) =>
      a.kind === "stepper" && Boolean(a.driveSignals.step || a.driveSignals.dir);
    // Keep all non-servo actuator references as candidate loads so explicit
    // integratedDriver: false always overrides step/dir driver inference.
    const motorRefs = new Set(
      contract.actuators.flatMap(a => a.kind !== "servo" && a.pcbComponent ? [a.pcbComponent] : []),
    );
    const driverRefs = new Set(
      contract.actuators.flatMap(a => isStepDirStepper(a) && a.pcbComponent ? [a.pcbComponent] : []),
    );
    const refs = contract.rails.filter(r => isAdcReference(r.name) && r.voltageV > 0 && !r.isolated);
    const adcMaxV = Math.min(logicV, contract.board.adcReferenceV ?? logicV, ...refs.map(r => r.voltageV));
    const ctx: LintContext = { boardHasCap, actuatorPwmSignals, motorRefs, driverRefs, adcMaxV };
    const assignedPins = new Map<PinMeta, SignalBinding>();
    for (const s of contract.signals) {
      const pin = resolvedPins.get(s);
      const { header, mcuRef } = contract.board;
      if (header && pin) {
        const contact = `${header}.${s.physicalPin ?? "?"}`;
        if (pin.headerPin !== contact) {
          diagnostics.push({ severity: "error", code: "physical-pin", signal: s.name, pin: s.mcuPin,
            message: `${s.name}: ${mcuRef} pin ${s.physicalPin ?? "unknown"} (${contact}) is labeled ${s.mcuPin}, ${pin.headerPin ? "expected " + pin.headerPin : "no matching catalog contact"}` });
        }
      }
      if (!pin) {
        diagnostics.push({ severity: "error", code: "unknown-pin", signal: s.name, pin: s.mcuPin, message: `${s.name}: ${s.mcuPin} is not a pin on ${board.boardId}` });
        continue;
      }
      const prev = assignedPins.get(pin);
      if (prev) {
        diagnostics.push({
          severity: "error",
          code: "pin-conflict",
          signal: s.name,
          pin: s.mcuPin,
          message: `${s.name} on ${s.mcuPin} conflicts with ${prev.name} on ${prev.mcuPin}: both map to ${pin.name} on ${board.boardId}`,
        });
      } else {
        assignedPins.set(pin, s);
      }
      lintSignal(s, board, pin, logicV, ctx, (d) => diagnostics.push({ ...d, signal: s.name, pin: s.mcuPin }));
    }
    lintGrounds(contract, diagnostics);
    lintBanks(banks, board, diagnostics);
    lintPower(contract, board, rails, diagnostics);
    lintBuses(contract.signals, resolvedPins, board, adcMaxV, diagnostics);
  }
  const errors = diagnostics.filter((d) => d.severity === "error");
  const warnings = diagnostics.filter((d) => d.severity === "warning");
  const lint = { ok: errors.length === 0, boardId: board?.boardId ?? boardId, errors, warnings, diagnostics };
  return { lint, board, resolvedPins, banks, rails };
}

/** One line per diagnostic, errors first. */
export function formatLintReport(r: LintReport): string {
  const lines = [`${r.ok ? "ok" : "FAIL"}: ${r.boardId}: ${r.errors.length} error(s), ${r.warnings.length} warning(s)`];
  for (const d of [...r.errors, ...r.warnings]) lines.push(`  ${d.severity === "error" ? "error" : "warn "} [${d.code}] ${d.message}`);
  return lines.join("\n");
}
