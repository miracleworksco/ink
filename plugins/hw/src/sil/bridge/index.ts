// Electrical SIL bridge: drives the electronics plugin's DC MNA solver with PWM phase partitioning,
// 4-quadrant back-EMF/regeneration motor sources, Thévenin bridge probing, and rail feedback.

import type { CircuitJson } from "@electronics/bridge.ts";
import { simulate, type Load, type SimulateOptions, type SimulateResult, type Supply } from "@electronics/simulate.ts";
import { findPin, loadBoardCatalog } from "../../catalog.ts";
import { findBoardPowerSources } from "../../extract/index.ts";
import type { ActuatorSpec, HardwareContract, PowerRail, SignalBinding } from "../../schema.ts";
import { supplyMode } from "../../power.ts";
import type { BridgeMode } from "../protocol.ts";
import { buildPwmPhases, indexBoard, mergeRailStates, solveBracketedRoot } from "./pwm.ts";
import { collectStepTelemetry } from "./telemetry.ts";
import {
  BACK_EMF_PASSES,
  CACHE_LIMIT,
  DUMP_LOAD_PREFIX,
  MOTOR_SRC_PREFIX,
  OPEN_OHMS,
  PROBE_SRC_PREFIX,
  UNDRIVEN_VOLTS,
  isDrivenSignal,
  isGroundRail,
  isSensedSignal,
  motorLoadOhms,
  type BoardSourceRail,
  type ElectronicsBridgeOptions,
  type ElectronicsStepOptions,
  type ElectronicsStepResult,
  type MotorDrive,
  type PwmAlignment,
  type RailOverride,
  type RailState,
  type SilFaultEvent,
  type SolvedPhases,
} from "./types.ts";

export {
  isDrivenSignal,
  isSensedSignal,
  motorLoadOhms,
  type ElectronicsBridgeOptions,
  type ElectronicsStepOptions,
  type ElectronicsStepResult,
  type MotorDrive,
  type PwmAlignment,
  type RailOverride,
  type SilFaultEvent,
};

export class ElectronicsBridge {
  readonly warnings: string[] = [];
  /** DC motors this board says nothing of, and why: how they are driven, braked or held is not known. */
  readonly unmodelled = new Map<string, string>();
  /** How many times the board was actually solved (memoised steps do not count). */
  solves = 0;
  private readonly ground: string;
  private readonly rails: RailState[] = [];
  private readonly boardSourceRails = new Map<string, BoardSourceRail>();
  private readonly loads: Load[] = [];
  private readonly motorActuators: ActuatorSpec[] = [];
  private readonly pinRef = new Map<string, string>();
  private readonly pinMaxMa = new Map<string, number | undefined>();
  private readonly signalByName = new Map<string, SignalBinding>();
  private readonly cache = new Map<string, Promise<SimulateResult>>();
  private readonly rThCache = new Map<string, number>();
  private lastOhms: number[][] | undefined;
  private lastWeights: number[] | undefined;
  /** The board-level (or overridden) current limit applied to MCU pins when a pin has no per-pin limit. */
  readonly pinMaxCurrentMa: number | undefined;
  private readonly defaultPwmAlignment: PwmAlignment;

  constructor(readonly contract: HardwareContract, readonly circuitJson: CircuitJson, options: ElectronicsBridgeOptions = {}) {
    const board = indexBoard(circuitJson);
    const boardMeta = loadBoardCatalog().resolve(contract.board.boardId);
    this.pinMaxCurrentMa = options.pinMaxCurrentMa ?? boardMeta?.maxPinCurrentMa;
    this.defaultPwmAlignment = options.pwmAlignment ?? "edge";
    if (!boardMeta && options.pinMaxCurrentMa === undefined) {
      this.warnings.push(`board ${contract.board.boardId} is not in the board catalog and no pinMaxCurrentMa was given: MCU pin currents are not checked`);
    }
    const hasNet = (name: string) => board.nets.has(name.replace(/^net\./i, "").toLowerCase());
    const netRef = (name: string) => `net.${name.replace(/^net\./i, "")}`;
    const groundRail = contract.rails.find((r) => isGroundRail(r) && hasNet(r.name));
    this.ground = groundRail ? netRef(groundRail.name) : "GND";

    const boardSources = findBoardPowerSources(circuitJson);
    const pushRail = (rail: PowerRail, positive: string) => {
      this.rails.push({
        supply: { name: rail.name, positive, negative: this.ground, voltage: rail.voltageV, maxCurrentMa: rail.maxCurrentMa },
        nominalVoltageV: rail.voltageV,
        supplyMode: supplyMode(rail),
        internalResistanceOhms: rail.internalResistanceOhms ?? 0,
        maxRegenVoltageV: rail.maxRegenVoltageV,
        busDumpResistanceOhms: rail.busDumpResistanceOhms,
      });
    };

    for (const rail of contract.rails) {
      if (isGroundRail(rail)) continue;
      const boardSource = boardSources.get(rail.name.replace(/^net\./i, "").toLowerCase());
      if (boardSource) {
        // Two names for one source: the tighter limit holds, and the mode less sure to take current back.
        const prev = this.boardSourceRails.get(boardSource), mode = supplyMode(rail);
        const tighter = !prev || (rail.maxCurrentMa ?? Infinity) < (prev.maxCurrentMa ?? Infinity);
        this.boardSourceRails.set(boardSource, { railName: tighter ? rail.name : prev.railName, maxCurrentMa: tighter ? rail.maxCurrentMa : prev.maxCurrentMa,
          supplyMode: (["blocking", "unspecified"] as const).find((m) => mode === m || prev?.supplyMode === m) ?? mode });
        continue;
      }
      if (hasNet(rail.name)) pushRail(rail, netRef(rail.name));
      else if (rail.name.includes(".") && board.ports.has(rail.name.split(".")[0])) pushRail(rail, rail.name);
      else this.warnings.push(`rail ${rail.name} (${rail.voltageV} V) is not a net on this board: not supplied`);
    }

    const mcuPorts = board.ports.get(contract.board.mcuRef) ?? [];
    for (const s of contract.signals) {
      this.signalByName.set(s.name, s);
      const want = s.mcuPin.toLowerCase();
      const port = mcuPorts.find((p) => p.name.toLowerCase() === want) ?? mcuPorts.find((p) => p.hints.some((h) => h.toLowerCase() === want));
      if (s.physicalPin !== undefined && port?.pin !== s.physicalPin) {
        throw new Error(`${s.name}: ${contract.board.mcuRef}.${s.mcuPin} expected physical pin ${s.physicalPin}, found ${port?.pin ?? "none"}. Regenerate the contract.`);
      }
      this.pinRef.set(s.name, `${contract.board.mcuRef}.${port?.name ?? s.mcuPin}`);
      const pinMeta = boardMeta
        ? findPin(boardMeta, s.mcuPin)
          ?? (port ? findPin(boardMeta, port.name) ?? port.hints.map((h) => findPin(boardMeta, h)).find(Boolean) : undefined)
          ?? (s.gpioNumber !== undefined ? findPin(boardMeta, s.mcuPin, s.gpioNumber) : undefined)
        : undefined;
      this.pinMaxMa.set(s.name, options.pinMaxCurrentMa ?? pinMeta?.maxCurrentMa ?? this.pinMaxCurrentMa);
    }
    if (boardMeta && this.pinMaxCurrentMa === undefined && !contract.signals.some((s) => this.pinMaxMa.get(s.name) !== undefined)) {
      this.warnings.push(`board ${contract.board.boardId} has no maxPinCurrentMa in the catalog and no pinMaxCurrentMa was given: MCU pin currents are not checked`);
    }

    for (const a of contract.actuators) {
      if (a.kind !== "dc-motor") continue;
      const pin = (given: string | undefined, fallback: string) => (given?.includes(".") ? given : a.pcbComponent ? `${a.pcbComponent}.${given ?? fallback}` : undefined);
      const positive = pin(a.pcbPosPin, "pin1"), negative = pin(a.pcbNegPin, "pin2");
      if (!positive || !negative) {
        const why = `actuator ${a.name} names no board pins (pcbComponent, or pcbPosPin and pcbNegPin)`;
        this.warnings.push(`${why}: it is never driven`);
        this.unmodelled.set(a.name, why);
        continue;
      }
      if (a.windingResistanceOhms === undefined) {
        this.warnings.push(`actuator ${a.name} has no windingResistanceOhms: not modelled as a resistive DC load`);
        continue;
      }
      this.loads.push({ name: a.name, positive, negative, resistanceOhms: a.windingResistanceOhms });
      this.motorActuators.push(a);
    }
  }

  private solve(o: SimulateOptions): Promise<SimulateResult> {
    let key = "";
    if (o.supplies) for (const s of o.supplies) key += `S:${s.name ?? ""}|${s.positive}|${s.negative ?? ""}|${s.voltage}|${s.maxCurrentMa ?? ""};`;
    if (o.switches) for (const k of Object.keys(o.switches).sort()) key += `W:${k}=${String(o.switches[k])};`;
    if (o.loads) for (const l of o.loads) key += `L:${l.name ?? ""}|${l.positive}|${l.negative}|${l.resistanceOhms};`;
    let hit = this.cache.get(key);
    if (!hit) {
      this.solves++;
      hit = simulate(this.circuitJson, { ...o, solveOnly: true });
      if (this.cache.size >= CACHE_LIMIT) this.cache.delete(this.cache.keys().next().value!);
      this.cache.set(key, hit);
      void hit.catch(() => {
        if (this.cache.get(key) === hit) this.cache.delete(key);
      });
    }
    return hit;
  }

  /** What the board is to a motor, in ohms: from its current at a test voltage, and at `loadedV` with `loadOhms` on it. */
  private async probeTheveninOhms(baseSupplies: Supply[], switches: Record<string, boolean | string>, extraLoads: Load[], motorIdx: number, loadedV: number, loadOhms: number): Promise<number> {
    const l = this.loads[motorIdx];
    let key = `P:${l.name}|`;
    for (const s of baseSupplies) key += `${s.name ?? ""}=${s.voltage},`;
    for (const k of Object.keys(switches).sort()) key += `${k}=${String(switches[k])},`;
    for (const el of extraLoads) key += `${el.positive}:${el.negative}=${el.resistanceOhms},`;
    const cached = this.rThCache.get(key);
    if (cached !== undefined) return cached;

    const probeName = `${PROBE_SRC_PREFIX}${l.name}`, testV = 1.0;
    const sim = await this.solve({
      supplies: [...baseSupplies, { name: probeName, positive: l.positive, negative: l.negative, voltage: testV }],
      switches,
      loads: [...this.loads.map((x, j) => (j === motorIdx ? { ...x, resistanceOhms: OPEN_OHMS } : x)), ...extraLoads],
    });
    const iA = (sim.supplies.find((s) => s.name === probeName)?.currentMa ?? 0) / 1000;
    const vV = sim.outputs.find((o) => o.name === l.name)?.voltageV ?? testV;
    const dA = iA + loadedV / loadOhms;
    const rTh = Math.abs(dA) > 1e-6 ? Math.max(0, (vV - loadedV) / dA) : Infinity;
    if (this.rThCache.size >= CACHE_LIMIT) this.rThCache.delete(this.rThCache.keys().next().value!);
    this.rThCache.set(key, rTh);
    return rTh;
  }

  private async solvePhaseWithMotorSources(
    baseSupplies: Supply[],
    switches: Record<string, boolean | string>,
    baseLoads: Load[],
    extraLoads: Load[],
    sourceMotors: { idx: number; backEmfV: number; vOc: number; rArm: number }[],
  ): Promise<{ sim: SimulateResult; motorV: Map<number, number>; motorI: Map<number, number> }> {
    const motorV = new Map<number, number>(), motorI = new Map<number, number>();
    const srcName = (idx: number) => `${MOTOR_SRC_PREFIX}${this.loads[idx].name}`;
    const guesses = new Map<number, number>(sourceMotors.map((m) => [m.idx, m.vOc]));

    const evalPoint = async (m: { idx: number; backEmfV: number; rArm: number }, vm: number) => {
      guesses.set(m.idx, vm);
      const extraSup: Supply[] = sourceMotors.map((s) => ({
        name: srcName(s.idx),
        positive: this.loads[s.idx].positive,
        negative: this.loads[s.idx].negative,
        voltage: Number(guesses.get(s.idx)!.toPrecision(9)),
      }));
      const loads = [...baseLoads.map((l, j) => (guesses.has(j) ? { ...l, resistanceOhms: OPEN_OHMS } : l)), ...extraLoads];
      const sim = await this.solve({ supplies: [...baseSupplies, ...extraSup], switches, loads });
      const iSrcA = (sim.supplies.find((s) => s.name === srcName(m.idx))?.currentMa ?? 0) / 1000;
      const vAb = vm - 1e-3 * iSrcA;
      return { sim, vAb, iMotorA: -iSrcA, f: iSrcA - (m.backEmfV - vAb) / m.rArm };
    };

    let lastSim: SimulateResult | undefined;
    for (let outer = 0; outer < (sourceMotors.length > 1 ? 3 : 1); outer++) {
      for (const m of sourceMotors) {
        let lo = Math.min(m.vOc, m.backEmfV) - 1e-3, hi = Math.max(m.vOc, m.backEmfV) + 1e-3;
        const rE = await evalPoint(m, m.backEmfV);
        lastSim = rE.sim;
        if (Math.abs(rE.f) < 1e-5) { motorV.set(m.idx, rE.vAb); motorI.set(m.idx, rE.iMotorA); continue; }
        let fLo: number, fHi: number;
        if (m.backEmfV >= m.vOc) {
          hi = m.backEmfV; fHi = rE.f;
          const rLo = await evalPoint(m, lo);
          lastSim = rLo.sim; fLo = rLo.f;
          if (Math.abs(fLo) < 1e-5) { motorV.set(m.idx, rLo.vAb); motorI.set(m.idx, rLo.iMotorA); continue; }
        } else {
          lo = m.backEmfV; fLo = rE.f;
          const rHi = await evalPoint(m, hi);
          lastSim = rHi.sim; fHi = rHi.f;
          if (Math.abs(fHi) < 1e-5) { motorV.set(m.idx, rHi.vAb); motorI.set(m.idx, rHi.iMotorA); continue; }
        }
        const res = await solveBracketedRoot(lo, hi, fLo, fHi, 24, 5e-5, 1e-5, async (x) => {
          const r = await evalPoint(m, x);
          lastSim = r.sim;
          return r;
        });
        motorV.set(m.idx, res?.vAb ?? (lo + hi) / 2);
        motorI.set(m.idx, res?.iMotorA ?? 0);
      }
    }
    return { sim: lastSim!, motorV, motorI };
  }

  /** Solve the board with the firmware's pins and the physical switches in this state. */
  async stepElectronics(opts: ElectronicsStepOptions): Promise<ElectronicsStepResult> {
    const { contract } = this;
    const logicV = contract.board.logicVoltageV;
    const driven = contract.signals.filter((s) => isDrivenSignal(s, opts.outputs));
    const { weights, levels } = buildPwmPhases(driven, opts.outputs, contract.actuators, opts.pwmAlignment ?? this.defaultPwmAlignment);
    const railStates = mergeRailStates(this.rails, opts.railOverrides, this.ground);
    const dumpLoads: Load[] = railStates
      .filter((r) => r.busDumpResistanceOhms !== undefined && r.busDumpResistanceOhms > 0)
      .map((r) => ({ name: `${DUMP_LOAD_PREFIX}${r.supply.name}`, positive: r.supply.positive, negative: r.supply.negative ?? this.ground, resistanceOhms: r.busDumpResistanceOhms! }));
    const extraLoads: Load[] = [...dumpLoads, ...(opts.externalLoads ?? [])];
    const motorVolts = (sim: SimulateResult, name: string) => sim.outputs.find((o) => o.name === name)?.voltageV ?? 0;
    const backEmf = (name: string) => opts.backEmfV?.[name] ?? 0;

    const solveAllPhases = async (railVoltages: number[]): Promise<SolvedPhases> => {
      const supplies: Supply[][] = levels.map((phaseLvls) => [
        ...railStates.map((r, ri) => ({ ...r.supply, voltage: railVoltages[ri] })),
        ...driven.map((s): Supply => ({ name: s.name, positive: this.pinRef.get(s.name)!, negative: this.ground, voltage: (phaseLvls[s.name] ?? 0) * logicV, maxCurrentMa: this.pinMaxMa.get(s.name) })),
      ]);
      const hasBackEmf = this.loads.some((l) => (opts.backEmfV?.[l.name!] ?? 0) !== 0);
      const sameWeights = this.lastWeights?.length === weights.length && this.lastWeights.every((w, i) => w === weights[i]);
      let ohms = (hasBackEmf || weights.length > 1) && sameWeights && this.lastOhms?.length === weights.length
        ? this.lastOhms.map((row) => row.slice())
        : weights.map(() => this.loads.map((l) => l.resistanceOhms));
      let sims: SimulateResult[] = [], converged = false;
      for (let pass = 1; ; pass++) {
        sims = await Promise.all(supplies.map((sup, k) => this.solve({
          supplies: sup,
          switches: opts.switches,
          loads: [...this.loads.map((l, j) => ({ ...l, resistanceOhms: ohms[k][j] })), ...extraLoads],
        })));
        if (sims.some((sim) => sim.errors.length)) break;
        const next = sims.map((sim) => this.loads.map((l) => {
          const avgVolts = sims.reduce((t, x, k) => t + weights[k] * motorVolts(x, l.name!), 0);
          return motorLoadOhms(l.resistanceOhms, motorVolts(sim, l.name!), avgVolts, backEmf(l.name!));
        }));
        if (next.every((row, k) => row.every((r, j) => r === ohms[k][j]))) { converged = true; break; }
        if (pass === BACK_EMF_PASSES) break;
        ohms = next;
      }
      this.lastOhms = converged ? ohms : undefined;
      this.lastWeights = converged ? weights : undefined;

      const phaseBridgeModes: BridgeMode[][] = sims.map(() => this.loads.map(() => "drive"));
      const phaseRTh: number[][] = sims.map(() => this.loads.map(() => 0));
      const phaseMotorV: number[][] = sims.map((sim) => this.loads.map((l) => motorVolts(sim, l.name!)));
      const phaseMotorI: (number | undefined)[][] = sims.map(() => this.loads.map(() => undefined));

      if (!sims.some((sim) => sim.errors.length)) {
        const avgVoltsInitial = this.loads.map((l) => sims.reduce((t, x, k) => t + weights[k] * motorVolts(x, l.name!), 0));
        for (let k = 0; k < sims.length; k++) {
          const sourceMotors: { idx: number; backEmfV: number; vOc: number; rArm: number }[] = [];
          for (let j = 0; j < this.loads.length; j++) {
            const l = this.loads[j], vPhase = motorVolts(sims[k], l.name!), eV = backEmf(l.name!);
            // Under a hundredth of the current the motor stalls at, it may be no drive at all, but what leaks through a resistor into an
            // open bridge or a switch drops in a shorted one. The board says which by its ohms and the volts it gives with no motor on it.
            const slightV = Math.max(UNDRIVEN_VOLTS, ...railStates.map((r) => Math.abs(r.nominalVoltageV) / 100));
            const doubtful = Math.abs(vPhase / ohms[k][j]) < slightV / l.resistanceOhms;
            const rTh = doubtful ? await this.probeTheveninOhms(supplies[k], opts.switches, extraLoads, j, vPhase, ohms[k][j]) : 0;
            const isCoast = !Number.isFinite(rTh) || rTh > 100 * l.resistanceOhms;
            if (isCoast || (doubtful && Math.abs(vPhase * (1 + rTh / ohms[k][j])) < slightV)) {
              phaseRTh[k][j] = rTh;
              phaseBridgeModes[k][j] = isCoast ? "coast" : "brake";
              const maxRailV = Math.max(0, ...railVoltages);
              if ((!isCoast && Math.abs(eV) > UNDRIVEN_VOLTS) || (isCoast && maxRailV > 0 && Math.abs(eV) > maxRailV + 0.5)) {
                sourceMotors.push({ idx: j, backEmfV: eV, vOc: 0, rArm: l.resistanceOhms });
              }
            } else {
              phaseBridgeModes[k][j] = "drive";
              if (!(vPhase / (avgVoltsInitial[j] - eV) > 0) && Math.abs(eV) > UNDRIVEN_VOLTS) {
                sourceMotors.push({ idx: j, backEmfV: eV, vOc: vPhase, rArm: l.resistanceOhms });
              }
            }
          }
          if (sourceMotors.length > 0) {
            const solved = await this.solvePhaseWithMotorSources(supplies[k], opts.switches, this.loads.map((l, j) => ({ ...l, resistanceOhms: ohms[k][j] })), extraLoads, sourceMotors);
            sims[k] = solved.sim;
            for (const m of sourceMotors) {
              phaseMotorV[k][m.idx] = solved.motorV.get(m.idx)!;
              phaseMotorI[k][m.idx] = solved.motorI.get(m.idx)!;
            }
          }
        }
      }
      return { sims, phaseBridgeModes, phaseRTh, phaseMotorV, phaseMotorI };
    };

    const railVoltages = railStates.map((r) => r.nominalVoltageV);
    const busBlockedRails = new Set<string>();
    let solvedAll: SolvedPhases;
    try {
      solvedAll = await solveAllPhases(railVoltages);
      if (railStates.some((r) => r.internalResistanceOhms > 0 || r.supplyMode === "blocking") && !solvedAll.sims.some((s) => s.errors.length)) {
        const avgRailCurrentA = (sims: SimulateResult[], railName: string) =>
          sims.reduce((t, sim, k) => t + weights[k] * ((sim.supplies.find((s) => s.name === railName)?.currentMa ?? 0) / 1000), 0);
        if (railStates.some((r) => r.internalResistanceOhms > 0)) {
          for (let iter = 0; iter < 6; iter++) {
            let maxDelta = 0;
            for (let ri = 0; ri < railStates.length; ri++) {
              const r = railStates[ri];
              if (!(r.internalResistanceOhms > 0)) continue;
              const iA = avgRailCurrentA(solvedAll.sims, r.supply.name!);
              const targetV = Math.max(0.01, r.nominalVoltageV - (r.supplyMode === "blocking" ? Math.max(0, iA) : iA) * r.internalResistanceOhms);
              const nextV = railVoltages[ri] + 0.7 * (targetV - railVoltages[ri]);
              maxDelta = Math.max(maxDelta, Math.abs(nextV - railVoltages[ri]));
              railVoltages[ri] = Number(nextV.toPrecision(7));
            }
            if (maxDelta < 1e-4) break;
            solvedAll = await solveAllPhases(railVoltages);
          }
        }
        for (let ri = 0; ri < railStates.length; ri++) {
          const r = railStates[ri];
          if (r.supplyMode !== "blocking") continue;
          const iInit = avgRailCurrentA(solvedAll.sims, r.supply.name!);
          if (iInit >= -1e-5) continue;
          busBlockedRails.add(r.supply.name!);
          let lo = railVoltages[ri], hi = Math.max(lo + 0.5, Math.max(0, ...this.motorActuators.map((a) => Math.abs(backEmf(a.name)))) + 1.0);
          let fLo = iInit;
          railVoltages[ri] = hi;
          let simHi = await solveAllPhases(railVoltages), fHi = avgRailCurrentA(simHi.sims, r.supply.name!);
          for (let expand = 0; expand < 4 && fHi < 0; expand++) {
            lo = hi; fLo = fHi; hi *= 2; railVoltages[ri] = hi;
            simHi = await solveAllPhases(railVoltages);
            fHi = avgRailCurrentA(simHi.sims, r.supply.name!);
          }
          solvedAll = simHi;
          await solveBracketedRoot(lo, hi, fLo, fHi, 18, 5e-5, 1e-4, async (x) => {
            railVoltages[ri] = Number(x.toPrecision(7));
            solvedAll = await solveAllPhases(railVoltages);
            return { f: avgRailCurrentA(solvedAll.sims, r.supply.name!) };
          });
        }
      }
    } catch (e) {
      this.lastOhms = undefined;
      this.lastWeights = undefined;
      return {
        ok: false, inputs: {}, voltages: {}, leds: [], motors: {}, rails: {},
        faults: [{ code: "electrical-error", component: "board", message: (e as Error).message }],
        warnings: [...this.warnings], phases: [],
      };
    }
    return collectStepTelemetry(
      { contract, motorActuators: this.motorActuators, pinRef: this.pinRef, signalByName: this.signalByName, boardSourceRails: this.boardSourceRails, bridgeWarnings: this.warnings },
      opts, weights, railStates, railVoltages, busBlockedRails, solvedAll,
    );
  }
}
