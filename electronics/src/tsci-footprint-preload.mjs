// Bun --preload hook for `tsci build`:
// 1. Preserve each component's authored footprint string on its source_component record in
//    Circuit JSON (tscircuit drops it whenever cadModel={null} or an external model URL
//    overrides the footprinter CAD record).
// 2. Fix @tscircuit/core's reversePcbTraceRoute() terminal-wire-width bug right after
//    autorouted pcb_trace elements are inserted into root.db (before @tscircuit/checks DRC
//    and before Gerber/KiCad/GLB export), without weakening any fab DRC rule.
// 3. Read resistance, capacitance, inductance, voltage, current and frequency props in RKM
//    and scientific notation ("4k7", "3V3", "1e3"), which tscircuit misreads (value.ts), and
//    reject what is no value ("4k7J", "1meg") instead of keeping its leading digits.
// 4. Say what the compile read: with INK_ELECTRONICS_INPUTS=FILE, the path of every module the
//    process loads after this hook is written to FILE as it ends (Bun keeps import, require, JSON
//    and dynamic imports in one registry), so a build is tied to the files it was really made from.
// 5. Keep circular pour openings and trace bends clear between polygon vertices.
// 6. Attribute side branches of a completed point-to-point trace before width checks.
// 7. Hold post-footprint render phases until every async footprint fetch (kicad:, URL, file
//    parser, parts-engine footprint) finishes so pad, port, paste and CAD IDs never depend on
//    network arrival order.
// 8. Refuse chip package names whose pads nobody checked (footprint-names.ts).
// 9. Print the footprints' outlines, marks and part names as a common shop can (legend.ts).
// 10. Record the board's fabricatorPreset on its pcb_board, so ERC checks it for that shop (tscircuit drops it).
// 11. Look up the very part a board names, and list what is not settled instead of choosing (part-choice.ts).
// Patch both any project-local `tscircuit` install (which `tsci build` prefers over
// the plugin's copy) and the plugin's own install.
import { existsSync, realpathSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { supplierHash } from "./runner/supplier.ts";
import { parseVolts } from "./circuit.ts";
import { installFootprintNames } from "./footprint-names.ts";
import { printLegend } from "./legend.ts";
import { keepDrawings, recordTurns } from "./placement.ts";
import { neverGuessing, nodesOf, sayEnds, searchesJlcpcb } from "./part-choice.ts";
import { keepRecords, supplied } from "./supplier-part.ts";
import { normalizeTerminalWireWidths } from "./trace-route.ts";
import { parseValue, VALUE_EXAMPLE } from "./value.ts";

/** Where pin 1 can be, each a quarter turn on from the last, as circuit-json names them. */
const PATCHED = Symbol.for("ink.electronics.footprintPreload");


function patchRootCircuit(RootCircuit) {
  const proto = RootCircuit?.prototype;
  const orig = proto?.getCircuitJson;
  if (typeof orig !== "function" || proto[PATCHED]) return;
  proto[PATCHED] = true;
  proto.getCircuitJson = function (...args) {
    const cj = orig.apply(this, args);
    const resolved = new Map();
    const featureNames = new Map();
    const fps = new Map();
    const capacitorLabels = new Map();
    const dimensions = new Map();
    const volts = new Map();
    const nc = new Set();
    const lookups = new Map();
    const switchSymbols = new Map();
    const shops = new Map();
    const doNotBuild = new Map();
    const schematicDisabled = Boolean(this.schematicDisabled || this.platform?.schematicDisabled);
    const walk = (node) => {
      if (!node || typeof node !== "object") return;
      // These names disappear on export. Keep the render node's actual record ID,
      // so reordering or moving two identical features cannot swap their identities.
      if (typeof node.props?.name === "string" && node.props.name) {
        for (const kind of ["pcb_hole", "pcb_cutout", "pcb_keepout"]) {
          const id = node[kind + "_id"];
          if (id) featureNames.set(id, node.props.name);
        }
      }
      const reason = node.props?.["data-ink-do-not-build"];
      if (node.pcb_board_id && (reason || reason === "")) doNotBuild.set(node.pcb_board_id, reason || true);
      if (node.pcb_board_id && node.props?.fabricatorPreset) shops.set(node.pcb_board_id, node.props.fabricatorPreset);
      if (typeof node.source_component_id === "string") {
        if (node._asyncSupplierPartNumbers) resolved.set(node.source_component_id, node._asyncSupplierPartNumbers);
        if (node.props?.footprint != null) fps.set(node.source_component_id, node.props.footprint);
        // @tscircuit/props strips capacitor pinLabels before core assigns the
        // ports. Keep what the author asked for, including rejected labels.
        if ((node.props?.pinLabels || node._invalidPinLabelMessages?.length) && node.config?.sourceFtype === "simple_capacitor") {
          capacitorLabels.set(node.source_component_id, node._invalidPinLabelMessages?.length ? null : node.props.pinLabels);
        }
        const height = node.props?.["data-ink-height-mm"];
        const lead = node.props?.["data-ink-lead-protrusion-mm"];
        const runs = node.props?.["data-ink-runs"];
        if (height !== undefined || lead !== undefined || runs !== undefined) dimensions.set(node.source_component_id, {
          ...(height !== undefined && { ink_height_mm: height }),
          ...(lead !== undefined && { ink_lead_protrusion_mm: lead }),
          ...(runs !== undefined && { ink_runs: runs }),
        });
        const v = parseVolts(node.props?.voltage);
        if (v !== undefined) volts.set(node.source_component_id, v);
        const lookup = node.props?.["data-ink-supplier-lookup"];
        if (typeof lookup === "string" && lookup) lookups.set(node.source_component_id, lookup);
        if (node.props?.isNormallyClosed === true || node.props?.normallyClosed === true) nc.add(node.source_component_id);
        // When schematic layout is skipped (simulate/erc/check), schematic_component records are not emitted;
        // preserve switch symbol names so simulate() still distinguishes SPDT/DPDT/DPST/SPST/NC contacts.
        if (schematicDisabled) {
          const sym = node.config?.schematicSymbolName;
          if (typeof sym === "string" && sym) switchSymbols.set(node.source_component_id, sym);
        }
      }
      if (Array.isArray(node.children)) for (const ch of node.children) walk(ch);
    };
    walk(this);
    for (const el of cj) {
      if (el?.type === "source_component_misconfigured_error" && el.message) el.message = sayEnds(el.message);
      const name = featureNames.get(el?.[el.type + "_id"]);
      if (name) el.ink_feature_name = name;
      if (el?.type === "pcb_board" && doNotBuild.has(el.pcb_board_id)) el.ink_do_not_build = doNotBuild.get(el.pcb_board_id);
      if (el?.type === "pcb_board" && shops.has(el.pcb_board_id)) el.fabricator_preset ??= shops.get(el.pcb_board_id);
      if (el?.type !== "source_component") continue;
      Object.assign(el, dimensions.get(el.source_component_id));
      if (capacitorLabels.has(el.source_component_id)) el.ink_pin_labels = capacitorLabels.get(el.source_component_id);
      const footprint = fps.get(el.source_component_id);
      if (typeof footprint === "string") {
        if (typeof el.footprint !== "string") el.footprint = footprint;
      } else if (footprint != null && el.ftype === "simple_test_point") {
        // A JSX footprint and an implicit bare pad otherwise both lose the footprint string.
        el.ink_custom_footprint = true;
      }
      if (typeof el.voltage !== "number" && volts.has(el.source_component_id)) el.voltage = volts.get(el.source_component_id);
      if (el.is_normally_closed === undefined && nc.has(el.source_component_id)) el.is_normally_closed = true;
      if ((el.ftype === "simple_switch" || el.ftype === "simple_push_button") && switchSymbols.has(el.source_component_id)) {
        el.ink_switch_symbol = switchSymbols.get(el.source_component_id);
      }
      if (el.supplier_part_numbers?.ink_picked) {
        const { ink_picked, ...numbers } = el.supplier_part_numbers;
        el.ink_picked = ink_picked;
        el.supplier_part_numbers = numbers;
        resolved.set(el.source_component_id, numbers);
      }
      if (Object.values(el.supplier_part_numbers ?? {}).flat().length && JSON.stringify(el.supplier_part_numbers) === JSON.stringify(resolved.get(el.source_component_id))) {
        el.ink_supplier_hash = supplierHash(el, cj);
      } else if (lookups.has(el.source_component_id)) {
        // The lookup `import` recorded in the part's file: export checks it against the part as built here.
        el.ink_supplier_hash = lookups.get(el.source_component_id);
        el.ink_imported = true;
      }
      const record = supplied(this.platform?.partsEngine, el);
      if (record) el.ink_supplier_part = record;
    }
    recordTurns(cj, this.platform?.partsEngine);
    return printLegend(cj);
  };
}

function normalizeRootTraces(component) {
  const traces = component?.root?.db?.pcb_trace?.list?.();
  if (!Array.isArray(traces)) return;
  for (const tr of traces) {
    if (Array.isArray(tr?.route)) normalizeTerminalWireWidths(tr.route, tr.route_thickness_mode);
  }
}

// Core falls back to the first source trace touching either endpoint of
// an autorouted net branch. That can assign A-C the width request of A-B.
// Only move A-C if a separate A-B route exists (otherwise C could be on
// the return path) and C has a unique connection to this same net.
function attributeSideBranches(db) {
  const bySource = new Map();
  for (const trace of db.pcb_trace.list()) {
    const source = db.source_trace.get(trace.source_trace_id);
    if (source?.connected_source_port_ids?.length !== 2 || source.connected_source_net_ids?.length ||
        !source.subcircuit_connectivity_map_key) continue;
    // Autorouted traces have connectsTo before core decorates the route
    // vertices with port IDs. Manual routes already have those IDs.
    const [start, end] = trace.connectsTo?.length === 2 ? trace.connectsTo
      : [trace.route[0]?.start_pcb_port_id, trace.route.at(-1)?.end_pcb_port_id];
    if (!start || !end) continue;
    const a = db.pcb_port.get(start)?.source_port_id;
    const b = db.pcb_port.get(end)?.source_port_id;
    if (!a || !b || a === b) continue;
    if (!bySource.has(source)) bySource.set(source, []);
    bySource.get(source).push({ trace, ports: [a, b] });
  }
  const sources = db.source_trace.list();
  for (const [source, runs] of bySource) {
    const owns = port => source.connected_source_port_ids.includes(port);
    if (runs.length < 2 || !runs.some(run => run.ports.every(owns))) continue;
    for (const { trace, ports } of runs) {
      const other = ports.filter(port => !owns(port));
      if (other.length !== 1 || trace.connectsTo?.length !== 2) continue;
      const matches = sources.filter(s =>
        s.subcircuit_connectivity_map_key === source.subcircuit_connectivity_map_key &&
        s.connected_source_port_ids?.length === 1 && s.connected_source_port_ids[0] === other[0] &&
        s.connected_source_net_ids?.length === 1);
      if (matches.length === 1) db.pcb_trace.update(trace.pcb_trace_id, { source_trace_id: matches[0].source_trace_id });
    }
  }
}

function wrapProtoMethod(proto, methodName, timing) {
  if (!proto || typeof proto[methodName] !== "function") return;
  const key = Symbol.for(`ink.electronics.traceTerminalWidthPreload.${methodName}`);
  if (Object.prototype.hasOwnProperty.call(proto, key)) return;
  proto[key] = true;
  const orig = proto[methodName];
  proto[methodName] = function (...args) {
    if (timing === "before") {
      normalizeRootTraces(this);
      if (this.root?.db) attributeSideBranches(this.root.db);
    }
    const res = orig.apply(this, args);
    if (timing === "after") normalizeRootTraces(this);
    return res;
  };
}

function patchTraceTerminalWidths(mod) {
  const groupProto = mod?.Group?.prototype;
  wrapProtoMethod(groupProto, "_updatePcbTraceRenderFromPcbTraces", "after");
  wrapProtoMethod(groupProto, "_updatePcbTraceRenderFromSimpleRouteJson", "after");
  wrapProtoMethod(groupProto, "doInitialPcbDesignRuleChecks", "before");

  const boardProto = mod?.Board?.prototype;
  if (boardProto && boardProto !== groupProto) {
    wrapProtoMethod(boardProto, "doInitialPcbDesignRuleChecks", "before");
  }

  const traceProto = mod?.Trace?.prototype;
  wrapProtoMethod(traceProto, "doInitialPcbTraceRender", "after");
  wrapProtoMethod(traceProto, "doInitialPcbManualTraceRender", "after");
}

// @tscircuit/copper-pour-solver 0.0.74 subtracts a 32-gon at each circular
// pad, pill end and vertex of a constant-width trace. Its nearest edge is
// cos(pi/32) times (radius + margin) from the centre. Compensate only in
// the solver input, before clipping and DRC. The actual copper is unchanged.
function patchPourCircles(mod) {
  const proto = mod.SOLVERS?.CopperPourPipelineSolver?.prototype;
  const solve = proto?.getOutput;
  if (!solve || solve[PATCHED]) return;
  const excess = 1 / Math.cos(Math.PI / 32) - 1;
  proto.getOutput = function (...args) {
    const input = this.input;
    if (!input?.regionsForPour || !input.pads) return solve.apply(this, args);
    const caps = [];
    const pads = input.pads.map(pad => {
      const trace = pad.shape === "trace";
      if (!trace && pad.shape !== "circle" && pad.shape !== "pill") return pad;
      const radius = trace ? pad.width / 2 : pad.radius;
      const cutout = /^(hole|cutout):/.test(pad.connectivityKey);
      const keepout = pad.connectivityKey.startsWith("keepout:");
      // A layer's pours share obstacles. Bound the chord error for the
      // largest applicable margin, including an explicit cutoutMargin.
      let extra = 0;
      for (const region of input.regionsForPour) {
        if (region.layer !== pad.layer || region.connectivityKey === pad.connectivityKey) continue;
        const margin = trace ? region.traceMargin : keepout ? 0 : cutout ? region.cutout_margin ?? 0 : region.padMargin;
        extra = Math.max(extra, (radius + margin) * excess);
      }
      if (!extra) return pad;
      if (pad.shape === "pill") {
        // As for a trace, correct only the caps. Preserve the solver's pill
        // for thermal reliefs and bridges, and its margin key for each disc.
        const { x, y, width, height, layer, connectivityKey } = pad;
        const angle = ((pad.ccwRotation ?? 0) + (height >= width ? 90 : 0)) * Math.PI / 180;
        const half = Math.max(0, Math.max(width, height) / 2 - radius);
        const eps = 8 * Number.EPSILON * Math.max(Math.abs(x), Math.abs(y), width, height);
        for (const d of [-half, half]) caps.push({
          shape: "circle", layer, connectivityKey, radius: radius + extra + eps,
          x: x + d * Math.cos(angle), y: y + d * Math.sin(angle),
        });
        return { ...pad, radius: radius + eps, width: width + 2 * eps, height: height + 2 * eps };
      }
      if (!trace) return { ...pad, radius: radius + extra };
      // A single-vertex trace subtracts just a disc, with traceMargin.
      // Keep straight channels tangent too: allow only roundoff from
      // rotating, translating and clipping at the trace's coordinate scale.
      const scale = pad.segments.reduce((s, p) => Math.max(s, Math.abs(p.x), Math.abs(p.y)), pad.width);
      const width = pad.width + 2 * (8 * Number.EPSILON * scale);
      for (const point of pad.segments) caps.push({ ...pad, segments: [point], width: width + 2 * extra });
      return { ...pad, width };
    });
    this.input = { ...input, pads: pads.concat(caps) };
    try { return solve.apply(this, args); } finally { this.input = input; }
  };
  proto.getOutput[PATCHED] = true;
}

// Core gates PcbFootprintLayout on PcbFootprintStringRender / FetchPartFootprint, but leaves
// PcbPrimitiveRender, PcbPortRender, PcbPortAttachment, InitializePortsFromChildren,
// CadModelRender, and fallback Port SourceRender ungated. Two network-loaded footprints
// (kicad:, URLs, or parts-engine connectors falling back to canonical ports on empty/failed
// lookups) therefore insert and number their ports, pads, paste and CAD records in whichever
// order their fetches resolve. Allow only the pre-footprint phases plus NormalComponent's own
// SourceRender / PcbComponentRender (so failing fetches still have source_component_id and
// pcb_component_id for error/warning attribution), and hold Port/Trace/Net SourceRender and
// every post-footprint phase until all queued footprint loads have settled so the whole tree
// renders in canonical order.
const FOOTPRINT_PRE_PHASES = new Set([
  "ReactSubtreesRender",
  "RenderIsolatedSubcircuits",
  "InflateSubcircuitCircuitJson",
  "SourceNameDuplicateComponentRemoval",
  "PcbFootprintStringRender",
  "FetchPartFootprint",
  "SourceGroupRender",
  "AssignNameToUnnamedComponents",
]);
const COMPONENT_ID_PHASES = new Set(["SourceRender", "PcbComponentRender"]);

function patchFootprintRenderBarrier(mod) {
  const NormalComponent = mod?.NormalComponent;
  let proto = NormalComponent?.prototype;
  while (proto && !Object.prototype.hasOwnProperty.call(proto, "runRenderPhase")) {
    proto = Object.getPrototypeOf(proto);
  }
  const orig = proto?.runRenderPhase;
  if (typeof orig !== "function" || orig[PATCHED]) return;
  proto.runRenderPhase = function (phase) {
    keepRecords(this.root?.platform?.partsEngine);
    keepDrawings(this.root?.platform);
    const allowedBeforeFootprints =
      FOOTPRINT_PRE_PHASES.has(phase) ||
      (COMPONENT_ID_PHASES.has(phase) && this instanceof NormalComponent);
    if (
      !allowedBeforeFootprints &&
      typeof this._hasIncompleteAsyncEffectsForPhase === "function" &&
      (this._hasIncompleteAsyncEffectsForPhase("PcbFootprintStringRender") ||
        this._hasIncompleteAsyncEffectsForPhase("FetchPartFootprint"))
    ) {
      return;
    }
    return orig.call(this, phase);
  };
  proto.runRenderPhase[PATCHED] = true;
}

const VALUE_UNITS = { resistance: "Ω", capacitance: "F", inductance: "H", voltage: "V", current: "A", frequency: "Hz" };

/** The value `v` names, or an issue saying it names none. */
function readValue(name, unit, v, ctx) {
  const ours = parseValue(v, unit);
  if (ours === null) ctx.addIssue({ code: "custom", message: `${name} "${v}" is not a value in ${unit}: write it like "${VALUE_EXAMPLE[unit]}"` });
  return ours ?? NaN;
}

// circuit-json's value schemas are the ones @tscircuit/props builds every component's props from.
function patchValueSchemas(mod) {
  for (const [name, unit] of Object.entries(VALUE_UNITS)) {
    let s = mod?.[name];
    // capacitance rounds after reading: wrap the innermost transform, the one handed the authored value.
    while (s?._def?.schema?._def?.effect) s = s._def.schema;
    const effect = s?._def?.effect;
    if (effect?.type !== "transform" || effect[PATCHED]) continue;
    const read = effect.transform;
    s._def.effect = {
      ...effect,
      [PATCHED]: true,
      transform(v, ctx) {
        if (typeof v !== "string") return read(v, ctx);
        const ours = readValue(name, unit, v, ctx);
        let theirs;
        try { theirs = read(v, ctx); } catch { theirs = NaN; }
        // Keep tscircuit's number where it agrees, so plain "2.2k" stays bit-for-bit what it was.
        return Math.abs(ours - theirs) <= 1e-9 * Math.abs(ours) ? theirs : ours;
      },
    };
  }
}

// A fuse's and an inductor's ratings are read outside those schemas, the same way: "500mA slow" is a 500 A fuse.
const RATINGS = { fuseProps: { currentRating: "current", voltageRating: "voltage" }, inductorProps: { maxCurrentRating: "current" } };
function patchRatings(mod) {
  for (const [schema, fields] of Object.entries(RATINGS)) {
    const s = mod?.[schema];
    if (!s?._def?.shape || s[PATCHED]) continue;
    const shape = { ...s._def.shape() };
    for (const [field, kind] of Object.entries(fields)) {
      if (shape[field]) shape[field] = shape[field].transform((v, ctx) => (typeof v === "string" ? readValue(field, VALUE_UNITS[kind], v, ctx) : v));
    }
    s._def.shape = () => shape;
    s._cached = null;
    s[PATCHED] = true;
  }
}

const searchDirs = new Set([process.cwd(), dirname(fileURLToPath(import.meta.url))]);
for (const arg of process.argv.slice(2)) {
  if (!arg || arg.startsWith("-")) continue;
  try {
    const p = resolve(arg);
    if (existsSync(p)) searchDirs.add(statSync(p).isDirectory() ? p : dirname(p));
  } catch { /* ignore non-path args */ }
}

const urls = new Set();
const addPath = (p) => {
  urls.add(pathToFileURL(p).href);
  try {
    const real = realpathSync(p);
    if (real !== p) urls.add(pathToFileURL(real).href);
  } catch { /* ignore */ }
};

for (const dir of searchDirs) {
  for (const pkg of ["tscircuit", "@tscircuit/core"]) {
    try {
      addPath(Bun.resolveSync(pkg, dir));
    } catch { /* package not resolvable from this dir */ }
  }
}
for (const rel of ["../node_modules/tscircuit/dist/index.js", "../node_modules/@tscircuit/core/dist/index.js"]) {
  const fallback = resolve(dirname(fileURLToPath(import.meta.url)), rel);
  if (existsSync(fallback)) addPath(fallback);
}

// Each install's own circuit-json, both where its core and where its @tscircuit/props resolve it.
const schemaUrls = new Set(), propsUrls = new Set();
for (const url of urls) {
  const dir = dirname(fileURLToPath(url));
  try { propsUrls.add(pathToFileURL(Bun.resolveSync("@tscircuit/props", dir)).href); } catch { /* not resolvable from here */ }
  for (const from of [dir, (() => { try { return dirname(Bun.resolveSync("@tscircuit/props", dir)); } catch { return null; } })()]) {
    try { if (from) schemaUrls.add(pathToFileURL(Bun.resolveSync("circuit-json", from)).href); } catch { /* not resolvable from here */ }
  }
}
for (const url of schemaUrls) {
  try { patchValueSchemas(await import(url)); } catch { /* ignore unreadable candidate */ }
}
for (const url of propsUrls) {
  try { patchRatings(await import(url)); } catch { /* ignore unreadable candidate */ }
}

// Each install's own footprinter, which its core asks for a name's pads.
for (const url of urls) {
  try { installFootprintNames((await import(pathToFileURL(Bun.resolveSync("@tscircuit/footprinter", dirname(fileURLToPath(url)))).href)).fp); } catch { /* not resolvable from here */ }
}

for (const url of urls) {
  try {
    const mod = await import(url);
    // Core's key leaves out value and ratings. Key the exact findPart request,
    // in a new namespace so even existing project caches are safe to reuse.
    const proto = mod.NormalComponent?.prototype;
    if (proto?._getPartsEngineCacheKey) {
      const lookUp = proto._getSupplierPartNumbers;
      // What the board's contract says of its nets (tsci.ts).
      const said = JSON.parse(process.env.INK_ELECTRONICS_ELECTRICAL || "{}");
      const across = (c) => nodesOf(c.root?.db?.toArray?.() ?? [], c.source_component_id, said);
      proto._getSupplierPartNumbers = function (engine, ...ask) {
        return lookUp.call(this, neverGuessing(engine, this.root?.platform?.platformFetch ?? fetch, { props: this.props, across: across(this) }), ...ask);
      };
      proto._getPartsEngineCacheKey = function (sourceComponent, footprinterString) {
        // Some authored ratings (e.g. voltage) reach Circuit JSON only later.
        const props = Object.fromEntries(Object.entries(this.props).filter(([, v]) =>
          typeof v === "string" || typeof v === "number" || typeof v === "boolean"));
        // A project's own engine and JLCPCB's search answer by different rules: neither's answer is the other's.
        const engine = this.getInheritedProperty("partsEngine");
        return JSON.stringify({ inkPartsVersion: 3, engine: engine && searchesJlcpcb(engine) ? "jlcpcb" : "project", sourceComponent, footprinterString, props, across: across(this) });
      };
    }
    patchRootCircuit(mod?.RootCircuit);
    patchFootprintRenderBarrier(mod);
    patchTraceTerminalWidths(mod);
    patchPourCircles(mod);
  } catch { /* ignore unreadable candidate */ }
}

// Last, so what is loaded by now (this hook, the patched installs, any preload the environment
// named before it) is not taken for the board's: only what the compile goes on to load is listed.
if (process.env.INK_ELECTRONICS_INPUTS) {
  const loaded = createRequire(import.meta.url).cache;
  const already = new Set(Object.keys(loaded));
  process.on("exit", () => {
    try { writeFileSync(process.env.INK_ELECTRONICS_INPUTS, JSON.stringify(Object.keys(loaded).filter((path) => !already.has(path)))); } catch { /* no list: the build is not reused */ }
  });
}
