import { byType, type CircuitJson, type El } from "../bridge/types.ts";
import type { CopperOptions } from "./types.ts";

// JLCPCB lists 18 µm average hole plating. Override with the specified finished wall thickness.
// Inner layers default to half an ounce, the inner foil JLCPCB and OSH Park make unless asked.
export const defaults = { copperWeightOz: 1, innerCopperWeightOz: 0.5, viaPlatingUm: 18, warnTempRiseC: 10, maxTempRiseC: 20 };

/** Mechanical pad heights and trace ampacity use the same copper thickness. */
export function copperStackup(cj: CircuitJson, copperWeightOz?: number) {
  const pcb = byType(cj, "pcb_board")[0];
  // The board's recorded stackup (a fabricatorPreset's: 15.2 µm inner foil on JLC 4-layer boards)
  // gives each layer's foil and the barrel wall, unless a copper weight or plating is set outright.
  const stackup = byType(cj, "pcb_stackup").find(s => !pcb?.pcb_board_id || s.pcb_board_id === pcb.pcb_board_id);
  const foilMm = new Map<string, number>((stackup?.layers ?? [])
    .filter((l: El) => l.layer_type === "copper" && Number.isFinite(l.thickness) && l.thickness > 0)
    .map((l: El) => [l.layer, l.thickness]));
  const wallMm = stackup?.plated_hole_copper_thickness;
  const weightOz = copperWeightOz ?? pcb?.copper_weight_oz ?? pcb?.copper_oz;
  const outerFoil = (layer: string): number => (weightOz === undefined ? foilMm.get(layer) : undefined)
    ?? (weightOz ?? defaults.copperWeightOz) * 0.035;
  return { foilMm, wallMm, weightOz, outerFoil };
}

export function validateThermal(o: CopperOptions) {
  if (!o || typeof o !== "object" || Array.isArray(o)) throw new Error("thermal must be an object");
  for (const [key, value] of Object.entries(o)) {
    if (key === "exposedPads") {
      if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("exposedPads must map component names to requirements");
      for (const [name, pad] of Object.entries(o.exposedPads!)) {
        if (!name.trim() || !pad || typeof pad !== "object" ||
            Object.keys(pad).some(k => !["pin", "net", "powerW", "minVias", "minPourMm2"].includes(k)) ||
            typeof pad.pin !== "string" || !pad.pin.trim() || typeof pad.net !== "string" || !pad.net.trim() ||
            !Number.isFinite(pad.powerW) || pad.powerW <= 0 ||
            (pad.minVias === undefined && pad.minPourMm2 === undefined) ||
            (pad.minVias !== undefined && (!Number.isSafeInteger(pad.minVias) || pad.minVias <= 0)) ||
            (pad.minPourMm2 !== undefined && (!Number.isFinite(pad.minPourMm2) || pad.minPourMm2 <= 0)))
          throw new Error(`exposedPads[${name}] needs pin, net, positive powerW and positive minVias (integer) or minPourMm2`);
      }
    } else if (key === "netCurrentsA") {
      if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("netCurrentsA must map net names to amperes");
      for (const [name, amps] of Object.entries(value)) {
        if (!name.trim() || typeof amps !== "number" || !Number.isFinite(amps) || amps < 0)
          throw new Error(`netCurrentsA[${name}] must specify a named net and finite nonnegative current`);
      }
    } else if (key === "pinCurrentsA") {
      if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("pinCurrentsA must map pins (J3.pin3) or parts (J3) to amperes");
      for (const [name, amps] of Object.entries(value)) {
        if (!/^[^.\s]+(\.[^.\s]+)?$/.test(name) || typeof amps !== "number" || !Number.isFinite(amps) || amps < 0)
          throw new Error(`pinCurrentsA[${name}] must name a part or PART.PIN and a finite nonnegative current`);
      }
    } else if (!Object.hasOwn(defaults, key)) throw new Error(`unknown thermal setting "${key}"`);
    else if (!Number.isFinite(value) || value <= 0) throw new Error(`${key} must be positive and finite`);
  }
  if ((o.warnTempRiseC ?? defaults.warnTempRiseC) > (o.maxTempRiseC ?? defaults.maxTempRiseC))
    throw new Error("warnTempRiseC must not exceed maxTempRiseC");
}

// L. Rozenblat's 2–100 °C fit to IPC-2152 Fig 5-2 (J. Olson's chart
// coefficients), https://www.smps.us/pcb-calculator.html. Universal chart:
// still air, no plane credit. Areas converted from square mils to mm².
export const ipc2152Area = (amps: number, rise: number) => (117.555 * rise ** -0.913 + 1.15) * amps ** (0.84 * rise ** -0.108 + 1.159) * 0.0254 ** 2;

export function ipc2152Rise(amps: number, area: number, warn: number, max: number) {
  const need = (rise: number) => ipc2152Area(amps, rise);
  // Compare at the limit itself, before rounding the inverse or the width.
  const exceeds = (limit: number) => limit <= 100 && area < need(Math.max(2, limit));
  const status = amps === 0 ? "ok" : exceeds(max) ? "error" : exceeds(warn) ? "warning"
    : warn < 2 || (max > 100 && area < need(100)) ? "outside fit" : "ok";
  if (amps === 0) return { status, temperatureRiseC: 0 } as const;
  if (area > need(2)) return { status, temperatureRiseC: null, riseRange: "<2" } as const;
  if (area < need(100)) return { status, temperatureRiseC: null, riseRange: ">100" } as const;
  let lo = 2, hi = 100;
  for (let i = 0; i < 32; i++) {
    const mid = (lo + hi) / 2;
    if (area < need(mid)) lo = mid; else hi = mid;
  }
  return { status, temperatureRiseC: Math.round(hi * 1e6) / 1e6 } as const;
}

export function ipc2152(amps: number, width: number, foil: number, warn: number, max: number) {
  const requiredWidthMm = !amps ? 0 : warn < 2 ? null : Math.ceil(ipc2152Area(amps, Math.min(warn, 100)) / foil * 1000) / 1000;
  return { ...ipc2152Rise(amps, width * foil, warn, max), requiredWidthMm };
}
