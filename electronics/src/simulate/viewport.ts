// The viewport: how a simulated board's LEDs look, and a .ink scene that
// lights them.

import { ident, ledColor, type Part } from "../bridge.ts";
import { uniqueName } from "../geom.ts";
import { r3, type LedStatus, type SimulateResult } from "./model.ts";

/** Viewport `(attr glow k)` scalar at full LED brightness (multiples of its colour). */
export const GLOW_PEAK = 3;
/** Radiance of an LED at full brightness, as a multiple of its colour (alias of GLOW_PEAK). */
export const EMISSIVE_PEAK = GLOW_PEAK;

export interface LedVisual {
  status: LedStatus;
  brightness: number;
  color: [number, number, number];
  /** Scalar for Ink's `(attr glow k)` attribute: 0 when off, up to GLOW_PEAK at full brightness. */
  glow: number;
  emissive: [number, number, number];
}

/** How each LED should look: its lens `color` (dark tinted epoxy when off, full colour when lit, in the
 * same space as the .ink's color attribute), `glow` (scalar for Ink's `(attr glow k)` attribute), and
 * `emissive` (linear RGB radiance, zero when off), keyed by component name: the part is tagged
 * comp-<name> in the board's .ink. */
export function ledVisuals(r: SimulateResult): Record<string, LedVisual> {
  const out: Record<string, LedVisual> = {};
  for (const l of r.leds) {
    const rgb = ledColor(l.color).match(/\(vec ([^)]*)\)/)![1].split(/\s+/).map(Number) as [number, number, number];
    const k = 0.35 + 0.65 * l.brightness;
    const glow = r3(l.brightness * GLOW_PEAK);
    out[l.name] = { status: l.status, brightness: l.brightness, color: rgb.map((x) => r3(x * k)) as [number, number, number], glow, emissive: rgb.map((x) => r3(x * glow)) as [number, number, number] };
  }
  return out;
}

type LitPart = Pick<Part, "name" | "ident" | "layer" | "sourceId">;

/**
 * Emit a self-contained .ink scene importing `boardInk` and overlaying every lit LED with a clear
 * emissive lens body using Ink's `(attr transmission 0.85) (attr glow k)` contract so it glows
 * directly in ink-viewport. Pass `parts` (from `buildBoard`/`measureParts`) so colliding sanitized
 * component names resolve to their exact `comp-<ident>-box` and bottom-mounted LEDs glow on their
 * low-Z lens face.
 */
export function litBoardInk(boardInk: string, r: SimulateResult, parts?: LitPart[]): string {
  const esc = (s: string) => s.replace(/\\/g, "\\\\").replace(/"/g, '\\"');
  const lines = [`; Simulated powered board view (lit LEDs via Ink's (attr glow k) contract).`, `(import "std")`, `(import "${esc(boardInk)}" as b)`];
  const instances = [`  (instance board b.board)`];
  // Match each LED to its physical Part by source_component_id first (immune to pcb_component ordering),
  // falling back to unique component name when sourceId is absent.
  const partBySourceId = new Map<string, LitPart>();
  const partByKey = new Map<string, LitPart>();
  const seen = new Map<string, number>();
  for (const p of parts ?? []) {
    if (p.sourceId) partBySourceId.set(p.sourceId, p);
    const n = (seen.get(p.name) ?? 0) + 1;
    seen.set(p.name, n);
    partByKey.set(n === 1 ? p.name : `${p.name}#${n}`, p);
  }
  const ledByName = new Map(r.leds.map((l) => [l.name, l]));
  const usedBodyIds = new Set<string>();
  for (const [name, v] of Object.entries(ledVisuals(r))) {
    if (!(v.glow > 0)) continue;
    const led = ledByName.get(name);
    const part = (led?.sourceComponentId ? partBySourceId.get(led.sourceComponentId) : undefined) ?? partByKey.get(name);
    const id = part ? part.ident ?? ident(name) : uniqueName(ident(name), (s) => usedBodyIds.has(s), "-");
    if (usedBodyIds.has(id)) continue;
    usedBodyIds.add(id);
    const [cr, cg, cb] = v.color;
    // Clear glowing lens hood over the outer 65% of comp-<id>-box (high-Z for top LEDs, low-Z for bottom LEDs),
    // 0.02 mm proud so it wraps the dome cleanly.
    const box = `b.comp-${id}-box`;
    const clip = part?.layer === "bottom"
      ? `(- z (- (nth ${box} 5) (* 0.35 (- (nth ${box} 5) (nth ${box} 4)))))`
      : `(- (+ (nth ${box} 4) (* 0.35 (- (nth ${box} 5) (nth ${box} 4)))) z)`;
    const shape = `(- (max (b.box-field ${box}) ${clip}) 0.02)`;
    lines.push(`(body led-${id} (shape ${shape}) (attr color (vec ${cr} ${cg} ${cb})) (attr roughness 0.12) (attr transmission 0.85) (attr glow ${v.glow}))`);
    instances.push(`  (instance led-${id} led-${id})`);
  }
  lines.push(`(assembly root\n${instances.join("\n")}\n)`);
  return lines.join("\n") + "\n";
}
