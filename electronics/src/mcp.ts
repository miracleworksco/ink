// The ink-electronics MCP server (stdio). Tools take plain JSON Schemas:
// tscircuit needs zod 3 at the top of node_modules, the SDK keeps its own zod 4.
// With a root (--root DIR, INK_ELECTRONICS_ROOT, or INK_PLUGIN_ROOT), every path a tool is given
// must lie inside it; without one, any path is taken.

import { readFileSync } from "node:fs";
import { fromJsonSchema, McpServer, type CallToolResult, type JsonSchemaType } from "@modelcontextprotocol/server";
import { StdioServerTransport } from "@modelcontextprotocol/server/stdio";
import { importPart, MAX_LIMIT, SOURCES, searchParts, type Source } from "./parts.ts";
import { SUPPLIERS } from "./supplier-lookup.ts";
import { simulateBoard } from "./simulate.ts";
import { brief, buildBoard, CAMERA_PRESETS, exportFab, FAB_FORMATS, GUIDE, inspectBoard, resolveRoot, scope, TSCIRCUIT_VERSION, VIEWS, type View } from "./runner.ts";

const FILE = { type: "string", description: "Absolute path to a tscircuit board .tsx, or to a compiled .circuit.json" } as const;
const CONTRACT = { type: "string", description: "Path to a board-contract.json. Default: board-contract.json beside the board, if there is one" } as const;
const OUT = { type: "string", description: "Directory for the outputs. Default: the board's directory" } as const;
const NO_CONTRACT = { type: "boolean", description: "Check no contract at all, not even one beside the board or recorded in its summary. Default false" } as const;
const PARTS_ENGINE = { type: "boolean", description: "Off by default. Get explicit approval before sending part numbers and values to JLCPCB through the user's Ink account." } as const;

const json = (v: unknown, isError = false): CallToolResult => ({ content: [{ type: "text", text: JSON.stringify(v, null, 2) }], ...(isError ? { isError } : {}) });

async function run(f: () => Promise<{ ok: boolean } & Record<string, unknown>>): Promise<CallToolResult> {
  try {
    const r = await f();
    return json(r, !r.ok);
  } catch (e) {
    return json({ ok: false, error: (e as Error).message }, true);
  }
}

type Hints = { readOnlyHint: boolean; destructiveHint: boolean; idempotentHint: boolean; openWorldHint: boolean };
// Truthful annotations. Every tool given a .tsx runs it (a board is code) and stages temporary
// files beside it while compiling, so none of those is read-only; the parts engine, part search
// and import, and 3D models reach the network.
const RUNS_BOARD: Hints = { readOnlyHint: false, destructiveHint: false, idempotentHint: true, openWorldHint: true };
const WRITES_OUTPUTS: Hints = { readOnlyHint: false, destructiveHint: true, idempotentHint: true, openWorldHint: true };

function server(o: { root?: string | null } = {}): McpServer {
  const root = resolveRoot(o.root);
  const inside = scope(root);
  const contractOf = (a: any) => (a.no_contract ? null : inside(a.contract));
  const s = new McpServer(
    { name: "ink-electronics", version: "0.2.0" },
    { instructions: "PCBs for ink designs, written as tscircuit TSX. Read electronics_guide before the first build. Get explicit approval for supplier searches, JLCPCB/LCSC imports and parts_engine." },
  );
  const tool = (name: string, title: string, description: string, props: Record<string, JsonSchemaType>, required: string[], hints: Hints, handler: (a: any) => Promise<CallToolResult>) =>
    s.registerTool(name, {
      title,
      description,
      inputSchema: fromJsonSchema({ type: "object", properties: props, required, additionalProperties: false }),
      annotations: hints,
    } as any, handler as any);

  tool("electronics_guide", "Electronics guide",
    `How to make a PCB for an ink design: tscircuit TSX (vendored tscircuit ${TSCIRCUIT_VERSION}) built headlessly, a copy-paste starter board, verified parts, board-contract.json, importing the generated .ink into an assembly, and debugging routing and DRC. Read it first.`,
    {}, [], { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false }, async () => ({ content: [{ type: "text", text: GUIDE() }] }));

  // This server has no ink_write route. A read-only tool must never select searchParts' supplier default (even via []).
  const publicSources = SOURCES.filter((s) => !(SUPPLIERS as readonly string[]).includes(s));
  const search = {
    query: { type: "string", description: 'e.g. "usb-c 16pin", "tactile switch 6x6", "C720477", "TYPE-C-31-M-12"' },
    limit: { type: "integer", minimum: 1, description: `Results per source (default 10; more than ${MAX_LIMIT} is clamped to ${MAX_LIMIT})` },
    verbose: { type: "boolean", description: "Also return each source's raw record. Default false" },
  } as const;
  const searchHints = { readOnlyHint: true, destructiveHint: false, idempotentHint: false, openWorldHint: true };
  const find = (a: any) => run(() => searchParts({ query: a.query, sources: a.sources as Source[], limit: a.limit, verbose: a.verbose }));
  tool("electronics_search_parts", "Search public parts libraries",
    "Search tscircuit, kicad or datasheets without an account. Specify at least one source. For JLCPCB or other suppliers, get approval and use electronics_search_suppliers.",
    { ...search, sources: { type: "array", minItems: 1, items: { type: "string", enum: publicSources } } },
    ["query", "sources"], searchHints, find);
  tool("electronics_search_suppliers", "Search suppliers",
    "Get explicit approval before sending a query through the user's Ink account. Searches JLCPCB/LCSC and tscircuit by default. Also supports digikey, mouser, ti and public libraries. Exact matches first. Check sourceErrors for failed sources.",
    { ...search, sources: { type: "array", items: { type: "string", enum: [...SOURCES] } } },
    ["query"], { ...searchHints, readOnlyHint: false }, find);

  tool("electronics_import_part", "Import part",
    "Import a real part as a tscircuit component: writes <project_dir>/imports/<Name>.tsx (or <out_dir>/<Name>.tsx) with its footprint, part numbers and the maker's 3D model, repairs what would not compile, and smoke-checks it (compiles alone; its height measured). Returns the file, the component's symbol and how to use it. part: an LCSC number (C165948), jlcpcb:<query>, or registry:<package>. A JLCPCB part needs the user's Ink account (INK_CLOUD_API_KEY); a registry package does not.",
    {
      part: { type: "string", description: "C165948, jlcpcb:<query>, or registry:<package>" },
      lcsc: { type: "string", description: "Same as part, for an LCSC number" },
      project_dir: { type: "string", description: "The board's directory (absolute)" },
      out_dir: { type: "string", description: "Where to write the .tsx. Default: <project_dir>/imports" },
    },
    ["project_dir"], WRITES_OUTPUTS,
    (a) => run(async () => {
      const part = a.part ?? a.lcsc;
      if (!part) throw new Error("give part (or lcsc)");
      return importPart({ query: String(part), dir: inside(a.project_dir)!, outDir: inside(a.out_dir), root });
    }));

  tool("electronics_build", "Build board",
    "Compile and autoroute a tscircuit board, run tscircuit's DRC, check board-contract.json, measure component heights from the 3D models, and write <name>.ink (the board as an ink body: frames, component boxes, connector ports, contract-hash, component-keepout), <name>.circuit.json, <name>.glb and <name>.board-summary.json (every component's numbers). Refuses to overwrite a <name>.ink it did not write. ok is false on any DRC error or contract failure.",
    {
      file: FILE, out_dir: OUT, contract: CONTRACT, no_contract: NO_CONTRACT,
      parts_engine: PARTS_ENGINE,
      external_models: { type: "array", items: { type: "string", minLength: 1 }, description: "Component names whose 3D bodies are attached externally in the Ink assembly (omit placeholder boxes)" },
      omit_placeholders: { type: "boolean", description: "Visually omit orange 5 mm placeholder boxes from board-parts in .ink (estimates and keepouts stay honest). Default false" },
    },
    ["file"], WRITES_OUTPUTS,
    (a) => run(async () => brief(await buildBoard({ file: inside(a.file)!, outDir: inside(a.out_dir), contract: contractOf(a), partsEngine: a.parts_engine, externalModels: a.external_models, omitPlaceholders: a.omit_placeholders, root }))));

  tool("electronics_check", "Check board",
    "The checks of electronics_build (DRC, contract with mm deltas, heights) without writing outputs or board-contract.gen.tsx: the fast loop, on a .tsx or a .circuit.json. It runs the board's code and cleans up its temporary build files after.",
    {
      file: FILE, contract: CONTRACT, no_contract: NO_CONTRACT,
      parts_engine: { ...PARTS_ENGINE, description: PARTS_ENGINE.description + " polarityUnverified lists unchecked LEDs and diodes. True compares pin 1 for TSX and refuses a mismatch. Saved Circuit JSON skips this comparison." },
      external_models: { type: "array", items: { type: "string", minLength: 1 }, description: "Component names whose 3D bodies are attached externally in the Ink assembly" },
      omit_placeholders: { type: "boolean", description: "Visually omit orange 5 mm placeholder boxes from board-parts in .ink (estimates stay honest). Default false" },
    },
    ["file"], RUNS_BOARD,
    (a) => run(async () => brief(await buildBoard({ file: inside(a.file)!, contract: contractOf(a), partsEngine: a.parts_engine ?? false, write: false, externalModels: a.external_models, omitPlaceholders: a.omit_placeholders, root }))));

  tool("electronics_inspect", "Inspect board",
    "Render a board headlessly: PCB (SVG and PNG), schematic (SVG) and a 3D view (PNG), as <name>.pcb.svg, <name>.pcb.png, <name>.schematic.svg, <name>.3d.png. Returns the files, and the PNGs as images. An image it fails to render is reported, never an old one.",
    { file: FILE, out_dir: OUT, views: { type: "array", items: { type: "string", enum: [...VIEWS] } }, camera: { type: "string", enum: [...CAMERA_PRESETS], description: "3D camera preset" } },
    ["file"], WRITES_OUTPUTS, async (a) => {
      try {
        const r = await inspectBoard({ file: inside(a.file)!, outDir: inside(a.out_dir), views: a.views as View[], camera: a.camera, root });
        const images = (["3d.png", "pcb.png"] as const).filter((k) => r.files[k]).map((k) => ({ type: "image" as const, mimeType: "image/png", data: readFileSync(r.files[k]).toString("base64") }));
        return { content: [{ type: "text", text: JSON.stringify(r, null, 2) }, ...images], ...(r.ok ? {} : { isError: true }) };
      } catch (e) {
        return json({ ok: false, error: (e as Error).message }, true);
      }
    });

  tool("electronics_export", "Export fab files",
    "Fabrication files, only for a board that passes DRC and its contract (made from the build electronics_build saved while that is still what the board compiles to, else it is built first and that build's .ink, .circuit.json and summary are saved too, so the files are the board that was checked; a failing board writes nothing and says why, unless allow_failing). A .circuit.json is checked against the contract its build recorded in <name>.board-summary.json beside it. gerbers: <name>-gerbers.zip; bom: <name>-bom.csv; cpl: <name>-cpl.csv (pick and place); kicad: <name>-kicad.zip; step: <name>.step; glb: <name>.glb. Default: gerbers, bom, cpl. checksPassed: DRC, the contract, routing and ERC all pass. open: what is not settled of the pads, holes, print, files, contract estimates and which way round each part goes, once each, with what settles it. Open does not mean wrong: tell the user what is open and settle each before ordering. It is shortest with the parts engine on and a supplier number for every part. notChecked: what no export looks at (whether the circuit works, among others): pass it on in plain words, and never call a board verified. lints (names, the schematic, an open pin, stock today) and erc.warnings on how well the circuit works are not in open. An imported part counts as looked up: import records its LCSC lookup in the part file (data-ink-supplier-lookup), and export calls it stale if the number or part changes. cplRotationWarnings lists pick-and-place rotations the assembler's part data could not confirm: review them before SMT assembly. supplierPartsNotFound lists parts the parts engine found no JLCPCB part for, and why: the BOM has no LCSC number for them.",
    {
      file: FILE, out_dir: OUT, contract: CONTRACT, no_contract: NO_CONTRACT,
      formats: { type: "array", items: { type: "string", enum: [...FAB_FORMATS] } },
      parts_engine: PARTS_ENGINE,
      external_models: { type: "array", items: { type: "string", minLength: 1 }, description: "Component names whose 3D bodies are attached externally in the Ink assembly" },
      allow_failing: { type: "boolean", description: "Write the files although the board fails its checks (to debug them). Default false" },
    },
    ["file"], WRITES_OUTPUTS,
    (a) => run(() => exportFab({ file: inside(a.file)!, outDir: inside(a.out_dir), contract: contractOf(a), formats: a.formats, partsEngine: a.parts_engine, externalModels: a.external_models, allowFailing: a.allow_failing, root })));

  const PIN = { type: "string", description: 'A pin ("J1.pin1", "USB1.VBUS", "LED1.anode") or a net ("VIN", "net.GND")' } as const;
  tool("electronics_simulate", "Simulate board",
    "Functional DC check of a board: power it, press its switches, hang loads on its outputs, and see which LEDs light and how brightly, or why not (off: which switch lights it; reverse-biased; over-current with the resistor that fixes it; dim; open-circuit), with every switch, resistor (power against its rating), transistor, supply (against its current limit) and output port (voltage, current, powered, polarity for a motor's direction). ok is false when a limit is broken (failures: a shorted supply, or a supply, part or trace past what it is good for) and while a current or voltage has no limit to be judged by (notChecked says what to pass). Solved as a DC operating point with SPICE device models; returns the ngspice netlist it solved. A .tsx is compiled without routing first. A <voltagesource> or <battery> on the board is used too.",
    {
      file: FILE,
      supplies: { type: "array", items: { type: "object", properties: { positive: PIN, negative: { ...PIN, description: "Default: the net named GND" }, voltage: { type: "number" }, maxCurrentMa: { type: "number", description: "The most it gives (USB 2.0: 500). Without it the supply is notChecked, which is not ok" }, name: { type: "string" } }, required: ["positive", "voltage"], additionalProperties: false } },
      switches: { type: "object", additionalProperties: { type: ["boolean", "string"] }, description: 'Switch name -> true (pressed/thrown) or false (at rest, the default); an SPDT/DPDT takes its throw pin ("pin2" or "pin3")' },
      loads: { type: "array", items: { type: "object", properties: { positive: PIN, negative: PIN, resistanceOhms: { type: "number", description: "e.g. a small DC motor's winding, 12" }, name: { type: "string" } }, required: ["positive", "negative", "resistanceOhms"], additionalProperties: false } },
      ratings: { type: "array", items: { type: "object", properties: { name: { type: "string", description: 'A part ("Q1"), a MOSFET\'s gate ("Q1.gate"), a BJT\'s base ("Q1.base") or a supply on the board' }, maxCurrentMa: { type: "number" }, maxVoltageV: { type: "number" }, maxPowerMw: { type: "number" } }, required: ["name"], additionalProperties: false }, description: "What a part is good for, where notChecked asks" },
      led_forward_voltage: { type: "object", additionalProperties: { type: "number" }, description: "LED name -> forward voltage at 20 mA, where its colour's typical is wrong for the part" },
      engine: { type: "string", enum: ["auto", "dc-mna", "ngspice"], description: "auto/dc-mna: the built-in solver (offline, ~ms). ngspice: the same netlist in ngspice, downloaded from tscircuit's CDN" },
    },
    ["file"], RUNS_BOARD,
    (a) => run(() => simulateBoard(inside(a.file)!, { supplies: a.supplies, switches: a.switches, loads: a.loads, ratings: a.ratings, ledForwardVoltage: a.led_forward_voltage, engine: a.engine, root })));

  return s;
}

export async function serve(o: { root?: string | null } = {}) {
  await server(o).connect(new StdioServerTransport());
}
