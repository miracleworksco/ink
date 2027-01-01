// Aggregate multi-phase DC solve outputs into SIL step telemetry (inputs, LEDs, rails, motors, faults).

import { LED_LIT_MA, LED_OFF_MA, type SimulateResult } from "@electronics/simulate.ts";
import type { ActuatorSpec, HardwareContract, SignalBinding } from "../../schema.ts";
import type { BridgeMode, SilLedTelemetry, SilRailTelemetry } from "../protocol.ts";
import {
  BODY_DIODE_DROP_V,
  LED_FULL_MA,
  UNDRIVEN_VOLTS,
  isInternalSupply,
  isSensedSignal,
  type BoardSourceRail,
  type ElectronicsStepOptions,
  type ElectronicsStepResult,
  type MotorDrive,
  type RailState,
  type SilFaultEvent,
  type SolvedPhases,
} from "./types.ts";

export interface TelemetryContext {
  contract: HardwareContract;
  motorActuators: ActuatorSpec[];
  pinRef: Map<string, string>;
  signalByName: Map<string, SignalBinding>;
  boardSourceRails: Map<string, BoardSourceRail>;
  bridgeWarnings: string[];
}

const unsaidMode = (rail: string) => `motors push current back into ${rail}, and nothing says its supply takes it: this run held its voltage as though it did, so what follows is not known. `
  + "Give supply-mode: regenerative if the supply takes current back, blocking if the rail would rise instead";

export function collectStepTelemetry(
  ctx: TelemetryContext,
  opts: ElectronicsStepOptions,
  weights: number[],
  railStates: RailState[],
  railVoltages: number[],
  busBlockedRails: Set<string>,
  solvedAll: SolvedPhases,
): ElectronicsStepResult {
  const { contract } = ctx;
  const logicV = contract.board.logicVoltageV;
  const phases = solvedAll.sims.map((sim, k) => ({ weight: weights[k], sim }));
  const single = phases.length === 1;
  const avg = (f: (sim: SimulateResult, k: number) => number) =>
    (single ? f(phases[0].sim, 0) : phases.reduce((t, p, k) => t + p.weight * f(p.sim, k), 0));
  const backEmf = (name: string) => opts.backEmfV?.[name] ?? 0;

  const faults: SilFaultEvent[] = [];
  const seenErrors = new Set<string>();
  for (const { sim } of phases) {
    for (const message of sim.errors) {
      if (seenErrors.has(message)) continue;
      seenErrors.add(message);
      faults.push({ code: "electrical-error", component: "board", message });
    }
  }

  const inputs: Record<string, number> = {};
  const voltages: Record<string, number> = {};
  for (const s of contract.signals) {
    if (!isSensedSignal(s, opts.outputs)) continue;
    const ref = ctx.pinRef.get(s.name)!;
    const v = avg((sim) => sim.pins[ref] ?? sim.nodes[s.net] ?? 0);
    voltages[s.name] = v;
    inputs[s.name] = s.direction === "adc" ? v : v >= 0.5 * logicV ? 1 : 0;
  }

  const first = phases[0].sim;
  const leds: SilLedTelemetry[] = first.leds.map((l0, i) => {
    const each = phases.map((p) => p.sim.leds[i]).filter((l): l is NonNullable<typeof l> => l !== undefined);
    const currentMa = avg((sim) => sim.leds[i]?.currentMa ?? 0);
    const peak = each.reduce((a, b) => (b.currentMa > a.currentMa ? b : a), l0);
    const bad = (status: string) => each.find((l) => l.status === status);
    let status: string, diagnostic: string | undefined;
    if (bad("open-circuit")) { status = "open-circuit"; diagnostic = bad("open-circuit")!.diagnostic; }
    else if (peak.status === "over-current") { status = "over-current"; diagnostic = peak.diagnostic; }
    else if (bad("reverse-biased")) { status = "reverse-biased"; diagnostic = bad("reverse-biased")!.diagnostic; }
    else status = single ? l0.status : currentMa >= LED_LIT_MA ? "lit" : currentMa >= LED_OFF_MA ? "dim" : "off";
    if (diagnostic) faults.push({ code: `led-${status}` as SilFaultEvent["code"], component: l0.name, message: `${l0.name}: ${diagnostic}` });
    const lit = status === "lit" || status === "dim" || status === "over-current";
    return {
      name: l0.name,
      color: l0.color,
      lit,
      status,
      currentMa,
      voltageV: avg((sim) => sim.leds[i]?.voltageV ?? 0),
      brightness: single ? l0.brightness : lit ? Math.min(1, Math.cbrt(Math.max(0, currentMa) / LED_FULL_MA)) : 0,
    };
  });

  const railsTelemetry: Record<string, SilRailTelemetry> = {};
  const anyBlockingWithoutDump = railStates.some((r) => busBlockedRails.has(r.supply.name!) && !r.busDumpResistanceOhms);
  for (let ri = 0; ri < railStates.length; ri++) {
    const r = railStates[ri], name = r.supply.name!;
    const rawMa = avg((sim) => sim.supplies.find((s) => s.name === name)?.currentMa ?? 0);
    const currentMa = r.supplyMode === "blocking" && busBlockedRails.has(name) && rawMa < 0.2 ? 0 : rawMa;
    const voltageV = railVoltages[ri];
    const regenerating = r.supplyMode !== "blocking" && currentMa < -1e-3;
    railsTelemetry[name] = {
      name,
      nominalVoltageV: r.nominalVoltageV,
      voltageV,
      currentMa,
      powerW: (voltageV * currentMa) / 1000,
      regenerating,
      supplyMode: r.supplyMode,
    };
    if (regenerating && r.supplyMode === "unspecified") faults.push({ code: "supply-mode-unknown", component: name, message: unsaidMode(name) });
    if (r.maxRegenVoltageV !== undefined && voltageV > r.maxRegenVoltageV + 1e-6) {
      faults.push({
        code: "supply-over-voltage",
        component: name,
        message: `supply ${name} pumped to ${+voltageV.toPrecision(4)} V, over its ${r.maxRegenVoltageV} V limit`,
      });
    }
  }

  const motors: Record<string, MotorDrive> = {};
  for (const a of contract.actuators) motors[a.name] = { voltageV: 0, currentMa: 0, polarity: 0 };
  const maxRailNominalV = Math.max(0, ...railStates.map((r) => r.nominalVoltageV));
  for (let j = 0; j < ctx.motorActuators.length; j++) {
    const a = ctx.motorActuators[j];
    const out = (sim: SimulateResult) => sim.outputs.find((o) => o.name === a.name);
    const allCoast = solvedAll.phaseBridgeModes.every((row) => row[j] === "coast");
    const anyDrive = solvedAll.phaseBridgeModes.some((row) => row[j] === "drive");
    const eV = backEmf(a.name);
    const hasDirectSource = solvedAll.phaseMotorI.some((row) => row[j] !== undefined);
    let bridgeMode: BridgeMode, voltageV: number, currentMa: number, theveninResistanceOhms: number, polarity: 1 | -1 | 0, regenerating = false;

    if (allCoast) {
      bridgeMode = "coast";
      theveninResistanceOhms = Infinity;
      const clampedCurrentA = hasDirectSource ? avg((_sim, k) => solvedAll.phaseMotorI[k][j] ?? 0) : 0;
      const clamped = Math.abs(clampedCurrentA) > 1e-4;
      voltageV = clamped ? avg((_sim, k) => solvedAll.phaseMotorV[k][j]) : 0;
      currentMa = clamped ? 1000 * clampedCurrentA : 0;
      polarity = 0;
      regenerating = clamped && !anyBlockingWithoutDump;
    } else if (!anyDrive) {
      bridgeMode = "brake";
      theveninResistanceOhms = avg((_sim, k) => solvedAll.phaseRTh[k][j]);
      voltageV = avg((_sim, k) => solvedAll.phaseMotorV[k][j]);
      if (hasDirectSource && Math.abs(eV) > UNDRIVEN_VOLTS) {
        const iA = avg((_sim, k) => solvedAll.phaseMotorI[k][j] ?? 0);
        if (Math.abs(iA) > 1e-4) theveninResistanceOhms = Math.max(0, -voltageV / iA);
      }
      currentMa = hasDirectSource
        ? 1000 * avg((_sim, k) => solvedAll.phaseMotorI[k][j] ?? 0)
        : (1000 * (voltageV - eV)) / (a.windingResistanceOhms! + theveninResistanceOhms);
      polarity = 0;
    } else {
      const avgV = avg((_sim, k) => solvedAll.phaseMotorV[k][j]);
      // Both ways for equal times is no volts on average, yet the motor is powered: no short, and no power-off brake.
      const balanced = a.pwmMode === "locked-antiphase" && Math.abs(avgV) < UNDRIVEN_VOLTS;
      bridgeMode = "drive";
      theveninResistanceOhms = 0;
      voltageV = avgV;
      currentMa = hasDirectSource
        ? 1000 * avg((_sim, k) => solvedAll.phaseMotorI[k][j] ?? (avgV - eV) / a.windingResistanceOhms!)
        : (1000 * (voltageV - eV)) / a.windingResistanceOhms!;
      const powered = phases.some((p, k) => solvedAll.phaseBridgeModes[k][j] === "drive" && (out(p.sim)?.powered || Math.abs(solvedAll.phaseMotorV[k][j]) >= 0.5));
      polarity = balanced
        ? 0
        : single
          ? (hasDirectSource ? (voltageV > 0.5 ? 1 : voltageV < -0.5 ? -1 : 0) : (out(first)?.polarity ?? 0))
          : (!powered ? 0 : voltageV > 0 ? 1 : -1);
      regenerating = !anyBlockingWithoutDump && voltageV * currentMa < -1e-3;
    }
    motors[a.name] = {
      voltageV,
      currentMa,
      polarity,
      bridgeMode,
      theveninResistanceOhms,
      clampVoltageV: maxRailNominalV > 0 ? maxRailNominalV + 2 * BODY_DIODE_DROP_V : undefined,
      busBlocked: anyBlockingWithoutDump,
      regenerating,
    };
  }

  for (const s0 of first.supplies) {
    if (isInternalSupply(s0.name)) continue;
    const matches = phases.map((p) => p.sim.supplies.find((x) => x.name === s0.name && x.from === s0.from)).filter((x): x is NonNullable<typeof x> => x !== undefined);
    if (!matches.length) continue;
    const peak = matches.reduce((a, b) => (Math.abs(b.currentMa) > Math.abs(a.currentMa) ? b : a));
    const boardLimit = s0.from === "board" ? ctx.boardSourceRails.get(s0.name) : undefined;
    if (boardLimit && boardLimit.supplyMode !== "regenerative" && avg((sim) => sim.supplies.find((x) => x.name === s0.name && x.from === s0.from)?.currentMa ?? 0) < -1e-3) {
      faults.push({ code: "supply-mode-unknown", component: boardLimit.railName, message: boardLimit.supplyMode === "unspecified" ? unsaidMode(boardLimit.railName)
        : `motors push current back into ${boardLimit.railName}, which blocks it: the rail would rise, and for a supply that is a part on the board (${s0.name}) this run does not work out how far. Leave the part out and let the contract supply the rail` });
    }
    const limitMa = peak.maxCurrentMa ?? boardLimit?.maxCurrentMa ?? null;
    if (!peak.overCurrent && !(limitMa !== null && Math.abs(peak.currentMa) > limitMa)) continue;
    const sig = s0.from === "options" ? ctx.signalByName.get(s0.name) : undefined;
    const name = boardLimit?.railName ?? s0.name;
    const what = sig ? `MCU pin ${sig.name} (${ctx.pinRef.get(sig.name)})` : `supply ${name}`;
    faults.push({ code: "supply-over-current", component: name, message: `${what} carries ${Math.abs(peak.currentMa)} mA, over its ${limitMa} mA limit` });
  }
  first.resistors.forEach((r0, i) => {
    const powerMw = avg((sim) => sim.resistors[i]?.powerMw ?? 0);
    if (r0.ratingMw === null || !(single ? r0.overPower : powerMw > r0.ratingMw)) return;
    faults.push({ code: "resistor-over-power", component: r0.name, message: `${r0.name} dissipates ${+powerMw.toPrecision(4)} mW, over its ${r0.ratingMw} mW rating` });
  });

  const warnings = [...new Set([...ctx.bridgeWarnings, ...phases.flatMap((p) => p.sim.warnings)])];
  return { ok: faults.length === 0, inputs, voltages, leds, motors, rails: railsTelemetry, faults, warnings, phases };
}
