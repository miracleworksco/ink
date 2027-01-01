// Stepper (microstepping + L/R pull-out torque curve) and position servo (RC PWM + PD loop) actuator mechanics.

import type { ActuatorSpec } from "../../schema.ts";
import type { SilFaultEvent } from "../bridge/index.ts";
import { clamp01 } from "../bridge/types.ts";
import { applyHardStops, stepPassiveShaft } from "./shaft.ts";
import {
  DEFAULT_MECHANICAL_TIME_CONSTANT_S,
  DEFAULT_STALL_THRESHOLD_S,
  hardStops,
  type ActuatorState,
  type MechanicsOptions,
  type ServoDriveInput,
  type StepperDriveInput,
} from "./types.ts";

const SERVO_MAX_SUBSTEP_S = 0.0005;

/** Dynamic pull-out torque (N·m) of a hybrid stepper at output angular speed |omegaOutRadS|. */
export function stepperPullOutTorque(a: ActuatorSpec, omegaOutRadS: number): number {
  const tauHold = a.holdingTorqueNm ?? a.stallTorqueNm ?? a.continuousTorqueNm ?? 0.5;
  const w = Math.abs(omegaOutRadS);
  if (w === 0) return tauHold;
  const stepsPerRev = a.stepsPerRev ?? 200;
  let omegaC: number;
  if (a.windingInductanceMh !== undefined && a.continuousCurrentMa !== undefined) {
    const L = a.windingInductanceMh * 1e-3, I = a.continuousCurrentMa * 1e-3, R = a.windingResistanceOhms ?? 0;
    const vEff = Math.sqrt(Math.max(0, a.ratedVoltageV * a.ratedVoltageV - I * R * I * R));
    omegaC = vEff > 0 ? vEff / (Math.max(1, stepsPerRev / 4) * L * I * a.gearRatio) : 0;
  } else {
    omegaC = (((a.maxRpm ?? 600 / a.gearRatio) * 2 * Math.PI) / 60) / Math.sqrt(3);
  }
  return omegaC > 0 ? tauHold / Math.sqrt(1 + (w / omegaC) * (w / omegaC)) : 0;
}

export function stepStepperActuator(
  a: ActuatorSpec,
  st: ActuatorState,
  input: StepperDriveInput,
  dtS: number,
  o: MechanicsOptions,
): { state: ActuatorState; faults: SilFaultEvent[] } {
  const faults: SilFaultEvent[] = [];
  const enabled = input.enabled ?? true;
  const dir: 1 | -1 = input.dir === -1 ? -1 : 1;
  const stepAngleRad = (2 * Math.PI) / ((a.stepsPerRev ?? 200) * (a.microsteps ?? 1) * a.gearRatio);
  const perRad = (a.directionSign * a.unitsPerRev) / (2 * Math.PI);
  const tauHold = a.holdingTorqueNm ?? a.stallTorqueNm ?? a.continuousTorqueNm ?? 0.5;
  const tauDetent = Math.abs(a.detentTorqueNm ?? 0);
  const tauFriction = Math.abs(a.loadTorqueNm ?? 0);
  const tauBrake = Math.abs(a.brakeTorqueNm ?? 0);
  const bMech = o.viscousDampingNmPerRadS ?? a.viscousDampingNmPerRadS ?? 0;
  const tauExt = input.externalLoadTorqueNm ?? o.externalLoadTorqueNm?.[a.name] ?? a.externalLoadTorqueNm ?? 0;
  const omegaMax = ((a.maxRpm ?? 600 / a.gearRatio) * 2 * Math.PI) / 60;
  const J = a.rotorInertiaKgM2 ?? ((tauHold / Math.max(1e-6, omegaMax)) * (o.mechanicalTimeConstantS ?? DEFAULT_MECHANICAL_TIME_CONSTANT_S));

  let pulses = 0;
  if (input.stepPulses !== undefined) pulses = Math.max(0, Math.round(input.stepPulses));
  else if (input.stepRateHz !== undefined) {
    st.stepPhase += Math.abs(input.stepRateHz) * dtS;
    pulses = Math.floor(st.stepPhase);
    st.stepPhase -= pulses;
  } else if (input.stepLevel !== undefined) {
    if (input.stepLevel > 1) pulses = Math.round(input.stepLevel);
    else { if (st.prevStepLevel < 0.5 && input.stepLevel >= 0.5) pulses = 1; st.prevStepLevel = input.stepLevel; }
  }

  const omega0 = st.velocity / perRad;
  let position = st.position, velocity = st.velocity, torqueNm = 0, currentMa = 0, stalledNow = false, stallReason = "";

  if (!enabled) {
    ({ position, velocity } = stepPassiveShaft(a, st, omega0, tauExt, tauFriction + tauDetent + tauBrake, bMech, J, perRad, dtS, 1e-9, faults));
    st.bridgeMode = "coast";
  } else {
    currentMa = a.continuousCurrentMa ?? (a.windingResistanceOhms ? (1000 * a.ratedVoltageV) / a.windingResistanceOhms : 0);
    st.bridgeMode = pulses > 0 ? "drive" : "brake";
    if (pulses > 0) {
      const dTheta = dir * pulses * stepAngleRad, omegaCmd = dTheta / dtS;
      const tauPullOut = stepperPullOutTorque(a, Math.abs(omegaCmd));
      const tauReq = Math.sign(omegaCmd) * (tauFriction + bMech * Math.abs(omegaCmd)) - tauExt + (a.rotorInertiaKgM2 !== undefined ? (J * (omegaCmd - omega0)) / dtS : 0);
      if (Math.abs(tauReq) > tauPullOut + 1e-12) {
        st.missedSteps += pulses;
        stalledNow = true;
        stallReason = `required torque (${+Math.abs(tauReq).toPrecision(3)} N·m) exceeds pull-out torque (${+tauPullOut.toPrecision(3)} N·m) at ${+((Math.abs(omegaCmd) * 60) / (2 * Math.PI)).toPrecision(3)} rpm`;
        ({ position, velocity } = stepPassiveShaft(a, st, omega0, tauExt, tauFriction + tauDetent, bMech, J, perRad, dtS, 1e-9, faults));
        torqueNm = Math.sign(tauReq) * tauPullOut;
      } else {
        const nextPos = st.position + dTheta * perRad, { min, max } = hardStops(a);
        ({ position, velocity } = applyHardStops(a, st, nextPos, omegaCmd * perRad, omegaCmd, faults));
        torqueNm = tauReq;
        if (nextPos < min || nextPos > max) { st.missedSteps += pulses; stalledNow = true; stallReason = "against its hard stop"; }
        else st.stepCount += dir * pulses;
      }
    } else if (Math.abs(tauExt) <= tauHold + tauFriction + 1e-12) {
      velocity = 0;
      torqueNm = Math.abs(tauExt) <= tauFriction ? 0 : -(tauExt - Math.sign(tauExt) * tauFriction);
    } else {
      stalledNow = true;
      stallReason = `external load (${+Math.abs(tauExt).toPrecision(3)} N·m) exceeds holding torque (${+tauHold.toPrecision(3)} N·m)`;
      ({ position, velocity } = stepPassiveShaft(a, st, omega0, tauExt, tauFriction + tauDetent, bMech, J, perRad, dtS, 0, faults));
      torqueNm = -Math.sign(tauExt) * tauHold;
    }
  }

  st.position = position; st.velocity = velocity; st.torqueNm = torqueNm; st.currentMa = currentMa; st.backEmfV = 0; st.regenerating = false;
  if (stalledNow) {
    st.stallDurationS += dtS;
    if (!st.stalled) faults.push({ code: "motor-stall", component: a.name, message: `${a.name} stepper stalled (${st.missedSteps} missed steps): ${stallReason}` });
    st.stalled = true;
  } else { st.stallDurationS = 0; st.stalled = false; }
  return { state: st, faults };
}

function decodeServoCommand(a: ActuatorSpec, input: ServoDriveInput): { enabled: boolean; target?: number } {
  if (input.enabled === false) return { enabled: false };
  const span = a.travelMax - a.travelMin;
  if (input.targetPosition !== undefined && Number.isFinite(input.targetPosition)) {
    return { enabled: true, target: Math.max(a.travelMin, Math.min(a.travelMax, input.targetPosition)) };
  }
  const useRcPulse = a.servoMinPulseUs !== undefined || a.servoMaxPulseUs !== undefined || a.servoPwmFreqHz !== undefined;
  const pulseUs = input.pulseUs !== undefined && Number.isFinite(input.pulseUs)
    ? input.pulseUs
    : useRcPulse && input.duty !== undefined && Number.isFinite(input.duty)
      ? input.duty * (1e6 / (a.servoPwmFreqHz ?? 50))
      : undefined;
  if (pulseUs !== undefined) {
    if (pulseUs <= 0) return { enabled: false };
    const minUs = a.servoMinPulseUs ?? 1000, maxUs = a.servoMaxPulseUs ?? 2000;
    return { enabled: true, target: a.travelMin + clamp01((pulseUs - minUs) / Math.max(1e-9, maxUs - minUs)) * span };
  }
  if (input.duty !== undefined && Number.isFinite(input.duty)) {
    return { enabled: true, target: a.travelMin + clamp01(input.duty) * span };
  }
  return { enabled: false };
}

export function stepServoActuator(
  a: ActuatorSpec,
  st: ActuatorState,
  input: ServoDriveInput,
  dtS: number,
  o: MechanicsOptions,
): { state: ActuatorState; faults: SilFaultEvent[] } {
  const faults: SilFaultEvent[] = [];
  const cmd = decodeServoCommand(a, input);
  const perRad = (a.directionSign * a.unitsPerRev) / (2 * Math.PI);
  const omegaMax = ((a.maxRpm ?? a.noLoadRpm ?? 60) * 2 * Math.PI) / 60;
  const tauMax = a.stallTorqueNm ?? a.holdingTorqueNm ?? a.continuousTorqueNm ?? 1.0;
  const T = o.mechanicalTimeConstantS ?? DEFAULT_MECHANICAL_TIME_CONSTANT_S;
  const J = a.rotorInertiaKgM2 ?? ((tauMax / omegaMax) * T);
  const bMech = o.viscousDampingNmPerRadS ?? a.viscousDampingNmPerRadS ?? 0;
  const tauFriction = Math.abs(a.loadTorqueNm ?? 0), tauBrake = Math.abs(a.brakeTorqueNm ?? 0);
  const tauExt = input.externalLoadTorqueNm ?? o.externalLoadTorqueNm?.[a.name] ?? a.externalLoadTorqueNm ?? 0;
  const deadband = Math.abs(a.servoDeadbandUnits ?? 0);
  const omegaN = 1 / T, kp = a.servoKp ?? (J * omegaN * omegaN), kd = a.servoKd ?? (2 * J * omegaN);

  let position = st.position, omega = st.velocity / perRad, velocity = st.velocity, torqueNm = 0, currentMa = 0, saturated = false;
  if (!cmd.enabled || cmd.target === undefined) {
    ({ position, velocity } = stepPassiveShaft(a, st, omega, tauExt, tauFriction + tauBrake, bMech, J, perRad, dtS, 1e-9 * omegaMax, faults));
    st.targetPosition = undefined;
    st.bridgeMode = "coast";
  } else {
    const target = cmd.target;
    st.targetPosition = target;
    st.bridgeMode = "drive";
    const subSteps = Math.max(1, Math.ceil(dtS / SERVO_MAX_SUBSTEP_S)), h = dtS / subSteps;
    const { min, max } = hardStops(a);
    const motorTorque = (pos: number, w: number) => {
      const errUnits = target - pos;
      const tauCmd = kp * (Math.abs(errUnits) <= deadband ? 0 : errUnits / perRad) - kd * w;
      const tauHi = Math.max(-tauMax, Math.min(tauMax, tauMax * (1 - w / omegaMax)));
      const tauLo = Math.max(-tauMax, Math.min(tauMax, -tauMax * (1 + w / omegaMax)));
      return { tau: Math.max(tauLo, Math.min(tauHi, tauCmd)), sat: Math.abs(tauCmd) >= tauMax * 0.99 };
    };
    const deriv = (pos: number, w: number): [number, number] => {
      const net = motorTorque(pos, w).tau + tauExt - bMech * w;
      if (w === 0 && Math.abs(net) <= tauFriction) return [0, 0];
      return [w * perRad, (net - (w !== 0 ? Math.sign(w) : Math.sign(net)) * tauFriction) / J];
    };
    for (let i = 0; i < subSteps; i++) {
      const prevW = omega;
      const [kp1, kw1] = deriv(position, omega);
      const [kp2, kw2] = deriv(position + 0.5 * h * kp1, omega + 0.5 * h * kw1);
      const [kp3, kw3] = deriv(position + 0.5 * h * kp2, omega + 0.5 * h * kw2);
      const [kp4, kw4] = deriv(position + h * kp3, omega + h * kw3);
      position += (h / 6) * (kp1 + 2 * kp2 + 2 * kp3 + kp4);
      omega += (h / 6) * (kw1 + 2 * kw2 + 2 * kw3 + kw4);
      if (tauFriction > 0 && prevW !== 0 && omega * prevW < 0 && Math.abs(motorTorque(position, 0).tau + tauExt) <= tauFriction) omega = 0;
      if (position < min || position > max) break;
    }
    if (Math.abs(omega) < 1e-9 * omegaMax && Math.abs(target - position) <= Math.max(deadband, 1e-9)) omega = 0;
    ({ position, velocity, omega } = applyHardStops(a, st, position, omega * perRad, omega, faults));
    const finalM = motorTorque(position, omega);
    torqueNm = finalM.tau; saturated = finalM.sat;
    const iPeak = a.stallCurrentMa ?? a.continuousCurrentMa ?? 0;
    currentMa = iPeak > 0 ? (torqueNm / tauMax) * iPeak : 0;
  }

  st.position = position; st.velocity = velocity; st.torqueNm = torqueNm; st.currentMa = currentMa; st.backEmfV = 0; st.regenerating = false;
  const trackingErr = cmd.enabled && cmd.target !== undefined ? Math.abs(cmd.target - position) : 0;
  const blocked = saturated && trackingErr > Math.max(deadband, 1e-3 * (a.travelMax - a.travelMin)) && Math.abs(velocity) < 1e-3 * Math.abs(omegaMax * perRad);
  st.stallDurationS = blocked ? st.stallDurationS + dtS : 0;
  const stalled = st.stallDurationS >= (o.stallThresholdS ?? DEFAULT_STALL_THRESHOLD_S) - 1e-9;
  if (stalled && !st.stalled) {
    faults.push({ code: "motor-stall", component: a.name, message: `${a.name} servo stalled at ${+position.toPrecision(4)} ${a.units} (target ${+cmd.target!.toPrecision(4)} ${a.units}, torque limit ${tauMax} N·m)` });
  }
  st.stalled = stalled;
  return { state: st, faults };
}
