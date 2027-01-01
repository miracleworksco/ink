// Drift catcher: compare two contracts field by field (what firmware was
// built against vs. what the CAD and PCB say now), and compare committed
// binding files byte-for-byte against fresh generation.

import { existsSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import type { Inside } from "@electronics/scope.ts";
import { BINDING_FILES, BINDING_TARGETS, CONTRACT_FILE, generateBinding, serializeContract } from "./codegen.ts";
import { readContractJson, canonicalJsonValue, computeContractHash, type HardwareContract } from "./schema.ts";

export type DiffEntity = "board" | "rail" | "port" | "signal" | "actuator" | "endstop" | "indicator" | "meta";

export interface ContractDiff {
  kind: "added" | "removed" | "changed";
  entity: DiffEntity;
  name: string;
  field?: string;
  expected?: unknown;
  actual?: unknown;
  message: string;
}

const FIELD_LABEL: Record<string, string> = {
  mcuPin: "pin moved",
  gpioNumber: "GPIO number changed",
  polarity: "polarity flipped",
  direction: "direction changed",
  railVoltageV: "rail voltage changed",
  voltageV: "voltage changed",
  unitsPerRev: "units per rev changed",
  gearRatio: "gear ratio changed",
  directionSign: "direction sign flipped",
  travelMin: "travel min changed",
  travelMax: "travel max changed",
  holdingTorqueNm: "holding torque changed",
  stepsPerRev: "steps per rev changed",
  microsteps: "microsteps changed",
  maxRpm: "max rpm changed",
  position: "position moved",
  normallyClosed: "contact changed",
};

const show = (v: unknown) => (v === undefined ? "(none)" : typeof v === "string" ? v : JSON.stringify(v));
const same = (a: unknown, b: unknown) => JSON.stringify(canonicalJsonValue(a)) === JSON.stringify(canonicalJsonValue(b));

function diffFields(entity: DiffEntity, name: string, e: Record<string, unknown>, a: Record<string, unknown>, out: ContractDiff[], skip: string[] = []) {
  const keys = [...new Set([...Object.keys(e), ...Object.keys(a)])].filter((k) => !skip.includes(k)).sort();
  for (const k of keys) {
    if (same(e[k], a[k])) continue;
    let ev = e[k], av = a[k];
    if (k === "normallyClosed") { ev = ev ? "NC" : "NO"; av = av ? "NC" : "NO"; }
    const label = FIELD_LABEL[k] ?? `${k} changed`;
    out.push({ kind: "changed", entity, name, field: k, expected: e[k], actual: a[k], message: `${name}: ${label} ${show(ev)} -> ${show(av)}` });
  }
}

function diffList<T extends { name: string }>(entity: DiffEntity, exp: T[], act: T[], out: ContractDiff[], describe: (x: T) => string, skip: string[] = []) {
  const em = new Map(exp.map((x) => [x.name, x]));
  const am = new Map(act.map((x) => [x.name, x]));
  for (const [n, x] of em) if (!am.has(n)) out.push({ kind: "removed", entity, name: n, expected: x, message: `${n}: ${entity} removed (was ${describe(x)})` });
  for (const [n, x] of am) if (!em.has(n)) out.push({ kind: "added", entity, name: n, actual: x, message: `${n}: ${entity} added (${describe(x)})` });
  for (const [n, e] of em) {
    const a = am.get(n);
    if (a) diffFields(entity, n, e as Record<string, unknown>, a as Record<string, unknown>, out, skip);
  }
}

/** Every difference between what firmware expects and what the hardware now is. */
export function diffContracts(expected: HardwareContract, actual: HardwareContract): ContractDiff[] {
  const out: ContractDiff[] = [];
  if (expected.schemaVersion !== actual.schemaVersion) out.push({ kind: "changed", entity: "meta", name: "schemaVersion", expected: expected.schemaVersion, actual: actual.schemaVersion, message: `schema version ${expected.schemaVersion} -> ${actual.schemaVersion}` });
  if (expected.name !== actual.name) out.push({ kind: "changed", entity: "meta", name: "name", expected: expected.name, actual: actual.name, message: `name ${expected.name} -> ${actual.name}` });
  diffFields("board", "board", expected.board as unknown as Record<string, unknown>, actual.board as unknown as Record<string, unknown>, out);
  diffList("rail", expected.rails, actual.rails, out, (r) => `${r.voltageV} V`);
  diffList("port", expected.externalPorts ?? [], actual.externalPorts ?? [], out, p => p.kind);
  diffList("signal", expected.signals, actual.signals, out, (s) => `${s.mcuPin}, ${s.direction}, ${s.polarity}`, ["notes"]);
  diffList("actuator", expected.actuators, actual.actuators, out, (a) => `${a.kind}, ${a.travelMin}..${a.travelMax} ${a.units}`);
  diffList("endstop", expected.endstops, actual.endstops, out, (e) => `${e.actuator} ${e.triggerDirection} at ${e.position}`);
  diffList("indicator", expected.indicators, actual.indicators, out, (i) => `${i.pcbComponent} on ${i.signal}`);
  return out;
}

export interface StaleFile {
  file: string;
  reason: "missing" | "drifted" | "hand-edited" | "unreadable";
  message: string;
}

export interface BindingCheckResult {
  ok: boolean;
  dir: string;
  contractHash: string;
  /** Files compared and matching byte-for-byte. */
  fresh: string[];
  stale: StaleFile[];
  /** Contract differences between the committed hardware.json and the given contract. */
  diffs: ContractDiff[];
}

const isNamedObjArray = (v: unknown): boolean =>
  Array.isArray(v) && v.every((x) => !!x && typeof x === "object" && !Array.isArray(x) && typeof (x as Record<string, unknown>).name === "string");

function readRegularFile(path: string, file: string, inside?: Inside): { text?: string; error?: StaleFile } {
  inside?.(path);
  try {
    if (!statSync(path).isFile()) {
      return { error: { file, reason: "unreadable", message: `${file}: expected a regular file` } };
    }
    return { text: readFileSync(path, "utf8") };
  } catch (e) {
    return { error: { file, reason: "unreadable", message: `${file}: could not read (${(e as Error).message})` } };
  }
}

/**
 * Check a directory of committed bindings against a contract (the truth, e.g. fresh from CAD + PCB):
 * hardware.json must exist and match; every hardware_pins.{h,yaml,rs,py} present must match fresh generation.
 */
export function checkBindings(contract: HardwareContract, dir: string, opts: { inside?: Inside } = {}): BindingCheckResult {
  const { inside } = opts;
  inside?.(dir);
  const stale: StaleFile[] = [];
  const fresh: string[] = [];
  let diffs: ContractDiff[] = [];
  const jsonPath = join(dir, CONTRACT_FILE);
  if (!existsSync(jsonPath)) {
    inside?.(jsonPath);
    stale.push({ file: CONTRACT_FILE, reason: "missing", message: `${CONTRACT_FILE}: missing (run hw-contract generate)` });
  } else {
    const readRes = readRegularFile(jsonPath, CONTRACT_FILE, inside);
    let committed: HardwareContract | undefined;
    if (readRes.error) {
      stale.push(readRes.error);
    } else {
      const text = readRes.text!;
      try {
        const parsed = readContractJson(text) as Partial<HardwareContract> | null;
        if (
          !parsed ||
          typeof parsed !== "object" ||
          Array.isArray(parsed) ||
          !parsed.board ||
          typeof parsed.board !== "object" ||
          Array.isArray(parsed.board) ||
          !isNamedObjArray(parsed.rails) ||
          (parsed.externalPorts !== undefined && !isNamedObjArray(parsed.externalPorts)) ||
          !isNamedObjArray(parsed.signals) ||
          !isNamedObjArray(parsed.actuators) ||
          !isNamedObjArray(parsed.endstops) ||
          !isNamedObjArray(parsed.indicators)
        ) {
          stale.push({ file: CONTRACT_FILE, reason: "unreadable", message: `${CONTRACT_FILE}: missing or malformed contract fields (expected hardware.json v1.0)` });
        } else {
          committed = parsed as HardwareContract;
        }
      } catch (e) {
        stale.push({ file: CONTRACT_FILE, reason: "unreadable", message: `${CONTRACT_FILE}: not valid JSON (${(e as Error).message})` });
      }
      if (committed) {
        const stored = committed.contractHash;
        if (typeof stored !== "string" || !stored) {
          stale.push({ file: CONTRACT_FILE, reason: "hand-edited", message: `${CONTRACT_FILE}: missing contractHash (regenerate with hw-contract generate)` });
        } else if (stored !== computeContractHash(committed)) {
          stale.push({ file: CONTRACT_FILE, reason: "hand-edited", message: `${CONTRACT_FILE}: edited by hand (stored hash ${stored.slice(0, 12)} does not match its contents)` });
        }
        diffs = diffContracts(committed, contract);
        if (text === serializeContract(contract)) fresh.push(CONTRACT_FILE);
        else if (!stale.some((s) => s.file === CONTRACT_FILE)) {
          // The diff compares hardware, not its sources, which the hash also covers: name those.
          const was = committed.sources ?? {}, now = contract.sources;
          const moved = (["cad", "pcb", "circuit"] as const).filter((k) => was[k] !== now[k]).map((k) => `sources.${k} ${show(was[k])} -> ${show(now[k])}`);
          const outline = was.boardContractHash !== now.boardContractHash
            ? [`the board's mechanical contract changed (sources.boardContractHash ${show(was.boardContractHash)} -> ${show(now.boardContractHash)})`] : [];
          const why = diffs.length ? diffs.map((d) => d.message).join("; ")
            : moved.length || outline.length ? [...outline, ...(moved.length ? [`read from other paths: ${moved.join("; ")}`] : [])].join("; ")
            : "formatting or hash only";
          stale.push({ file: CONTRACT_FILE, reason: "drifted", message: `${CONTRACT_FILE}: drifted from the hardware (${why})` });
        }
      }
    }
  }
  for (const t of BINDING_TARGETS) {
    const file = BINDING_FILES[t];
    const path = join(dir, file);
    if (!existsSync(path)) continue;
    const readRes = readRegularFile(path, file, inside);
    if (readRes.error) { stale.push(readRes.error); continue; }
    const have = readRes.text!;
    if (have === generateBinding(contract, t)) { fresh.push(file); continue; }
    const hash = have.match(/[0-9a-f]{64}/)?.[0];
    const why = hash && hash !== contract.contractHash
      ? `built from contract ${hash.slice(0, 12)}, hardware is now ${contract.contractHash.slice(0, 12)}`
      : hash === contract.contractHash
        ? "contents differ from fresh generation despite matching contract hash (edited by hand?)"
        : "contents differ from fresh generation";
    stale.push({ file, reason: "drifted", message: `${file}: stale (${why})` });
  }
  return { ok: stale.length === 0 && diffs.length === 0, dir, contractHash: contract.contractHash, fresh, stale, diffs };
}

export function formatCheckResult(r: BindingCheckResult): string {
  const lines = [`${r.ok ? "ok" : "DRIFT"}: ${r.dir} against contract ${r.contractHash.slice(0, 12)}`];
  for (const d of r.diffs) lines.push(`  ${d.kind.padEnd(7)} ${d.message}`);
  for (const s of r.stale) lines.push(`  stale   ${s.message}`);
  for (const f of r.fresh) lines.push(`  fresh   ${f}`);
  return lines.join("\n");
}
