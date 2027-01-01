// hw-contract: extract, generate, check, lint and simulate a hardware-software contract.

import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { parseArgs } from "node:util";
import type { Inside } from "@electronics/scope.ts";
import { checkBindings, formatCheckResult } from "./check.ts";
import { parseTargets, serializeContract, writeBindings } from "./codegen.ts";
import { finalizeContract, readContractJson, parseHardwareContract, type HardwareContract } from "./schema.ts";

const USAGE = `hw-contract: one hardware-software contract from Ink CAD + tscircuit PCB

  hw-contract extract  --cad shade.ink --pcb board.tsx [--mcu U1] [--board ID] [--name N] [-o hardware.json] [--json]
  hw-contract generate (--contract hardware.json | --cad ... --pcb ...) --out DIR [--targets c,esphome,rust,python] [--allow-lint-errors] [--json]
  hw-contract diagram  (--contract hardware.json | --cad ... --pcb ...) [--format svg|md|both] [-o FILE|DIR] [--board ID] [--json]
  hw-contract check    (--contract hardware.json | --cad ... --pcb ...) --dir DIR [--json]
  hw-contract lint     (--contract hardware.json | --cad ... --pcb ...) [--board ID] [--json]
  hw-contract sim      --contract hardware.json --pcb board.tsx [options] (--firmware CMD | -- FIRMWARE [ARGS...])   (hw-contract sim --help)

Sources: --cad FILE.ink  --pcb FILE.tsx|FILE.circuit.json  --mcu REF  --board ID  --logic-voltage V  --ecosystem E  --root DIR
A file may also be given bare: FILE.json is --contract, FILE.ink --cad, FILE.tsx or FILE.circuit.json --pcb.
Every valued option also takes --flag=value. -V, --version prints the version.
generate lints first and writes nothing while lint has errors, unless --allow-lint-errors.
Exit codes: 0 ok, 1 drift / lint errors / SIL faults, 2 usage or extraction error.`;

/** The option a bare file stands for, by its extension. */
export function fileOption(path: string): "contract" | "cad" | "pcb" | undefined {
  if (path.endsWith(".circuit.json") || path.endsWith(".tsx")) return "pcb";
  if (path.endsWith(".json")) return "contract";
  if (path.endsWith(".ink")) return "cad";
  return undefined;
}

/**
 * Bare files as the options they stand for, each only where that option is not already
 * set: `hw-contract lint hardware.json` is `lint --contract hardware.json`, as `ink hw`'s
 * `file` passes it. Returns the positionals left over, from the first that is no such file.
 */
export function mapFiles(values: Record<string, unknown>, positionals: string[]): string[] {
  let i = 0;
  for (; i < positionals.length; i++) {
    const key = fileOption(positionals[i]);
    if (!key || values[key] !== undefined) break;
    values[key] = positionals[i];
  }
  return positionals.slice(i);
}

export const VERSION: string = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")).version;

const OPTIONS = {
  cad: { type: "string" },
  pcb: { type: "string" },
  contract: { type: "string" },
  mcu: { type: "string" },
  board: { type: "string" },
  name: { type: "string" },
  ecosystem: { type: "string" },
  "logic-voltage": { type: "string" },
  out: { type: "string", short: "o" },
  dir: { type: "string" },
  targets: { type: "string" },
  format: { type: "string", short: "f" },
  title: { type: "string" },
  json: { type: "boolean" },
  "allow-lint-errors": { type: "boolean" },
  root: { type: "string" },
  help: { type: "boolean", short: "h" },
} as const;

type Values = Record<string, unknown>;

function nonEmptyPath(flag: string, value: unknown): string | undefined {
  if (value === undefined) return undefined;
  const s = String(value);
  if (!s.trim()) throw new Error(`${flag} needs a non-empty path`);
  return s;
}

/** Source paths are relative to the folder the contract sits in, so one written or
 * compared elsewhere points to the same files from there, and its hash follows. */
function relocate(c: HardwareContract, from: string, to: string): HardwareContract {
  const paths = ["cad", "pcb", "circuit"] as const;
  const sources = { ...c.sources };
  for (const k of paths) {
    const p = sources[k];
    if (p !== undefined && !isAbsolute(p)) sources[k] = relative(resolve(to), resolve(from, p)).split(sep).join("/");
  }
  return paths.every(k => sources[k] === c.sources[k]) ? c : finalizeContract({ ...c, sources });
}

/** The contract of --contract, or extracted from --cad / --pcb, with its source paths relative to `writtenTo`.
 * A contract file keeps its own paths, and hash, unless it is `moved` there: written or compared in that folder. */
async function loadContract(v: Values, root: string | undefined, inside: Inside, writtenTo?: string, moved = true): Promise<HardwareContract> {
  const contractPath = nonEmptyPath("--contract", v.contract);
  if (contractPath !== undefined) {
    inside(contractPath);
    if (!existsSync(contractPath)) throw new Error(`no such contract: ${contractPath}`);
    let raw: unknown;
    try {
      raw = readContractJson(readFileSync(contractPath, "utf8"));
    } catch (e) {
      throw new Error(`${contractPath}: not valid JSON (${(e as Error).message})`);
    }
    // Parsing has verified the stored hash, so re-hashing cannot hide a hand edit.
    const c = parseHardwareContract(raw);
    return writtenTo === undefined || !moved ? c : relocate(c, dirname(contractPath), writtenTo);
  }
  const pcbPath = nonEmptyPath("--pcb", v.pcb);
  const cadPath = nonEmptyPath("--cad", v.cad);
  if (!pcbPath) throw new Error("need --contract hardware.json, or --pcb (and usually --cad) to extract one");
  let logicVoltageV: number | undefined;
  if (v["logic-voltage"] !== undefined) {
    const raw = String(v["logic-voltage"]).trim();
    const n = Number(raw);
    if (!raw || !Number.isFinite(n) || !(n > 0)) {
      throw new Error(`--logic-voltage: "${raw}" must be a positive number`);
    }
    logicVoltageV = n;
  }
  const { extractContractWithWarnings } = await import("./extract/index.ts");
  const { contract, warnings } = await extractContractWithWarnings({
    cadFile: cadPath,
    pcbFile: pcbPath,
    mcuRef: v.mcu as string | undefined,
    boardId: v.board as string | undefined,
    name: v.name as string | undefined,
    ecosystem: v.ecosystem as string | undefined,
    logicVoltageV,
    root,
    sourcesRelativeTo: writtenTo,
  });
  for (const w of warnings) console.error(`warning: ${w}`);
  return contract;
}

const COMMANDS = ["extract", "generate", "diagram", "check", "lint", "sim"];

export async function main(argv: string[]): Promise<number> {
  const [cmd, ...rest] = argv;
  const ours = argv.includes("--") ? argv.slice(0, argv.indexOf("--")) : argv;
  if (ours.includes("-V") || ours.includes("--version")) {
    console.log(`hw-contract ${VERSION}`);
    return 0;
  }
  if (!cmd || cmd === "help" || cmd === "--help" || cmd === "-h") {
    console.log(USAGE);
    return cmd ? 0 : 2;
  }
  const json = ours.includes("--json");
  try {
    if (!COMMANDS.includes(cmd)) throw new Error(`unknown command "${cmd}"\n\n${USAGE}`);
    // Help and version work even before the companion PCB plugin is installed.
    try { Bun.resolveSync("@electronics/scope.ts", import.meta.dir); }
    catch { throw new Error("Install the PCB plugin alongside hw-contract with ink plugins install path/to/electronics"); }
    if (cmd === "sim") return await (await import("./sil/cli.ts")).cli(rest);
    return await run(cmd, rest);
  } catch (e) {
    if (json) console.log(JSON.stringify({ command: cmd, passed: false, error: (e as Error).message }));
    console.error(`hw-contract: ${(e as Error).message}`);
    return 2;
  }
}

async function run(cmd: string, rest: string[]): Promise<number> {
  const { values: v, positionals } = parseArgs({ args: rest, options: OPTIONS, allowPositionals: true });
  if (v.help) { console.log(USAGE); return 0; }
  const extra = mapFiles(v, positionals);
  if (extra.length) throw new Error(`${cmd}: unexpected argument "${extra[0]}" (a bare file is FILE.json, FILE.ink, FILE.tsx or FILE.circuit.json)`);
  const explicitRoot = nonEmptyPath("--root", v.root);
  const [{ resolveRoot, scope }, { say }] = await Promise.all([import("@electronics/scope.ts"), import("@electronics/say.ts")]);
  const root = resolveRoot(explicitRoot);
  const inside = scope(root);
  switch (cmd) {
    case "extract": {
      const outPath = nonEmptyPath("--out", v.out);
      if (outPath !== undefined) inside(outPath);
      const c = await loadContract(v, root, inside, outPath ? dirname(outPath) : undefined);
      const text = serializeContract(c);
      if (outPath !== undefined) {
        const outDir = dirname(outPath);
        if (outDir && outDir !== ".") {
          inside(outDir);
          mkdirSync(outDir, { recursive: true });
        }
        inside(outPath);
        writeFileSync(outPath, text);
        console.error(`wrote ${outPath} (contract ${c.contractHash.slice(0, 12)})`);
        if (v.json) console.log(JSON.stringify({ command: "extract", ok: true, passed: true, contractHash: c.contractHash, files: { contract: outPath } }, null, 2));
      } else return say(text);
      return 0;
    }
    case "generate": {
      const outDir = nonEmptyPath("--out", v.out);
      if (!outDir) throw new Error("generate needs --out DIR");
      inside(outDir);
      const c = await loadContract(v, root, inside, outDir);
      const targets = parseTargets(v.targets);
      // Bindings for a contract that fails lint look exactly like safe ones.
      const { lintContract } = await import("./lint.ts");
      const r = lintContract(c);
      const lint = { ok: r.ok, errors: r.errors, warnings: r.warnings };
      for (const d of r.diagnostics) console.error(`lint ${d.severity} [${d.code}]: ${d.message}`);
      if (!r.ok && !v["allow-lint-errors"]) {
        const error = `refusing to write bindings: lint found ${r.errors.length} error${r.errors.length === 1 ? "" : "s"} (fix them, or pass --allow-lint-errors)`;
        if (v.json) console.log(JSON.stringify({ command: "generate", ok: false, passed: false, error, contractHash: c.contractHash, lint }, null, 2));
        console.error(`hw-contract: ${error}`);
        return 1;
      }
      const written = writeBindings(c, outDir, targets, inside);
      const files = Object.fromEntries(written.map((p) => [basename(p), p]));
      if (v.json) console.log(JSON.stringify({ command: "generate", ok: true, passed: r.ok, contractHash: c.contractHash, outDir, files, written, lint }, null, 2));
      else for (const p of written) console.log(p);
      return 0;
    }
    case "diagram": {
      const outPath = nonEmptyPath("--out", v.out);
      const { buildWiringModel, renderDiagram, parseDiagramFormat } = await import("./diagram.ts");
      const format = parseDiagramFormat(v.format as string | undefined, outPath);
      if (format === "both" && !outPath) {
        throw new Error("diagram --format both needs --out DIR");
      }
      if (outPath !== undefined) inside(outPath);
      // A sheet names the contract it was drawn from, so a given one is not moved.
      const outDir = outPath ? (format === "both" ? outPath : dirname(outPath)) : undefined;
      const c = await loadContract(v, root, inside, outDir, false);
      const target = v.board ? { ...c, board: { ...c.board, boardId: String(v.board) } } : c;
      const model = buildWiringModel(target, { title: v.title || undefined });
      const summary = {
        boardId: model.lint.boardId,
        mcuRef: target.board.mcuRef,
        signalCount: model.rows.length,
        railCount: model.railBudgets.length,
        railBudgets: model.railBudgets,
        busCount: model.busCount,
        estopCount: model.estopInputs.length,
        lintOk: model.lint.ok,
        lintErrors: model.lint.errors.length,
        lintWarnings: model.lint.warnings.length,
      };
      const result = { command: "diagram", ok: true, passed: true, contractHash: target.contractHash, format, summary };
      let files: Record<string, string>;
      if (format === "both") {
        const dir = outPath!;
        files = { svg: join(dir, "hardware_wiring.svg"), md: join(dir, "hardware_wiring.md") };
        inside(files.svg);
        inside(files.md);
        mkdirSync(dir, { recursive: true });
        writeFileSync(files.svg, renderDiagram(model, "svg"));
        writeFileSync(files.md, renderDiagram(model, "md"));
      } else {
        const content = renderDiagram(model, format);
        if (outPath === undefined) {
          if (!v.json) return say(content);
          console.log(JSON.stringify({ ...result, content }, null, 2));
          return 0;
        }
        if (outDir && outDir !== ".") {
          inside(outDir);
          mkdirSync(outDir, { recursive: true });
        }
        inside(outPath);
        writeFileSync(outPath, content);
        files = { [format]: outPath };
      }
      if (v.json) console.log(JSON.stringify({ ...result, files }, null, 2));
      else for (const path of Object.values(files)) console.log(path);
      return 0;
    }
    case "check": {
      const dir = nonEmptyPath("--dir", v.dir);
      if (!dir) throw new Error("check needs --dir DIR (the committed hardware.json and bindings)");
      inside(dir);
      const c = await loadContract(v, root, inside, dir);
      const r = checkBindings(c, dir, { inside });
      console.log(v.json ? JSON.stringify({ command: "check", passed: r.ok, ...r }, null, 2) : formatCheckResult(r));
      return r.ok ? 0 : 1;
    }
    default: { // lint
      const c = await loadContract(v, root, inside);
      const target = v.board ? { ...c, board: { ...c.board, boardId: v.board } } : c;
      const { formatLintReport, lintContract } = await import("./lint.ts");
      const r = lintContract(target);
      console.log(v.json ? JSON.stringify({ command: "lint", passed: r.ok, ...r }, null, 2) : formatLintReport(r));
      return r.ok ? 0 : 1;
    }
  }
}

if (import.meta.main) {
  main(process.argv.slice(2)).then(
    (code) => process.exit(code),
    (e) => { console.error(`hw-contract: ${(e as Error).message}`); process.exit(2); },
  );
}
