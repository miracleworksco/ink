// Shared types, constants, and predicates for the SIL electronics bridge.

import type { Load, SimulateResult, Supply } from "@electronics/simulate.ts";
import type { SignalBinding, SupplyMode } from "../../schema.ts";
import type { BridgeMode, SilFault, SilLedTelemetry, SilRailTelemetry } from "../protocol.ts";

/** A fault as the electrical or mechanical model sees it; the runner stamps the step and time. */
export type SilFaultEvent = Omit<SilFault, "step" | "time_s">;
export type PwmAlignment = "edge" | "center";

export interface RailOverride extends Supply {
  supplyMode?: SupplyMode;
  internalResistanceOhms?: number;
  maxRegenVoltageV?: number;
  busDumpResistanceOhms?: number;
}

export interface ElectronicsStepOptions {
  /** Firmware pin values by signal name: 0/1, or a 0..1 duty on a `pwm` signal. A missing output is driven low. */
  outputs: Record<string, number>;
  /** Switch states by board switch name, exactly as simulate() takes them (true = actuated). */
  switches: Record<string, boolean | string>;
  externalLoads?: Load[];
  /** Each turning motor's back-EMF in volts, by actuator name, signed like its terminal voltage. Missing: at rest. */
  backEmfV?: Record<string, number>;
  /** Replace a contract rail's supply (matched by name, else by positive terminal), or add another supply. */
  railOverrides?: RailOverride[];
  /** Override PWM phase alignment for this step ("edge" default, or "center"). */
  pwmAlignment?: PwmAlignment;
}

export interface MotorDrive {
  /** Time-averaged voltage from the motor's positive pin to its negative pin (0 V when open-bridge coasting unclamped). */
  voltageV: number;
  /** Time-averaged signed motor current (mA): (V - E) / R when conducting, 0 when open-bridge coasting unclamped. */
  currentMa: number;
  polarity: 1 | -1 | 0;
  /** Detected electrical bridge state for DC motors: driven, actively braked (shorted), or open-bridge coasting (high-Z). */
  bridgeMode?: BridgeMode;
  /** Effective Thévenin impedance (ohms) seen by the motor looking into the board (Infinity for open-bridge coast). */
  theveninResistanceOhms?: number;
  /** Body-diode clamping voltage (V) for open-bridge coasting when a motor rail is present. */
  clampVoltageV?: number;
  /** True when a blocking supply cut off reverse regenerative current into the rail. */
  busBlocked?: boolean;
  /** True when returning electrical power to a supply rail. */
  regenerating?: boolean;
}

export interface ElectronicsStepResult {
  /** True when this state raises no electrical fault. */
  ok: boolean;
  /** Per input signal: 0 or 1 for a digital input, volts for an `adc` input. */
  inputs: Record<string, number>;
  /** Per input signal: the solved voltage at its MCU pin. */
  voltages: Record<string, number>;
  leds: SilLedTelemetry[];
  /** Per actuator name. */
  motors: Record<string, MotorDrive>;
  /** Signed bus voltage & current telemetry per power rail. */
  rails: Record<string, SilRailTelemetry>;
  /** Every fault condition present in this state (a level, not an event: the same fault shows on every step it lasts). */
  faults: SilFaultEvent[];
  warnings: string[];
  /** The solve of each PWM phase and the fraction of the period it lasts (one phase when nothing is mid-duty). */
  phases: { weight: number; sim: SimulateResult }[];
}

export interface ElectronicsBridgeOptions {
  /** Max MCU pin source/sink current in mA (default: board catalog max for contract.board.boardId). */
  pinMaxCurrentMa?: number;
  /** Default PWM alignment ("edge" default, or "center"). */
  pwmAlignment?: PwmAlignment;
}

/** What the contract says of a supply that is a part on the board. */
export interface BoardSourceRail { railName: string; maxCurrentMa?: number; supplyMode: SupplyMode | "unspecified" }

export interface RailState {
  supply: Supply;
  nominalVoltageV: number;
  supplyMode: SupplyMode | "unspecified";
  internalResistanceOhms: number;
  maxRegenVoltageV?: number;
  busDumpResistanceOhms?: number;
}

export interface SolvedPhases {
  sims: SimulateResult[];
  phaseBridgeModes: BridgeMode[][];
  phaseRTh: number[][];
  phaseMotorV: number[][];
  phaseMotorI: (number | undefined)[][];
}

/** 20 mA: the current at which simulate.ts calls an indicator LED fully bright (its LED_NOMINAL_A). */
export const LED_FULL_MA = 20;
export const CACHE_LIMIT = 512;
/** A motor drawing nothing. */
export const OPEN_OHMS = 1e9;
/** Below this across a motor it is not being driven, and its load decides nothing. */
export const UNDRIVEN_VOLTS = 1e-3;
export const BACK_EMF_PASSES = 6;
export const MOTOR_SRC_PREFIX = "__motor_emf_";
export const PROBE_SRC_PREFIX = "__bridge_probe_";
export const DUMP_LOAD_PREFIX = "__rail_dump_";
export const BODY_DIODE_DROP_V = 0.7;

/**
 * The resistor that carries a motor's current (avgVolts - E) / R at the voltage of the phase that drives it.
 * Rounded to nine digits, past anything simulate() reports (four), so a speed that has settled to the last bit gives one value.
 */
export function motorLoadOhms(windingOhms: number, phaseVolts: number, avgVolts: number, backEmfV: number): number {
  if (Math.abs(phaseVolts) < UNDRIVEN_VOLTS) return windingOhms;
  const ratio = phaseVolts / (avgVolts - backEmfV);
  if (!(ratio > 0)) return OPEN_OHMS;
  return Math.min(OPEN_OHMS, Number((windingOhms * ratio).toPrecision(9)));
}

export const clamp01 = (x: number) => (Number.isFinite(x) ? Math.min(1, Math.max(0, x)) : 0);
export const isGroundRail = (r: { name: string; voltageV: number }) => r.voltageV === 0 || /^(net\.)?(a|d|p)?(gnd|ground|vss)$/i.test(r.name);
export const isInternalSupply = (name: string) => name.startsWith(MOTOR_SRC_PREFIX) || name.startsWith(PROBE_SRC_PREFIX);

/** Does the firmware drive this signal's pin? */
export function isDrivenSignal(s: SignalBinding, outputs: Record<string, number> = {}): boolean {
  if (s.direction === "output" || s.direction === "pwm") return true;
  return (s.direction === "bidirectional" || s.direction === "step-dir") && outputs[s.name] !== undefined;
}

/** Does the firmware read this signal's pin? */
export function isSensedSignal(s: SignalBinding, outputs: Record<string, number> = {}): boolean {
  if (s.direction === "input" || s.direction === "adc") return true;
  return s.direction === "bidirectional" && outputs[s.name] === undefined;
}
