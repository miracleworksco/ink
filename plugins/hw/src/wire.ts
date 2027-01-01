// What a wire of a load's feed safely carries, how hot its copper runs, and what it drops. AWG sizes use a
// table of UL wire in free air; metric sizes use IEC 60204-1. Each table keeps its own reference
// ambient and grouping.

import type { FeedWire } from "./schema.ts";

/** IEC 60204-1 assumes this around machinery wiring; the default where the wiring says no (ambient ...). */
export const DEFAULT_AMBIENT_C = 40;
export const DEFAULT_MAX_DROP_PCT = 3;

const IEC_INSULATION_C = 70, IEC_REF_C = 40;
const UL_REF_C = 30;
const ALPHA_CU = 0.00393;

/** IEC 60204-1:2016 Table 6, method B1 (in conduit or trunking), PVC rated 70 °C in a 40 °C ambient, A;
 * and IEC 60228 class 5 (flexible) copper's maximum resistance at 20 °C, Ω/km. */
const IEC_PVC = [
  { mm2: 0.75, ampacityA: 8.6, ohmPerKm: 26 }, { mm2: 1, ampacityA: 10.3, ohmPerKm: 19.5 }, { mm2: 1.5, ampacityA: 13.5, ohmPerKm: 13.3 },
  { mm2: 2.5, ampacityA: 18.3, ohmPerKm: 7.98 }, { mm2: 4, ampacityA: 24, ohmPerKm: 4.95 }, { mm2: 6, ampacityA: 31, ohmPerKm: 3.3 },
  { mm2: 10, ampacityA: 44, ohmPerKm: 1.91 }, { mm2: 16, ampacityA: 59, ohmPerKm: 1.21 },
];
/** Free air at 30 °C, A: UL1015 (105 °C PVC) to 14 AWG from NEC 310.17, UL1007 (80 °C PVC) from Remington's table. */
const UL_PVC: Record<number, number> = { 10: 55, 12: 40, 14: 35, 16: 19, 18: 15, 20: 10, 22: 8, 24: 5, 26: 4, 28: 3, 30: 2, 32: 1 };
/** Every gauge from 10 to 32. An odd one is no UL stock and takes the figures of the next finer. */
export const AWG_TABLE = Array.from({ length: 23 }, (_, i) => {
  const awg = 10 + i, as = awg + awg % 2;
  // ASTM B258.
  return { awg, as, conductorDiameterMm: 0.127 * 92 ** ((36 - awg) / 39), ampacityA: UL_PVC[as]!, insulationC: as <= 14 ? 105 : 80 };
});
type Metric = typeof IEC_PVC[number];
type Gauge = typeof AWG_TABLE[number];

const areaMm2 = (g: Gauge) => Math.PI / 4 * g.conductorDiameterMm ** 2;

/** IEC 60028: annealed copper's resistivity at 20 °C, Ω·mm²/m, and its rise per °C. */
export function copperResistanceOhm(conductorDiameterMm: number, lengthMm: number, tempC: number): number {
  return 0.017241 * (1 + ALPHA_CU * (tempC - 20)) * lengthMm / 1000 / (Math.PI / 4 * conductorDiameterMm ** 2);
}

/** The table's row for a wire: its own size, or the next one down that is listed; none below 32 AWG. */
function rowOf(w: FeedWire): { gauge: Gauge } | { metric: Metric } | undefined {
  const finer = (fits: (g: Gauge) => boolean) => AWG_TABLE.filter(fits).sort((a, b) => a.awg - b.awg)[0];
  if (w.awg !== undefined) {
    const gauge = finer(g => g.awg >= w.awg!);
    return gauge && { gauge };
  }
  if (w.mm2 === undefined) return undefined;
  const metric = IEC_PVC.filter(r => r.mm2 <= w.mm2!).at(-1);
  if (metric) return { metric };
  const gauge = finer(g => areaMm2(g) <= w.mm2!);
  return gauge && { gauge };
}

/** IEC 60364-5-52 Table B.52.17, item 1 (bunched), by circuit; Table 6 already rates one circuit. */
function iecGrouping(circuits: number): number | undefined {
  const row = [1, 0.8, 0.7, 0.65, 0.6, 0.57, 0.54, 0.52, 0.5];
  if (circuits <= row.length) return row[circuits - 1];
  return circuits <= 12 ? 0.45 : circuits <= 16 ? 0.41 : circuits <= 20 ? 0.38 : undefined;
}

/** Free-air ratings are per conductor: 0.85 for a wire and its return, then NEC 310.15(C)(1). */
function ulBundling(conductors: number): number {
  return conductors <= 1 ? 1 : conductors <= 3 ? 0.85 : conductors <= 6 ? 0.8 : conductors <= 9 ? 0.7
    : conductors <= 20 ? 0.5 : conductors <= 30 ? 0.45 : conductors <= 40 ? 0.4 : 0.35;
}

/** Factors are shown to four places and never rounded up. */
const down4 = (v: number) => Math.floor(v * 1e4) / 1e4;
/** Discard binary arithmetic noise, never round to display precision. */
const exact = (v: number) => Number(v.toPrecision(15));

export interface WireRating {
  /** "26 AWG" or "1.5 mm²". */
  size: string;
  basis: string;
  tableA: number;
  insulationC: number;
  ambientC: number;
  conductors: number;
  ambientFactor: number;
  /** Undefined beyond the grouping table, which then rates the wire at nothing. */
  bundleFactor?: number;
  ampacityMa: number;
}

/** The current the wire carries indefinitely, at its ambient and bundling, never above the table. Undefined where nothing says its size. */
export function rateWire(w: FeedWire): WireRating | undefined {
  const row = rowOf(w);
  if (!row) return undefined;
  const ambientC = w.ambientC ?? DEFAULT_AMBIENT_C, gauge = "gauge" in row ? row.gauge : undefined;
  const tableInsulationC = gauge ? gauge.insulationC : IEC_INSULATION_C;
  const insulationC = w.insulationC ?? tableInsulationC;
  // I² rises with the allowed conductor temperature rise over ambient.
  const rise = (insulationC - ambientC) / (tableInsulationC - (gauge ? UL_REF_C : IEC_REF_C));
  const ambientFactor = down4(Math.min(1, Math.sqrt(Math.max(0, rise))));
  // A wire has its return beside it, wherever they are held.
  const conductors = Math.max(2, w.bundled);
  const bundleFactor = gauge ? ulBundling(conductors) : iecGrouping(Math.ceil(conductors / 2));
  const tableA = "gauge" in row ? row.gauge.ampacityA : row.metric.ampacityA;
  return {
    size: w.awg !== undefined ? `${w.awg} AWG` : `${w.mm2} mm²`,
    basis: gauge ? `free-air (${gauge.as === w.awg ? "" : `as ${gauge.as} AWG `}${tableInsulationC === 105 ? "UL1015" : "UL1007"}, ${UL_REF_C} °C)`
      : `in conduit (IEC 60204-1 B1, ${IEC_REF_C} °C)`,
    tableA, insulationC, ambientC, conductors, ambientFactor, bundleFactor,
    ampacityMa: exact(tableA * 1000 * ambientFactor * (bundleFactor ?? 0)),
  };
}

/** Copper temperature at a steady current: the rise to the insulation rating scales with (I / Iz)². */
export function conductorTempC(r: WireRating, ma: number): number {
  if (r.ampacityMa <= 0) return Math.max(r.ambientC, r.insulationC);
  return r.ambientC + (r.insulationC - r.ambientC) * Math.min(1, ma / r.ampacityMa) ** 2;
}

/** The wire's own resistance at a copper temperature. */
export function wireOhms(w: FeedWire, tempC: number): number {
  const row = rowOf(w)!;
  if ("gauge" in row) return copperResistanceOhm(row.gauge.conductorDiameterMm, w.lengthMm, tempC);
  return row.metric.ohmPerKm * w.lengthMm / 1e6 * (1 + ALPHA_CU * (tempC - 20));
}
