// Electrical Rule Checking (ERC) for boards. The wires between them are checked in Ink, from the assembly's (wiring ...).

import type { CircuitJson } from "./bridge/types.ts";
import { readBoardForErc } from "./runner/build.ts";
import { withoutSchematic } from "./runner/tsci.ts";
import { notMade } from "./bridge/types.ts";
import { scope } from "./scope.ts";
import { checkBoardErc } from "./erc/board.ts";
import { classifyBusNet, classifyNet, domainsConflict, parseVoltageFromNetName, pinElectricalRole } from "./erc/nets.ts";
import type { ErcDiagnostic, ErcOptions, ErcReport } from "./erc/types.ts";

export {
  checkBoardErc,
  classifyBusNet,
  classifyNet,
  domainsConflict,
  parseVoltageFromNetName,
  pinElectricalRole,
  type ErcDiagnostic,
  type ErcOptions,
  type ErcReport,
};
export type { ErcCategory, ErcSeverity, Fabricator, NetDomain } from "./erc/types.ts";

export interface AssemblyErcInput {
  /** Single board Circuit JSON (shorthand for boards: { board: cj }). */
  board?: CircuitJson;
  /** Named boards in the assembly: boardName -> CircuitJson. */
  boards?: Record<string, CircuitJson>;
  /** Each board's contract options (its thermal budget and electrical declarations); options take precedence. */
  boardThermal?: Record<string, ErcOptions>;
  options?: ErcOptions;
}

/** A report on nothing, or on a board beside wires nobody looked at, would read as a pass. */
function askedOfBoards(input: object, boards: number) {
  const wires = ["harness", "routedHarness", "harnessFile"].filter((key) => key in input);
  if (wires.length) throw new Error(`${wires.join(", ")}: ERC checks boards, and no wires. Draw them in the assembly, (wiring NAME (wire NAME FROM TO MAKE) ...): ` +
    "`ink spec --section Wiring` says how, `ink require FILE` checks them and `ink inspect FILE --targets root --ports` shows what they carry");
  if (!boards) throw new Error("no board to check");
}

/** Run ERC across one or more boards, returning structured diagnostics. */
export function checkAssemblyErc(input: AssemblyErcInput): ErcReport {
  const opts = input.options ?? {};
  const errors: ErcDiagnostic[] = [];
  const warnings: ErcDiagnostic[] = [];
  const unratedRails: NonNullable<ErcReport["unratedRails"]> = [];
  const traceMetrics: NonNullable<ErcReport["traceMetrics"]> = [];
  const copperMetrics: NonNullable<ErcReport["copperMetrics"]> = [];
  const notConnected: string[] = [];

  const boardMap: Record<string, CircuitJson> = {
    ...(input.board ? { board: input.board } : {}),
    ...(input.boards ?? {}),
  };
  const boardEntries = Object.entries(boardMap);
  askedOfBoards(input, boardEntries.length);
  let netsAnalyzed = 0;

  for (const [bName, cj] of boardEntries) {
    const thermal = input.boardThermal?.[bName];
    const merge = <K extends "exposedPads" | "netCurrentsA" | "netVoltages" | "netAcRmsV" | "isolationDomains">(key: K) =>
      thermal![key] || opts[key] ? { [key]: { ...thermal![key], ...opts[key] } } : {};
    const res = checkBoardErc(cj, bName, thermal ? {
      ...thermal, ...Object.fromEntries(Object.entries(opts).filter(([, v]) => v !== undefined)),
      ...merge("exposedPads"), ...merge("netCurrentsA"), ...merge("netVoltages"), ...merge("netAcRmsV"), ...merge("isolationDomains"),
      ...(thermal.accessibleMetal || opts.accessibleMetal ? { accessibleMetal: [...thermal.accessibleMetal ?? [], ...opts.accessibleMetal ?? []] } : {}),
      ...(thermal.isolationDevices || opts.isolationDevices ? { isolationDevices: [...thermal.isolationDevices ?? [], ...opts.isolationDevices ?? []] } : {}),
    } : opts);
    unratedRails.push(...res.unratedRails);
    traceMetrics.push(...res.traceMetrics);
    copperMetrics.push(...res.copperMetrics);
    errors.push(...res.errors);
    warnings.push(...res.warnings);
    notConnected.push(...res.notConnected);
    netsAnalyzed += res.netsAnalyzed;
  }

  return {
    ok: errors.length === 0,
    errors,
    warnings,
    ...(unratedRails.length ? { unratedRails } : {}),
    ...(traceMetrics.length ? { traceMetrics } : {}),
    ...(copperMetrics.length ? { copperMetrics } : {}),
    ...(notConnected.length ? { notConnected } : {}),
    summary: {
      boardsChecked: boardEntries.length,
      netsAnalyzed,
      errorCount: errors.length,
      warningCount: warnings.length,
    },
  };
}

/** The ERC options whose checks run on routed copper: currents, pads, the fab's rules, pair skew and every voltage and clearance input. */
export const ROUTED_OPTIONS = ["keepouts", "netCurrentsA", "exposedPads", "fabricator", "maxPairSkewMm", "netVoltages", "netAcRmsV", "mainsRmsV",
  "isolationDomains", "isolationDevices", "accessibleMetal", "externalCoating", "altitudeM", "copperWeightOz", "innerCopperWeightOz"] as const satisfies readonly (keyof ErcOptions)[];

/**
 * Whether ERC routes a .tsx board before checking it: when any option checked on routed copper is
 * given, as a contract's electrical section does. 230 V AC given on the command line was checked
 * against an unrouted board, its traces never drawn, and passed.
 */
export function routesBoards(options: ErcOptions | undefined): boolean {
  return ROUTED_OPTIONS.some((k) => options?.[k] !== undefined);
}

/** CLI helper: load board `.tsx`/`.circuit.json` file(s) and run ERC. */
export async function runErcFromFiles(o: {
  boardFiles?: { name: string; file: string }[];
  options?: ErcOptions;
  /** The boards' contract, as build, check and export take it: a path, null for none, or (unset) each board's own. */
  contract?: string | null;
  root?: string | null;
}): Promise<ErcReport> {
  askedOfBoards(o, o.boardFiles?.length ?? 0);
  const inside = scope(o.root);
  const boards: Record<string, CircuitJson> = {};
  const boardThermal: Record<string, ErcOptions> = {};
  const unread: ErcDiagnostic[] = [];
  const routed = routesBoards(o.options);
  for (const b of o.boardFiles ?? []) {
    const { cj, thermal, unread: why, failed } = await withoutSchematic(() => readBoardForErc(b.file, inside, routed, o.contract));
    boards[b.name] = cj;
    if (thermal) boardThermal[b.name] = thermal;
    // The board's own check says which parts are missing.
    if (failed && !notMade(cj).length) unread.push({
      code: "ERC_BOARD_NOT_BUILT", severity: "error", category: "build", board: b.name,
      message: `${b.name}: ${b.file} is a failed build (${failed}), so its copper is not the board its source describes and ERC cannot vouch for it.`,
      fix: "Fix the board's DRC errors and build it again (ink pcb build), then run erc on the new build.",
    });
    if (why) unread.push({
      code: "ERC_CONTRACT_UNREAD", severity: "warning", category: "ampacity", board: b.name,
      message: `${why}, so the continuous net currents and copper settings in its thermal budget (if any) are not checked`,
      fix: "restore the board contract it was built against, or run erc on its source .tsx",
    });
  }
  const report = checkAssemblyErc({ boards, boardThermal, options: o.options });
  if (!unread.length) return report;
  report.errors.unshift(...unread.filter((d) => d.severity === "error"));
  report.warnings.unshift(...unread.filter((d) => d.severity === "warning"));
  report.ok = report.errors.length === 0;
  report.summary.errorCount = report.errors.length;
  report.summary.warningCount = report.warnings.length;
  return report;
}
