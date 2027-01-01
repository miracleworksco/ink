// Ink (.ink) mechanical contract extractor: reads (def hw-contract (data ...)),
// (turn ...)/(slide ...) joints with (limits ...) and (effort-limits ...),
// and endstop frames/instances into InkMechanics.

import { delimiter, dirname, resolve } from "node:path";
import { resolveRoot, scope } from "@electronics/scope.ts";
import { unknownKeyHint } from "../schema.ts";
import type { ActuatorSpec, BoardTarget, EndstopSpec, IndicatorSpec, LogicLevels, ComponentFacts, ExternalPort, LoadSwitch, OvercurrentProtection, PowerRail, PowerRailLoad, ProtectionChain, SignalDirection, SignalRole } from "../schema.ts";
import { atomText, head, loadModuleEnv, numIn, parseBool, parseSexprs, props, type ModuleEnv, type Quantity, type SExpr } from "./sexpr.ts";
import { readModel, resolveModel } from "./model.ts";
import { readFeeds, type Bound } from "./wiring.ts";

export { parseSexprs, type SExpr };

export interface ExtractInkOptions {
  /** Path to the .ink file (used to resolve relative (import "...") statements). */
  filePath?: string;
  /** Base directory for relative imports when filePath is not given. */
  baseDir?: string;
  /** Extra module search directories (INK_PATH is always searched after baseDir). */
  searchPaths?: string[];
  /** Project root boundary for scoping relative/absolute imports. */
  root?: string;
}

export interface SignalOverride extends LogicLevels {
  name: string;
  mcuPin?: string;
  direction?: SignalDirection;
  polarity?: "active-high" | "active-low";
  role?: SignalRole;
  maxCurrentMa?: number;
  supplyRail?: string;
  voltageV?: number;
  minVoltageV?: number;
  componentFacts?: ComponentFacts[];
  pull?: "up" | "down" | "none";
  pullOhms?: number;
  i2cFrequencyHz?: number;
  i2cCapacitancePf?: number;
  terminators?: { ref: string; ohms: number }[];
  terminationNone?: boolean;
  notes?: string;
}

export interface JointInfo {
  name: string;
  kind: "turn" | "slide";
  axis?: string;
  def?: string;
  limits?: [number, number];
  effortLimits?: [number, number];
}

export interface ActuatorDraft extends Partial<Omit<ActuatorSpec, "driveSignals">> {
  name: string;
  slideJointName?: string;
  driveSignals?: ActuatorSpec["driveSignals"];
}

export interface EndstopDraft extends Partial<EndstopSpec> {
  name: string;
  frameName?: string;
  instanceName?: string;
  frameOffset?: number;
  /** True when declared with (connector ...) / (pcb-connector ...). */
  isConnector?: boolean;
}

export interface InkMechanics {
  name?: string;
  board?: Partial<BoardTarget>;
  rails: PowerRail[];
  /** Loads whose current and wiring the model says. */
  bound: Bound[];
  externalPorts?: ExternalPort[];
  signals: SignalOverride[];
  actuators: ActuatorDraft[];
  endstops: EndstopDraft[];
  indicators: Partial<IndicatorSpec>[];
  joints: JointInfo[];
}

const ACTUATOR_FIELDS: [string, keyof ActuatorSpec, Quantity][] = [
  ["units-per-rev", "unitsPerRev", "length"],
  ["gear-ratio", "gearRatio", "ratio"],
  ["travel-min", "travelMin", "length"],
  ["travel-max", "travelMax", "length"],
  ["hard-stop-min", "hardStopMin", "length"],
  ["hard-stop-max", "hardStopMax", "length"],
  ["rated-voltage", "ratedVoltageV", "voltage"],
  ["supply-current", "supplyCurrentMa", "current"],
  ["driver-min-voltage", "driverMinVoltageV", "voltage"],
  ["driver-max-voltage", "driverMaxVoltageV", "voltage"],
  ["motor-min-voltage", "motorMinVoltageV", "voltage"],
  ["motor-max-voltage", "motorMaxVoltageV", "voltage"],
  ["driver-max-current", "driverMaxCurrentMa", "current"],
  ["current-limit", "currentLimitMa", "current"],
  ["winding-resistance", "windingResistanceOhms", "resistance"],
  ["no-load-rpm", "noLoadRpm", "speed"],
  ["no-load-speed", "noLoadRpm", "speed"],
  ["max-rpm", "maxRpm", "speed"],
  ["max-speed", "maxRpm", "speed"],
  ["steps-per-rev", "stepsPerRev", "ratio"],
  ["microsteps", "microsteps", "ratio"],
  ["stall-torque", "stallTorqueNm", "torque"],
  ["holding-torque", "holdingTorqueNm", "torque"],
  ["continuous-torque", "continuousTorqueNm", "torque"],
  ["stall-current", "stallCurrentMa", "current"],
  ["continuous-current", "continuousCurrentMa", "current"],
  ["rated-current", "continuousCurrentMa", "current"],
  ["run-current", "continuousCurrentMa", "current"],
  ["load-torque", "loadTorqueNm", "torque"],
  ["external-load-torque", "externalLoadTorqueNm", "torque"],
  ["viscous-damping", "viscousDampingNmPerRadS", "ratio"],
  ["rotor-inertia", "rotorInertiaKgM2", "ratio"],
  ["brake-torque", "brakeTorqueNm", "torque"],
  ["winding-inductance", "windingInductanceMh", "ratio"],
  ["detent-torque", "detentTorqueNm", "torque"],
  ["servo-kp", "servoKp", "ratio"],
  ["servo-kd", "servoKd", "ratio"],
  ["servo-min-pulse-us", "servoMinPulseUs", "ratio"],
  ["servo-max-pulse-us", "servoMaxPulseUs", "ratio"],
  ["servo-pwm-freq-hz", "servoPwmFreqHz", "ratio"],
  ["servo-deadband", "servoDeadbandUnits", "length"],
  ["initial-position", "initialPosition", "length"],
];

function parseActuator(items: SExpr[], defs: ModuleEnv): ActuatorDraft {
  const name = atomText(items[0]);
  if (!name) throw new Error("(actuator NAME ...): missing name");
  known(items.slice(1), ACTUATOR_CLAUSES, `actuator ${name}`);
  const p = props(items.slice(1));
  const a: ActuatorDraft = { name };
  const units = atomText(p.get("units")?.[0]);
  if (units === "mm" || units === "deg") a.units = units;
  else if (units) throw new Error(`actuator ${name}: units must be mm or deg, got ${units}`);
  const lenQ = (): Quantity => (a.units === "deg" ? "angle" : "length");
  const kind = atomText(p.get("kind")?.[0]);
  if (kind) {
    if (kind !== "dc-motor" && kind !== "stepper" && kind !== "servo") throw new Error(`actuator ${name}: kind must be dc-motor, stepper or servo`);
    a.kind = kind;
  }
  for (const [key, field] of [["joint", "jointName"], ["slide-joint", "slideJointName"], ["pcb-component", "pcbComponent"], ["pcb-pos-pin", "pcbPosPin"], ["pcb-neg-pin", "pcbNegPin"]] as const) {
    const v = atomText(p.get(key)?.[0]);
    if (v) a[field] = v;
  }
  for (const [key, field, q0] of ACTUATOR_FIELDS) {
    const v = p.get(key);
    if (v) (a as any)[field] = numIn(v[0], q0 === "length" ? lenQ() : q0, `actuator ${name} ${key}`, defs);
  }
  if (p.has("supply-rail")) {
    a.supplyRail = atomText(p.get("supply-rail")?.[0]);
    if (!a.supplyRail) throw new Error(`actuator ${name}: supply-rail requires a name`);
  }
  const travel = p.get("travel");
  if (travel) { a.travelMin = numIn(travel[0], lenQ(), `actuator ${name} travel`, defs); a.travelMax = numIn(travel[1], lenQ(), `actuator ${name} travel`, defs); }
  const hs = p.get("hard-stops");
  if (hs) { a.hardStopMin = numIn(hs[0], lenQ(), `actuator ${name} hard-stops`, defs); a.hardStopMax = numIn(hs[1], lenQ(), `actuator ${name} hard-stops`, defs); }
  const ds = p.get("direction-sign");
  if (ds) {
    const v = numIn(ds[0], "ratio", `actuator ${name} direction-sign`, defs);
    if (v !== 1 && v !== -1) throw new Error(`actuator ${name}: direction-sign must be 1 or -1`);
    a.directionSign = v;
  }
  const pm = atomText(p.get("pwm-mode")?.[0]);
  if (pm) {
    if (pm !== "sign-magnitude" && pm !== "locked-antiphase") throw new Error(`actuator ${name}: pwm-mode must be sign-magnitude or locked-antiphase`);
    a.pwmMode = pm;
  }
  const drive: ActuatorSpec["driveSignals"] = {};
  known(p.get("drive") ?? [], DRIVE_CLAUSES, `actuator ${name} drive`);
  const driveProps = props(p.get("drive") ?? []);
  for (const k of ["forward", "reverse", "pwm", "enable", "step", "dir"] as const) {
    const args = driveProps.get(k) ?? p.get(k);
    if (!args) continue;
    const v = atomText(args[0]);
    if (!v || args.length !== 1) throw new Error(`actuator ${name}: expected (${k} SIGNAL)`);
    drive[k] = v;
  }
  if (Object.keys(drive).length) a.driveSignals = drive;
  return a;
}

function parseEndstop(items: SExpr[], defs: ModuleEnv): EndstopDraft {
  const name = atomText(items[0]);
  if (!name) throw new Error("(endstop NAME ...): missing name");
  known(items.slice(1), ENDSTOP_CLAUSES, `endstop ${name}`);
  const p = props(items.slice(1));
  const e: EndstopDraft = { name };
  const s = (k: string) => atomText(p.get(k)?.[0]);
  if (s("actuator")) e.actuator = s("actuator");
  if (p.has("signal")) {
    e.signal = s("signal");
    if (!e.signal || p.get("signal")!.length !== 1) throw new Error(`endstop ${name}: expected (signal NAME)`);
  }
  const swRef = s("switch") ?? s("pcb-switch"), connRef = s("connector") ?? s("pcb-connector");
  if (swRef && connRef && swRef !== connRef) throw new Error(`endstop ${name}: cannot specify both switch ${swRef} and connector ${connRef}`);
  if (connRef) { e.pcbSwitch = connRef; e.isConnector = true; }
  else if (swRef) e.pcbSwitch = swRef;
  if (s("frame")) e.frameName = s("frame");
  if (s("instance")) e.instanceName = s("instance");
  if (p.get("frame-offset")) e.frameOffset = numIn(p.get("frame-offset")![0], "length", `endstop ${name} frame-offset`, defs);
  if (p.get("position")) {
    const x = p.get("position")![0];
    e.position = numIn(x, x?.t === "num" && /deg|rad|rev/.test(x.unit) ? "angle" : "length", `endstop ${name} position`, defs);
  }
  if (p.get("hysteresis")) {
    const x = p.get("hysteresis")![0];
    e.hysteresis = numIn(x, x?.t === "num" && /deg|rad/.test(x.unit) ? "angle" : "length", `endstop ${name} hysteresis`, defs);
  }
  const trig = s("trigger") ?? s("trigger-direction");
  if (trig) {
    if (trig !== "max" && trig !== "min") throw new Error(`endstop ${name}: trigger must be min or max`);
    e.triggerDirection = trig;
  }
  const nc = p.get("normally-closed") ?? p.get("nc");
  if (nc) e.normallyClosed = parseBool(nc[0], `endstop ${name} normally-closed`);
  return e;
}

const VALID_SIGNAL_DIRECTIONS = new Set<SignalDirection>(["input", "output", "bidirectional", "pwm", "adc", "i2c", "spi", "uart", "can", "rs485", "step-dir"]);
const VALID_SIGNAL_ROLES = new Set<SignalRole>(["motor-fwd", "motor-rev", "motor-pwm", "motor-en", "motor-step", "motor-dir", "endstop", "button", "led", "sensor", "bus", "gpio"]);
const VALID_PULLS = new Set(["up", "down", "none"]);

// props() keeps the last of repeated keys. A second switch must not leave
// the first unchecked.
function single(items: SExpr[], key: string, at: string) {
  if (items.filter(it => head(it) === key).length > 1) {
    throw new Error(`${at}: more than one (${key} ...) declared, but only one can be checked`);
  }
}

/** A clause nothing reads would silently turn a check off: `(inductve true)`
 * would leave a winding without its flyback check. Reject it by name. */
function known(items: SExpr[], allowed: readonly string[], at: string) {
  for (const it of items) {
    const key = head(it);
    if (it.t !== "list" || !key) throw new Error(`${at}: unexpected ${atomText(it) ?? "value"}; expected (KEY VALUE ...) clauses`);
    if (!allowed.includes(key)) throw new Error(`${at}: unknown clause '${key}' (${unknownKeyHint(key, allowed)})`);
  }
}

const SIGNAL_LEVELS = ["drive-mode", "vih-min", "vil-max", "voh-min", "vol-max", "max-input", "output-max"];
const SIGNAL_CLAUSES = [...SIGNAL_LEVELS, "pin", "polarity", "direction", "role", "i2c-frequency", "i2c-capacitance", "pull",
  "max-current", "supply-rail", "voltage", "min-voltage", "termination", "terminator", "component", "notes"];
const COMPONENT_CLAUSES = [...SIGNAL_LEVELS, "integrated-driver", "isolated", "inductive", "terminator", "termination"];
const DRIVE_CLAUSES = ["forward", "reverse", "pwm", "enable", "step", "dir"];
const ACTUATOR_CLAUSES = ["units", "kind", "joint", "slide-joint", "pcb-component", "pcb-pos-pin", "pcb-neg-pin", "supply-rail", "travel",
  "hard-stops", "direction-sign", "pwm-mode", "drive", ...DRIVE_CLAUSES, ...ACTUATOR_FIELDS.map(f => f[0])];
const ENDSTOP_CLAUSES = ["actuator", "signal", "switch", "pcb-switch", "connector", "pcb-connector", "frame", "instance", "frame-offset",
  "position", "hysteresis", "trigger", "trigger-direction", "normally-closed", "nc"];
const BOARD_CLAUSES = ["id", "board-id", "mcu", "mcu-ref", "header", "logic-voltage", "ecosystem"];
const PORT_CLAUSES = ["overcurrent-protected", "reverse-polarity-protected", "esd-protected"];
const RAIL_CLAUSES = ["external", "isolated", "common-ground", "regulator", "supply-mode", "max-current", "max-power-w", "min-headroom-pct",
  "internal-resistance", "max-regen-voltage", "bus-dump-resistance", "reverse-polarity", "protection", "load"];
const LOAD_CLAUSES = ["pins", "state", "max-drop", "inductive", "flyback", "protection", "switch"];
const WIRE_MOVED = "wiring is not typed here any more. Wire the load in the model and name its pins: (load NAME (pins PATH/PORT/+ PATH/PORT/-))";
const INDICATOR_CLAUSES = ["signal", "component", "pcb-component", "color"];
const CONTRACT_FORMS = ["data", "name", "board", "external-port", "rail", "signal", "actuator", "endstop", "indicator"];

function signalProps(items: SExpr[], at: string, target: SignalOverride | ComponentFacts, defs: ModuleEnv) {
  const p = props(items);
  for (const [key, args] of p) {
    if (!("name" in target) && (key === "terminator" || key === "termination")) {
      throw new Error(`${at}: put (${key} ...) on the signal`);
    }
    if ((key === "component" || key === "terminator") && "name" in target) continue;
    single(items, key, at);
    if (key === "pull" && args.length === 2) continue;
    if (args.length !== 1) throw new Error(`${at}: expected (${key} VALUE)`);
  }
  if (p.has("drive-mode")) {
    const mode = atomText(p.get("drive-mode")![0]);
    if (mode !== "open-drain" && mode !== "push-pull") throw new Error(`${at}: drive-mode must be open-drain or push-pull`);
    target.driveMode = mode;
  }
  for (const [key, field] of [["vih-min", "vihMinV"], ["vil-max", "vilMaxV"], ["voh-min", "vohMinV"], ["vol-max", "volMaxV"],
    ["max-input", "maxInputV"], ["output-max", "outputMaxV"]] as const) {
    const args = p.get(key);
    if (!args) continue;
    const value = numIn(args[0], "voltage", `${at} ${key}`, defs);
    if (field === "maxInputV" || field === "outputMaxV") {
      if (!("ref" in target)) throw new Error(`${at}: put (${key} ...) inside a component`);
      target[field] = value;
    } else target[field] = value;
  }
  return p;
}

function parseProtection(args: SExpr[], at: string, defs: ModuleEnv): OvercurrentProtection {
  const kind = atomText(args[0]);
  if ((kind !== "fuse" && kind !== "ptc" && kind !== "breaker" && kind !== "efuse") || args.length < 4 || args.length > 5) {
    throw new Error(`${at}: expected (protection fuse|ptc|breaker|efuse HOLD TRIP VOLTAGE [AMPACITY])`);
  }
  return {
    kind,
    holdMa: numIn(args[1], "current", `${at} hold`, defs),
    tripMa: numIn(args[2], "current", `${at} trip`, defs),
    voltageRatingV: numIn(args[3], "voltage", `${at} voltage rating`, defs),
    ...(args[4] && { ampacityMa: numIn(args[4], "current", `${at} ampacity`, defs) }),
  };
}

/** Repeated clauses are devices in series, listed from the source toward the load. */
function parseProtections(items: SExpr[], at: string, defs: ModuleEnv): ProtectionChain | undefined {
  const devices = items.flatMap(it => it.t === "list" && head(it) === "protection" ? [parseProtection(it.items.slice(1), at, defs)] : []);
  return devices.length > 1 ? devices : devices[0];
}

function parseBlocker(args: SExpr[], at: string, defs: ModuleEnv): PowerRail["reversePolarity"] {
  const kind = atomText(args[0]);
  const fit = kind === "p-fet" ? args.length === 6 || args.length === 7 : args.length === 5;
  if ((kind !== "schottky" && kind !== "p-fet" && kind !== "ideal-diode") || !fit) {
    throw new Error(`${at}: expected (reverse-polarity schottky|p-fet|ideal-diode VR IMAX VF_OR_RDS POWER [VGS_MAX [GATE_CLAMP] for p-fet])`);
  }
  const ratings = {
    reverseVoltageV: numIn(args[1], "voltage", `${at} reverse voltage`, defs),
    maxCurrentMa: numIn(args[2], "current", `${at} current rating`, defs),
    maxPowerW: numIn(args[4], "power", `${at} power rating`, defs),
  };
  if (kind === "schottky") return { ...ratings, kind, forwardVoltageV: numIn(args[3], "voltage", `${at} Vf`, defs) };
  const rdsOnOhms = numIn(args[3], "resistance", `${at} Rds on`, defs);
  if (kind !== "p-fet") return { ...ratings, kind, rdsOnOhms };
  const fet = { ...ratings, kind: "p-fet" as const, rdsOnOhms, vgsMaxV: numIn(args[5], "voltage", `${at} Vgs max`, defs) };
  return args[6] ? { ...fet, gateClampV: numIn(args[6], "voltage", `${at} gate clamp`, defs) } : fet;
}

function parseFlyback(args: SExpr[], at: string, defs: ModuleEnv): PowerRailLoad["flyback"] {
  if (args.length === 1 && atomText(args[0]) === "integrated") return "integrated";
  const cathode = atomText(args[2]);
  if (args.length !== 2 && !(args.length === 3 && (cathode === "positive" || cathode === "negative"))) {
    throw new Error(`${at}: expected (flyback VR IF [positive|negative]) or (flyback integrated)`);
  }
  return {
    reverseVoltageV: numIn(args[0], "voltage", `${at} flyback reverse voltage`, defs),
    forwardCurrentMa: numIn(args[1], "current", `${at} flyback forward current`, defs),
    ...(cathode === "positive" || cathode === "negative" ? { cathode } : {}),
  };
}

const SWITCH_USAGE = "expected (switch DRIVE VGS_ON RDS_ON MAX_POWER [low-side|high-side n-ch|p-ch] [(vgs-max VOLTS)] [(vds-max VOLTS)])";

function parseSwitch(args: SExpr[], at: string, defs: ModuleEnv): LoadSwitch {
  if (args.length < 4) throw new Error(`${at}: ${SWITCH_USAGE}`);
  const sw: LoadSwitch = {
    gateDriveV: atomText(args[0]) === "mcu" ? "mcu" : numIn(args[0], "voltage", `${at} drive`, defs),
    vgsOnV: numIn(args[1], "voltage", `${at} Vgs on`, defs),
    rdsOnOhms: numIn(args[2], "resistance", `${at} Rds on`, defs),
    maxPowerW: numIn(args[3], "power", `${at} max power`, defs),
  };
  for (const a of args.slice(4)) {
    const word = atomText(a);
    if (a.t === "list" && head(a) === "vgs-max" && a.items.length === 2 && sw.vgsMaxV === undefined) sw.vgsMaxV = numIn(a.items[1], "voltage", `${at} Vgs max`, defs);
    else if (a.t === "list" && head(a) === "vds-max" && a.items.length === 2 && sw.vdsMaxV === undefined) sw.vdsMaxV = numIn(a.items[1], "voltage", `${at} Vds max`, defs);
    else if ((word === "low-side" || word === "high-side") && !sw.topology) sw.topology = word;
    else if ((word === "n-ch" || word === "p-ch") && !sw.channel) sw.channel = word;
    else throw new Error(`${at}: ${SWITCH_USAGE}`);
  }
  if ((sw.topology === undefined) !== (sw.channel === undefined)) throw new Error(`${at}: declare low-side or high-side together with n-ch or p-ch`);
  return sw;
}

function parseContractBody(items: SExpr[], out: InkMechanics, defs: ModuleEnv) {
  for (const it of items) {
    const h = head(it);
    if (!h || it.t !== "list") continue;
    known([it], CONTRACT_FORMS, "hw-contract");
    const rest = it.items.slice(1);
    if (h === "data") parseContractBody(rest, out, defs);
    else if (h === "name") out.name = atomText(rest[0]);
    else if (h === "board") {
      known(rest, BOARD_CLAUSES, "board");
      const p = props(rest), b: Partial<BoardTarget> = {};
      const id = atomText(p.get("id")?.[0] ?? p.get("board-id")?.[0]);
      if (id) b.boardId = id;
      const mcu = atomText(p.get("mcu")?.[0] ?? p.get("mcu-ref")?.[0]);
      if (mcu) b.mcuRef = mcu;
      const header = atomText(p.get("header")?.[0]);
      if (header) b.header = header;
      if (p.get("logic-voltage")) b.logicVoltageV = numIn(p.get("logic-voltage")![0], "voltage", "board logic-voltage", defs);
      const eco = atomText(p.get("ecosystem")?.[0]);
      if (eco) b.ecosystem = eco;
      out.board = { ...out.board, ...b };
    } else if (h === "external-port") {
      const name = atomText(rest[0]), kind = atomText(rest[1]);
      if (!name || (kind !== "dc-input" && kind !== "fieldbus" && kind !== "sensor")) throw new Error("external-port needs a name and dc-input, fieldbus or sensor");
      const port: ExternalPort = { name, kind };
      known(rest.slice(2), PORT_CLAUSES, `external-port ${name}`);
      const p = props(rest.slice(2));
      for (const [key, field] of [["overcurrent-protected", "overcurrentProtected"], ["reverse-polarity-protected", "reversePolarityProtected"], ["esd-protected", "esdProtected"]] as const) {
        if (p.has(key)) port[field] = parseBool(p.get(key)?.[0], `external-port ${name} ${key}`);
      }
      (out.externalPorts ??= []).push(port);
    } else if (h === "rail") {
      const name = atomText(rest[0]);
      if (!name) throw new Error("(rail NAME VOLTS): missing name");
      const r: PowerRail = { name, voltageV: numIn(rest[1], "voltage", `rail ${name}`, defs) };
      const rp = props(rest.slice(2));
      for (const key of ["switch", "inductive", "flyback"]) {
        if (rp.has(key)) throw new Error(`rail ${name}: put (${key} ...) inside a load`);
      }
      for (const key of ["vgs-max", "vds-max"]) {
        if (rp.has(key)) throw new Error(`rail ${name}: put (${key} ...) inside a switch`);
      }
      for (const key of ["terminator", "termination"]) {
        if (rp.has(key)) throw new Error(`rail ${name}: put (${key} ...) inside a signal`);
      }
      if (rp.has("wire")) throw new Error(`rail ${name}: ${WIRE_MOVED}`);
      known(rest.slice(2), RAIL_CLAUSES, `rail ${name}`);
      for (const [key, field] of [["external", "external"], ["isolated", "isolated"], ["common-ground", "commonGround"]] as const) {
        if (rp.has(key)) r[field] = parseBool(rp.get(key)?.[0], `rail ${name} ${key}`);
      }
      const reg = rp.get("regulator");
      if (reg) {
        const kind = atomText(reg[0]), inputRail = atomText(reg[1]);
        if (!inputRail || (kind !== "buck" && kind !== "boost" && kind !== "ldo") || reg.length !== (kind === "ldo" ? 2 : 3)) {
          throw new Error(`rail ${name}: expected (regulator ldo INPUT) or (regulator buck|boost INPUT EFFICIENCY)`);
        }
        r.regulator = kind === "ldo" ? { kind, inputRail } : { kind, inputRail, efficiency: numIn(reg[2], "ratio", `rail ${name} efficiency`, defs) };
      }
      const sm = atomText(rp.get("supply-mode")?.[0]);
      if (sm) {
        if (sm !== "regenerative" && sm !== "blocking") throw new Error(`rail ${name}: supply-mode must be regenerative or blocking`);
        r.supplyMode = sm;
      }
      for (const [k, field, q] of [
        ["max-current", "maxCurrentMa", "current"],
        ["max-power-w", "maxPowerW", "power"],
        ["min-headroom-pct", "minHeadroomPct", "ratio"],
        ["internal-resistance", "internalResistanceOhms", "resistance"],
        ["max-regen-voltage", "maxRegenVoltageV", "voltage"],
        ["bus-dump-resistance", "busDumpResistanceOhms", "resistance"],
      ] as const) {
        const v = rp.get(k);
        if (v) (r as any)[field] = numIn(v[0], q, `rail ${name} ${k}`, defs);
      }
      single(rest.slice(2), "reverse-polarity", `rail ${name}`);
      const blocker = rp.get("reverse-polarity");
      if (blocker) r.reversePolarity = parseBlocker(blocker, `rail ${name} reverse-polarity`, defs);
      const protection = parseProtections(rest.slice(2), `rail ${name}`, defs);
      if (protection) r.protection = protection;
      const loads: PowerRailLoad[] = [];
      for (const clause of rest.slice(2)) {
        if (clause.t === "list" && head(clause) === "load") {
          const loadName = atomText(clause.items[1]);
          if (!loadName) throw new Error(`rail ${name}: (load NAME CURRENT) missing name`);
          const at = `rail ${name} load ${loadName}`;
          // A load wired in the model draws what its part says there; any other says it here.
          const wired = clause.items.slice(2).some(f => head(f) === "pins"), typed = !wired || clause.items[2]?.t !== "list";
          if (wired && typed) throw new Error(`${at}: its pins say what it draws, so give no current here`);
          const load: PowerRailLoad = { name: loadName, currentMa: wired ? 0 : numIn(clause.items[2], "current", at, defs) };
          const fields = clause.items.slice(wired ? 2 : 3), p = props(fields);
          if (p.has("wire")) throw new Error(`${at}: ${WIRE_MOVED}`);
          if (p.has("reverse-polarity")) throw new Error(`${at}: put (reverse-polarity ...) on the rail`);
          for (const key of ["vgs-max", "vds-max"]) {
            if (p.has(key)) throw new Error(`${at}: put (${key} ...) inside a switch`);
          }
          known(fields, LOAD_CLAUSES, at);
          for (const key of ["switch", "inductive", "flyback", "pins", "max-drop"]) single(fields, key, at);
          const texts = (args: SExpr[]) => args.map(a => atomText(a)).filter((t): t is string => t !== undefined);
          if (wired) {
            const pins = texts(p.get("pins")!);
            if (pins.length !== 2) throw new Error(`${at}: expected (pins PATH/PORT/+ PATH/PORT/-)`);
            const state = fields.flatMap(f => f.t === "list" && head(f) === "state" ? [texts(f.items.slice(1)).join(" ")] : []);
            out.bound.push({ rail: r, load: loadName, pins: pins as [string, string], ...(state.length && { state }) });
          } else if (p.has("state") || p.has("max-drop")) throw new Error(`${at}: (state ...) and (max-drop ...) are for a load with (pins ...)`);
          const drop = p.get("max-drop");
          if (drop) load.maxDropPct = numIn(drop[0], "ratio", `${at} max-drop`, defs);
          const inductive = p.get("inductive");
          if (inductive) {
            if (inductive.length !== 1) throw new Error(`${at}: expected (inductive true|false)`);
            load.inductive = parseBool(inductive[0], `${at} inductive`);
          }
          const flyback = p.get("flyback");
          if (flyback) load.flyback = parseFlyback(flyback, at, defs);
          const branch = parseProtections(fields, at, defs);
          if (branch) load.protection = branch;
          const sw = p.get("switch");
          if (sw) load.switch = parseSwitch(sw, at, defs);
          loads.push(load);
        }
      }
      if (loads.length) r.loads = loads;
      out.rails.push(r);
    } else if (h === "signal") {
      const name = atomText(rest[0]);
      if (!name) throw new Error("(signal NAME ...): missing name");
      if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(name)) throw new Error(`signal ${name}: name must be a valid identifier [A-Za-z_][A-Za-z0-9_]*`);
      if (out.signals.some(o => o.name === name)) throw new Error(`signal ${name}: duplicate declaration`);
      const o: SignalOverride = { name };
      known(rest.slice(1), SIGNAL_CLAUSES, `signal ${name}`);
      const p = signalProps(rest.slice(1), `signal ${name}`, o, defs);
      const s = (k: string) => atomText(p.get(k)?.[0]);
      if (s("pin")) o.mcuPin = s("pin");
      const pol = s("polarity");
      if (pol) {
        if (pol !== "active-high" && pol !== "active-low") throw new Error(`signal ${name}: polarity must be active-high or active-low`);
        o.polarity = pol;
      }
      const dir = s("direction");
      if (dir) {
        if (!VALID_SIGNAL_DIRECTIONS.has(dir as SignalDirection)) {
          throw new Error(`signal ${name}: unknown direction "${dir}" (expected one of: ${[...VALID_SIGNAL_DIRECTIONS].join(", ")})`);
        }
        o.direction = dir as SignalDirection;
      }
      const role = s("role");
      if (role) {
        if (!VALID_SIGNAL_ROLES.has(role as SignalRole)) {
          throw new Error(`signal ${name}: unknown role "${role}" (expected one of: ${[...VALID_SIGNAL_ROLES].join(", ")})`);
        }
        o.role = role as SignalRole;
      }
      for (const [key, field, unit] of [["i2c-frequency", "i2cFrequencyHz", "frequency"], ["i2c-capacitance", "i2cCapacitancePf", "capacitance"]] as const) {
        const args = p.get(key);
        if (!args) continue;
        o[field] = numIn(args[0], unit, `signal ${name} ${key}`, defs);
      }
      const pull = s("pull");
      if (pull) {
        if (!VALID_PULLS.has(pull)) {
          throw new Error(`signal ${name}: pull must be up, down, or none (got "${pull}")`);
        }
        const args = p.get("pull")!;
        if (args.length > 2 || (pull === "none" && args.length > 1)) throw new Error(`signal ${name}: invalid pull resistance`);
        if (args[1]) o.pullOhms = numIn(args[1], "resistance", `signal ${name} pull`, defs);
        o.pull = pull as "up" | "down" | "none";
      }
      if (p.get("max-current")) o.maxCurrentMa = numIn(p.get("max-current")![0], "current", `signal ${name} max-current`, defs);
      if (p.has("supply-rail") && !(o.supplyRail = s("supply-rail"))) throw new Error(`signal ${name}: supply-rail requires a name`);
      if (p.has("voltage")) o.voltageV = numIn(p.get("voltage")![0], "voltage", `signal ${name} voltage`, defs);
      if (p.has("min-voltage")) o.minVoltageV = numIn(p.get("min-voltage")![0], "voltage", `signal ${name} min-voltage`, defs);
      if (p.has("termination")) {
        if (s("termination") !== "none") throw new Error(`signal ${name}: expected (termination none) or (terminator REF OHMS)`);
        o.terminationNone = true;
      }
      for (const clause of rest.slice(1)) {
        if (clause.t !== "list" || head(clause) !== "terminator") continue;
        if (clause.items.length !== 3) throw new Error(`signal ${name}: expected (terminator REF OHMS)`);
        const ref = atomText(clause.items[1])?.trim();
        if (!ref) throw new Error(`signal ${name}: terminator needs a reference`);
        if (o.terminators?.some(t => t.ref === ref)) throw new Error(`signal ${name}: duplicate terminator ${ref}`);
        const ohms = numIn(clause.items[2], "resistance", `signal ${name} terminator ${ref}`, defs);
        if (!Number.isFinite(ohms) || ohms <= 0) throw new Error(`signal ${name} terminator ${ref}: resistance must be > 0`);
        (o.terminators ??= []).push({ ref, ohms });
      }
      if (o.terminationNone && o.terminators?.length) {
        throw new Error(`signal ${name}: cannot combine (termination none) with (terminator ...)`);
      }
      for (const clause of rest.slice(1)) {
        if (clause.t !== "list" || head(clause) !== "component") continue;
        const ref = atomText(clause.items[1]);
        if (!ref) throw new Error(`signal ${name}: component needs a reference`);
        if (o.componentFacts?.some(c => c.ref === ref)) throw new Error(`signal ${name}: duplicate component ${ref}`);
        const fact: ComponentFacts = { ref };
        known(clause.items.slice(2), COMPONENT_CLAUSES, `signal ${name} ${ref}`);
        const facts = signalProps(clause.items.slice(2), `signal ${name} ${ref}`, fact, defs);
        for (const [key, field] of [["integrated-driver", "integratedDriver"], ["isolated", "isolated"], ["inductive", "inductive"]] as const) {
          if (facts.has(key)) fact[field] = parseBool(facts.get(key)?.[0], `signal ${name} ${ref} ${key}`);
        }
        (o.componentFacts ??= []).push(fact);
      }
      if (s("notes")) o.notes = s("notes");
      out.signals.push(o);
    } else if (h === "actuator") out.actuators.push(parseActuator(rest, defs));
    else if (h === "endstop") out.endstops.push(parseEndstop(rest, defs));
    else if (h === "indicator") {
      known(rest.slice(1), INDICATOR_CLAUSES, `indicator ${atomText(rest[0])}`);
      const p = props(rest.slice(1)), ind: Partial<IndicatorSpec> = { name: atomText(rest[0]) }, s = (k: string) => atomText(p.get(k)?.[0]);
      if (s("signal")) ind.signal = s("signal");
      if (s("component") ?? s("pcb-component")) ind.pcbComponent = s("component") ?? s("pcb-component");
      if (s("color")) ind.color = s("color");
      out.indicators.push(ind);
    }
  }
}

/** The source without some of its forms, each line still where it was. */
function blanked(source: string, spans: [number, number][]): string {
  return spans.reduce((s, [a, b]) => s.slice(0, a) + s.slice(a, b).replace(/[^\n]/g, " ") + s.slice(b), source);
}

/** Extract the mechanical half of the contract from .ink source. */
export function extractInkMechanics(inkSource: string, opts: ExtractInkOptions = {}): InkMechanics {
  const spans = new Map<SExpr, [number, number]>();
  const forms = parseSexprs(inkSource, spans);
  const baseDir = opts.baseDir ?? (opts.filePath ? dirname(resolve(opts.filePath)) : undefined);
  const searchPaths = [...(opts.searchPaths ?? []), ...(process.env.INK_PATH ?? "").split(delimiter).filter(Boolean)];
  const inside = opts.root ? scope(resolveRoot(opts.root)) : undefined;
  const defs = loadModuleEnv(forms, opts.filePath ? resolve(opts.filePath) : "<source>", baseDir, searchPaths, new Map(), inside);
  const out: InkMechanics = { rails: [], bound: [], signals: [], actuators: [], endstops: [], indicators: [], joints: [] };
  const metadata: Extract<SExpr, { t: "list" }>[] = [];
  const visit = (e: SExpr) => {
    if (e.t !== "list" || head(e) === "data") return;
    if ((head(e) === "def" || head(e) === "attr") && atomText(e.items[1]) === "hw-contract") {
      metadata.push(e);
    } else e.items.forEach(visit);
  };
  forms.forEach(visit);
  const hasModel = forms.some(f => ["assembly", "body", "import", "for"].includes(head(f) ?? ""));
  const model = hasModel ? readModel(inkSource, forms, spans, metadata, defs, searchPaths) : undefined;
  for (const form of metadata) parseContractBody(form.items.slice(2), out, defs);
  if (out.bound.length) {
    if (!hasModel) throw new Error(`rail ${out.bound[0].rail.name} load ${out.bound[0].load}: (pins ...) names pins of an Ink model, and this file has none`);
    const feeds = readFeeds(blanked(inkSource, metadata.map(f => spans.get(f)!)), out.bound, defs, searchPaths);
    for (const [b, fed] of feeds) Object.assign(b.rail.loads!.find(l => l.name === b.load)!, fed);
  }
  if (model) {
    resolveModel(out, model);
  } else if (out.endstops.some(e => e.frameName || e.instanceName)) {
    throw new Error("endstop reference requires an Ink model");
  }
  return out;
}
