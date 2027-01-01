// Analytical shaft integration (viscous/EM damped and pure inertial/Coulomb) and hard-stop clamping.

import type { ActuatorSpec } from "../../schema.ts";
import type { SilFaultEvent } from "../bridge/index.ts";
import { hardStops, type ActuatorState } from "./types.ts";

/**
 * Exact analytical solution over dt of:
 *   J * domega/dt = netDrive - b * omega - friction * sign(omega)
 * with static Coulomb friction holding the shaft at rest while |netDrive| <= friction.
 */
export function integrateShaftExact(
  omega: number,
  netDrive: number,
  friction: number,
  b: number,
  J: number,
  dt: number,
): { omega: number; angle: number } {
  if (!(dt > 0) || !(J > 0)) return { omega, angle: 0 };
  const f = Math.max(0, friction);
  let angle = 0, left = dt;

  if (b > 0) {
    const T = J / b;
    for (let pass = 0; pass < 4 && left > 0; pass++) {
      if (omega === 0 && Math.abs(netDrive) <= f) break;
      const s = omega !== 0 ? Math.sign(omega) : Math.sign(netDrive);
      const target = (netDrive - s * f) / b;
      const run = (t: number) => {
        const decay = Math.exp(-t / T);
        angle += target * t + (omega - target) * T * (1 - decay);
        omega = target + (omega - target) * decay;
      };
      if (omega !== 0 && target * s < 0) {
        const tZero = T * Math.log(1 - omega / target);
        if (tZero < left) { run(tZero); omega = 0; left -= tZero; continue; }
      }
      run(left);
      left = 0;
    }
    return { omega, angle };
  }

  for (let pass = 0; pass < 4 && left > 0; pass++) {
    if (omega === 0 && Math.abs(netDrive) <= f) break;
    const s = omega !== 0 ? Math.sign(omega) : Math.sign(netDrive);
    const alpha = (netDrive - s * f) / J;
    if (omega !== 0 && alpha * s < 0) {
      const tZero = -omega / alpha;
      if (tZero < left) { angle += 0.5 * omega * tZero; omega = 0; left -= tZero; continue; }
    }
    angle += omega * left + 0.5 * alpha * left * left;
    omega += alpha * left;
    left = 0;
  }
  return { omega, angle };
}

/** Backwards-compatible exact solution over dt of J*domega/dt = drive - b*omega - friction*sign(omega), J = b*T. */
export function integrateShaft(omega: number, drive: number, friction: number, b: number, T: number, dt: number): { omega: number; angle: number } {
  return integrateShaftExact(omega, drive, friction, b, b * T, dt);
}

export function applyHardStops(
  a: ActuatorSpec,
  st: ActuatorState,
  position: number,
  velocity: number,
  omega: number,
  faults: SilFaultEvent[],
): { position: number; velocity: number; omega: number; hit: boolean } {
  const { min, max } = hardStops(a);
  const unit = a.units;
  let hit = false;
  const crash = (end: "min" | "max", at: number, already: boolean) => {
    hit = true;
    if (!already) {
      st.hardStopImpactCount++;
      faults.push({
        code: "hard-stop-crash",
        component: a.name,
        message: `${a.name} ran into its ${end} hard stop at ${at} ${unit} doing ${+Math.abs(velocity).toPrecision(3)} ${unit}/s (travel is ${a.travelMin}..${a.travelMax} ${unit})`,
      });
    }
    position = at;
    velocity = 0;
    omega = 0;
  };
  if (position < min) { crash("min", min, st.atMinHardStop); st.atMinHardStop = true; } else st.atMinHardStop = false;
  if (position > max) { crash("max", max, st.atMaxHardStop); st.atMaxHardStop = true; } else st.atMaxHardStop = false;
  return { position, velocity, omega, hit };
}

export function stepPassiveShaft(
  a: ActuatorSpec,
  st: ActuatorState,
  omega0: number,
  tauExt: number,
  passiveF: number,
  bMech: number,
  J: number,
  perRad: number,
  dtS: number,
  zeroTol: number,
  faults: SilFaultEvent[],
): { position: number; velocity: number; omega: number } {
  const next = integrateShaftExact(omega0, tauExt, passiveF, bMech, J, dtS);
  const omega = zeroTol > 0 && Math.abs(next.omega) < zeroTol && Math.abs(tauExt) <= passiveF ? 0 : next.omega;
  return applyHardStops(a, st, st.position + next.angle * perRad, omega * perRad, omega, faults);
}
