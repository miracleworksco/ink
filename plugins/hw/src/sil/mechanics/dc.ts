// Brushed DC gearmotor actuator mechanics: drive, shorted-bridge brake, and body-diode-clamped coasting.

import type { ActuatorSpec } from "../../schema.ts";
import type { SilFaultEvent } from "../bridge/index.ts";
import type { BridgeMode } from "../protocol.ts";
import { applyHardStops, integrateShaftExact } from "./shaft.ts";
import {
  DEFAULT_MECHANICAL_TIME_CONSTANT_S,
  DEFAULT_STALL_THRESHOLD_S,
  DRIVEN_VOLTS,
  UNDRIVEN_VOLTS,
  maxSpeed,
  type ActuatorState,
  type DcDriveInput,
  type MechanicsOptions,
} from "./types.ts";

/** Integrate open-bridge coasting with optional symmetrical body-diode voltage clamp at |E| = clampV. */
function integrateCoastWithClamp(
  omega0: number,
  tauExt: number,
  friction: number,
  bMech: number,
  bEm: number,
  kT: number,
  rEff: number,
  kE: number,
  clampV: number,
  J: number,
  dt: number,
): { omega: number; angle: number; clamped: boolean } {
  if (!Number.isFinite(clampV) || clampV <= 0 || !(kE > 0)) {
    return { ...integrateShaftExact(omega0, tauExt, friction, bMech, J, dt), clamped: false };
  }
  const omegaClamp = clampV / kE;
  const probe = integrateShaftExact(omega0, tauExt, friction, bMech, J, dt);
  if (Math.abs(omega0) <= omegaClamp && Math.abs(probe.omega) <= omegaClamp) return { ...probe, clamped: false };
  let omega = omega0, angle = 0, clamped = false;
  const subSteps = Math.max(8, Math.ceil(dt / 0.001)), h = dt / subSteps;
  for (let i = 0; i < subSteps; i++) {
    const active = Math.abs(omega) > omegaClamp;
    if (active) clamped = true;
    const step = active
      ? integrateShaftExact(omega, (kT * (Math.sign(omega) * clampV)) / rEff + tauExt, friction, bEm + bMech, J, h)
      : integrateShaftExact(omega, tauExt, friction, bMech, J, h);
    omega = step.omega;
    angle += step.angle;
  }
  return { omega, angle, clamped };
}

export function stepDcActuator(
  a: ActuatorSpec,
  st: ActuatorState,
  input: DcDriveInput,
  dtS: number,
  o: MechanicsOptions,
): { state: ActuatorState; faults: SilFaultEvent[] } {
  if (a.noLoadRpm === undefined || a.stallTorqueNm === undefined || a.windingResistanceOhms === undefined || a.stallCurrentMa === undefined || a.continuousCurrentMa === undefined) {
    throw new Error(`actuator ${a.name}: SIL mechanics require DC motor fields (noLoadRpm, stallTorqueNm, windingResistanceOhms, stallCurrentMa, continuousCurrentMa)`);
  }
  const faults: SilFaultEvent[] = [];
  const V = Number.isFinite(input.voltageV) ? input.voltageV : 0;
  const bridgeMode: BridgeMode = input.bridgeMode ?? (Math.abs(V) >= UNDRIVEN_VOLTS ? "drive" : "brake");
  const rArm = a.windingResistanceOhms, rEff = rArm + Math.max(0, input.theveninResistanceOhms ?? 0);
  const omegaNoLoad = (a.noLoadRpm * 2 * Math.PI) / 60;
  const kE = a.ratedVoltageV / omegaNoLoad;
  const kT = (a.stallTorqueNm * rArm) / a.ratedVoltageV;
  const bEmNom = a.stallTorqueNm / omegaNoLoad;
  const bEmEff = (kT * kE) / rEff;
  const J = a.rotorInertiaKgM2 ?? bEmNom * (o.mechanicalTimeConstantS ?? DEFAULT_MECHANICAL_TIME_CONSTANT_S);
  const bMech = o.viscousDampingNmPerRadS ?? a.viscousDampingNmPerRadS ?? 0;
  const perRad = (a.directionSign * a.unitsPerRev) / (2 * Math.PI);
  const tauExt = input.externalLoadTorqueNm ?? o.externalLoadTorqueNm?.[a.name] ?? a.externalLoadTorqueNm ?? 0;
  // A power-off brake is released by power, not by the volts it comes to on average.
  const unpowered = bridgeMode !== "drive";
  const friction = Math.abs(a.loadTorqueNm ?? 0) + (unpowered ? Math.abs(a.brakeTorqueNm ?? 0) : 0);
  const omega0 = st.velocity / perRad;
  const clampV = input.clampVoltageV ?? Infinity;
  const busBlocked = Boolean(input.busBlocked);

  let nextOmega: number, nextAngle: number, coastClamped = false;
  let currentA: (omega: number) => number;
  if (bridgeMode === "coast") {
    const res = integrateCoastWithClamp(omega0, tauExt, friction, bMech, bEmEff, kT, rEff, kE, busBlocked ? Infinity : clampV, J, dtS);
    nextOmega = res.omega; nextAngle = res.angle; coastClamped = res.clamped;
    currentA = (w) => {
      const e = kE * w;
      return !busBlocked && Number.isFinite(clampV) && Math.abs(e) > clampV ? (Math.sign(e) * clampV - e) / rEff : 0;
    };
  } else if (bridgeMode === "drive" && busBlocked && Math.abs(V) >= UNDRIVEN_VOLTS && (V - kE * omega0) * Math.sign(V) < 0) {
    const res = integrateShaftExact(omega0, tauExt, friction, bMech, J, dtS);
    nextOmega = res.omega; nextAngle = res.angle;
    currentA = (w) => { const e = kE * w; return (V - e) * Math.sign(V) < 0 ? 0 : (V - e) / rEff; };
  } else {
    const res = integrateShaftExact(omega0, (kT * V) / rEff + tauExt, friction, bEmEff + bMech, J, dtS);
    nextOmega = res.omega; nextAngle = res.angle;
    currentA = (w) => (V - kE * w) / rEff;
  }

  const staticDrive = (bridgeMode === "drive" ? (kT * V) / rEff : 0) + tauExt;
  const rawOmega = Math.abs(nextOmega) < 1e-9 * omegaNoLoad && Math.abs(staticDrive) <= friction ? 0 : nextOmega;
  const { position, velocity, omega } = applyHardStops(a, st, st.position + nextAngle * perRad, rawOmega * perRad, rawOmega, faults);

  const iEndA = currentA(omega), eEndV = kE * omega;
  st.position = position;
  st.velocity = velocity;
  st.backEmfV = eEndV;
  st.bridgeMode = bridgeMode;
  st.torqueNm = kT * iEndA;
  st.currentMa = 1000 * iEndA;
  st.regenerating = !busBlocked && (
    (bridgeMode === "drive" && V * iEndA < -1e-6)
    || (bridgeMode === "coast" && (coastClamped || (Number.isFinite(clampV) && Math.abs(eEndV) > clampV && Math.abs(iEndA) > 1e-6)))
  );

  const driven = bridgeMode === "drive" && Math.abs(V) >= DRIVEN_VOLTS;
  st.stallDurationS = driven && Math.abs(velocity) < 1e-3 * maxSpeed(a) ? st.stallDurationS + dtS : 0;
  const stalled = st.stallDurationS >= (o.stallThresholdS ?? DEFAULT_STALL_THRESHOLD_S) - 1e-9;
  if (stalled && !st.stalled) {
    const why = st.atMinHardStop || st.atMaxHardStop
      ? "against its hard stop"
      : `its load (${friction} N·m) is more than the ${+Math.abs((kT * V) / rEff + tauExt).toPrecision(3)} N·m it makes at ${+V.toPrecision(3)} V`;
    faults.push({ code: "motor-stall", component: a.name, message: `${a.name} has been driven at ${+V.toPrecision(3)} V for ${+st.stallDurationS.toPrecision(3)} s without moving: ${why}` });
  }
  st.stalled = stalled;

  const peakMa = Math.max(Math.abs(1000 * currentA(omega0)), Math.abs(st.currentMa));
  const absCurMa = Math.abs(st.currentMa);
  const overCurrent = peakMa > a.stallCurrentMa * 1.05 || (stalled && absCurMa > a.continuousCurrentMa);
  if (overCurrent && !st.overCurrent) {
    const message = peakMa > a.stallCurrentMa * 1.05
      ? `${a.name} draws ${Math.round(peakMa)} mA, over its ${a.stallCurrentMa} mA stall current`
      : `${a.name} is stalled at ${Math.round(absCurMa)} mA, over the ${a.continuousCurrentMa} mA it can carry continuously`;
    faults.push({ code: "motor-over-current", component: a.name, message });
  }
  st.overCurrent = overCurrent;

  const peakTorque = Math.max(Math.abs(kT * currentA(omega0)), Math.abs(st.torqueNm));
  const overTorque = peakTorque > a.stallTorqueNm * 1.01;
  if (overTorque && !st.overTorque) {
    faults.push({ code: "motor-over-torque", component: a.name, message: `${a.name} makes ${+peakTorque.toPrecision(3)} N·m, over its ${a.stallTorqueNm} N·m stall torque` });
  }
  st.overTorque = overTorque;
  return { state: st, faults };
}
