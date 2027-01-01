import { r6 } from "../geom.ts";
import { classifyBusNet } from "./nets.ts";
import type { ErcDiagnostic } from "./types.ts";

export interface PairLine {
  id: string;
  kind: "can" | "rs485" | "usb" | "eth";
  side: "high" | "low";
}

/** Only unambiguous pair names. In particular CAN_TX and CAN_RX are single-ended. */
export function pairLine(name: string): PairLine | null {
  const m = classifyBusNet(name);
  if (m && m.kind !== "i2c") return { id: m.busId, kind: m.kind, side: m.line === "high" ? "high" : "low" };
  const match = /^(USB\d*[_-]?D|ETH\d*[_-]?[TR]X)[_]?(\+|-|−|P|N|M)$/i.exec(name.trim().replace(/^net\./i, ""));
  if (!match) return null;
  const id = match[1].toUpperCase().replace(/[_-]/g, "");
  return { id, kind: id.startsWith("USB") ? "usb" : "eth", side: /^[+P]$/i.test(match[2]) ? "high" : "low" };
}

export type Member = { name: string; root: string; length?: number };
export type Pair = { high?: Member; low?: Member };

/** Missing/shorted members fail even before routing. Unmeasured length is never zero. */
export function checkPair(
  board: string, id: string, { high, low }: Pair, maxSkewMm?: number,
): ErcDiagnostic | undefined {
  if (maxSkewMm !== undefined && (!Number.isFinite(maxSkewMm) || maxSkewMm < 0)) throw new Error(`${id}: max skew must be a nonnegative length in mm`);
  const nets = [high, low].flatMap(line => line ? [line.name] : []);
  const label = `${board}: ${id} (${nets.join("/")})`;
  const base = { board, category: "differential-pair", severity: "error", nets } as const;
  if (!high || !low) return {
    ...base, code: "ERC_DIFF_PAIR_MISSING_PARTNER",
    message: `${label} is missing its ${!high ? "positive" : "negative"} partner`,
    fix: "Connect both members of the differential pair.",
  };
  if (high.root === low.root) return {
    ...base, code: "ERC_DIFF_PAIR_SHORT",
    message: `${label} has both polarities on the same electrical node`,
    fix: "Remove the short between the two signals.",
  };
  if (maxSkewMm === undefined || high.length === undefined || low.length === undefined) return;
  const skewMm = r6(Math.abs(high.length - low.length));
  if (skewMm > maxSkewMm) return {
    ...base, code: "ERC_DIFF_PAIR_SKEW", skewMm, maxSkewMm,
    message: `${label} routed lengths ${r6(high.length)} and ${r6(low.length)} mm differ by ${skewMm} mm (limit ${maxSkewMm} mm)`,
    fix: `Length-match ${high.name} and ${low.name} within ${maxSkewMm} mm.`,
  };
}
