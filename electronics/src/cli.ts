// ink-electronics: the command line. Every command prints JSON and exits 1 when not ok.

import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { Source } from "./parts.ts";
import { say } from "./say.ts";
import type { View } from "./runner.ts";
import { resolveRoot, scope } from "./scope.ts";
import type { SimulateOptions } from "./simulate.ts";

const CAMERA_PRESETS = ["top-down", "top-down-ortho", "top-left-corner", "top-left", "top-right-corner", "top-right", "left-sideview", "right-sideview", "front", "top-center-angled"] as const;
const FAB_FORMATS = ["gerbers", "bom", "cpl", "kicad", "step", "glb"] as const;
const GUIDE_PATH = resolve(dirname(fileURLToPath(import.meta.url)), "../GUIDE.md");

export const USAGE = `ink-electronics: tscircuit boards for ink (runs the vendored tscircuit headlessly)

  build    BOARD [--out DIR] [--contract FILE | --no-contract] [--parts-engine] [--no-routing] [--omit-placeholders] [--external-model NAME,...]
             compile + autoroute + DRC + contract; writes NAME.ink, NAME.circuit.json, NAME.glb,
             NAME.board-summary.json (refuses to overwrite a NAME.ink it did not write)
  check    BOARD [--contract FILE | --no-contract] [--parts-engine] [--omit-placeholders] [--external-model NAME,...]   the same checks, without writing the outputs;
             the parts engine is off unless asked, here and in build and export: it looks each part up
             through your Ink account (INK_CLOUD_API_KEY). Without it nothing is asked of a supplier, and
             polarityUnverified names each LED and diode whose pin 1 was not compared with its supplier part's.
             Saved Circuit JSON skips this check even with --parts-engine. Export lists unchecked polarity as open.
  inspect  BOARD [--out DIR] [--views pcb,schematic,3d] [--camera PRESET]
             PRESET: ${CAMERA_PRESETS.join(", ")}
  export   BOARD [--out DIR] [--formats ${FAB_FORMATS.join(",")}] [--contract FILE | --no-contract] [--parts-engine] [--external-model NAME,...] [--allow-failing]
             only for a board that passes DRC, its contract and ERC on the routed copper (the contract's
             thermal.netCurrentsA, returns included; thermal.pinCurrentsA for what a branch's pins draw);
             default formats gerbers,bom,cpl. Made from the build that build saved while it is still what
             the board compiles to, else it builds and saves that build's files too. Always writes
             NAME-fab-manifest.json: digests of the design and every file, which ink buy checks. A
             .circuit.json is checked against the contract its build recorded in NAME.board-summary.json.
             cplRotationWarnings: pick-and-place rotations to review before SMT assembly
             open: what is not settled, each with what settles it (open is not wrong); notChecked: what no export looks at
             lints: remarks that do not matter to making it (names, the schematic, an open pin, stock today); never left open
             supplierPartsNotFound: parts the BOM has no LCSC number for, and why
  simulate BOARD --supply POS:[NEG:]VOLTS[:MAXMA] [--switch SW1 --switch SW2=pin3] [--load POS:NEG:OHMS[:NAME]] [--rating Q1=5A --rating Q1=1.4W --rating C1=25V]
             [--led-vf LED1=3.1] [--engine dc-mna|ngspice]
             DC functional check: which LEDs light and how brightly (or why not), each switch, resistor,
             transistor, supply and output port. POS/NEG: COMP.PIN or a net (VIN, net.GND); NEG defaults
             to GND; --switch SW1 presses SW1 (repeat or comma-separate); --engine ngspice needs the network
             A supply drawn past its MAXMA fails the run.
  search   QUERY... [--sources jlcpcb,tscircuit,kicad,digikey,mouser,ti,datasheets] [--limit N] [--verbose]
             the default searches jlcpcb and tscircuit. Get approval before asking suppliers.
             jlcpcb, digikey, mouser and ti are asked through your Ink account (INK_CLOUD_API_KEY).
             tscircuit, kicad and datasheets need none. INK_OFFLINE=1 turns every live source off
  import   PART [--dir DIR] [--out DIR] [--tscircuit]   PART: C165948, jlcpcb:<query> or registry:<package>
             (--tscircuit: a registry package by its bare name); writes DIR/imports/<Name>.tsx
             (DIR: the current folder unless given; or --out DIR/<Name>.tsx) and smoke-checks it.
             A JLCPCB part needs your Ink account (INK_CLOUD_API_KEY); a registry package does not
  contract FILE   validate a board-contract.json, write board-contract.gen.tsx beside it, print its
             hash and name any generated .ink beside it built from another version of it
  erc      [BOARD] [--board NAME=FILE ...] [--contract FILE | --no-contract] [--max-pair-skew MM]
             Electrical Rule Checking on board(s): detects power/ground
             and voltage-domain shorts, floating required power pins,
             ampacity, decoupling, termination, differential pairs and connector plug clearance.
             A board's current budgets come from its contract, found as build, check and export find it.
             A budget that names no net of the board is an error.
             The wires between boards are checked in Ink: \`(wiring ...)\` in the assembly.
             Set INK_ELECTRONICS_FABRICATOR to jlcpcb, oshpark or pcbway for routed fabrication checks
  topper   [route] SPEC.json [--out DIR] [--check] [--route] [--max-layers 1|2] [--kit PRESET|bench|FILE] [--breadboard PRESET|bench|FILE] [--bench FILE]
             verify, auto-route (topper route or when wires is omitted), and build a 3D-printed
             breadboard topper (GUIDE.md: Breadboard toppers); checks nets, rail holes, crossings and
             kit lengths; a second wire layer only where one cannot route (--max-layers 1 forbids
             it); --kit bench reads the Shop Profile (ink bench) or a bench file (--bench FILE or
             INK_BENCH); writes NAME.ink + color-coded assembly sheet (+ NAME.routed.spec.json)
  catalog-board BOARD|SPEC.json [--out DIR] [--probes]
             [--lit --supply POS:[NEG:]VOLTS[:MAXMA] [--switch ...] [--load ...] [--rating ...] [--led-vf ...] [--engine ...]]
             a catalog board in pure SDF (no GLB): NAME.ink (frames base, top, mount-N, port-NAME;
             component-keepout) and NAME.json, its record, from a tscircuit board or a declarative
             spec (GUIDE.md: Catalog boards); --probes adds require probes of its size, holes and
             ports; --lit simulates the board (simulate's flags) and draws its lit LEDs glowing.
             Refuses to overwrite a NAME.ink or NAME.json it did not write
  guide           print GUIDE.md
  mcp [--root DIR]   serve the MCP tools on stdio
  tsci ARGS...    the vendored tscircuit CLI itself

BOARD is a tscircuit .tsx or a compiled .circuit.json. --root DIR (or INK_ELECTRONICS_ROOT /
INK_PLUGIN_ROOT) refuses any path outside DIR: given, implicit (board-contract.json, a summary's
contract), a board's 3D model files, and import's destination. An option a command does not take
is refused, never ignored. erc's --contract FILE is for the one board given.`;

/**
 * Each command's options, besides --root. One a command does not take is refused: `erc --contract
 * rated.json` was once read by nothing, and the 10 A budget in it went unchecked without a word.
 */
export const OPTIONS: Record<string, readonly string[]> = {
  build: ["out", "contract", "no-contract", "parts-engine", "no-parts-engine", "routing", "no-routing", "omit-placeholders", "external-model"],
  check: ["contract", "no-contract", "parts-engine", "no-parts-engine", "omit-placeholders", "external-model"],
  inspect: ["out", "views", "camera"],
  export: ["out", "formats", "contract", "no-contract", "parts-engine", "no-parts-engine", "external-model", "allow-failing"],
  simulate: ["supply", "switch", "load", "rating", "led-vf", "engine"],
  search: ["sources", "limit", "verbose"],
  import: ["dir", "out", "tscircuit"],
  contract: [],
  erc: ["board", "contract", "no-contract", "max-pair-skew"],
  topper: ["out", "check", "route", "max-layers", "kit", "breadboard", "bench"],
  "catalog-board": ["out", "probes", "lit", "supply", "switch", "load", "rating", "led-vf", "engine"],
  guide: [],
  mcp: [],
};

function refuseUnknownOptions(cmd: string | undefined, flags: Record<string, string | true>) {
  const takes = cmd === undefined ? undefined : OPTIONS[cmd];
  if (!takes) return;
  // Its answers are JSON, asked for or not: every ink command takes these two.
  const unknown = Object.keys(flags).filter((k) => !["root", "json", "compact"].includes(k) && !takes.includes(k));
  if (!unknown.length) return;
  throw new Error(`${cmd}: unknown option${unknown.length > 1 ? "s" : ""} ${unknown.map((k) => `--${k}`).join(", ")}: ${cmd} takes ${takes.length ? [...takes, "root"].map((k) => `--${k}`).join(", ") : "only --root"}`);
}

export const VALUED = new Set(["out", "contract", "views", "camera", "formats", "sources", "limit", "dir", "root", "supply", "switch", "load", "rating", "led-vf", "engine", "kit", "breadboard", "bench", "max-layers", "external-model", "board", "max-pair-skew"]);
const LIST_FLAGS = new Set(["views", "formats", "sources", "supply", "switch", "load", "rating", "led-vf", "external-model", "board"]);

export function parseArgs(argv: string[]) {
  let cmd: string | undefined;
  const pos: string[] = [];
  const flags: Record<string, string | true> = {};
  let afterCmdDashDash = false;

  const setFlag = (k: string, v: string | true) => {
    if (VALUED.has(k) && (flags[k] === true || v === true)) {
      flags[k] = true;
    } else if (typeof v === "string" && LIST_FLAGS.has(k) && typeof flags[k] === "string") {
      flags[k] = `${flags[k]},${v}`;
    } else {
      flags[k] = v;
    }
  };

  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (afterCmdDashDash) {
      pos.push(a);
      continue;
    }
    if (a === "--") {
      if (cmd !== undefined) afterCmdDashDash = true;
      continue;
    }
    if (a.startsWith("--")) {
      const eq = a.indexOf("=");
      const k = eq < 0 ? a.slice(2) : a.slice(2, eq);
      if (eq >= 0) setFlag(k, a.slice(eq + 1));
      else if (VALUED.has(k) && i + 1 < argv.length && !argv[i + 1].startsWith("--")) setFlag(k, argv[++i]);
      else setFlag(k, true);
      continue;
    }
    if (cmd === undefined) {
      cmd = a;
      if (cmd === "tsci") {
        pos.push(...argv.slice(i + 1));
        break;
      }
    } else {
      pos.push(a);
    }
  }
  return { cmd, pos, flags };
}

const list = (v: string | true | undefined) => (typeof v === "string" ? v.split(",").map((s) => s.trim()).filter(Boolean) : undefined);
const str = (v: string | true | undefined) => (typeof v === "string" ? v : undefined);
const bool = (v: string | true | undefined) => v === true || (typeof v === "string" && v !== "false" && v !== "0" && v !== "");

/** simulate's flags as SimulateOptions: --supply POS:[NEG:]VOLTS[:MAXMA], --switch SW1 / SW2=pin3, --load POS:NEG:OHMS[:NAME], --rating Q1=5A / Q1=1.4W / C1=25V, --led-vf LED1=3.1. */
function simulateOptions(flags: Record<string, string | true>): SimulateOptions {
  const num = (v: string | undefined, what: string) => {
    if (v === undefined || !v.trim()) throw new Error(`${what}: missing number`);
    const n = Number(v);
    if (!Number.isFinite(n)) throw new Error(`${what}: ${v} is not a number`);
    return n;
  };
  const reqList = (flag: string): string[] => {
    const raw = flags[flag];
    if (raw === undefined) return [];
    if (raw === true || !raw.trim()) throw new Error(`--${flag}: requires a value`);
    return raw.split(",").map((s) => s.trim());
  };
  const supplies = reqList("supply").map((s) => {
    const f = s.split(":");
    if (f.length < 2 || f.length > 4 || !f[0]) throw new Error(`--supply ${s}: give POS:VOLTS, POS:NEG:VOLTS or POS:NEG:VOLTS:MAXMA`);
    const [positive, negative, volts, max] = f.length === 2 ? [f[0], undefined, f[1], undefined] : f;
    if (f.length >= 3 && !negative) throw new Error(`--supply ${s}: missing negative terminal`);
    return { positive, ...(negative ? { negative } : {}), voltage: num(volts, "--supply"), ...(max !== undefined ? { maxCurrentMa: num(max, "--supply") } : {}) };
  });
  const switches: Record<string, boolean | string> = {};
  for (const s of reqList("switch")) {
    if (!s) throw new Error("--switch: requires a switch name");
    const eq = s.indexOf("=");
    const name = eq < 0 ? s : s.slice(0, eq);
    const state = eq < 0 ? undefined : s.slice(eq + 1);
    if (!name || (eq >= 0 && !state)) throw new Error(`--switch ${s}: give NAME or NAME=STATE`);
    switches[name] = state === undefined || state === "true" || state === "pressed" ? true : state === "false" || state === "released" ? false : state;
  }
  const loads = reqList("load").map((s) => {
    const f = s.split(":");
    if (f.length < 3 || f.length > 4) throw new Error(`--load ${s}: give POS:NEG:OHMS[:NAME]`);
    const [positive, negative, ohms, name] = f;
    if (!positive || !negative || !ohms) throw new Error(`--load ${s}: give POS:NEG:OHMS[:NAME]`);
    return { positive, negative, resistanceOhms: num(ohms, "--load"), ...(name ? { name } : {}) };
  });
  const ratings = reqList("rating").map((s) => {
    const m = /^([^=]+)=(\d+(?:\.\d+)?|\.\d+)\s*(mA|A|V|mW|W)?$/i.exec(s);
    if (!m) throw new Error(`--rating ${s}: give NAME=MA, NAME=5A, NAME=25V or NAME=2W`);
    const n = Number(m[2]), unit = m[3]?.toUpperCase();
    return { name: m[1], ...(unit === "V" ? { maxVoltageV: n } : unit === "W" || unit === "MW" ? { maxPowerMw: unit === "W" ? n * 1000 : n } : { maxCurrentMa: unit === "A" ? n * 1000 : n }) };
  });
  const ledForwardVoltage: Record<string, number> = {};
  for (const s of reqList("led-vf")) {
    const eq = s.indexOf("=");
    if (eq <= 0) throw new Error(`--led-vf ${s}: give LED=VOLTS`);
    ledForwardVoltage[s.slice(0, eq)] = num(s.slice(eq + 1), "--led-vf");
  }
  const engine = str(flags.engine) as SimulateOptions["engine"];
  if (engine !== undefined && !["auto", "dc-mna", "ngspice"].includes(engine)) {
    throw new Error(`--engine: unknown engine "${engine}" (expected auto, dc-mna, or ngspice)`);
  }
  return { supplies, switches, loads, ratings, ledForwardVoltage, ...(engine ? { engine } : {}) };
}

function print<T extends { ok: boolean }>(r: T) {
  say(JSON.stringify(r, null, 2) + "\n", r.ok ? 0 : 1);
}

/** Generated .ink files in dir and the contract hash each was built from. */
function inkHashes(dir: string, generatedMark: string): { file: string; hash: string }[] {
  return readdirSync(dir).filter((f) => f.endsWith(".ink") && statSync(join(dir, f)).isFile()).flatMap((f) => {
    const text = readFileSync(join(dir, f), "utf8");
    if (!text.split("\n")[0].includes(generatedMark)) return [];
    return [{ file: join(dir, f), hash: text.match(/\(def contract-hash "([^"]*)"\)/)?.[1] ?? "none" }];
  });
}

function validateValuedFlags(flags: Record<string, string | true>) {
  for (const k of VALUED) {
    if (flags[k] === undefined) continue;
    if (flags[k] === true || (typeof flags[k] === "string" && !flags[k].trim())) {
      if (k === "root" || k === "out" || k === "dir") throw new Error(`--${k}: requires a directory`);
      if (k === "max-layers") throw new Error("--max-layers: requires 1 or 2");
      if (k === "external-model") throw new Error("--external-model: requires a component name");
      if (k === "engine") throw new Error("--engine: requires a value (auto, dc-mna, or ngspice)");
      throw new Error(`--${k}: requires a value`);
    }
  }
}

class UsageError extends Error {}

async function main() {
  const { cmd, pos, flags } = parseArgs(process.argv.slice(2));
  if (flags.root === true || (typeof flags.root === "string" && !flags.root.trim())) throw new Error("--root: requires a directory");
  const root = resolveRoot(str(flags.root));
  const inPlugin = Boolean(process.env.INK_PLUGIN_COMMAND);
  if (cmd === "tsci") {
    if (root || inPlugin) {
      throw new Error("tsci passthrough is refused under a project root or ink plugin");
    }
    const { tsci } = await import("./runner.ts");
    const r = await tsci(pos, process.cwd());
    say(r.stderr, r.code, 2);
    say(r.stdout, r.code);
    return;
  }
  if (cmd && flags.help) {
    say(USAGE + "\n");
    return;
  }
  refuseUnknownOptions(cmd, flags);
  if (cmd && cmd !== "help" && cmd !== "guide") validateValuedFlags(flags);
  const inside = scope(root);
  const contract = bool(flags["no-contract"]) ? null : inside(str(flags.contract));
  const needPos = (what: string) => {
    if (!pos[0]) throw new UsageError(`${cmd}: give ${what}\n\n${USAGE}`);
    return pos[0];
  };
  const need = (what: string) => inside(needPos(what))!;
  // Board compilation only asks suppliers when requested. --no-parts-engine says the default.
  const partsEngine = bool(flags["parts-engine"]) && !bool(flags["no-parts-engine"]);
  const routing = flags.routing !== undefined ? bool(flags.routing) : !bool(flags["no-routing"]);
  const importDir = () => {
    const given = str(flags.dir);
    if (given !== undefined) return inside(given)!;
    try { return inside(process.cwd())!; } catch { return inside(root!)!; }
  };
  const externalModels = (() => {
    const raw = flags["external-model"];
    if (raw === undefined) return undefined;
    if (raw === true || !raw.trim()) throw new Error("--external-model: requires a component name");
    const names = raw.split(",").map((s) => s.trim()).filter(Boolean);
    if (!names.length) throw new Error("--external-model: requires a component name");
    return names;
  })();
  switch (cmd) {
    case "build": {
      const { brief, buildBoard } = await import("./runner.ts");
      return print(brief(await buildBoard({ file: need("a board"), outDir: inside(str(flags.out)), contract, partsEngine, routing, externalModels, omitPlaceholders: bool(flags["omit-placeholders"]), root })));
    }
    case "check": {
      const { brief, buildBoard } = await import("./runner.ts");
      return print(brief(await buildBoard({ file: need("a board"), contract, partsEngine, write: false, externalModels, omitPlaceholders: bool(flags["omit-placeholders"]), root })));
    }
    case "inspect": {
      const { inspectBoard } = await import("./runner.ts");
      return print(await inspectBoard({ file: need("a board"), outDir: inside(str(flags.out)), views: list(flags.views) as View[], camera: str(flags.camera), root }));
    }
    case "export": {
      const { exportFab } = await import("./runner.ts");
      return print(await exportFab({ file: need("a board"), outDir: inside(str(flags.out)), formats: list(flags.formats), contract, partsEngine, externalModels, allowFailing: bool(flags["allow-failing"]), root }));
    }
    case "simulate": {
      const { simulateBoard } = await import("./simulate.ts");
      return print(await simulateBoard(need("a board"), { ...simulateOptions(flags), root }));
    }
    case "search": {
      needPos("a query");
      let limit: number | undefined;
      if (str(flags.limit) !== undefined) {
        const raw = str(flags.limit)!.trim();
        limit = Number(raw);
        if (!Number.isInteger(limit) || limit < 1) throw new Error(`--limit: expected a positive integer, got "${raw}"`);
      }
      const { searchParts } = await import("./parts.ts");
      return print(await searchParts({ query: pos.join(" "), sources: list(flags.sources) as Source[], limit, verbose: bool(flags.verbose) }));
    }
    case "import": {
      needPos("a part");
      const { importPart } = await import("./parts.ts");
      return print(await importPart({ query: pos.join(" "), dir: importDir(), outDir: inside(str(flags.out)), source: bool(flags.tscircuit) ? "tscircuit" : undefined, root }));
    }
    case "contract": {
      const file = resolve(need("a board-contract.json"));
      if (!existsSync(file)) throw new UsageError(`no such file: ${file}`);
      const [{ GENERATED_MARK }, { contractHash, parseContractText }, { writeContractTsx }] = await Promise.all([
        import("./bridge.ts"),
        import("./contract.ts"),
        import("./runner.ts"),
      ]);
      const c = parseContractText(readFileSync(file, "utf8"), file);
      const hash = contractHash(c);
      const built = inkHashes(dirname(file), GENERATED_MARK);
      const stale = built.filter((b) => b.hash !== hash).map((b) => `${b.file} (built from ${b.hash === "none" ? "no contract" : b.hash.slice(0, 12)})`);
      return print({ ok: stale.length === 0, contract: file, contractHash: hash, tsx: writeContractTsx(c, file, dirname(file)), current: built.filter((b) => b.hash === hash).map((b) => b.file), ...(stale.length ? { stale, fix: "rebuild those boards: their .ink predates this contract" } : {}) });
    }
    case "erc": {
      const { runErcFromFiles } = await import("./erc.ts");
      const boardFiles: { name: string; file: string }[] = [];
      if (pos[0]) boardFiles.push({ name: "board", file: inside(pos[0])! });
      for (const spec of list(flags.board) ?? []) {
        const eq = spec.indexOf("=");
        if (eq > 0) boardFiles.push({ name: spec.slice(0, eq), file: inside(spec.slice(eq + 1))! });
        else boardFiles.push({ name: `board${boardFiles.length + 1}`, file: inside(spec)! });
      }
      if (!boardFiles.length) throw new UsageError(`erc: give a board (.tsx / .circuit.json)\n\n${USAGE}`);
      // One contract cannot be several boards': each of those is found beside its board or in its build's record.
      if (typeof contract === "string" && boardFiles.length !== 1) throw new Error(`--contract: erc takes it with one board (${boardFiles.length} given); each board's own is found beside it`);
      // NaN comparisons pass silently. (validateValuedFlags has already refused a missing or blank value.)
      const skew = str(flags["max-pair-skew"]), maxPairSkewMm = skew === undefined ? undefined : Number(skew);
      if (maxPairSkewMm !== undefined && !(Number.isFinite(maxPairSkewMm) && maxPairSkewMm >= 0)) throw new Error(`--max-pair-skew: expected a number >= 0, got "${skew}"`);
      const fabricator = process.env.INK_ELECTRONICS_FABRICATOR;
      if (fabricator !== undefined && fabricator !== "jlcpcb" && fabricator !== "oshpark" && fabricator !== "pcbway")
        throw new Error("INK_ELECTRONICS_FABRICATOR: expected jlcpcb, oshpark or pcbway");
      return print(await runErcFromFiles({ boardFiles, options: { fabricator, maxPairSkewMm }, contract, root }));
    }
    case "topper": {
      const isRouteSub = pos[0] === "route";
      const fileArg = isRouteSub ? pos[1] : pos[0];
      if (!fileArg) {
        throw new UsageError(`${cmd}: give a breadboard topper spec (.json)\n\n${USAGE}`);
      }
      const absSpec = resolve(inside(fileArg)!);
      const rawMaxLayers = str(flags["max-layers"]);
      let maxLayers: 1 | 2 | undefined;
      if (flags["max-layers"] === true) {
        throw new Error("--max-layers: requires 1 or 2");
      }
      if (rawMaxLayers !== undefined) {
        if (rawMaxLayers !== "1" && rawMaxLayers !== "2") {
          throw new Error(`--max-layers: expected 1 or 2, got "${rawMaxLayers}"`);
        }
        maxLayers = Number(rawMaxLayers) as 1 | 2;
      }
      const topperOpts = {
        outDir: inside(str(flags.out)),
        write: !bool(flags.check),
        kitOverride: str(flags.kit),
        breadboardOverride: str(flags.breadboard),
        benchPath: str(flags.bench),
        ...(maxLayers !== undefined ? { maxLayers } : {}),
        root,
      };
      let shouldRoute = isRouteSub || bool(flags.route);
      if (!shouldRoute && existsSync(absSpec)) {
        try {
          const parsed = JSON.parse(readFileSync(absSpec, "utf8")) as { wires?: unknown[]; nets?: Record<string, unknown[]> };
          // Only implicitly auto-route when `wires` is omitted; preserve explicit `"wires": []` so `--check` reports net_open.
          if (parsed.wires === undefined) {
            shouldRoute = Boolean(parsed.nets && Object.keys(parsed.nets).length > 0);
          }
        } catch {
          // Let runTopper report parse errors cleanly.
        }
      }
      if (shouldRoute) {
        const { runTopperRoute } = await import("./topper-router.ts");
        return print(runTopperRoute(absSpec, topperOpts));
      }
      const { runTopper } = await import("./topper.ts");
      return print(runTopper(absSpec, topperOpts));
    }
    case "catalog-board": {
      const t0 = performance.now();
      const file = resolve(need("a board (.tsx or .circuit.json) or a catalog board spec (.json)"));
      const out = inside(str(flags.out)) ?? dirname(file);
      const probes = bool(flags.probes);
      const { generateCatalogBoardFromSpec, generateCatalogBoardFromTsx, readSpec, writeCatalogBoard } = await import("./catalog-gen.ts");
      const spec = readSpec(file);
      let lit: SimulateOptions | undefined;
      if (bool(flags.lit)) {
        if (spec) throw new Error("--lit simulates a tscircuit board; a spec lights an LED with its own glow");
        lit = simulateOptions(flags);
        if (!lit.supplies?.length) throw new Error("--lit: give the board's power with --supply POS:[NEG:]VOLTS");
      }
      const gen = spec
        ? generateCatalogBoardFromSpec({ ...spec, includeProbes: spec.includeProbes || probes })
        : await generateCatalogBoardFromTsx({ file, root, lit, includeProbes: probes });
      const files = writeCatalogBoard(gen, { out, root });
      return print({ ok: true, name: gen.name, files, ports: gen.ports, mounts: gen.mounts, lit: gen.lit, seconds: Math.round((performance.now() - t0) / 100) / 10 });
    }
    case "guide":
      say(readFileSync(GUIDE_PATH, "utf8"));
      return;
    case "mcp": {
      if (inPlugin) {
        throw new Error("mcp server is refused under an ink plugin; run ink-electronics mcp directly");
      }
      const { serve } = await import("./mcp.ts");
      return serve({ root });
    }
    default: {
      const bad = (cmd && cmd !== "help") || (!cmd && !flags.help && Object.keys(flags).length > 0);
      if (bad) {
        throw new UsageError(USAGE);
      }
      say(USAGE + "\n");
      return;
    }
  }
}

if (import.meta.main) {
  // Unset, the debug package (tscircuit's, here and in the GLB worker) reads process.stderr to choose: see say.
  process.env.DEBUG_COLORS ??= "no";
  main().catch((e) => {
    if (e instanceof UsageError) {
      console.error(e.message);
      process.exitCode = 2;
    } else print({ ok: false, error: (e as Error).message });
  });
}
