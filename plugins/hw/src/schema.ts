// Shared versioned hardware-software contract schema (hardware.json v1.0).
// Single source of truth connecting Ink CAD assemblies (.ink), tscircuit PCBs
// (.tsx / .circuit.json), firmware bindings (.h / .yaml / .rs / .py),
// catalog pin-safety linting, and the closed-loop SIL bridge.

import { createHash } from "node:crypto";
import { findPin, loadBoardCatalog, type BoardCatalog } from "./catalog.ts";
import { isCanSignal, isRs485Signal, parseCanSignal, parseRs485Signal } from "./differential.ts";

export const CONTRACT_SCHEMA_VERSION = "1.0" as const;

export type SupplyMode = "regenerative" | "blocking";

export interface OvercurrentProtection {
  kind: "fuse" | "ptc" | "breaker" | "efuse";
  holdMa: number;
  /** Guaranteed trip at the allowed clearing time, distinct from interrupt capacity. */
  tripMa: number;
  voltageRatingV: number;
  /** Lowest safe current of the protected wire, trace and connector. */
  ampacityMa?: number;
}

/** A wire a load's current goes through, as Ink laid and solved it. What nobody says is left out. */
export interface FeedWire {
  /** Its path in the machine, and its core where it has several. */
  wire: string;
  awg?: number;
  mm2?: number;
  insulationC?: number;
  lengthMm: number;
  /** All that goes through it, this load's current and every other's. */
  currentMa?: number;
  /** Current-carrying conductors in the tightest bundle on its way, itself among them. */
  bundled: number;
  ambientC?: number;
  /** The machine's other loads whose current goes through it, whatever is switched, that the contract does not name: by their pins. */
  unnamed?: string[];
}

/** A fuse or breaker on the way. */
export interface FeedFuse {
  /** Its two pins. */
  fuse: string;
  holdMa?: number;
  tripMa?: number;
  voltageRatingV?: number;
  currentMa?: number;
  /** As of a wire. */
  unnamed?: string[];
}

/** How a load off the board is fed: read from the wiring of the Ink model by extraction, never typed. */
export interface Feed {
  /** The load's pins, + before -. */
  pins: [string, string];
  /** What has to be switched for it to run, where the machine does not run it as it is. */
  state?: string[];
  /** What lies between the source and each of its pins, from the source. */
  supply: (FeedWire | FeedFuse)[];
  return: (FeedWire | FeedFuse)[];
}

export const isFuse = (s: FeedWire | FeedFuse): s is FeedFuse => "fuse" in s;

/** Devices in series on one path, ordered from the source toward the load. */
export type ProtectionChain = OvercurrentProtection | OvercurrentProtection[];

export const protectionDevices = (p: ProtectionChain | undefined): OvercurrentProtection[] =>
  p === undefined ? [] : Array.isArray(p) ? p : [p];

export interface LoadSwitch {
  /** Magnitude across gate and source. "mcu" denotes direct ground-referenced drive. */
  gateDriveV: number | "mcu";
  /** Drive required for the specified on-resistance, not the threshold voltage. */
  vgsOnV: number;
  rdsOnOhms: number;
  maxPowerW: number;
  /** Between rail and load, or between load and ground return. Declared with channel. */
  topology?: "low-side" | "high-side";
  channel?: "n-ch" | "p-ch";
  /** Absolute maximum gate-to-source voltage magnitude. */
  vgsMaxV?: number;
  /** Absolute maximum drain-to-source voltage magnitude. */
  vdsMaxV?: number;
}

export interface FlybackDiode {
  reverseVoltageV: number;
  forwardCurrentMa: number;
  /** Terminal of the energized winding connected to the diode's band, as declared. */
  cathode?: "positive" | "negative";
  /** The board's diode across this winding, found by extraction. Only this proves the polarity, and only with its `stamp`. */
  diode?: BoardDiode;
}

/** A diode on the board across a switched winding, and where its band sits when the winding is energized. */
export interface BoardDiode {
  ref: string;
  anodeNet: string;
  cathodeNet: string;
  cathode: "positive" | "negative";
  /** Written by extraction when it binds the diode: flybackDiodeStamp of these facts, the rail and the load. */
  stamp?: string;
}

/**
 * What extraction writes beside each board diode it binds: a digest of the diode's facts and the
 * rail and load it binds them to. A `diode` typed into a contract by hand has none, and one edited
 * or copied to another load no longer matches, so lint takes it as the claim it is (flyback-unverified,
 * never green). It marks where the facts came from; it is not a signature against deliberate forgery.
 */
export function flybackDiodeStamp(rail: string, load: string, d: BoardDiode): string {
  return createHash("sha256").update(JSON.stringify(["ink-hw-flyback-diode/1", rail, load, d.ref, d.anodeNet, d.cathodeNet, d.cathode])).digest("hex");
}

/** The load's board diode when extraction bound it: stamped, and the stamp still its facts'. */
export function provenDiode(rail: string, load: PowerRailLoad): BoardDiode | undefined {
  const d = typeof load.flyback === "object" ? load.flyback.diode : undefined;
  return d?.stamp !== undefined && d.stamp === flybackDiodeStamp(rail, load.name, d) ? d : undefined;
}

export interface PowerRailLoad {
  name: string;
  currentMa: number;
  protection?: ProtectionChain;
  switch?: LoadSwitch;
  inductive?: boolean;
  flyback?: FlybackDiode | "integrated";
  /** Its wiring, where it stands off the board. */
  feed?: Feed;
  /** Largest drop over that wiring, supply and return together, percent of the rail. Defaults to 3. */
  maxDropPct?: number;
}

/** A known return to MCU ground, or a deliberately isolated interface. */
export interface GroundReference {
  commonGround?: boolean;
  isolated?: boolean;
}

export interface ExternalPort {
  name: string;
  kind: "dc-input" | "fieldbus" | "sensor";
  overcurrentProtected?: boolean;
  reversePolarityProtected?: boolean;
  esdProtected?: boolean;
}

export type Regulator =
  | { kind: "ldo"; inputRail: string }
  | { kind: "buck" | "boost"; inputRail: string; efficiency: number };

/** Series input device. Ratings apply to the complete blocking path. */
export type ReversePolarityProtection = {
  reverseVoltageV: number;
  maxCurrentMa: number;
  maxPowerW: number;
} & (
  | { kind: "schottky"; forwardVoltageV: number }
  /** A gate clamp (Zener) limits |Vgs| below the rail. */
  | { kind: "p-fet"; rdsOnOhms: number; vgsMaxV: number; gateClampV?: number }
  | { kind: "ideal-diode"; rdsOnOhms: number }
);

export interface PowerRail extends GroundReference {
  external?: boolean;
  name: string;
  voltageV: number;
  maxCurrentMa?: number;
  /** Allowable continuous heat dissipation of the LDO feeding this rail, in watts. */
  maxPowerW?: number;
  minHeadroomPct?: number;
  regulator?: Regulator;
  reversePolarity?: ReversePolarityProtection;
  protection?: ProtectionChain;
  /** Optional peripheral/subsystem DC loads powered directly from this rail (for rail current budgeting). */
  loads?: PowerRailLoad[];
  /** Whether the supply can sink regenerative current ("regenerative") or blocks reverse current ("blocking"). Unknown where it is not given:
   * read it through `supplyMode` in power.ts, which also sees a series diode. */
  supplyMode?: SupplyMode;
  /** Series internal resistance of the supply rail in ohms (causes voltage sag under load and rise under regeneration). */
  internalResistanceOhms?: number;
  /** Maximum allowable rail voltage (V) before raising supply-over-voltage during bus pumping / regeneration. */
  maxRegenVoltageV?: number;
  /** Optional bleeder / braking dump resistance (ohms) across the rail to absorb regenerated energy on a blocking bus. */
  busDumpResistanceOhms?: number;
}

/** Whether a rail is of this voltage. Ground is of none. */
export const atVoltage = (r: PowerRail, volts: number) => r.voltageV !== 0 && Math.sign(r.voltageV) === Math.sign(volts) && Math.abs(r.voltageV - volts) <= 0.15;

export type SignalDirection =
  | "input"
  | "output"
  | "bidirectional"
  | "pwm"
  | "adc"
  | "i2c"
  | "spi"
  | "uart"
  | "can"
  | "rs485"
  | "step-dir";

export type ActivePolarity = "active-high" | "active-low";

export type PolaritySource =
  | "inferred-pullup"
  | "inferred-pulldown"
  | "inferred-led-sink"
  | "inferred-led-source"
  | "inferred-transistor"
  | "declared";

export type SignalRole =
  | "motor-fwd"
  | "motor-rev"
  | "motor-pwm"
  | "motor-en"
  | "motor-step"
  | "motor-dir"
  | "endstop"
  | "button"
  | "led"
  | "sensor"
  | "bus"
  | "gpio";

/** Guaranteed logic levels at one pad, in volts at the design load. */
export interface LogicLevels {
  driveMode?: "open-drain" | "push-pull";
  vihMinV?: number;
  vilMaxV?: number;
  vohMinV?: number;
  volMaxV?: number;
}

export interface ComponentFacts extends GroundReference, LogicLevels {
  /** Numbered connector contacts on this signal, in PCB pin order. */
  connectorPins?: number[];
  /** Absolute input limit, independent of the recognition thresholds. */
  maxInputV?: number;
  /** Maximum push-pull swing, independent of the guaranteed high. */
  outputMaxV?: number;
  ref: string;
  integratedDriver?: boolean;
  /** A winding (relay, motor, fan, pump, valve, magnetic buzzer) or not, whatever its reference says. */
  inductive?: boolean;
}

export interface SignalBinding extends LogicLevels {
  name: string;
  mcuPin: string;
  physicalPin?: number; // source_port.pin_number on board.mcuRef, independent of the editable label
  gpioNumber?: number;
  net: string;
  direction: SignalDirection;
  polarity: ActivePolarity;
  polaritySource: PolaritySource;
  pull?: "up" | "down" | "none";
  pullOhms?: number;
  /** What the pin reads whether its switch is open or closed: the board takes the switch and the pull to the same side. Its
   * polarity then is only what the switch alone would make it. */
  stuckAt?: "high" | "low";
  /** Clock shared by SDA and SCL. Capacitance belongs to this wire only. */
  i2cFrequencyHz?: number;
  i2cCapacitancePf?: number;
  /** Known electrical facts for devices sharing this I2C wire. */
  i2cDevices?: { ref: string; voltageV?: number; driveMode?: "open-drain" | "push-pull" }[];
  /** Resistors across a differential pair. The same ref on both lines is one device. */
  terminators?: { ref: string; ohms: number }[];
  railVoltageV: number;
  /** ADC pad minimum. Omitted for ordinary ground-referenced signals. */
  minVoltageV?: number;
  maxCurrentMa?: number;
  /** The rail its current comes from, where several have its voltage. */
  supplyRail?: string;
  connectedComponents: string[];
  /** Electrical facts at the connected pin of each named component. */
  componentFacts?: ComponentFacts[];
  role?: SignalRole;
  notes?: string;
}

export type PwmDriveMode = "sign-magnitude" | "locked-antiphase";

export interface ActuatorSpec {
  name: string;
  kind: "dc-motor" | "stepper" | "servo";
  jointName?: string;
  pcbComponent?: string;
  pcbPosPin?: string;
  pcbNegPin?: string;
  driveSignals: {
    forward?: string;
    reverse?: string;
    pwm?: string;
    enable?: string;
    step?: string;
    dir?: string;
  };
  units: "mm" | "deg";
  unitsPerRev: number;
  gearRatio: number;
  directionSign: 1 | -1;
  travelMin: number;
  travelMax: number;
  hardStopMin?: number;
  hardStopMax?: number;
  ratedVoltageV: number;
  /** Named supply and its input draw, independent of phase current. */
  supplyRail?: string;
  supplyCurrentMa?: number;
  driverMinVoltageV?: number;
  driverMaxVoltageV?: number;
  motorMinVoltageV?: number;
  motorMaxVoltageV?: number;
  driverMaxCurrentMa?: number;
  /** Continuous output setting, on the same basis as the motor rating. */
  currentLimitMa?: number;
  windingResistanceOhms?: number;
  noLoadRpm?: number;
  stallTorqueNm?: number;
  holdingTorqueNm?: number;
  continuousTorqueNm?: number;
  stallCurrentMa?: number;
  continuousCurrentMa?: number;
  stepsPerRev?: number;
  microsteps?: number;
  maxRpm?: number;
  /** Passive Coulomb friction / resisting torque at the output shaft (N·m, always opposes motion). */
  loadTorqueNm?: number;
  /** Active signed external/gravity torque applied to the output shaft (N·m, positive in +voltage shaft direction). */
  externalLoadTorqueNm?: number;
  /** Passive mechanical viscous damping at the output shaft (N·m·s/rad). */
  viscousDampingNmPerRadS?: number;
  /** Output-shaft equivalent rotor+load inertia J (kg·m²); when omitted, derived from b_em * mechanicalTimeConstantS. */
  rotorInertiaKgM2?: number;
  /** Power-off mechanical holding brake torque (N·m), engaged while nothing drives the actuator and never while the bridge does, however little. */
  brakeTorqueNm?: number;
  /** H-bridge PWM modulation scheme ("sign-magnitude" default, or "locked-antiphase" complementary drive). */
  pwmMode?: PwmDriveMode;
  /** Stepper phase winding inductance (mH) for inductive L/R pull-out torque roll-off. */
  windingInductanceMh?: number;
  /** Stepper unpowered magnetic detent torque (N·m). */
  detentTorqueNm?: number;
  /** Servo position-loop proportional gain (N·m/rad at output shaft). */
  servoKp?: number;
  /** Servo position-loop derivative gain (N·m·s/rad at output shaft). */
  servoKd?: number;
  /** RC servo PWM pulse width (us) corresponding to travelMin (default 1000 us when RC pulse mode is active). */
  servoMinPulseUs?: number;
  /** RC servo PWM pulse width (us) corresponding to travelMax (default 2000 us when RC pulse mode is active). */
  servoMaxPulseUs?: number;
  /** RC servo PWM carrier frequency (Hz, default 50 Hz). */
  servoPwmFreqHz?: number;
  /** Servo position deadband in actuator units (default 0). */
  servoDeadbandUnits?: number;
  initialPosition?: number;
}

export interface EndstopSpec {
  name: string;
  actuator: string;
  signal: string;
  pcbSwitch: string;
  offBoard?: boolean;
  position: number;
  triggerDirection: "max" | "min";
  hysteresis: number;
  normallyClosed: boolean;
}

export interface IndicatorSpec {
  name: string;
  signal: string;
  pcbComponent: string;
  color?: string;
}

export interface BoardTarget {
  mcuRef: string;
  header?: string;
  boardId: string;
  logicVoltageV: number;
  /** Lowest known MCU conversion reference or analog supply. */
  adcReferenceV?: number;
  ecosystem?: string;
}

export interface HardwareContract {
  schemaVersion: typeof CONTRACT_SCHEMA_VERSION;
  name: string;
  board: BoardTarget;
  sources: {
    cad?: string;
    pcb?: string;
    /** Selected export when the requested input was TSX. */
    circuit?: string;
    /** Mechanical board contract, independent of the firmware contractHash. */
    boardContractHash?: string;
  };
  rails: PowerRail[];
  externalPorts?: ExternalPort[];
  signals: SignalBinding[];
  actuators: ActuatorSpec[];
  endstops: EndstopSpec[];
  indicators: IndicatorSpec[];
  contractHash: string;
}

export type HardwareContractInput = Omit<HardwareContract, "contractHash"> & {
  contractHash?: string;
};

/** Canonicalize any JSON value with sorted keys so hashing is deterministic. */
export function canonicalJsonValue(v: unknown): unknown {
  if (Array.isArray(v)) return v.map(canonicalJsonValue);
  if (v && typeof v === "object") {
    const obj = v as Record<string, unknown>;
    return Object.fromEntries(
      Object.keys(obj)
        .filter((k) => obj[k] !== undefined)
        .sort()
        .map((k) => [k, canonicalJsonValue(obj[k])]),
    );
  }
  return v;
}

/** Compute sha256 hex digest of a contract excluding its `contractHash` field. */
export function computeContractHash(contract: HardwareContractInput): string {
  const { contractHash: _ignored, ...rest } = contract;
  return createHash("sha256")
    .update(JSON.stringify(canonicalJsonValue(rest)))
    .digest("hex");
}

/** Attach/recompute `contractHash` and return a normalized HardwareContract. */
export function finalizeContract(input: HardwareContractInput): HardwareContract {
  const contractHash = computeContractHash(input);
  return { ...input, contractHash };
}

const isFin = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);
const isPos = (v: unknown): v is number => isFin(v) && v > 0;
const isNonNeg = (v: unknown): v is number => isFin(v) && v >= 0;
const isStr = (v: unknown): v is string => typeof v === "string" && v.length > 0;

/** Edits between two words, a swap of neighbouring letters counting as one. */
function distance(a: string, b: string) {
  const d = Array.from({ length: a.length + 1 }, (_, i) => Array.from({ length: b.length + 1 }, (_, j) => i || j));
  for (let i = 1; i <= a.length; i++) {
    for (let j = 1; j <= b.length; j++) {
      d[i][j] = Math.min(d[i - 1][j] + 1, d[i][j - 1] + 1, d[i - 1][j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
      if (i > 1 && j > 1 && a[i - 1] === b[j - 2] && a[i - 2] === b[j - 1]) d[i][j] = Math.min(d[i][j], d[i - 2][j - 2] + 1);
    }
  }
  return d[a.length][b.length];
}

/** Why a key nothing reads is rejected: its nearest spelling, or the keys that are read. */
export function unknownKeyHint(key: string, allowed: readonly string[]): string {
  const near = allowed.map(k => [k, distance(key.toLowerCase(), k.toLowerCase())] as const).sort((x, y) => x[1] - y[1])[0];
  return near && near[1] <= Math.max(1, Math.floor(key.length / 3)) ? `did you mean '${near[0]}'?` : `expected one of: ${allowed.join(", ")}`;
}

// A safety field nothing reads would silently turn its check off.
const RAIL_KEYS = ["name", "voltageV", "external", "isolated", "commonGround", "maxCurrentMa", "maxPowerW", "minHeadroomPct", "regulator",
  "reversePolarity", "protection", "loads", "supplyMode", "internalResistanceOhms", "maxRegenVoltageV", "busDumpResistanceOhms"];
const LOAD_KEYS = ["name", "currentMa", "protection", "feed", "maxDropPct", "switch", "inductive", "flyback"];
const FEED_KEYS = ["pins", "state", "supply", "return"];
const FEED_WIRE_KEYS = ["wire", "awg", "mm2", "insulationC", "lengthMm", "currentMa", "bundled", "ambientC", "unnamed"];
const FEED_FUSE_KEYS = ["fuse", "holdMa", "tripMa", "voltageRatingV", "currentMa", "unnamed"];
const WIRE_MOVED = "wiring is no longer typed into a contract: wire the load in the Ink model and name its pins, (load NAME (pins PATH/+ PATH/-))";
const SWITCH_KEYS = ["gateDriveV", "vgsOnV", "rdsOnOhms", "maxPowerW", "topology", "channel", "vgsMaxV", "vdsMaxV"];
const FLYBACK_KEYS = ["reverseVoltageV", "forwardCurrentMa", "cathode", "diode"];
const DIODE_KEYS = ["ref", "anodeNet", "cathodeNet", "cathode", "stamp"];

const VALID_DIRECTIONS = new Set<SignalDirection>(["input", "output", "bidirectional", "pwm", "adc", "i2c", "spi", "uart", "can", "rs485", "step-dir"]);

/** JSON.parse accepts repeated keys. Check decoded names in each object
 * before a second value can conceal the first one from contract validation. */
export function readContractJson(text: string): unknown {
  const raw = JSON.parse(text);
  const stack: Set<string>[] = [];
  for (const [token] of text.matchAll(/"(?:[^"\\]|\\.)*"\s*:?|[{}]/g)) {
    if (token === "{") stack.push(new Set());
    else if (token === "}") stack.pop();
    else if (token.endsWith(":")) {
      const key = JSON.parse(token.slice(0, -1));
      const keys = stack.at(-1)!;
      if (keys.has(key)) throw new Error(`duplicate JSON key "${key}"`);
      keys.add(key);
    }
  }
  return raw;
}

function checkMotion(c: HardwareContractInput, errors: string[], catalog?: BoardCatalog) {
  if (!c.actuators.length && !c.endstops.length) return;
  const signals = new Map(c.signals.map(s => [s.name, s]));
  const axes = new Map(c.actuators.map(a => [a.name, a]));
  const board = (catalog ?? loadBoardCatalog()).resolve(c.board.boardId);
  const pin = (s: SignalBinding) => board && findPin(board, s.mcuPin, s.gpioNumber);

  // A switch may actuate beyond commanded travel. Only a known physical stop
  // constrains reach, and equality is valid on either side.
  function checkPosition(a: ActuatorSpec, label: string, position: number) {
    if (a.hardStopMin !== undefined && position < a.hardStopMin)
      errors.push(`${label} ${position} ${a.units} is below hardStopMin ${a.hardStopMin} ${a.units}`);
    if (a.hardStopMax !== undefined && position > a.hardStopMax)
      errors.push(`${label} ${position} ${a.units} exceeds hardStopMax ${a.hardStopMax} ${a.units}`);
  }
  for (const a of c.actuators) {
    checkPosition(a, `actuator ${a.name} travelMin`, a.travelMin);
    checkPosition(a, `actuator ${a.name} travelMax`, a.travelMax);
    for (const [key, name] of Object.entries(a.driveSignals)) {
      if (name === undefined) continue;
      const s = signals.get(name);
      const at = `actuator ${a.name}: drive ${key} signal ${name}`;
      if (!s) { errors.push(`${at} is not on the board`); continue; }
      const pad = pin(s);
      const allowPwm = key !== "step" && key !== "dir";
      if (s.direction !== "output" && s.direction !== "step-dir" && !(allowPwm && s.direction === "pwm")) {
        errors.push(`${at} is ${s.direction}, expected an output`);
      }
      if (board && !pad) errors.push(`${at} uses unknown pin ${s.mcuPin} on ${board.boardId}`);
      if (pad?.flags.includes("input-only")) errors.push(`${at} uses ${s.mcuPin}, an input-only pin`);
      else if (pad && !pad.capabilities.includes("output")) errors.push(`${at} uses ${s.mcuPin}, which cannot drive an output`);
    }
    const { step, dir } = a.driveSignals;
    const stepSignal = step && signals.get(step), dirSignal = dir && signals.get(dir);
    if (!stepSignal || !dirSignal) continue;
    const stepPin = pin(stepSignal);
    if (stepSignal.net === dirSignal.net || (stepPin && stepPin === pin(dirSignal))
        || (stepSignal.gpioNumber !== undefined && stepSignal.gpioNumber === dirSignal.gpioNumber)) {
      errors.push(`actuator ${a.name}: STEP (${step}) and DIR (${dir}) must use distinct pins and nets`);
    }
  }
  for (const e of c.endstops) {
    const a = axes.get(e.actuator);
    if (!a) errors.push(`endstop ${e.name}: actuator ${e.actuator} is not declared`);
    else checkPosition(a, `endstop ${e.name} on actuator ${a.name} at`, e.position);
    const s = signals.get(e.signal);
    const at = `endstop ${e.name}: signal ${e.signal}`;
    if (!s) errors.push(`${at} is not on the board`);
    else if (s.direction !== "input" && s.direction !== "bidirectional") errors.push(`${at} is ${s.direction}, expected an input`);
    else if (board && !pin(s)) errors.push(`${at} uses unknown pin ${s.mcuPin} on ${board.boardId}`);
  }
}

/** Validate a parsed JSON object as a HardwareContract v1.0. Throws with all errors. */
export function parseHardwareContract(raw: unknown, catalog?: BoardCatalog): HardwareContract {
  const errs: string[] = [];
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) throw new Error("hardware.json must be a JSON object");
  const c = raw as Record<string, unknown>;
  if (c.schemaVersion !== CONTRACT_SCHEMA_VERSION) errs.push(`schemaVersion must be "${CONTRACT_SCHEMA_VERSION}", got ${JSON.stringify(c.schemaVersion)}`);
  if (typeof c.name !== "string" || !c.name.trim()) errs.push("name must be a non-empty string");
  if (!c.sources || typeof c.sources !== "object" || Array.isArray(c.sources)) {
    errs.push("sources must be an object");
  } else {
    const sources = c.sources as Record<string, unknown>;
    if (sources.cad !== undefined && !isStr(sources.cad)) errs.push("sources.cad must be a non-empty string");
    if (sources.pcb !== undefined && !isStr(sources.pcb)) errs.push("sources.pcb must be a non-empty string");
    if (sources.circuit !== undefined && !isStr(sources.circuit)) errs.push("sources.circuit must be a non-empty string");
    const outline = sources.boardContractHash;
    if (outline !== undefined && (typeof outline !== "string" || !/^[0-9a-f]{64}$/.test(outline))) errs.push("sources.boardContractHash must be a SHA-256 digest");
  }
  const board = c.board as Record<string, unknown> | undefined;
  if (!board || typeof board !== "object" || Array.isArray(board)) errs.push("board must be an object");
  else {
    if (!isStr(board.mcuRef)) errs.push("board.mcuRef must be a non-empty string");
    if (board.header !== undefined && !isStr(board.header)) errs.push("board.header must be a non-empty string");
    if (!isStr(board.boardId)) errs.push("board.boardId must be a non-empty string");
    if (board.adcReferenceV !== undefined && !isPos(board.adcReferenceV)) errs.push("board.adcReferenceV must be > 0");
    if (!isPos(board.logicVoltageV)) errs.push("board.logicVoltageV must be a positive number");
  }
  for (const k of ["rails", "signals", "actuators", "endstops", "indicators"] as const) {
    if (!Array.isArray(c[k])) errs.push(`${k} must be an array`);
  }

  const checkObj = (arr: unknown, label: string, fn: (o: Record<string, unknown>, i: number) => void) => {
    if (!Array.isArray(arr)) return;
    for (let i = 0; i < arr.length; i++) {
      const o = arr[i] as Record<string, unknown>;
      if (!o || typeof o !== "object" || Array.isArray(o)) errs.push(`${label}[${i}] must be an object`);
      else fn(o, i);
    }
  };
  const checkUnique = (set: Set<string>, val: unknown, path: string, trim = false) => {
    if (typeof val !== "string" || !(trim ? val.trim() : val)) errs.push(`${path} must be a non-empty string`);
    else if (set.has(val)) errs.push(`${path} "${val}" is duplicated`);
    else set.add(val);
  };

  const checkFlags = (obj: Record<string, unknown>, path: string, extra: string) => {
    for (const k of ["isolated", "commonGround", extra]) {
      if (obj[k] !== undefined && typeof obj[k] !== "boolean") errs.push(`${path}.${k} must be boolean`);
    }
  };

  function checkLogic(o: Record<string, unknown>, path: string, peer: boolean) {
    if (o.driveMode !== undefined && o.driveMode !== "open-drain" && o.driveMode !== "push-pull") {
      errs.push(`${path}.driveMode must be open-drain or push-pull`);
    }
    for (const key of ["vihMinV", "vohMinV", "maxInputV", "outputMaxV"]) {
      if (o[key] !== undefined && !isPos(o[key])) errs.push(`${path}.${key} must be > 0`);
    }
    for (const key of ["vilMaxV", "volMaxV"]) {
      if (o[key] !== undefined && !isNonNeg(o[key])) errs.push(`${path}.${key} must be >= 0`);
    }
    if (isFin(o.vihMinV) && isFin(o.vilMaxV) && o.vilMaxV >= o.vihMinV) errs.push(`${path}.vilMaxV must be below vihMinV`);
    if (isFin(o.vohMinV) && isFin(o.volMaxV) && o.volMaxV >= o.vohMinV) errs.push(`${path}.volMaxV must be below vohMinV`);
    if (isFin(o.vihMinV) && isFin(o.maxInputV) && o.vihMinV > o.maxInputV) errs.push(`${path}.vihMinV exceeds maxInputV`);
    if (isFin(o.vohMinV) && isFin(o.outputMaxV) && o.vohMinV > o.outputMaxV) errs.push(`${path}.vohMinV exceeds outputMaxV`);
    if (!peer && (o.maxInputV !== undefined || o.outputMaxV !== undefined)) errs.push(`${path}: only components may declare maxInputV or outputMaxV`);
    if (!peer && o.direction === "input" && (o.vohMinV !== undefined || o.volMaxV !== undefined)) {
      errs.push(`${path}: input cannot specify output levels`);
    }
    if (peer && !o.driveMode && (o.vohMinV !== undefined || o.volMaxV !== undefined || o.outputMaxV !== undefined)) {
      errs.push(`${path}: output levels require driveMode`);
    }
    if ((o.driveMode === "open-drain" || (o.direction === "i2c" && !o.driveMode)) && (o.vohMinV !== undefined || o.outputMaxV !== undefined)) {
      errs.push(`${path}: open-drain outputs cannot specify a driven high`);
    }
  }

  const physicalPins = new Map<number, string>();
  const netDrivers = new Map<string, Set<string>>();
  const busTerminators = new Map<string, Map<string, number>>();
  const sigNames = new Set<string>();
  const sigPins = new Map<string, string>();
  checkObj(c.signals, "signals", (s, i) => {
    const label = typeof s.name === "string" && s.name ? s.name : `signals[${i}]`;
    if (typeof s.name !== "string" || !/^[A-Za-z_][A-Za-z0-9_]*$/.test(s.name)) errs.push(`signals[${i}].name "${String(s.name)}" must be a valid identifier`);
    else if (sigNames.has(s.name)) errs.push(`signals[${i}].name "${s.name}" is duplicated`);
    else sigNames.add(s.name);
    if (!isStr(s.mcuPin)) errs.push(`signals[${i}].mcuPin must be a non-empty string`);
    else {
      const pinKey = s.mcuPin.trim().toUpperCase();
      const prev = sigPins.get(pinKey);
      if (prev !== undefined) errs.push(`signals "${prev}" and "${label}" both use mcuPin "${s.mcuPin}"`);
      else sigPins.set(pinKey, label);
    }
    if (s.physicalPin !== undefined) {
      const n = s.physicalPin;
      if (!isPos(n) || !Number.isInteger(n)) errs.push(`signals[${i}].physicalPin must be a positive integer`);
      else {
        const prev = physicalPins.get(n);
        if (prev !== undefined) errs.push(`signals "${prev}" and "${label}" both use physical pin ${n}`);
        else physicalPins.set(n, label);
      }
    }
    if (s.gpioNumber !== undefined && (!isNonNeg(s.gpioNumber) || !Number.isInteger(s.gpioNumber))) {
      errs.push(`signals[${i}].gpioNumber must be a non-negative integer`);
    }
    if (!isStr(s.net)) errs.push(`signals[${i}].net must be a non-empty string`);
    if (typeof s.direction !== "string" || !VALID_DIRECTIONS.has(s.direction as SignalDirection)) {
      errs.push(`signals[${i}].direction must be one of ${[...VALID_DIRECTIONS].join(", ")}`);
    }
    if (s.polarity !== "active-high" && s.polarity !== "active-low") errs.push(`signals[${i}].polarity must be "active-high" or "active-low"`);
    if (!isFin(s.railVoltageV)) errs.push(`signals[${i}].railVoltageV must be a finite number`);
    if (s.minVoltageV !== undefined) {
      if (s.direction !== "adc" || !isFin(s.minVoltageV)) errs.push(`signals[${i}].minVoltageV must be a finite ADC voltage`);
      else if (isFin(s.railVoltageV) && s.minVoltageV > s.railVoltageV) errs.push(`signals[${i}].minVoltageV exceeds railVoltageV`);
    }
    if (s.maxCurrentMa !== undefined && !isNonNeg(s.maxCurrentMa)) errs.push(`signals[${i}].maxCurrentMa must be >= 0`);
    checkLogic(s, `signals[${i}]`, false);
    const analog = s.direction === "adc" || s.role === "adc";
    const hasLogic = (o: Record<string, unknown>) => ["driveMode", "vihMinV", "vilMaxV", "vohMinV", "volMaxV", "maxInputV", "outputMaxV"].some(k => o[k] !== undefined);
    if (analog && hasLogic(s)) errs.push(`signals[${i}]: digital levels require a digital pin`);
    const drivers = netDrivers.get(String(s.net)) ?? new Set<string>();
    netDrivers.set(String(s.net), drivers);
    function checkDriver(o: Record<string, unknown>, path: string) {
      if (!o.driveMode || !isStr(o.ref)) return;
      if (drivers.has(o.ref)) errs.push(`${path}: duplicate driver ${o.ref} on ${s.net}`);
      drivers.add(o.ref);
    }
    if (s.i2cFrequencyHz !== undefined && (!isPos(s.i2cFrequencyHz) || s.i2cFrequencyHz > 400_000)) {
      errs.push(`signals[${i}].i2cFrequencyHz must be in (0, 400000]`);
    }
    if (s.i2cCapacitancePf !== undefined && !isPos(s.i2cCapacitancePf)) errs.push(`signals[${i}].i2cCapacitancePf must be > 0`);
    if (s.i2cDevices !== undefined) {
      const key = `signals[${i}].i2cDevices`;
      if (!Array.isArray(s.i2cDevices)) errs.push(`${key} must be an array`);
      const refs = new Set<string>();
      checkObj(s.i2cDevices, key, (device, j) => {
        checkUnique(refs, device.ref, `${key}[${j}].ref`, true);
        checkDriver(device, `${key}[${j}]`);
        if (device.voltageV !== undefined && !isPos(device.voltageV)) errs.push(`${key}[${j}].voltageV must be > 0`);
        if (device.driveMode !== undefined && device.driveMode !== "open-drain" && device.driveMode !== "push-pull") {
          errs.push(`${key}[${j}].driveMode must be open-drain or push-pull`);
        }
      });
    }
    if (s.componentFacts !== undefined) {
      const key = `signals[${i}].componentFacts`;
      if (!Array.isArray(s.componentFacts)) errs.push(`${key} must be an array`);
      const refs = new Set<string>();
      checkObj(s.componentFacts, key, (fact, j) => {
        checkUnique(refs, fact.ref, `${key}[${j}].ref`, true);
        if (Array.isArray(s.connectedComponents) && !s.connectedComponents.includes(fact.ref)) errs.push(`${key}[${j}].ref is not connected`);
        const pins = fact.connectorPins;
        if (pins !== undefined && (!Array.isArray(pins) || !pins.length || new Set(pins).size !== pins.length
            || !pins.every(n => Number.isSafeInteger(n) && n > 0))) {
          errs.push(`${key}[${j}].connectorPins must list distinct positive pin numbers`);
        }
        checkLogic(fact, `${key}[${j}]`, true);
        if (analog && hasLogic(fact)) errs.push(`${key}[${j}]: digital levels require a digital pin`);
        if (isFin(fact.vohMinV) && fact.outputMaxV === undefined && isFin(s.railVoltageV) && fact.vohMinV > s.railVoltageV) {
          errs.push(`${key}[${j}].vohMinV exceeds railVoltageV. Give the driver's outputMaxV`);
        }
        checkDriver(fact, `${key}[${j}]`);
        checkFlags(fact, `${key}[${j}]`, "integratedDriver");
        if (fact.inductive !== undefined && typeof fact.inductive !== "boolean") errs.push(`${key}[${j}].inductive must be boolean`);
      });
    }
    if (s.terminators !== undefined) {
      const key = `signals[${i}].terminators`;
      if (!Array.isArray(s.terminators)) errs.push(`${key} must be an array`);
      const sigForBus = isStr(s.name) && isStr(s.net) && typeof s.direction === "string"
        ? (s as unknown as SignalBinding) : undefined;
      const isDiff = sigForBus ? (isCanSignal(sigForBus) || isRs485Signal(sigForBus)) : false;
      if (sigForBus && !isDiff) errs.push(`${key} requires a CAN or RS-485 signal`);
      const busKey = sigForBus && isDiff
        ? (isCanSignal(sigForBus) ? `can:${parseCanSignal(sigForBus).bus}` : `rs485:${parseRs485Signal(sigForBus).bus}`)
        : undefined;
      const seenBus = busKey ? (busTerminators.get(busKey) ?? new Map<string, number>()) : undefined;
      if (busKey && seenBus) busTerminators.set(busKey, seenBus);
      const refs = new Set<string>();
      checkObj(s.terminators, key, (term, j) => {
        checkUnique(refs, term.ref, `${key}[${j}].ref`, true);
        if (!isPos(term.ohms)) errs.push(`${key}[${j}].ohms must be > 0`);
        else if (seenBus && isStr(term.ref)) {
          const prev = seenBus.get(term.ref);
          if (prev !== undefined && Math.abs(prev - term.ohms) > 1e-6) {
            errs.push(`${key}[${j}]: terminator "${term.ref}" (${term.ohms} Ω) conflicts with ${prev} Ω on ${busKey!.split(":")[1]}`);
          } else seenBus.set(term.ref, term.ohms);
        }
      });
    }
    if (s.stuckAt !== undefined && s.stuckAt !== "high" && s.stuckAt !== "low") errs.push(`signals[${i}].stuckAt must be high or low`);
    if (s.pullOhms !== undefined && !isPos(s.pullOhms)) errs.push(`signals[${i}].pullOhms must be > 0`);
    if (!Array.isArray(s.connectedComponents) || !s.connectedComponents.every((x) => typeof x === "string")) {
      errs.push(`signals[${i}].connectedComponents must be an array of strings`);
    }
  });

  if (c.externalPorts !== undefined) {
    if (!Array.isArray(c.externalPorts)) errs.push("externalPorts must be an array");
    const names = new Set<string>();
    checkObj(c.externalPorts, "externalPorts", (p, i) => {
      checkUnique(names, p.name, `externalPorts[${i}].name`, true);
      if (p.kind !== "dc-input" && p.kind !== "fieldbus" && p.kind !== "sensor") errs.push(`externalPorts[${i}].kind must be dc-input, fieldbus or sensor`);
      for (const k of ["overcurrentProtected", "reversePolarityProtected", "esdProtected"]) {
        if (p[k] !== undefined && typeof p[k] !== "boolean") errs.push(`externalPorts[${i}].${k} must be boolean`);
      }
    });
  }

  function checkProtection(p: unknown, path: string) {
    if (p === undefined) return;
    if (Array.isArray(p) && p.length > 1) return checkObj(p, path, (d, i) => checkDevice(d, `${path}[${i}]`));
    if (!p || typeof p !== "object" || Array.isArray(p)) return errs.push(`${path} must be an object or a series of two or more`);
    checkDevice(p as Record<string, unknown>, path);
  }

  function checkDevice(rating: Record<string, unknown>, path: string) {
    if (!isStr(rating.kind) || !["fuse", "ptc", "breaker", "efuse"].includes(rating.kind)) {
      errs.push(`${path}.kind must be fuse, ptc, breaker or efuse`);
    }
    for (const k of ["holdMa", "tripMa", "voltageRatingV", "ampacityMa"]) {
      if (k === "ampacityMa" && rating[k] === undefined) continue;
      if (!isPos(rating[k])) errs.push(`${path}.${k} must be > 0`);
    }
    if (isPos(rating.holdMa) && isPos(rating.tripMa) && rating.tripMa < rating.holdMa) {
      errs.push(`${path}.tripMa must be >= holdMa`);
    }
  }

  function checkFeed(value: unknown, path: string, railV: unknown) {
    if (value === undefined) return;
    if (!value || typeof value !== "object" || Array.isArray(value)) return errs.push(`${path} must be an object`);
    const f = value as Record<string, unknown>;
    checkKeys(f, FEED_KEYS, path);
    if (railV === 0) errs.push(`${path} requires a nonzero rail`);
    if (!Array.isArray(f.pins) || f.pins.length !== 2 || !f.pins.every(isStr)) errs.push(`${path}.pins must be the load's two pins`);
    if (f.state !== undefined && (!Array.isArray(f.state) || !f.state.every(isStr))) errs.push(`${path}.state must list states`);
    for (const leg of ["supply", "return"] as const) {
      if (!Array.isArray(f[leg])) errs.push(`${path}.${leg} must be a list`);
      else checkObj(f[leg], `${path}.${leg}`, (s, i) => {
        const at = `${path}.${leg}[${i}]`, fuse = s.fuse !== undefined;
        checkKeys(s, fuse ? FEED_FUSE_KEYS : FEED_WIRE_KEYS, at);
        if (!isStr(fuse ? s.fuse : s.wire)) errs.push(`${at} must name a wire or a fuse`);
        for (const k of ["awg", "mm2", "holdMa", "tripMa", "voltageRatingV"]) if (s[k] !== undefined && !isPos(s[k])) errs.push(`${at}.${k} must be > 0`);
        for (const k of ["insulationC", "ambientC"]) if (s[k] !== undefined && !isFin(s[k])) errs.push(`${at}.${k} must be a temperature in °C`);
        if (s.currentMa !== undefined && !isNonNeg(s.currentMa)) errs.push(`${at}.currentMa must be >= 0`);
        if (s.unnamed !== undefined && (!Array.isArray(s.unnamed) || !s.unnamed.every(isStr))) errs.push(`${at}.unnamed must list loads by their pins`);
        if (fuse) return;
        if (!isNonNeg(s.lengthMm)) errs.push(`${at}.lengthMm must be >= 0`);
        if (!(Number.isSafeInteger(s.bundled) && (s.bundled as number) >= 1)) errs.push(`${at}.bundled must be a whole number >= 1`);
      });
    }
  }

  function checkReversePolarity(value: unknown, path: string) {
    if (!value || typeof value !== "object" || Array.isArray(value)) return errs.push(`${path} must be an object`);
    const d = value as Record<string, unknown>;
    if (d.kind !== "schottky" && d.kind !== "p-fet" && d.kind !== "ideal-diode") {
      return errs.push(`${path}.kind must be schottky, p-fet or ideal-diode`);
    }
    const fields = ["reverseVoltageV", "maxCurrentMa", "maxPowerW", d.kind === "schottky" ? "forwardVoltageV" : "rdsOnOhms"];
    if (d.kind === "p-fet") fields.push("vgsMaxV");
    for (const k of fields) if (!isPos(d[k])) errs.push(`${path}.${k} must be > 0`);
    if (d.kind === "p-fet" && d.gateClampV !== undefined && !isPos(d.gateClampV)) errs.push(`${path}.gateClampV must be > 0`);
    for (const k of ["forwardVoltageV", "rdsOnOhms", "vgsMaxV", "gateClampV"]) {
      if (k === "gateClampV" && d.kind === "p-fet") continue;
      if (!fields.includes(k) && d[k] !== undefined) errs.push(`${path}.${k} does not apply to ${d.kind}`);
    }
  }

  /** Keys in `misplaced` get their own message elsewhere. */
  function checkKeys(o: Record<string, unknown>, allowed: readonly string[], path: string, misplaced: readonly string[] = []) {
    for (const k of Object.keys(o)) {
      if (!allowed.includes(k) && !misplaced.includes(k)) errs.push(`${path}: unknown field '${k}' (${unknownKeyHint(k, allowed)})`);
    }
  }

  function checkFlyback(load: Record<string, unknown>, path: string) {
    if (load.inductive !== undefined && typeof load.inductive !== "boolean") errs.push(`${path}.inductive must be boolean`);
    const d = load.flyback;
    if (d === undefined) return;
    if (load.inductive !== true || load.switch === undefined) errs.push(`${path}.flyback requires an inductive load with a switch`);
    if (d === "integrated") return;
    if (!d || typeof d !== "object" || Array.isArray(d)) return errs.push(`${path}.flyback must be a diode object or "integrated"`);
    const diode = d as Record<string, unknown>;
    for (const k of ["reverseVoltageV", "forwardCurrentMa"]) {
      if (!isPos(diode[k])) errs.push(`${path}.flyback.${k} must be > 0`);
    }
    checkKeys(diode, FLYBACK_KEYS, `${path}.flyback`);
    if (diode.cathode !== undefined && diode.cathode !== "positive" && diode.cathode !== "negative") {
      errs.push(`${path}.flyback.cathode must be positive or negative`);
    }
    if (diode.diode === undefined) return;
    const b = diode.diode as Record<string, unknown>;
    if (!b || typeof b !== "object" || Array.isArray(b)) return errs.push(`${path}.flyback.diode must be an object`);
    checkKeys(b, DIODE_KEYS, `${path}.flyback.diode`);
    for (const k of ["ref", "anodeNet", "cathodeNet"]) if (!isStr(b[k])) errs.push(`${path}.flyback.diode.${k} must be a non-empty string`);
    if (b.cathode !== "positive" && b.cathode !== "negative") errs.push(`${path}.flyback.diode.cathode must be positive or negative`);
    if (b.stamp !== undefined && (typeof b.stamp !== "string" || !/^[0-9a-f]{64}$/.test(b.stamp))) errs.push(`${path}.flyback.diode.stamp must be the SHA-256 digest extraction writes`);
  }

  const railNames = new Set<string>();
  checkObj(c.rails, "rails", (r, i) => {
    checkFlags(r, `rails[${i}]`, "external");
    checkKeys(r, RAIL_KEYS, `rails[${i}]`, ["inductive", "flyback", "vdsMaxV", "wire"]);
    if (r.wire !== undefined) errs.push(`rails[${i}].wire: ${WIRE_MOVED}`);
    checkUnique(railNames, r.name, `rails[${i}].name`, true);
    if (!isFin(r.voltageV)) errs.push(`rails[${i}].voltageV must be a finite number`);
    for (const f of ["maxCurrentMa", "maxPowerW", "maxRegenVoltageV", "busDumpResistanceOhms"] as const) {
      if (r[f] !== undefined && !isPos(r[f])) errs.push(`rails[${i}].${f} must be > 0`);
    }
    if (r.maxPowerW !== undefined && (r.regulator as Regulator | undefined)?.kind !== "ldo") {
      errs.push(`rails[${i}].maxPowerW requires an LDO regulator`);
    }
    if (r.supplyMode !== undefined && r.supplyMode !== "regenerative" && r.supplyMode !== "blocking") errs.push(`rails[${i}].supplyMode must be "regenerative" or "blocking"`);
    const diode = (r.reversePolarity as ReversePolarityProtection | undefined)?.kind;
    if (r.supplyMode === "regenerative" && (diode === "schottky" || diode === "ideal-diode")) errs.push(`rails[${i}].supplyMode cannot be regenerative: its series ${diode} passes no current back`);
    if (r.internalResistanceOhms !== undefined && !isNonNeg(r.internalResistanceOhms)) errs.push(`rails[${i}].internalResistanceOhms must be >= 0`);
    if (r.minHeadroomPct !== undefined && (!isNonNeg(r.minHeadroomPct) || r.minHeadroomPct > 100)) errs.push(`rails[${i}].minHeadroomPct must be in [0, 100]`);
    if (r.regulator !== undefined) {
      const reg = r.regulator as Record<string, unknown>;
      const path = `rails[${i}].regulator`;
      if (!reg || typeof reg !== "object" || Array.isArray(reg)) errs.push(`${path} must be an object`);
      else {
        if (!isStr(reg.inputRail)) errs.push(`${path}.inputRail must name a rail`);
        if (reg.kind === "ldo") {
          if (reg.efficiency !== undefined) errs.push(`${path}: LDO uses pass-through current, omit efficiency`);
        } else if (reg.kind === "buck" || reg.kind === "boost") {
          if (!isPos(reg.efficiency) || reg.efficiency > 1) errs.push(`${path}.efficiency must be in (0, 1]`);
        } else errs.push(`${path}.kind must be buck, boost or ldo`);
      }
    }
    if (r.inductive !== undefined || r.flyback !== undefined) errs.push(`rails[${i}]: put inductive and flyback on the load`);
    if (r.vdsMaxV !== undefined) errs.push(`rails[${i}].vdsMaxV belongs on the switch`);
    if (r.reversePolarity !== undefined) {
      if (r.voltageV === 0) errs.push(`rails[${i}].reversePolarity requires a nonzero rail`);
      checkReversePolarity(r.reversePolarity, `rails[${i}].reversePolarity`);
    }
    checkProtection(r.protection, `rails[${i}].protection`);
    if (r.protection !== undefined && r.voltageV === 0) errs.push(`rails[${i}].protection requires a nonzero rail`);
    if (r.loads !== undefined && !Array.isArray(r.loads)) errs.push(`rails[${i}].loads must be an array`);
    checkObj(r.loads, `rails[${i}].loads`, (ld, j) => {
      const path = `rails[${i}].loads[${j}]`;
      checkKeys(ld, LOAD_KEYS, path, ["reversePolarity", "vdsMaxV", "wire"]);
      if (ld.wire !== undefined) errs.push(`${path}.wire: ${WIRE_MOVED}`);
      if (!isStr(ld.name)) errs.push(`${path}.name must be a non-empty string`);
      if (!isNonNeg(ld.currentMa)) errs.push(`${path}.currentMa must be >= 0`);
      if ((ld.switch !== undefined || ld.protection !== undefined) && r.voltageV === 0) errs.push(`${path} requires a nonzero rail`);
      checkProtection(ld.protection, `${path}.protection`);
      checkFeed(ld.feed, `${path}.feed`, r.voltageV);
      if (ld.maxDropPct !== undefined && (!isPos(ld.maxDropPct) || ld.maxDropPct > 100)) errs.push(`${path}.maxDropPct must be in (0, 100]`);
      if (ld.reversePolarity !== undefined) errs.push(`${path}.reversePolarity belongs on the rail`);
      checkFlyback(ld, path);
      if (ld.vdsMaxV !== undefined) errs.push(`${path}.vdsMaxV belongs on the switch`);
      if (ld.switch === undefined) return;
      const sw = ld.switch as Record<string, unknown>;
      if (!sw || typeof sw !== "object" || Array.isArray(sw)) errs.push(`${path}.switch must be an object`);
      else {
        checkKeys(sw, SWITCH_KEYS, `${path}.switch`, ["inductive", "flyback"]);
        if (sw.inductive !== undefined || sw.flyback !== undefined) errs.push(`${path}.switch: put inductive and flyback on the load`);
        if (sw.vdsMaxV !== undefined && !isPos(sw.vdsMaxV)) errs.push(`${path}.switch.vdsMaxV must be > 0`);
        if (sw.gateDriveV !== "mcu" && !isNonNeg(sw.gateDriveV)) errs.push(`${path}.switch.gateDriveV must be >= 0 or mcu`);
        if (sw.gateDriveV === "mcu" && r.isolated) errs.push(`${path}.switch.gateDriveV cannot be mcu on an isolated rail. Give the isolated driver's gate-source voltage`);
        for (const k of ["vgsOnV", "rdsOnOhms", "maxPowerW"]) {
          if (!isPos(sw[k])) errs.push(`${path}.switch.${k} must be > 0`);
        }
        // Either alone leaves the source terminal, and so the gate-source voltage, unknown.
        if ((sw.topology === undefined) !== (sw.channel === undefined)) errs.push(`${path}.switch: declare topology and channel together`);
        if (sw.topology !== undefined && sw.topology !== "low-side" && sw.topology !== "high-side") errs.push(`${path}.switch.topology must be low-side or high-side`);
        if (sw.channel !== undefined && sw.channel !== "n-ch" && sw.channel !== "p-ch") errs.push(`${path}.switch.channel must be n-ch or p-ch`);
        if (sw.vgsMaxV !== undefined && !isPos(sw.vgsMaxV)) errs.push(`${path}.switch.vgsMaxV must be > 0`);
        else if (isPos(sw.vgsMaxV) && isPos(sw.vgsOnV) && sw.vgsMaxV < sw.vgsOnV) errs.push(`${path}.switch.vgsMaxV is below vgsOnV`);
      }
    });
  });

  const actNames = new Set<string>();
  checkObj(c.signals, "signals", (s, i) => {
    if (s.supplyRail === undefined) return;
    const rail = Array.isArray(c.rails) ? (c.rails as PowerRail[]).find(r => r?.name === s.supplyRail) : undefined;
    if (!rail) errs.push(`signals[${i}].supplyRail must name a declared rail`);
    else if (isFin(s.railVoltageV) && !atVoltage(rail, s.railVoltageV)) errs.push(`signals[${i}].supplyRail ${rail.name} is ${rail.voltageV} V, not the signal's ${s.railVoltageV} V`);
  });
  checkObj(c.actuators, "actuators", (a, i) => {
    checkUnique(actNames, a.name, `actuators[${i}].name`);
    if (a.kind !== undefined && a.kind !== "dc-motor" && a.kind !== "stepper" && a.kind !== "servo") errs.push(`actuators[${i}].kind must be "dc-motor", "stepper" or "servo"`);
    if (a.units !== "mm" && a.units !== "deg") errs.push(`actuators[${i}].units must be "mm" or "deg"`);
    if (a.driveSignals !== undefined && (!a.driveSignals || typeof a.driveSignals !== "object" || Array.isArray(a.driveSignals))) {
      errs.push(`actuators[${i}].driveSignals must be an object`);
    } else {
      for (const [k, v] of Object.entries(a.driveSignals ?? {})) {
        if (v !== undefined && !isStr(v)) errs.push(`actuators[${i}].driveSignals.${k} must be a non-empty string`);
      }
    }
    for (const f of ["unitsPerRev", "gearRatio", "ratedVoltageV"] as const) {
      if (!isPos(a[f])) errs.push(`actuators[${i}].${f} must be > 0`);
    }
    if (a.supplyRail !== undefined && (!isStr(a.supplyRail) || !railNames.has(a.supplyRail))) errs.push(`actuators[${i}].supplyRail must name a declared rail`);
    for (const [min, max] of [["motorMinVoltageV", "motorMaxVoltageV"], ["driverMinVoltageV", "driverMaxVoltageV"]]) {
      for (const k of [min, max]) {
        if (a[k] !== undefined && !isFin(a[k])) errs.push(`actuators[${i}].${k} must be a finite voltage`);
      }
      if (isFin(a[min]) && isFin(a[max]) && a[min] > a[max]) errs.push(`actuators[${i}].${min} exceeds ${max}`);
    }
    if (a.directionSign !== 1 && a.directionSign !== -1) errs.push(`actuators[${i}].directionSign must be 1 or -1`);
    if (!isFin(a.travelMin) || !isFin(a.travelMax) || a.travelMax <= a.travelMin) errs.push(`actuators[${i}]: travelMax must be > travelMin`);
    if (a.hardStopMin !== undefined && !isFin(a.hardStopMin)) errs.push(`actuators[${i}].hardStopMin must be a finite number`);
    if (a.hardStopMax !== undefined && !isFin(a.hardStopMax)) errs.push(`actuators[${i}].hardStopMax must be a finite number`);
    if (isFin(a.hardStopMin) && isFin(a.hardStopMax) && a.hardStopMax <= a.hardStopMin) errs.push(`actuators[${i}]: hardStopMax must be > hardStopMin`);
    if (a.initialPosition !== undefined && !isFin(a.initialPosition)) errs.push(`actuators[${i}].initialPosition must be a finite number`);
    if ((a.kind === undefined || a.kind === "dc-motor" || a.windingResistanceOhms !== undefined) && !isPos(a.windingResistanceOhms)) {
      errs.push(`actuators[${i}].windingResistanceOhms must be > 0`);
    }
    for (const f of ["supplyCurrentMa", "driverMaxCurrentMa", "currentLimitMa", "noLoadRpm", "stallTorqueNm", "holdingTorqueNm", "continuousTorqueNm", "stallCurrentMa", "continuousCurrentMa", "stepsPerRev", "microsteps", "maxRpm", "rotorInertiaKgM2", "windingInductanceMh", "servoKp", "servoMinPulseUs", "servoMaxPulseUs", "servoPwmFreqHz"] as const) {
      if (a[f] !== undefined && !isPos(a[f])) errs.push(`actuators[${i}].${f} must be > 0`);
    }
    if (isPos(a.servoMinPulseUs) && isPos(a.servoMaxPulseUs) && a.servoMaxPulseUs <= a.servoMinPulseUs) {
      errs.push(`actuators[${i}]: servoMaxPulseUs must be > servoMinPulseUs`);
    }
    for (const f of ["loadTorqueNm", "viscousDampingNmPerRadS", "brakeTorqueNm", "detentTorqueNm", "servoKd", "servoDeadbandUnits"] as const) {
      if (a[f] !== undefined && !isNonNeg(a[f])) errs.push(`actuators[${i}].${f} must be >= 0`);
    }
    if (a.externalLoadTorqueNm !== undefined && !isFin(a.externalLoadTorqueNm)) errs.push(`actuators[${i}].externalLoadTorqueNm must be a finite number`);
    if (a.pwmMode !== undefined && a.pwmMode !== "sign-magnitude" && a.pwmMode !== "locked-antiphase") errs.push(`actuators[${i}].pwmMode must be "sign-magnitude" or "locked-antiphase"`);
  });

  const esNames = new Set<string>();
  checkObj(c.endstops, "endstops", (e, i) => {
    checkUnique(esNames, e.name, `endstops[${i}].name`);
    if (!isStr(e.actuator)) errs.push(`endstops[${i}].actuator must be a non-empty string`);
    if (!isStr(e.signal)) errs.push(`endstops[${i}].signal must be a non-empty string`);
    if (!isStr(e.pcbSwitch)) errs.push(`endstops[${i}].pcbSwitch must be a non-empty string`);
    if (!isFin(e.position)) errs.push(`endstops[${i}].position must be a finite number`);
    if (!isNonNeg(e.hysteresis)) errs.push(`endstops[${i}].hysteresis must be >= 0`);
    if (typeof e.normallyClosed !== "boolean") errs.push(`endstops[${i}].normallyClosed must be a boolean`);
    if (e.triggerDirection !== "min" && e.triggerDirection !== "max") errs.push(`endstops[${i}].triggerDirection must be "min" or "max"`);
  });

  checkObj(c.indicators, "indicators", (ind, i) => {
    if (!isStr(ind.name)) errs.push(`indicators[${i}].name must be a non-empty string`);
    if (!isStr(ind.signal)) errs.push(`indicators[${i}].signal must be a non-empty string`);
    if (!isStr(ind.pcbComponent)) errs.push(`indicators[${i}].pcbComponent must be a non-empty string`);
  });

  if (errs.length) throw new Error(`Invalid hardware.json: ${errs.join("; ")}`);

  // A power budget can include an actuator before it has any drive pins.
  const input = c as unknown as HardwareContractInput;
  const typed = { ...input, actuators: input.actuators.map(a => a.driveSignals ? a : { ...a, driveSignals: {} }) };
  checkMotion(typed, errs, catalog);
  supplyOrder(typed.rails);
  const volts = new Map(typed.rails.map(r => [r.name, r.voltageV]));
  for (const r of typed.rails) {
    if (!r.regulator) continue;
    const vin = volts.get(r.regulator.inputRail)!, out = Math.abs(r.voltageV), inp = Math.abs(vin);
    // Linear pass elements only drop voltage; switchers may invert, so compare magnitudes.
    const ok = r.regulator.kind === "ldo" ? Math.sign(vin) === Math.sign(r.voltageV) && out < inp
      : r.regulator.kind === "buck" ? out <= inp : out >= inp;
    if (!ok) errs.push(`rails ${r.name}: a ${r.regulator.kind} cannot make ${r.voltageV} V from ${r.regulator.inputRail} at ${vin} V`);
  }
  if (errs.length) throw new Error(`Invalid hardware.json: ${errs.join("; ")}`);
  const expectedHash = computeContractHash(typed);
  if (typeof c.contractHash === "string" && c.contractHash && c.contractHash !== expectedHash) {
    throw new Error(`Invalid hardware.json: contractHash mismatch (stored ${c.contractHash.slice(0, 12)}, computed ${expectedHash.slice(0, 12)})`);
  }
  return finalizeContract(typed);
}

/** Visit each regulator output before its input, even on shared or cascaded supplies. */
export function supplyOrder(rails: PowerRail[]): PowerRail[] {
  const byName = new Map(rails.map(r => [r.name, r]));
  const done = new Set<PowerRail>();
  const order: PowerRail[] = [];
  for (const start of rails) {
    const path = new Set<PowerRail>();
    let r = start;
    while (!done.has(r)) {
      if (path.has(r)) throw new Error(`Invalid hardware.json: regulator cycle at ${r.name}`);
      path.add(r);
      if (!r.regulator) break;
      const input = byName.get(r.regulator.inputRail);
      if (!input || !input.voltageV || !r.voltageV) throw new Error(`Invalid hardware.json: regulator ${r.name} from ${r.regulator.inputRail} requires two declared nonzero rails`);
      r = input;
    }
    for (const item of [...path].reverse()) {
      done.add(item);
      order.push(item);
    }
  }
  return order.reverse();
}
