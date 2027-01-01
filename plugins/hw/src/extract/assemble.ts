// Full hardware-contract assembly: link Ink mechanical specs with PCB electrical specs,
// resolve actuators, off-board endstops, indicators, and hash the canonical contract.

import { loadBoard } from "./board.ts";
import { existsSync, readFileSync } from "node:fs";
import { basename, relative, resolve, sep } from "node:path";
import { notMade } from "@electronics/bridge/types.ts";
import { resolveRoot, scope } from "@electronics/scope.ts";
import { loadBoardCatalog, type BoardCatalog } from "../catalog.ts";
import { extractInkMechanics, type ActuatorDraft, type EndstopDraft, type ExtractInkOptions, type InkMechanics, type JointInfo } from "../ink/index.ts";
import {
  CONTRACT_SCHEMA_VERSION,
  canonicalJsonValue,
  finalizeContract,
  parseHardwareContract,
  type ActuatorSpec,
  type EndstopSpec,
  type HardwareContract,
  type IndicatorSpec,
  type SignalBinding,
  type SignalDirection,
} from "../schema.ts";
import { isConnectorLike, isNonConnectorPart, isResistor, isSwitch, otherRails, round3, toUpperSnake, type CircuitJson } from "./netlist.ts";
import { bindFlybackDiodes } from "./flyback.ts";
import { declaredDirection, declaredPolarity, drivesPin, extractPcbContractInternal, measurePinCurrents, WEAK_PULL_OHMS, type ExtractedPcbInternal } from "./pcb.ts";

export interface ExtractOptions {
  name?: string;
  cadFile?: string;
  /** Base directory for resolving relative (import ...) in inkSource when cadFile is omitted. */
  cadBaseDir?: string;
  pcbFile?: string;
  /**
   * The directory the contract is written to. Its source paths are recorded relative to it, so
   * the same files give the same contract (and hash) from any working directory.
   */
  sourcesRelativeTo?: string;
  circuitJson?: CircuitJson;
  inkSource?: string;
  mcuRef?: string;
  boardId?: string;
  logicVoltageV?: number;
  ecosystem?: string;
  catalog?: BoardCatalog;
  /** Project root boundary for compiling .tsx (see electronics resolveRoot). */
  root?: string;
}

export interface ExtractResult {
  contract: HardwareContract;
  warnings: string[];
}

const REQUIRED_ACTUATOR_BY_KIND: Record<ActuatorSpec["kind"], (keyof ActuatorSpec)[]> = {
  "dc-motor": ["unitsPerRev", "gearRatio", "travelMin", "travelMax", "ratedVoltageV", "windingResistanceOhms", "noLoadRpm", "stallTorqueNm", "continuousTorqueNm", "stallCurrentMa", "continuousCurrentMa"],
  stepper: ["unitsPerRev", "gearRatio", "travelMin", "travelMax", "ratedVoltageV", "continuousCurrentMa"],
  servo: ["unitsPerRev", "gearRatio", "travelMin", "travelMax", "ratedVoltageV"],
};

function completeActuator(d: ActuatorDraft, joints: JointInfo[], signals: SignalBinding[], single: boolean): ActuatorSpec {
  const { slideJointName, ...rest } = d;
  const a = { ...rest } as ActuatorDraft;
  const joint = a.jointName ? joints.find((j) => j.name === a.jointName || j.def === a.jointName) : undefined;
  if (a.jointName && !joint) throw new Error(`actuator ${a.name}: joint ${a.jointName} is not in the .ink (joints: ${joints.map((j) => j.name).join(", ") || "none"})`);
  const slideJoint = slideJointName ? joints.find((j) => j.name === slideJointName || j.def === slideJointName) : undefined;
  if (slideJointName && !slideJoint) throw new Error(`actuator ${a.name}: slide-joint ${slideJointName} is not in the .ink`);
  a.kind ??= "dc-motor";
  a.units ??= joint?.kind === "turn" ? "deg" : "mm";
  if (a.units === "deg") a.unitsPerRev ??= 360;
  a.gearRatio ??= 1;
  a.directionSign ??= 1;
  if (joint?.limits) { a.travelMin ??= joint.limits[0]; a.travelMax ??= joint.limits[1]; }
  if (slideJoint?.limits) {
    if (a.hardStopMin !== undefined && Math.abs(a.hardStopMin - slideJoint.limits[0]) > 1e-6) {
      throw new Error(`actuator ${a.name}: hardStopMin ${a.hardStopMin} disagrees with slide-joint ${slideJointName} limit ${slideJoint.limits[0]}`);
    }
    if (a.hardStopMax !== undefined && Math.abs(a.hardStopMax - slideJoint.limits[1]) > 1e-6) {
      throw new Error(`actuator ${a.name}: hardStopMax ${a.hardStopMax} disagrees with slide-joint ${slideJointName} limit ${slideJoint.limits[1]}`);
    }
    a.hardStopMin ??= slideJoint.limits[0];
    a.hardStopMax ??= slideJoint.limits[1];
  } else if (joint?.kind === "slide" && joint.limits) {
    a.hardStopMin ??= joint.limits[0];
    a.hardStopMax ??= joint.limits[1];
  }
  if (joint?.kind === "turn" && joint.effortLimits && a.continuousTorqueNm === undefined) a.continuousTorqueNm = Math.max(Math.abs(joint.effortLimits[0]), Math.abs(joint.effortLimits[1]));
  if (a.kind === "dc-motor") {
    if (a.stallCurrentMa === undefined && a.ratedVoltageV !== undefined && a.windingResistanceOhms) a.stallCurrentMa = round3((a.ratedVoltageV / a.windingResistanceOhms) * 1000);
    if (a.windingResistanceOhms === undefined && a.ratedVoltageV !== undefined && a.stallCurrentMa) a.windingResistanceOhms = round3(a.ratedVoltageV / (a.stallCurrentMa / 1000));
  }
  const missing = REQUIRED_ACTUATOR_BY_KIND[a.kind].filter((k) => a[k] === undefined);
  if (missing.length) throw new Error(`actuator ${a.name}: missing ${missing.join(", ")} (declare them in (def hw-contract (data (actuator ${a.name} ...))))`);
  if (!a.driveSignals) {
    const drive: ActuatorSpec["driveSignals"] = {}, tag = toUpperSnake(a.name);
    const mine = signals.filter((s) => (s.role?.startsWith("motor-") || (a.kind === "stepper" && s.direction === "step-dir")) && (single || s.name.includes(tag)));
    for (const s of mine) {
      const k: keyof ActuatorSpec["driveSignals"] | undefined =
        s.role === "motor-fwd" ? "forward"
          : s.role === "motor-rev" ? "reverse"
          : s.role === "motor-pwm" ? "pwm"
          : s.role === "motor-en" ? "enable"
          : s.role === "motor-step" || (s.direction === "step-dir" && /(?:^|_)STEP(?:_|$|\d)/.test(s.name)) ? "step"
          : s.role === "motor-dir" || (s.direction === "step-dir" && /(?:^|_)DIR(?:_|$|\d)/.test(s.name)) ? "dir"
          : undefined;
      if (k) drive[k] ??= s.name;
    }
    a.driveSignals = drive;
  }
  for (const [k, v] of Object.entries(a.driveSignals)) {
    if (v && !signals.some((s) => s.name === v)) throw new Error(`actuator ${a.name}: drive ${k} signal ${v} is not on the board (signals: ${signals.map((s) => s.name).join(", ")})`);
  }
  return a as ActuatorSpec;
}

const stripNote = (s: SignalBinding, msg: string) => {
  if (!s.notes) return;
  const parts = s.notes.split("; ").filter((p) => p && p !== msg);
  if (parts.length) s.notes = parts.join("; "); else delete s.notes;
};
const addNote = (s: SignalBinding, msg: string) => {
  const parts = s.notes ? s.notes.split("; ").filter(Boolean) : [];
  if (!parts.includes(msg)) parts.push(msg);
  s.notes = parts.join("; ");
};

function resolveEndstop(d: EndstopDraft, actuators: ActuatorSpec[], extracted: ExtractedPcbInternal): EndstopSpec {
  const { pcb, nl, mcu: mcuComp, railMap } = extracted;
  const signals = pcb.signals;
  const isRail = (n: number) => railMap.kind.has(n);
  const isGnd = (n: number) => railMap.kind.get(n) === "ground";
  const isPwr = (n: number) => railMap.kind.get(n) === "power";
  const { frameName: _fn, instanceName: _in, frameOffset: _fo, isConnector, ...rest } = d;
  const e = { ...rest } as EndstopDraft;
  if (!e.actuator && actuators.length === 1) e.actuator = actuators[0].name;
  const act = actuators.find((a) => a.name === e.actuator);
  if (!act) throw new Error(`endstop ${e.name}: actuator ${e.actuator ?? "(none)"} is not declared`);

  let sw = e.pcbSwitch && !isConnector ? pcb.switches.find((s) => s.component === e.pcbSwitch) : undefined;
  if (e.pcbSwitch && !sw) {
    const comp = nl.compByName.get(e.pcbSwitch), refKind = isConnector ? "connector" : "switch";
    if (!comp || comp === mcuComp || isNonConnectorPart(comp) || isSwitch(comp)) {
      throw new Error(`endstop ${e.name}: ${refKind} ${e.pcbSwitch} is not wired to an MCU pin on the board`);
    }
    const connectedSigs = signals.filter((s) => s.connectedComponents.includes(e.pcbSwitch!));
    if (!connectedSigs.length) throw new Error(`endstop ${e.name}: ${refKind} ${e.pcbSwitch} is not wired to an MCU pin on the board`);
    if (e.signal) {
      if (!connectedSigs.some((s) => s.name === e.signal)) {
        throw new Error(`endstop ${e.name}: connector ${e.pcbSwitch} is not wired to signal ${e.signal} (wired to: ${connectedSigs.map((s) => s.name).join(", ")})`);
      }
    } else if (connectedSigs.length === 1) e.signal = connectedSigs[0].name;
    else throw new Error(`endstop ${e.name}: connector ${e.pcbSwitch} carries multiple signals (${connectedSigs.map((s) => s.name).join(", ")}); specify (signal NAME)`);
    e.offBoard = true;
  }
  if (!sw && !e.offBoard && e.signal) sw = pcb.switches.find((s) => s.signal === e.signal);
  if (!sw && !e.offBoard && !e.signal) {
    const tag = toUpperSnake(e.name);
    const byName = pcb.switches.filter((s) => s.signal.split("_").includes(tag) || s.signal === tag);
    if (byName.length === 1) sw = byName[0];
    else if (byName.length === 0) {
      const connHits: { comp: string; signal: string }[] = [];
      for (const s of signals) {
        for (const cName of s.connectedComponents) {
          const c = nl.compByName.get(cName);
          if (!c || c === mcuComp || !isConnectorLike(c)) continue;
          const cUpper = toUpperSnake(cName);
          if (cUpper === tag || cUpper.split("_").includes(tag) || s.name.split("_").includes(tag) || s.name === tag) {
            connHits.push({ comp: cName, signal: s.name });
          }
        }
      }
      if (connHits.length === 1) { e.pcbSwitch = connHits[0].comp; e.signal = connHits[0].signal; e.offBoard = true; }
    }
  }
  if (sw && e.signal && sw.signal !== e.signal) {
    throw new Error(`endstop ${e.name}: switch ${sw.component} is wired to ${sw.signal}, not ${e.signal}`);
  }
  if (sw) { e.pcbSwitch ??= sw.component; e.signal ??= sw.signal; e.normallyClosed ??= sw.normallyClosed; }
  if (!e.signal) throw new Error(`endstop ${e.name}: no signal (declare (signal NAME), (switch SWn), or (connector Jn)); switches on the board: ${pcb.switches.map((s) => `${s.component}->${s.signal}`).join(", ") || "none"}`);
  const sig = signals.find((s) => s.name === e.signal);
  if (!sig) throw new Error(`endstop ${e.name}: signal ${e.signal} is not on the board`);
  if (!e.pcbSwitch) {
    const conns = sig.connectedComponents.filter((cName) => { const c = nl.compByName.get(cName); return c !== undefined && c !== mcuComp && isConnectorLike(c); });
    if (conns.length === 1) { e.pcbSwitch = conns[0]; e.offBoard = true; }
    else if (conns.length > 1) throw new Error(`endstop ${e.name}: signal ${e.signal} connects to multiple connectors (${conns.join(", ")}); specify (connector REF)`);
    else throw new Error(`endstop ${e.name}: signal ${e.signal} has no switch or connector on the board`);
  }
  if (e.position === undefined) throw new Error(`endstop ${e.name}: missing position`);
  e.triggerDirection ??= e.position >= (act.travelMin + act.travelMax) / 2 ? "max" : "min";
  e.hysteresis ??= 0;
  e.normallyClosed ??= false;

  if (e.offBoard) {
    const declDir = declaredDirection.get(sig);
    if (declDir && declDir !== "input" && declDir !== "bidirectional") throw new Error(`endstop ${e.name}: signal ${sig.name} is declared direction "${declDir}" (expected "input")`);
    if (drivesPin(sig)) throw new Error(`endstop ${e.name}: signal ${sig.name} is a driven output (${sig.direction}${sig.role ? `, ${sig.role}` : ""}), not an endstop input`);
    if (sig.direction === "bidirectional" || sig.direction === "adc") { sig.direction = "input"; stripNote(sig, "no direction-setting topology found"); }
    const comp = nl.compByName.get(e.pcbSwitch);
    const sigPort = mcuComp ? nl.port(mcuComp, sig.mcuPin) : undefined;
    const rs = comp && sigPort ? otherRails(nl, comp, nl.net(sigPort), isRail) : [];
    const toGnd = rs.some(isGnd), toPwr = rs.find(isPwr);
    const hasExtUp = sig.pull === "up", hasExtDown = sig.pull === "down";
    // As for a switch on the board (pcb.ts).
    const alone = sig.connectedComponents.every((name) => {
      const c = nl.compByName.get(name);
      return name === e.pcbSwitch || c === mcuComp || (c !== undefined && isResistor(c));
    });
    if (alone && sig.pullOhms !== undefined && sig.pullOhms < WEAK_PULL_OHMS) {
      if (toPwr !== undefined && !toGnd && hasExtUp) sig.stuckAt = "high";
      if (toGnd && toPwr === undefined && hasExtDown) sig.stuckAt = "low";
    }
    if (!declaredPolarity.has(sig)) {
      const pullUpMode = hasExtUp || (toGnd && toPwr === undefined && !hasExtDown);
      const pullDownMode = !pullUpMode && (hasExtDown || (toPwr !== undefined && !toGnd && !hasExtUp));
      if (pullUpMode || pullDownMode) {
        sig.polarity = pullUpMode ? (e.normallyClosed ? "active-high" : "active-low") : (e.normallyClosed ? "active-low" : "active-high");
        sig.polaritySource = pullUpMode ? "inferred-pullup" : "inferred-pulldown";
        stripNote(sig, "no polarity-setting topology found: active-high by default");
        if (pullUpMode && !hasExtUp) {
          sig.pull = "none";
          addNote(sig, `off-board switch via ${e.pcbSwitch} to GND with no external pull-up: relies on the MCU's internal pull-up`);
        } else if (pullDownMode && !hasExtDown) {
          sig.pull = "none";
          addNote(sig, `off-board switch via ${e.pcbSwitch} to VCC with no external pull-down: relies on the MCU's internal pull-down`);
        }
        if (pullDownMode && toPwr !== undefined) {
          const pwrV = railMap.volts.get(toPwr);
          if (pwrV === undefined) {
            const label = nl.label(toPwr);
            throw new Error(`rail ${label} sets the voltage of ${pcb.board.mcuRef}.${sig.mcuPin}, but its voltage is unknown (declare it in the .ink: (rail ${label} 5))`);
          }
          if (pwrV > sig.railVoltageV) sig.railVoltageV = pwrV;
        }
        if (e.normallyClosed && !sig.stuckAt) addNote(sig, `${e.pcbSwitch} is normally closed: the pin reads ${sig.polarity === "active-high" ? "high" : "low"} when it is actuated`);
      }
    }
  }
  sig.role = "endstop";
  return e as EndstopSpec;
}

/** Extract, link and hash a full hardware contract from an Ink CAD file and a tscircuit board. */
export async function extractContractWithWarnings(opts: ExtractOptions): Promise<ExtractResult> {
  const root = resolveRoot(opts.root);
  const inside = scope(root);
  if (opts.cadFile) {
    inside(opts.cadFile);
    if (!existsSync(opts.cadFile)) throw new Error(`no such cad file: ${opts.cadFile}`);
  }
  const inkSource = opts.inkSource ?? (opts.cadFile ? readFileSync(opts.cadFile, "utf8") : undefined);
  const inkOpts: ExtractInkOptions | undefined = (opts.cadFile || opts.cadBaseDir || root) ? { filePath: opts.cadFile, baseDir: opts.cadBaseDir, root } : undefined;
  const ink = inkSource ? extractInkMechanics(inkSource, inkOpts) : { rails: [], bound: [], signals: [], actuators: [], endstops: [], indicators: [], joints: [] } as InkMechanics;
  const build = !opts.circuitJson && opts.pcbFile ? await loadBoard(opts.pcbFile, root) : undefined;
  const cj = opts.circuitJson ?? build?.circuitJson;
  if (!cj) throw new Error("extractContract needs a board: pcbFile (.tsx / .circuit.json) or circuitJson");
  const missing = notMade(cj);
  if (missing.length) throw new Error(`the board did not build whole, so a contract read from it would leave something out: ${missing.join("; ")}`);
  const extracted = extractPcbContractInternal(cj, {
    mcuRef: opts.mcuRef ?? ink.board?.mcuRef,
    header: ink.board?.header,
    boardId: opts.boardId ?? ink.board?.boardId,
    logicVoltageV: opts.logicVoltageV ?? ink.board?.logicVoltageV,
    ecosystem: opts.ecosystem ?? ink.board?.ecosystem,
    railVoltages: Object.fromEntries(ink.rails.map((r) => [r.name, r.voltageV])),
    signalOverrides: ink.signals,
    catalog: opts.catalog ?? loadBoardCatalog(),
  });
  const { pcb, nl } = extracted;
  const warnings = [...pcb.warnings];
  const rails = [...pcb.rails];
  for (const r of ink.rails) {
    const have = rails.find((x) => x.name === r.name) ?? rails.find((x) => x.name.toUpperCase() === r.name.toUpperCase());
    if (!have) rails.push(r);
    else {
      // A repeated Ink declaration may resolve to the same PCB net under another spelling.
      for (const key of ["protection", "reversePolarity", "loads"] as const) {
        if (have[key] && r[key]) throw new Error(`rail ${have.name}: put all ${key} in one rail declaration`);
      }
      // A declaration cannot connect a physically open supply return.
      const open = have.commonGround === false;
      Object.assign(have, { ...r, name: have.name });
      if (open) have.commonGround = false;
    }
  }
  rails.sort((a, b) => a.name.localeCompare(b.name));
  // PCB spelling wins when a CAD rail merged case-insensitively.
  const railName = (name: string) => (rails.find(r => r.name === name) ?? rails.find(r => r.name.toUpperCase() === name.toUpperCase()))?.name ?? name;
  for (const r of rails) if (r.regulator) r.regulator.inputRail = railName(r.regulator.inputRail);
  for (const a of ink.actuators) if (a.supplyRail) a.supplyRail = railName(a.supplyRail);
  for (const s of pcb.signals) if (s.supplyRail) s.supplyRail = railName(s.supplyRail);
  bindFlybackDiodes(rails, nl, extracted.railMap.kind, warnings);
  const signals = pcb.signals;
  const actuators = ink.actuators.map((d) => completeActuator(d, ink.joints, signals, ink.actuators.length === 1)).sort((a, b) => a.name.localeCompare(b.name));
  const ROLE_FOR_DRIVE: Record<string, SignalBinding["role"]> = { forward: "motor-fwd", reverse: "motor-rev", pwm: "motor-pwm", step: "motor-step", dir: "motor-dir", enable: "motor-en" };
  for (const a of actuators) {
    for (const [k, v] of Object.entries(a.driveSignals)) {
      const s = signals.find((x) => x.name === v);
      if (!s) continue;
      const wantDir: SignalDirection = k === "pwm" ? "pwm" : (k === "step" || k === "dir") ? "step-dir" : "output";
      const dirCompatible = (cur: SignalDirection) => cur === wantDir || (wantDir === "output" && (cur === "pwm" || cur === "step-dir")) || (wantDir === "step-dir" && cur === "output");
      const decl = declaredDirection.get(s);
      if (decl && !dirCompatible(decl)) throw new Error(`actuator ${a.name}: drive ${k} signal ${s.name} is declared direction "${decl}" (expected "${wantDir}")`);
      if (pcb.switches.some((w) => w.signal === s.name)) throw new Error(`actuator ${a.name}: drive ${k} signal ${s.name} is wired to a switch on the board`);
      if (!dirCompatible(s.direction)) s.direction = wantDir;
      s.role = ROLE_FOR_DRIVE[k] ?? "motor-en";
    }
  }
  warnings.push(...(await measurePinCurrents(cj, { board: pcb.board, rails, signals }, nl)));
  const endstops = ink.endstops.map((d) => resolveEndstop(d, actuators, extracted)).sort((a, b) => a.name.localeCompare(b.name));
  const indicators = [...pcb.indicators];
  for (const d of ink.indicators) {
    const have = indicators.find((i) => (d.pcbComponent && i.pcbComponent === d.pcbComponent) || (d.signal && i.signal === d.signal) || i.name === d.name);
    if (have) Object.assign(have, Object.fromEntries(Object.entries(d).filter(([, v]) => v !== undefined)));
    else {
      if (!d.name || !d.signal || !d.pcbComponent) throw new Error(`indicator ${d.name ?? "?"}: needs signal and component`);
      indicators.push(d as IndicatorSpec);
    }
  }
  indicators.sort((a, b) => a.name.localeCompare(b.name));
  const name = opts.name ?? ink.name ?? (opts.cadFile ? basename(opts.cadFile).replace(/\.ink$/, "") : opts.pcbFile ? basename(opts.pcbFile).replace(/(\.circuit)?\.(tsx|json)$/, "") : "hardware");
  const base = opts.sourcesRelativeTo;
  const where = (file: string) => base === undefined ? file : relative(resolve(base), resolve(file)).split(sep).join("/");
  const sources: HardwareContract["sources"] = { ...(opts.cadFile ? { cad: where(opts.cadFile) } : {}), ...(opts.pcbFile ? { pcb: where(opts.pcbFile) } : {}) };
  if (build?.boardContractHash) sources.boardContractHash = build.boardContractHash;
  if (build?.circuit) sources.circuit = where(build.circuit);
  const contract = finalizeContract({
    schemaVersion: CONTRACT_SCHEMA_VERSION, name, board: pcb.board, sources, rails, signals, actuators, endstops, indicators,
    ...(ink.externalPorts && { externalPorts: ink.externalPorts.sort((a, b) => a.name.localeCompare(b.name)) }),
  });
  return { contract: parseHardwareContract(canonicalJsonValue(contract), opts.catalog), warnings };
}

/** Extract, link and hash a full hardware contract from an Ink CAD file and a tscircuit board. */
export async function extractContract(opts: ExtractOptions): Promise<HardwareContract> {
  return (await extractContractWithWarnings(opts)).contract;
}
