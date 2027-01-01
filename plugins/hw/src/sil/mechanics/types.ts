// Shared types, constants, and state constructors for SIL actuator mechanics.

import type { ActuatorSpec } from "../../schema.ts";
import type { BridgeMode } from "../protocol.ts";

/** A motor with at least this across it is being driven (the stall detector's threshold). */
export const DRIVEN_VOLTS = 0.5;
export const DEFAULT_STALL_THRESHOLD_S = 0.15;
/** Typical of small brushed gearmotors (tens of milliseconds); used when the contract carries no rotor inertia. */
export const DEFAULT_MECHANICAL_TIME_CONSTANT_S = 0.03;
/** How far past its travel an axis reaches its hard stop when the contract gives none. */
export const DEFAULT_HARD_STOP_MARGIN = 5;
export const UNDRIVEN_VOLTS = 1e-3;

export interface DcDriveInput {
  kind?: "dc-motor";
  voltageV: number;
  bridgeMode?: BridgeMode;
  theveninResistanceOhms?: number;
  clampVoltageV?: number;
  busBlocked?: boolean;
  externalLoadTorqueNm?: number;
}

export interface StepperDriveInput {
  kind: "stepper";
  enabled?: boolean;
  dir?: 1 | -1;
  stepPulses?: number;
  stepLevel?: number;
  stepRateHz?: number;
  externalLoadTorqueNm?: number;
}

export interface ServoDriveInput {
  kind: "servo";
  enabled?: boolean;
  targetPosition?: number;
  duty?: number;
  pulseUs?: number;
  externalLoadTorqueNm?: number;
}

export type ActuatorDriveInput = number | DcDriveInput | StepperDriveInput | ServoDriveInput;

export interface ActuatorState {
  position: number;
  velocity: number;
  stalled: boolean;
  stallDurationS: number;
  atMinHardStop: boolean;
  atMaxHardStop: boolean;
  hardStopImpactCount: number;
  currentMa: number;
  torqueNm: number;
  backEmfV: number;
  bridgeMode: BridgeMode;
  regenerating: boolean;
  overCurrent: boolean;
  overTorque: boolean;
  stepCount: number;
  missedSteps: number;
  prevStepLevel: number;
  stepPhase: number;
  targetPosition?: number;
}

export interface MechanicsOptions {
  stallThresholdS?: number;
  mechanicalTimeConstantS?: number;
  initialPositions?: Record<string, number>;
  externalLoadTorqueNm?: Record<string, number>;
  viscousDampingNmPerRadS?: number;
}

export const hardStops = (a: ActuatorSpec) => ({
  min: a.hardStopMin ?? a.travelMin - DEFAULT_HARD_STOP_MARGIN,
  max: a.hardStopMax ?? a.travelMax + DEFAULT_HARD_STOP_MARGIN,
});

/** Free speed of the axis at rated voltage (or maxRpm for stepper/servo), in units per second. */
export const maxSpeed = (a: ActuatorSpec) => (((a.noLoadRpm ?? a.maxRpm ?? 0) / 60) * a.unitsPerRev);

export function initialActuatorState(a: ActuatorSpec, position?: number): ActuatorState {
  const { min, max } = hardStops(a);
  const p = position ?? a.initialPosition ?? a.travelMin;
  if (!Number.isFinite(p) || p < min || p > max) throw new Error(`actuator ${a.name}: initial position ${p} is outside its hard stops ${min}..${max}`);
  return {
    position: p,
    velocity: 0,
    stalled: false,
    stallDurationS: 0,
    atMinHardStop: false,
    atMaxHardStop: false,
    hardStopImpactCount: 0,
    currentMa: 0,
    torqueNm: 0,
    backEmfV: 0,
    bridgeMode: "coast",
    regenerating: false,
    overCurrent: false,
    overTorque: false,
    stepCount: 0,
    missedSteps: 0,
    prevStepLevel: 0,
    stepPhase: 0,
  };
}
