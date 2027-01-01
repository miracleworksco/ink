// The electronics build records a mechanical contract in its summary.
// That hash says nothing about firmware bindings or the contents of a netlist.
import { isDeepStrictEqual } from "node:util";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { boardOf, GENERATED_MARK } from "@electronics/bridge.ts";
import { contractHash, parseContract } from "@electronics/contract.ts";
import { boardName, compileBoardJson } from "@electronics/runner.ts";
import { resolveRoot, scope, type Inside } from "@electronics/scope.ts";
import { Netlist, type CircuitJson, type El } from "./netlist.ts";

function read(path: string, inside: Inside) {
  inside(path);
  try { return JSON.parse(readFileSync(path, "utf8")); }
  catch (error) { throw new Error(`${path}: ${(error as Error).message}`); }
}

function verifiedBuild(file: string, inside: Inside): BoardInput | undefined {
  const dir = dirname(file);
  const stem = boardName(file);
  const summary = join(dir, `${stem}.board-summary.json`);
  const data = existsSync(summary) ? read(summary, inside) : null;
  const record = data?.contract;
  const root = basename(file) === "circuit.json" && basename(dir) === "dist" ? dirname(dir) : dir;
  const local = join(root, "board-contract.json");
  if (record?.verdict === "fail") throw new Error(`${file}: board contract check failed, fix the board and rebuild`);
  if (data?.drc?.ok === false || data?.ok === false) throw new Error(`${file}: board build failed, check the design rules and rebuild`);
  // A moved build's adjacent default moves with it. A custom contract
  // keeps its own file (or its recorded copy), even beside another default.
  const exported = data?.files?.circuitJson;
  const adjacent = exported && record?.file === join(dirname(exported), "board-contract.json");
  const recorded = adjacent && existsSync(local) ? local : record?.file;
  const spec = recorded && existsSync(recorded) ? read(recorded, inside)
    : record?.spec ?? (existsSync(local) ? read(local, inside) : undefined);
  const model = join(dir, `${stem}.ink`);
  let declared: string | undefined;
  if (existsSync(model)) {
    inside(model);
    const text = readFileSync(model, "utf8");
    if (text.split("\n", 1)[0].includes(GENERATED_MARK)) {
      declared = text.match(/^\(def contract-hash "([^"]+)"\)\r?$/m)?.[1] ?? "missing";
    }
  }
  if (spec === undefined && !record && data?.contractHash == null && (!declared || declared === "none")) return;
  const hash = spec && contractHash(parseContract(spec));
  if (!hash || data?.contractHash !== hash || (record?.hash != null && record.hash !== hash)
    || (record?.spec != null && contractHash(record.spec) !== hash)
    || (declared && declared !== hash)) {
    throw new Error(`${file}: stale or missing board contract hash, rebuild with ink pcb build`);
  }
  const circuitJson = read(file, inside);
  if (data.board != null) {
    const actual = boardOf(circuitJson);
    if ((["width", "height", "thickness", "numLayers"] as const).some((key) => actual[key] !== data.board[key])) {
      throw new Error(`${file}: circuit dimensions or layer count disagree with the build summary`);
    }
  }
  return { circuitJson, boardContractHash: hash };
}

interface BoardInput {
  circuitJson: CircuitJson;
  boardContractHash?: string;
  circuit?: string;
}

// Compare what the pin extractor and SIL consume. Routing, diagnostics,
// project paths and the parts engine's search results are not wiring.
function electrical(circuit: CircuitJson): CircuitJson {
  return circuit.filter(e => /^(source_(component|component_internal_connection|port|net|trace)$|simulation_)/.test(e.type))
    .map(e => {
      if (e.type !== "source_component") return e;
      const { supplier_part_numbers, ink_supplier_hash, ...component } = e;
      return component;
    })
    .concat(circuit.filter(e => e.type === "schematic_component" || e.type === "cad_component")
      .map(({ type, source_component_id, symbol_name, footprinter_string }) =>
        ({ type, source_component_id, symbol_name, footprinter_string })));
}

function describe(e: El | undefined, circuit: CircuitJson): string {
  if (!e) return "missing";
  if (e.type === "source_port" || e.type === "source_trace") {
    const nl = new Netlist(circuit);
    const ids: string[] = e.connected_source_port_ids ?? [e.source_port_id];
    const pins = ids.map(id => {
      const p = nl.portsById.get(id);
      return p ? `${p.compName}.${p.name} (pin ${p.pin}, net ${nl.label(nl.net(p))})` : id;
    });
    if (pins.length) return pins.join(", ");
  }
  const component = e.source_component_id && circuit.find(c => c.type === "source_component" && c.source_component_id === e.source_component_id);
  return e.name ?? component?.name ?? e[e.type + "_id"] ?? e.type;
}

function electricalMismatch(built: CircuitJson, live: CircuitJson): string | undefined {
  const before = electrical(built), after = electrical(live);
  for (let i = 0; i < Math.max(before.length, after.length); i++) {
    const a = before[i], b = after[i];
    if (isDeepStrictEqual(a, b)) continue;
    const from = describe(a, built), to = describe(b, live);
    if (from !== to) return `${from} → ${to}`;
    if (!a || !b) return from;
    const key = [...Object.keys(a), ...Object.keys(b)].find(k => !isDeepStrictEqual(a[k], b[k]));
    return key ? `${from}, ${key} changed from ${JSON.stringify(a[key])} to ${JSON.stringify(b[key])}` : from;
  }
}

/** A board-outline hash cannot establish freshness of TSX or its imports. */
export async function loadBoard(file: string, boundary?: string): Promise<BoardInput> {
  const root = resolveRoot(boundary);
  const inside = scope(root);
  inside(file);
  if (!existsSync(file)) throw new Error(`no such pcb: ${file}`);
  if (file.endsWith(".json")) {
    return verifiedBuild(file, inside) ?? { circuitJson: read(file, inside) };
  }
  const dir = dirname(file);
  const named = join(dir, `${boardName(file)}.circuit.json`);
  for (const circuit of [named, join(dir, "circuit.json"), join(dir, "dist/circuit.json")]) {
    if (!existsSync(circuit)) continue;
    if (circuit !== named) {
      const stems = new Set([boardName(file)]);
      for (const name of readdirSync(dir)) {
        if (name.endsWith(".circuit.json")) stems.add(boardName(name));
        if (name.endsWith("-bom.csv")) stems.add(name.slice(0, -8));
        if (name.endsWith(".tsx") && !/\.(gen|d|test)\.tsx$/.test(name)) {
          const path = join(dir, name);
          inside(path);
          if (/<board[\s/>]/.test(readFileSync(path, "utf8"))) stems.add(boardName(name));
        }
      }
      if (stems.size !== 1 || !existsSync(join(dirname(circuit), "circuit.board-summary.json"))) continue;
    }
    inside(circuit);
    const build = verifiedBuild(circuit, inside);
    if (build) {
      const live = await compileBoardJson(file, root);
      const mismatch = electricalMismatch(build.circuitJson, live);
      if (mismatch !== undefined) {
        throw new Error(`${circuit}: electrical data differs from ${file} or its imports: ${mismatch}. Rebuild with ink pcb build ${file}`);
      }
      return { ...build, circuit };
    }
  }
  const contract = join(dir, "board-contract.json");
  const boardContractHash = existsSync(contract) ? contractHash(parseContract(read(contract, inside))) : undefined;
  return { circuitJson: await compileBoardJson(file, root), boardContractHash };
}
