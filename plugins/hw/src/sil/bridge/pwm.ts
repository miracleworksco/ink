// Board port indexing, PWM phase partitioning, rail-override merging, and bracketed secant/bisection solver.

import type { CircuitJson } from "@electronics/bridge.ts";
import type { Supply } from "@electronics/simulate.ts";
import type { ActuatorSpec, SignalBinding } from "../../schema.ts";
import { clamp01, type PwmAlignment, type RailOverride, type RailState } from "./types.ts";

export interface PortIndex { nets: Set<string>; ports: Map<string, { name: string; hints: string[]; pin?: number }[]> }

export function indexBoard(cj: CircuitJson): PortIndex {
  const nets = new Set<string>();
  const compName = new Map<string, string>();
  const ports: PortIndex["ports"] = new Map();
  for (const e of cj) {
    if (e.type === "source_net" && e.name) nets.add(String(e.name).toLowerCase());
    if (e.type === "source_component") compName.set(e.source_component_id, String(e.name ?? e.source_component_id));
  }
  for (const e of cj) {
    if (e.type !== "source_port") continue;
    const comp = compName.get(e.source_component_id);
    if (comp === undefined) continue;
    const list = ports.get(comp) ?? [];
    list.push({ name: String(e.name), pin: e.pin_number, hints: (e.port_hints ?? []).map(String) });
    ports.set(comp, list);
  }
  return { nets, ports };
}

interface PwmWindow { start: number; end: number }

export function buildPwmPhases(
  driven: SignalBinding[],
  outputs: Record<string, number>,
  actuators: ActuatorSpec[],
  alignment: PwmAlignment,
): { weights: number[]; levels: Record<string, number>[] } {
  const rawLevel = (s: SignalBinding) => clamp01(outputs[s.name] ?? 0);
  const lockedWindows = new Map<string, PwmWindow | null>();
  for (const a of actuators) {
    if (a.pwmMode !== "locked-antiphase") continue;
    const { forward: fwd, reverse: rev, enable: en } = a.driveSignals;
    if (!fwd || !rev) continue;
    const fVal = clamp01(outputs[fwd] ?? 0), rVal = clamp01(outputs[rev] ?? 0);
    const enSig = en ? driven.find((s) => s.name === en) : undefined;
    if (enSig) {
      const enVal = clamp01(outputs[enSig.name] ?? 0);
      if (!(enSig.polarity === "active-low" ? enVal < 0.5 : enVal >= 0.5)) {
        lockedWindows.set(fwd, null);
        lockedWindows.set(rev, null);
        continue;
      }
    }
    if (fVal > 0 && fVal < 1 && (rVal === 0 || Math.abs(fVal + rVal - 1) < 1e-6)) {
      lockedWindows.set(fwd, { start: 0, end: fVal });
      lockedWindows.set(rev, { start: fVal, end: 1 });
    }
  }
  const windows = new Map<string, PwmWindow>();
  const edgeSet = new Set<number>([0, 1]);
  for (const s of driven) {
    if (lockedWindows.has(s.name)) {
      const w = lockedWindows.get(s.name);
      if (w) { windows.set(s.name, w); edgeSet.add(w.start); edgeSet.add(w.end); }
      continue;
    }
    const d = rawLevel(s);
    if (s.direction === "pwm" && d > 0 && d < 1) {
      const w = alignment === "center" ? { start: (1 - d) / 2, end: (1 + d) / 2 } : { start: 0, end: d };
      windows.set(s.name, w);
      edgeSet.add(w.start);
      edgeSet.add(w.end);
    }
  }
  const edges = [...edgeSet].sort((a, b) => a - b);
  const weights: number[] = [];
  const levels: Record<string, number>[] = [];
  for (let i = 0; i < edges.length - 1; i++) {
    const start = edges[i], end = edges[i + 1], w = end - start;
    if (w <= 1e-12) continue;
    const mid = (start + end) / 2;
    const phaseLevels: Record<string, number> = {};
    for (const s of driven) {
      if (lockedWindows.has(s.name)) {
        const win = lockedWindows.get(s.name);
        phaseLevels[s.name] = win && mid >= win.start && mid < win.end ? 1 : 0;
      } else {
        const win = windows.get(s.name);
        phaseLevels[s.name] = win ? (mid >= win.start && mid < win.end ? 1 : 0) : rawLevel(s);
      }
    }
    weights.push(w);
    levels.push(phaseLevels);
  }
  return { weights, levels };
}

export function mergeRailStates(baseRails: RailState[], overrides: RailOverride[] | undefined, ground: string): RailState[] {
  const railStates: RailState[] = baseRails.map((r) => ({ ...r, supply: { ...r.supply } }));
  for (const o of overrides ?? []) {
    const i = railStates.findIndex(
      (r) => (o.name !== undefined && r.supply.name === o.name)
        || r.supply.positive.replace(/^net\./i, "").toLowerCase() === o.positive.replace(/^net\./i, "").toLowerCase(),
    );
    const { supplyMode, internalResistanceOhms, maxRegenVoltageV, busDumpResistanceOhms, ...supFields } = o;
    const merged: Supply = { negative: ground, ...supFields };
    if (i >= 0) {
      railStates[i] = {
        supply: { ...railStates[i].supply, ...merged },
        nominalVoltageV: o.voltage,
        supplyMode: supplyMode ?? railStates[i].supplyMode,
        internalResistanceOhms: internalResistanceOhms ?? railStates[i].internalResistanceOhms,
        maxRegenVoltageV: maxRegenVoltageV ?? railStates[i].maxRegenVoltageV,
        busDumpResistanceOhms: busDumpResistanceOhms ?? railStates[i].busDumpResistanceOhms,
      };
    } else {
      railStates.push({
        supply: merged,
        nominalVoltageV: o.voltage,
        supplyMode: supplyMode ?? "unspecified",
        internalResistanceOhms: internalResistanceOhms ?? 0,
        maxRegenVoltageV,
        busDumpResistanceOhms,
      });
    }
  }
  return railStates;
}

/** Safeguarded secant + bisection on a monotone bracket [lo, hi] where f(lo) <= 0 <= f(hi). */
export async function solveBracketedRoot<T extends { f: number }>(
  loInit: number,
  hiInit: number,
  fLoInit: number,
  fHiInit: number,
  maxIter: number,
  fTol: number,
  xTol: number,
  evalPoint: (x: number) => Promise<T>,
): Promise<T | undefined> {
  let lo = loInit, hi = hiInit, xPrev = loInit, fPrev = fLoInit, xCurr = hiInit, fCurr = fHiInit;
  let last: T | undefined;
  for (let iter = 0; iter < maxIter; iter++) {
    let xNext: number;
    if (Math.abs(fCurr - fPrev) > 1e-12) {
      const sec = xCurr - (fCurr * (xCurr - xPrev)) / (fCurr - fPrev);
      xNext = sec > lo + 0.05 * (hi - lo) && sec < hi - 0.05 * (hi - lo) ? sec : (lo + hi) / 2;
    } else {
      xNext = (lo + hi) / 2;
    }
    last = await evalPoint(xNext);
    if (Math.abs(last.f) < fTol || Math.abs(hi - lo) < xTol) break;
    if (last.f < 0) lo = xNext; else hi = xNext;
    xPrev = xCurr; fPrev = fCurr; xCurr = xNext; fCurr = last.f;
  }
  return last;
}
