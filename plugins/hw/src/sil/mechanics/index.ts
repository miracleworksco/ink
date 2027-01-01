// SIL mechanical engine: dispatches DC gearmotors, steppers, and servos, and evaluates endstops.

import type { ActuatorSpec, EndstopSpec, HardwareContract } from "../../schema.ts";
import type { SilFaultEvent } from "../bridge/index.ts";
import type { SilActuatorTelemetry } from "../protocol.ts";
import { stepDcActuator } from "./dc.ts";
import { integrateShaft, integrateShaftExact } from "./shaft.ts";
import { stepServoActuator, stepStepperActuator, stepperPullOutTorque } from "./stepper-servo.ts";
import {
  DEFAULT_HARD_STOP_MARGIN,
  DEFAULT_MECHANICAL_TIME_CONSTANT_S,
  DEFAULT_STALL_THRESHOLD_S,
  DRIVEN_VOLTS,
  hardStops,
  initialActuatorState,
  maxSpeed,
  type ActuatorDriveInput,
  type ActuatorState,
  type DcDriveInput,
  type MechanicsOptions,
  type ServoDriveInput,
  type StepperDriveInput,
} from "./types.ts";

export {
  DEFAULT_HARD_STOP_MARGIN,
  DEFAULT_MECHANICAL_TIME_CONSTANT_S,
  DEFAULT_STALL_THRESHOLD_S,
  DRIVEN_VOLTS,
  hardStops,
  initialActuatorState,
  integrateShaft,
  integrateShaftExact,
  maxSpeed,
  stepperPullOutTorque,
  type ActuatorDriveInput,
  type ActuatorState,
  type DcDriveInput,
  type MechanicsOptions,
  type ServoDriveInput,
  type StepperDriveInput,
};

/** Advance one actuator by dtS under its drive input. Mutates and returns state. */
export function stepActuator(
  a: ActuatorSpec,
  st: ActuatorState,
  drive: ActuatorDriveInput,
  dtS: number,
  o: MechanicsOptions = {},
): { state: ActuatorState; faults: SilFaultEvent[] } {
  if (!(dtS > 0)) throw new Error("dt must be positive");
  if (a.kind === "stepper") {
    const inp: StepperDriveInput = typeof drive === "number"
      ? { kind: "stepper", enabled: true, stepLevel: drive }
      : drive.kind === "stepper" ? drive : { kind: "stepper", enabled: false };
    return stepStepperActuator(a, st, inp, dtS, o);
  }
  if (a.kind === "servo") {
    const inp: ServoDriveInput = typeof drive === "number"
      ? { kind: "servo", enabled: true, duty: drive }
      : drive.kind === "servo" ? drive : { kind: "servo", enabled: false };
    return stepServoActuator(a, st, inp, dtS, o);
  }
  const dcInput: DcDriveInput = typeof drive === "number"
    ? { voltageV: drive }
    : drive.kind === undefined || drive.kind === "dc-motor" ? (drive as DcDriveInput) : { voltageV: 0, bridgeMode: "coast" };
  return stepDcActuator(a, st, dcInput, dtS, o);
}

/** Which limit switches the axis is pressing, by endstop name (with hysteresis latching). */
export function evaluateEndstops(endstops: EndstopSpec[], positions: Record<string, number>, previous: Record<string, boolean> = {}): Record<string, boolean> {
  const out: Record<string, boolean> = {};
  for (const e of endstops) {
    const p = positions[e.actuator];
    if (p === undefined) throw new Error(`endstop ${e.name}: no actuator ${e.actuator}`);
    const h = Math.abs(e.hysteresis);
    const actuates = e.triggerDirection === "max" ? p >= e.position : p <= e.position;
    const releases = e.triggerDirection === "max" ? p < e.position - h : p > e.position + h;
    out[e.name] = actuates ? true : releases ? false : previous[e.name] ?? false;
  }
  return out;
}

/** Every actuator and endstop of a contract, stepped together. */
export class Mechanics {
  readonly states: Record<string, ActuatorState> = {};
  private latched: Record<string, boolean> = {};

  constructor(readonly contract: HardwareContract, readonly options: MechanicsOptions = {}) {
    for (const a of contract.actuators) this.states[a.name] = initialActuatorState(a, options.initialPositions?.[a.name]);
    for (const name of Object.keys(options.initialPositions ?? {})) {
      if (!this.states[name]) throw new Error(`initialPositions: no actuator ${name} (actuators: ${contract.actuators.map((a) => a.name).join(", ") || "none"})`);
    }
    this.latched = evaluateEndstops(contract.endstops, this.positions());
  }

  positions(): Record<string, number> {
    return Object.fromEntries(Object.entries(this.states).map(([k, s]) => [k, s.position]));
  }

  /** Each DC motor's back-EMF in volts at its present speed, signed like the voltage that drives it that way. */
  backEmf(): Record<string, number> {
    const out: Record<string, number> = {};
    for (const a of this.contract.actuators) {
      if (a.kind !== "dc-motor") { out[a.name] = 0; continue; }
      const turnsPerS = this.states[a.name].velocity / (a.directionSign * a.unitsPerRev);
      out[a.name] = a.noLoadRpm ? (a.ratedVoltageV * turnsPerS * 60) / a.noLoadRpm : 0;
    }
    return out;
  }

  /** Limit-switch states keyed by board switch name, ready to hand to simulate() as `switches`. */
  endstops(): Record<string, boolean> {
    const out: Record<string, boolean> = {};
    for (const e of this.contract.endstops) out[e.pcbSwitch] = (out[e.pcbSwitch] ?? false) || this.latched[e.name];
    return out;
  }

  /** Advance every actuator by dtS under its drive input (missing: 0 V / idle), then move the limit switches. */
  step(drives: Record<string, ActuatorDriveInput>, dtS: number): { actuators: Record<string, SilActuatorTelemetry>; faults: SilFaultEvent[] } {
    const faults: SilFaultEvent[] = [];
    const actuators: Record<string, SilActuatorTelemetry> = {};
    for (const a of this.contract.actuators) {
      const inp = drives[a.name] ?? (a.kind === "dc-motor" ? 0 : a.kind === "stepper" ? { kind: "stepper" as const, enabled: false } : { kind: "servo" as const, enabled: false });
      const { state: s, faults: f } = stepActuator(a, this.states[a.name], inp, dtS, this.options);
      faults.push(...f);
      const V = typeof inp === "number" ? inp : (inp.kind === undefined || inp.kind === "dc-motor" ? (inp as DcDriveInput).voltageV : 0);
      const polarity: 1 | -1 | 0 = a.kind === "dc-motor"
        ? (s.bridgeMode === "drive" ? (V >= DRIVEN_VOLTS ? 1 : V <= -DRIVEN_VOLTS ? -1 : 0) : 0)
        : (s.velocity > 1e-9 ? 1 : s.velocity < -1e-9 ? -1 : 0);
      actuators[a.name] = {
        name: a.name, position: s.position, velocity: s.velocity, voltageV: V, currentMa: s.currentMa, torqueNm: s.torqueNm,
        polarity, stalled: s.stalled, atMinHardStop: s.atMinHardStop, atMaxHardStop: s.atMaxHardStop,
        backEmfV: s.backEmfV, bridgeMode: s.bridgeMode, regenerating: s.regenerating,
        ...(a.kind === "stepper" ? { missedSteps: s.missedSteps } : {}),
        ...(a.kind === "servo" && s.targetPosition !== undefined ? { targetPosition: s.targetPosition } : {}),
      };
    }
    this.latched = evaluateEndstops(this.contract.endstops, this.positions(), this.latched);
    return { actuators, faults };
  }
}
