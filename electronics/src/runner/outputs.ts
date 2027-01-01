// What a board is turned into: rendered views (tsci snapshot) and fab files (tsci export).

import { isNote, NOT_CHECKED, stillOpen, TYPED } from "./open.ts";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { crc32, deflateRawSync, inflateRawSync } from "node:zlib";
import { boardOf, type CircuitJson } from "../bridge.ts";
import { notMade } from "../bridge/types.ts";
import { contractErcOptions, type Contract } from "../contract.ts";
import { cplAndParityWarnings, fillBomComments, kicadZipProblems } from "./bom.ts";
import { staleLookups, supplierWarnings, selectedSku, supplierHash } from "./supplier.ts";
import { gerberStackupWarnings, silkWarnings } from "./fab-checks.ts";
import { scope } from "../scope.ts";
import { boardName, briefDrc, checkMessages, ContractNotFound, existing, inkIsOurs, readCircuit, readSaved, runBuild, saveBuild, savedBuild, type BuildResult } from "./build.ts";
import { checkBoardErc } from "../erc/board.ts";
import { fabOf } from "../erc/dfm.ts";
import { validateLanding } from "../landing.ts";
import { recordOf } from "../supplier-part.ts";
import { designDigest, sha256, writeFabManifest, type Digest } from "./manifest.ts";
import { absolutizeModels, checkModels } from "./models.ts";
import { projectDigest } from "./project.ts";
import { currentSources, inputDigest } from "./reuse.ts";
import { toConfirm } from "../placement.ts";
import { registerCleanup, tail, tsci, writeAtomic } from "./tsci.ts";

/** Each two-ended part with an end, or both, joined to nothing and not marked so. */
function unwired(cj: CircuitJson, fitted: CircuitJson): string[] {
  const joined = new Set(cj.flatMap((e) => (e.type === "source_trace" ? e.connected_source_port_ids ?? [] : e.type === "source_component_internal_connection" ? e.source_port_ids ?? [] : [])));
  return fitted.flatMap((c) => {
    const ends = cj.filter((e) => e.type === "source_port" && e.source_component_id === c.source_component_id), open = ends.filter((p) => !joined.has(p.source_port_id) && !p.do_not_connect);
    if (ends.length > 2) return open.length === ends.length ? [`${c.name}`] : [];
    return ends.length === 2 && open.length ? [open.length === 2 ? `${c.name}` : `${c.name}.${open[0].name ?? `pin${open[0].pin_number}`}`] : [];
  });
}

/** tscircuit's 3D camera presets (`tsci snapshot --camera-preset`); the tests hold this to tscircuit's own list. */
export const CAMERA_PRESETS = ["top-down", "top-down-ortho", "top-left-corner", "top-left", "top-right-corner", "top-right", "left-sideview", "right-sideview", "front", "top-center-angled"] as const;

export type View = "pcb" | "schematic" | "3d";
export const VIEWS: readonly View[] = ["pcb", "schematic", "3d"];

const nonEmpty = (path: string) => existsSync(path) && statSync(path).size > 0;

/**
 * Render views headlessly: <name>.pcb.svg, .pcb.png, .schematic.svg, .3d.png. The SVGs and the PNG
 * are drawn here as tsci snapshot and `tsci export -f pcb-png` draw them (circuit-to-svg, then resvg
 * at the SVG's own size, with no project snapshot settings), the same bytes without two CLI starts;
 * only the 3D view runs tsci snapshot, alongside.
 */
export async function inspectBoard(o: { file: string; outDir?: string; views?: View[]; camera?: string; root?: string | null }) {
  const views = o.views?.length ? o.views : [...VIEWS];
  for (const v of views) if (!VIEWS.includes(v)) throw new Error(`unknown view "${v}": one of ${VIEWS.join(", ")}`);
  const inside = scope(o.root);
  const outDir = resolve(o.outDir ?? dirname(resolve(o.file)));
  inside(outDir);
  const abs = existing(o.file, inside);
  const name = boardName(abs);
  const drawn: Partial<Record<string, string | Uint8Array>> = {};
  const cj = absolutizeModels(await readCircuit(abs, inside, { partsEngine: false }), dirname(abs));
  const problems = notMade(cj).map((why) => `not the whole board: ${why}`);
  checkModels(cj, inside);
  mkdirSync(outDir, { recursive: true });
  // An image left from an earlier run must never stand in for one this run failed to make.
  const wanted: [View, string][] = [["pcb", "pcb.svg"], ["pcb", "pcb.png"], ["schematic", "schematic.svg"], ["3d", "3d.png"]];
  for (const [v, as] of wanted) if (views.includes(v)) rmSync(join(outDir, `${name}.${as}`), { force: true });
  const shot3d = views.includes("3d") ? snapshot3d(cj, name, o.camera).catch((e) => `no 3d.png: ${(e as Error).message}`) : null;
  const draw = async (as: string, f: () => string | Uint8Array | Promise<string | Uint8Array>) => {
    try { drawn[as] = await f(); } catch (e) { problems.push(`no ${as}: ${(e as Error).message}`); }
  };
  if (views.includes("pcb") || views.includes("schematic")) {
    const svg = await import("circuit-to-svg");
    const elements = cj as Parameters<typeof svg.convertCircuitJsonToPcbSvg>[0];
    if (views.includes("pcb")) await draw("pcb.svg", () => svg.convertCircuitJsonToPcbSvg(elements, {}));
    if (views.includes("schematic")) await draw("schematic.svg", () => svg.convertCircuitJsonToStackedSchematicSheetsSvg(elements));
    if (typeof drawn["pcb.svg"] === "string") {
      await draw("pcb.png", async () => new (await import("@resvg/resvg-js")).Resvg(drawn["pcb.svg"] as string, { fitTo: { mode: "original" } }).render().asPng());
    }
  }
  if (shot3d) { const r = await shot3d; if (typeof r === "string") problems.push(r); else drawn["3d.png"] = r; }
  const files: Record<string, string> = {};
  for (const as of ["pcb.svg", "schematic.svg", "3d.png", "pcb.png"]) {
    const data = drawn[as];
    if (data === undefined) continue;
    files[as] = join(outDir, `${name}.${as}`);
    writeAtomic(files[as], data);
  }
  return { ok: problems.length === 0, name, files, problems };
}

/** tsci snapshot's 3D view of a Circuit JSON (models made absolute), in a private directory: the PNG, or why there is none. */
async function snapshot3d(cj: CircuitJson, name: string, camera?: string): Promise<Uint8Array | string> {
  const work = mkdtempSync(join(tmpdir(), "ink-electronics-snap-"));
  const release = registerCleanup(() => rmSync(work, { recursive: true, force: true }));
  try {
    const input = join(work, `${name}.circuit.json`);
    writeFileSync(input, JSON.stringify(cj));
    const r = await tsci(["snapshot", input, "--update", "--force-update", "--disable-parts-engine", "--3d", ...(camera ? ["--camera-preset", camera] : [])], work, undefined, undefined, undefined, work);
    const shots = join(work, "__snapshots__");
    const f = existsSync(shots) ? readdirSync(shots).find((x) => x.endsWith("-3d.snap.png")) : undefined;
    if (!f || statSync(join(shots, f)).size === 0) return `no 3d.png from tsci snapshot (exit ${r.code}): ${tail(r.stdout + r.stderr, 6)}`;
    return readFileSync(join(shots, f));
  } finally {
    release();
  }
}

export const FAB_FORMATS = ["gerbers", "bom", "cpl", "kicad", "step", "glb"] as const;

export interface ExportOptions {
  file: string;
  outDir?: string;
  formats?: string[];
  partsEngine?: boolean;
  contract?: string | Contract | null;
  /** Write the files even when DRC or the contract fails (to debug them): marked as failing. */
  allowFailing?: boolean;
  externalModels?: string[];
  root?: string | null;
  /** Told as the export goes: "checked" once the board has passed (before any file is made), "converted" once every file is made (before any is written to outDir). Awaited. */
  onStep?: (step: "checked" | "converted") => void | Promise<void>;
}

/** A line of tscircuit's export about a pick-and-place rotation it could not check against the assembler's part. */
const CPL_ROTATION = /pick-and-place rotation|incompatible_pin1_locations|pin-1 (orientation|frames)/i;

/**
 * Fab outputs, only for a board that passes: the board is built and checked first (DRC, its
 * contract when it has one, and ERC on the routed copper, with the contract's net currents), and
 * nothing is written if any fails, unless allowFailing.
 * gerbers: <name>-gerbers.zip (Gerbers and drills); bom: <name>-bom.csv; cpl: <name>-cpl.csv
 * (both from the same Gerber export); kicad: <name>-kicad.zip; step: <name>.step; glb: <name>.glb;
 * and always <name>-fab-manifest.json: the digests of the design and of each file, and these checks.
 *
 * One revision, start to end. The board is read (or compiled) once; DRC, the contract, ERC and
 * every converter run on that text, kept as a read-only file in this export's private folder,
 * and the manifest's digests are of that text, of its sources and contract as they were when it
 * was made, and of the bytes each file was written from. Nothing is read back from outDir or
 * from the board's folder to make them, so a build or an edit that lands there meanwhile cannot
 * put another revision's copper or digests among these. Before anything is written the inputs are
 * compared with what was held: if the saved build, a source or the contract has changed, the
 * export is refused and outDir is left as it was.
 */
export async function exportFab(o: ExportOptions) {
  const formats = [...new Set(o.formats?.length ? o.formats.map((f) => f.trim().toLowerCase()) : ["gerbers", "bom", "cpl"])];
  const bad = formats.filter((f) => !(FAB_FORMATS as readonly string[]).includes(f));
  if (bad.length) throw new Error(`unknown export format${bad.length > 1 ? "s" : ""} ${bad.map((f) => `"${f}"`).join(", ")}: valid formats are ${FAB_FORMATS.join(", ")}`);
  const file = resolve(o.file);
  const outDir = resolve(o.outDir ?? dirname(file));
  scope(o.root)(outDir);
  const stage = mkdtempSync(join(tmpdir(), "ink-electronics-fab-"));
  const releaseStage = registerCleanup(() => rmSync(stage, { recursive: true, force: true }));
  // The files are made from one checked build, never from a compile of their own. A .circuit.json is
  // that build. A .tsx's is the one saved (in outDir, or beside the board) while it is still what the
  // board compiles to; else a new one, saved to outDir with its .ink and summary once the export
  // goes ahead, so the board checked there is the board exported. A saved one is read here, once.
  const opts = { partsEngine: o.partsEngine, externalModels: o.externalModels, root: o.root };
  try {
    const given = file.endsWith(".json") ? readSaved(file, scope(o.root)) : savedBuild({ file, outDir, contract: o.contract, ...opts });
    const build = (contract: ExportOptions["contract"]): Promise<BuildResult> =>
      given ? runBuild({ file: given.circuit, outDir: stage, contract, ...opts }, false, given) : runBuild({ file, outDir: stage, contract, ...opts }, false, undefined, outDir);
    let r: BuildResult;
    // The contract its build was checked against cannot be found: only allowFailing writes the files.
    let lost: string | null = null;
    try {
      r = await build(o.contract);
    } catch (e) {
      if (!(e instanceof ContractNotFound)) throw e;
      if (!o.allowFailing) return { ok: false, name: boardName(file), checksPassed: false, refused: e.message, warnings: [] as string[], lints: [] as string[], drc: null, contract: null, erc: null, files: {} as Record<string, string>, problems: [] as string[], notes: [] as string[], cplRotationWarnings: [] as string[] };
      lost = e.message;
      r = await build(null);
    }
    // Remarks on the source and its schematic: listed, never `open`.
    const lint = (w: { type: string; message: string }) => isNote(w.type, w.message);
    // ERC on the exact routed copper the files are made from, with the contract's continuous net
    // currents (returns included): electrical safety, apart from DRC and from the files' integrity.
    const circuitText = given ? given.text : readFileSync(r.files.circuitJson, "utf8");
    const circuit: CircuitJson = JSON.parse(circuitText);
    const ercReport = checkBoardErc(circuit, r.name, contractErcOptions(r.contract?.spec));
    const erc = {
      ok: ercReport.errors.length === 0,
      currentsChecked: ercReport.current.currentsChecked,
      ...(ercReport.unratedRails.length ? { unratedRails: ercReport.unratedRails } : {}),
      ...(ercReport.traceMetrics.length ? { traceMetrics: ercReport.traceMetrics } : {}),
      ...(ercReport.copperMetrics.length ? { copperMetrics: ercReport.copperMetrics } : {}),
      // Each declared net budget, by whether the board has a net of that name: all must, for currentsChecked.
      ...("netCurrents" in ercReport.current ? { netCurrents: ercReport.current.netCurrents } : {}),
      errors: ercReport.errors.map((d) => (d.fix ? `${d.message} ${d.fix}` : d.message)),
      warnings: ercReport.warnings.map((d) => d.message),
      // Supply and ground pins the design marks not-connected: left open without an error, so named here.
      ...(ercReport.notConnected.length ? { notConnected: ercReport.notConnected } : {}),
    };
    const trusted = !file.endsWith(".json") || Boolean(r.built);
    const warnings = r.drc.warnings.filter(w => !lint(w)).map(w => `${w.type}: ${w.message}`);
    // An unresolved switch node may put input pulses on a DC rail. Preserve the reason with the files.
    const converterWarnings = ercReport.warnings.filter(d => d.code === "ERC_SWITCHING_PIN_UNKNOWN")
      .map(d => `${d.code}: ${d.message}${d.fix ? " " + d.fix : ""}`);
    warnings.push(...converterWarnings);
    const verification = {
      warnings,
      lints: r.drc.warnings.filter(lint).map(w => `${w.type}: ${w.message}`),
      // The build's warnings are `warnings` and `lints` above, once each.
      drc: { ok: r.drc.ok, errors: briefDrc(r.drc).errors },
      // Parts whose leads nobody held to their pads. Compare each with its datasheet before ordering.
      ...(r.drc.fitUnverified ? { fitUnverified: r.drc.fitUnverified } : {}),
      contract: r.contract ? { verdict: r.contract.verdict, file: r.contract.file, hash: r.contract.hash, ...(r.contract.from ? { recordedIn: r.contract.from } : {}), failures: checkMessages(r.contract, "fail"), ...(r.contract.unverified ? { unverified: checkMessages(r.contract, "unverified") } : {}) } : null,
      erc,
    };
    const unrouted = r.routing === false || r.drc.unrouted === true;
    const passed = r.ok && !lost && !unrouted && erc.ok;
    if ((!r.ok || unrouted || !erc.ok) && !o.allowFailing) {
      return {
        ok: false,
        name: r.name,
        checksPassed: false,
        refused: unrouted && r.ok
          ? "the board was built with routing disabled (--no-routing), so no fab files were written (allowFailing / --allow-failing writes them anyway, to debug)"
          : r.ok
            ? "the board fails electrical rule checks (erc.errors), so no fab files were written (allowFailing / --allow-failing writes them anyway, to debug)"
            : "the board fails its checks, so no fab files were written (allowFailing / --allow-failing writes them anyway, to debug)",
        ...verification,
        files: {} as Record<string, string>, problems: [] as string[], notes: [] as string[], cplRotationWarnings: [] as string[],
      };
    }
    await o.onStep?.("checked");
    // The checked text itself, where only this export looks, for every converter to read.
    const checked = join(stage, "checked", `${r.name}.circuit.json`);
    mkdirSync(dirname(checked));
    writeFileSync(checked, circuitText, { mode: 0o444 });
    const files: Record<string, string> = {};
    /** What will be written to outDir, held until every file is made and the inputs are seen unchanged. */
    const made: { key: string; dest: string; data: Uint8Array }[] = [];
    const make = (key: string, suffix: string, data: Uint8Array) => { made.push({ key, dest: out(suffix), data }); files[key] = out(suffix); };
    const problems: string[] = [];
    const notes = new Set([erc.currentsChecked
      ? `Verification covers routing, DRC, ERC (with ${r.contract?.spec.thermal?.netCurrentsA ? "the contract's" : "declared"} net currents) and any supplied mechanical contract. Circuit behavior is unchecked. Run pcb simulate with rated supplies.`
      : "Verification covers routing, DRC, ERC and any supplied mechanical contract. Electrical behavior and current limits are unchecked: declare thermal.netCurrentsA in the board contract, and run pcb simulate with rated supplies."]);
    if (!formats.includes("gerbers") && !formats.includes("bom")) warnings.push(...staleLookups(circuit));
    const headers = circuit.filter(e => e.type === "source_component" && e.ftype === "simple_pin_header" && e.are_pins_interchangeable === true);
    if (headers.length) notes.add(`tscircuit marks pins interchangeable on ${headers.map(e => e.name).join(", ")}. Verify signal assignments against numbered pads and exported copper.`);
    const rotations = new Set<string>(), confirm: string[] = [];
    // The exports run side by side; their logs are read, and their files placed, in this fixed order.
    const run = (fmt: string, dest: string) => {
      rmSync(dest, { force: true });
      if (fmt === "gerbers") return tsci([checked, dest], stage, 600_000, undefined, join(import.meta.dir, "gerbers.ts"));
      return tsci(["export", checked, "-f", fmt, "-o", dest, "--disable-parts-engine"], stage);
    };
    const done = (fmt: string, dest: string, e: Awaited<ReturnType<typeof tsci>>) => {
      for (const raw of (e.stdout + e.stderr).split("\n")) {
        const line = raw.trim();
        if (CPL_ROTATION.test(line)) rotations.add(line);
        else if (/cannot verify|unverified|warning/i.test(line)) notes.add(line);
      }
      if (!nonEmpty(dest)) { problems.push(`${fmt}: export failed (exit ${e.code}): ${tail(e.stdout + e.stderr, 8)}`); return false; }
      return true;
    };
    const out = (suffix: string) => join(outDir, `${r.name}${suffix}`);
    // One Gerber export serves gerbers, bom and cpl (the zip carries bom.csv and pick_and_place.csv).
    const zipPath = join(stage, `${r.name}-gerbers.zip`);
    const others = ([["kicad", "kicad_zip", "-kicad.zip"], ["step", "step", ".step"]] as const).filter(([f]) => formats.includes(f));
    const [gerbers, ...rest] = await Promise.all([
      formats.some((f) => f === "gerbers" || f === "bom" || f === "cpl") ? run("gerbers", zipPath) : null,
      ...others.map(([, fmt, suffix]) => run(fmt, join(stage, `export${suffix}`))),
    ]);
    if (gerbers && done("gerbers", zipPath, gerbers)) {
      const zip = readZip(readFileSync(zipPath));
      // Rows tscircuit leaves without a Comment (no part number, no value) name the part, in the zip and so in -bom.csv.
      const bom = zip.get("bom.csv");
      const filled = bom && fillBomComments(circuit, bom);
      if (filled) {
        zip.set("bom.csv", filled);
        writeFileSync(zipPath, writeZip(zip));
      }
      if (formats.includes("gerbers") || formats.includes("bom")) warnings.push(...supplierWarnings(circuit, zip.get("bom.csv")));
      // The Gerber archive carries the placement file too.
      if (formats.includes("cpl") || formats.includes("gerbers")) {
        const ask = toConfirm(circuit, trusted);
        warnings.push(...ask.warnings);
        confirm.push(...ask.parts);
      }
      if (formats.includes("cpl")) warnings.push(...cplAndParityWarnings(zip.get("pick_and_place.csv"), zip.get("bom.csv")));
      if (formats.includes("gerbers")) {
        warnings.push(...gerberStackupWarnings(circuit, zip, "archive"), ...silkWarnings(circuit, zip));
        make("gerbers", "-gerbers.zip", readFileSync(zipPath));
        files.gerberLayers = [...zip.keys()].join(", ");
      }
      for (const [f, inner, suffix] of [["bom", "bom.csv", "-bom.csv"], ["cpl", "pick_and_place.csv", "-cpl.csv"]] as const) {
        if (!formats.includes(f)) continue;
        const data = zip.get(inner);
        if (!data) { problems.push(`${f}: the Gerber export has no ${inner}`); continue; }
        make(f, suffix, data);
      }
    }
    others.forEach(([f, fmt, suffix], i) => {
      const tmp = join(stage, `export${suffix}`);
      if (done(fmt, tmp, rest[i]!)) {
        if (f === "kicad") {
          let zip: Map<string, Uint8Array>;
          try {
            zip = readZip(readFileSync(tmp));
          } catch (e) {
            problems.push(`kicad: invalid zip archive (${(e as Error).message})`);
            return;
          }
          const kProblems = kicadZipProblems(zip, circuit.some((e) => e.type === "pcb_board") ? boardOf(circuit).numLayers : 2);
          if (kProblems.length) { problems.push(...kProblems); return; }
          make(f, suffix, writeZip(stableKicad(zip, designDigest(circuitText))));
          return;
        }
        make(f, suffix, readFileSync(tmp));
      }
    });
    if (formats.includes("glb")) {
      if (given?.glb) make("glb", ".glb", given.glb);
      else if (r.files.glb) make("glb", ".glb", readFileSync(r.files.glb));
      else problems.push("glb: tscircuit could not export the 3D model (see the build's log)");
    }
    await o.onStep?.("converted");
    // What the files were made from, as it was held; and whether each is still that, before any is written.
    const sources: Digest[] = file.endsWith(".json") ? [{ file, sha256: given!.sha256 }] : (given?.built ?? r.built)!.sources;
    const inside = scope(o.root);
    const now = (path: string) => { try { if (path !== checked) inside(path); return sha256(readFileSync(path)); } catch { return null; } };
    const held: [string, string][] = [
      [checked, sha256(circuitText)],
      ...(given ? [[given.circuit, given.sha256], ...(given.summary ? [[given.summary.path, given.summary.sha256]] : [])] as [string, string][] : []),
      ...[...sources, ...(given?.companions ?? [])].map((s): [string, string] => [s.file, s.sha256]),
      ...(r.contract?.file && r.contract.fileSha256 ? [[r.contract.file, r.contract.fileSha256]] as [string, string][] : []),
    ];
    let changed = held.find(([path, digest]) => now(path) !== digest);
    // An added config, a newly shadowed import or a library change need not
    // touch any file that was in the original source list.
    const reuse = (given?.built ?? r.built)?.reuse;
    if (!changed && !r.contract && o.contract === undefined && !file.endsWith(".json")) {
      const added = join(dirname(file), "board-contract.json");
      if (existsSync(added)) changed = [added, ""];
    }
    const project = given ? given.built?.project : r.built?.project;
    if (!changed && project && projectDigest(file, o.root, given ? dirname(given.circuit) : outDir, r.name, sources) !== project) {
      changed = [file, project];
    }
    if (!changed && reuse) {
      let current;
      try { current = inputDigest(o, currentSources(file, o.root), r.contract); } catch { /* no longer readable */ }
      if (current !== reuse.inputs) changed = [file, reuse.inputs];
    }
    if (changed) {
      return {
        ok: false, name: r.name, checksPassed: false,
        refused: `${changed[0] === checked ? "the checked copy of the board" : changed[0]} changed while the board was being exported, so no fab files were written: export it again`,
        ...verification,
        files: {} as Record<string, string>, problems: [] as string[], notes: [] as string[], cplRotationWarnings: [] as string[],
      };
    }
    mkdirSync(outDir, { recursive: true });
    // Beside a NAME.ink somebody wrote there is no generated board to keep in step: nothing is saved.
    if (!given) {
      const solid = join(outDir, `${r.name}.ink`);
      inside(solid);
      if (inkIsOurs(solid)) r = saveBuild(r, outDir);
    }
    for (const { dest, data } of made) writeAtomic(dest, data);
    // A number written on the board is the part that will come: that nobody recorded a lookup of it is a remark.
    verification.lints.push(...warnings.filter((w) => TYPED.test(w)));
    warnings.splice(0, warnings.length, ...warnings.filter((w) => !TYPED.test(w)));
    const placed = new Set(circuit.filter((e) => e.type === "pcb_component" && !e.do_not_place).map((e) => e.source_component_id)), padded = new Set(circuit.filter((e) => e.type === "pcb_smtpad" || e.type === "pcb_plated_hole").map((e) => e.pcb_component_id));
    const fitted = circuit.filter((e) => e.type === "source_component" && placed.has(e.source_component_id) && !e.do_not_place && e.ftype !== "simple_test_point" && circuit.some((p) => p.type === "pcb_component" && p.source_component_id === e.source_component_id && padded.has(p.pcb_component_id)));
    // A saved board is as Ink built it, or nobody compared it.
    const parts = fitted.map((e) => ({ name: String(e.name ?? e.source_component_id), number: selectedSku(e), read: trusted && (Boolean(recordOf(e)) || (e.ink_imported === true && Boolean(selectedSku(e)) && e.ink_supplier_hash === supplierHash(e, circuit))) }));
    const open = stillOpen({ parts, estimates: r.contract?.unverified ? checkMessages(r.contract, "unverified") : [], asked: (trusted && circuit.some((e) => recordOf(e))) || (o.partsEngine === true && !file.endsWith(".json")), warnings, erc: ercReport.warnings.filter(d => d.code !== "ERC_SWITCHING_PIN_UNKNOWN").map(({ code, message, fix }) => ({ code, message: code === "ERC_CAPACITOR_POLARITY_UNKNOWN" ? message + " " + fix : message })), fitUnverified: r.drc.fitUnverified, polarityUnverified: r.polarityUnverified,
      marksNotChecked: r.marksNotChecked, notPrinted: r.notPrinted, rotations: formats.includes("cpl") ? [...rotations] : [], fab: fabOf(circuit), named: validateLanding(circuit).named ?? new Set(), unwired: unwired(circuit, fitted), leftOut: circuit.filter((e) => e.type === "source_component" && e.ftype === "simple_test_point" && placed.has(e.source_component_id) && (selectedSku(e) || e.manufacturer_part_number)).map((e) => String(e.name)), listed: r.supplierPartsNotFound.length > 0 });
    files.manifest = writeFabManifest({
      name: r.name, outDir, file, circuitText, sources, contractHash: r.contractHash, contract: r.contract, open, checksPassed: passed,
      artifacts: Object.fromEntries(made.map(({ key, dest, data }) => [key, { file: dest, sha256: sha256(data) }])),
      status: {
        drc: r.drc.ok, contract: r.contract?.verdict ?? null, routed: !unrouted, contractFound: !lost,
        erc: { ok: erc.ok, currentsChecked: erc.currentsChecked, errors: erc.errors,
          ...(converterWarnings.length ? { warnings: converterWarnings } : {}) },
        problems: problems.length, warnings: warnings.length,
      },
      stackup: {
        layers: r.board.numLayers, thicknessMm: r.board.thickness,
        ...ercReport.current.copper,
      },
      measured: ercReport.fab,
      // "USB1: cannot verify jlcpcb pick-and-place rotation ...": the part each names.
      cplRotationUnverified: [...new Set([...[...rotations].map(line => /^([^\s:]+):\s/.exec(line)?.[1] ?? line), ...confirm])].sort(),
    });
    return {
      ok: problems.length === 0, name: r.name, checksPassed: passed,
      ...(passed && !problems.length ? {} : {
        warning: passed ? "INCOMPLETE: a file could not be made; see problems" : lost
          ? `DO NOT ORDER: written with allowFailing without the contract its build was checked against (${lost})`
          : unrouted && r.ok
            ? "DO NOT ORDER: written with allowFailing although the board was built with routing disabled (--no-routing)"
            : r.ok
              ? "DO NOT ORDER: written with allowFailing although the board fails electrical rule checks (erc.errors)"
              : "DO NOT ORDER: written with allowFailing although the board fails its checks",
      }),
      // Not settled, which is not wrong: each says what would settle it.
      open, notChecked: NOT_CHECKED,
      ...verification, files, problems, notes: [...notes],
      // Rotations the assembler's part data could not confirm. Review them before SMT assembly.
      cplRotationWarnings: [...rotations],
      // Likewise: parts the BOM carries no supplier part number for, because the parts engine found none.
      ...(r.supplierPartsNotFound.length ? { supplierPartsNotFound: r.supplierPartsNotFound } : {}),
      ...(r.partsPicked.length ? { partsPicked: r.partsPicked } : {}),
      // And without --parts-engine: LEDs and diodes whose pin 1 nobody compared with the part's.
      ...(r.polarityUnverified.length ? { polarityUnverified: r.polarityUnverified } : {}),
      ...(r.marksNotChecked.length ? { marksNotChecked: r.marksNotChecked } : {}),
    };
  } finally {
    releaseStage();
  }
}

/**
 * The date on everything an export writes, so one board exported twice is one set of bytes: the
 * earliest a zip entry can carry, which writeZip gives each, and what stands where tscircuit's
 * exporters write the time they ran (gerbers.ts, stableKicad).
 */
export const EXPORT_DATE = "1980-01-01T00:00:00.000Z";

const UUID = /[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}/g;

/**
 * A KiCad archive's entries, the same bytes for the same design. tscircuit names what it draws in
 * the schematic and on the board by random UUIDs and dates the project file, so no two exports of
 * one board matched. Each id the files give something (a `(uuid ...)`, an id in the project file)
 * becomes the next of a series made from the design's digest, in every place it is written (a
 * symbol's sheet path names its sheet's), and the project's dates become EXPORT_DATE.
 */
function stableKicad(zip: Map<string, Uint8Array>, design: string): Map<string, Uint8Array> {
  const project = (name: string) => name.endsWith(".kicad_pro");
  const texts = [...zip].filter(([name]) => /\.kicad_(sch|pcb|pro)$/.test(name)).map(([name, data]) => [name, new TextDecoder().decode(data)] as const);
  const ids = new Map<string, string>();
  for (const [name, text] of texts) {
    for (const [, id] of text.matchAll(new RegExp(`${project(name) ? "" : '\\(uuid "?'}(${UUID.source})`, "g"))) {
      if (ids.has(id)) continue;
      const h = sha256(`${design} kicad ${ids.size}`);
      ids.set(id, `${h.slice(0, 8)}-${h.slice(8, 12)}-4${h.slice(13, 16)}-${"89ab"[parseInt(h[16], 16) & 3]}${h.slice(17, 20)}-${h.slice(20, 32)}`);
    }
  }
  const out = new Map(zip);
  for (const [name, text] of texts) {
    const renamed = text.replace(UUID, (id) => ids.get(id) ?? id);
    out.set(name, new TextEncoder().encode(project(name) ? renamed.replace(/("(?:created|modified)": ")[^"]*/g, `$1${EXPORT_DATE}`) : renamed));
  }
  return out;
}

/** Entries of a zip archive (stored or deflated), by name. */
export function readZip(buf: Uint8Array): Map<string, Uint8Array> {
  const dv = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  let eocd = buf.length - 22;
  while (eocd >= 0 && dv.getUint32(eocd, true) !== 0x06054b50) eocd--;
  if (eocd < 0) throw new Error("not a zip file");
  const count = dv.getUint16(eocd + 10, true);
  let p = dv.getUint32(eocd + 16, true);
  const out = new Map<string, Uint8Array>();
  for (let i = 0; i < count; i++) {
    const method = dv.getUint16(p + 10, true), size = dv.getUint32(p + 20, true);
    const nameLen = dv.getUint16(p + 28, true), extra = dv.getUint16(p + 30, true), comment = dv.getUint16(p + 32, true);
    const local = dv.getUint32(p + 42, true);
    const name = new TextDecoder().decode(buf.subarray(p + 46, p + 46 + nameLen));
    const start = local + 30 + dv.getUint16(local + 26, true) + dv.getUint16(local + 28, true);
    const raw = buf.subarray(start, start + size);
    if (!name.endsWith("/")) {
      if (method !== 0 && method !== 8) throw new Error(`unsupported zip compression method ${method} for ${name}`);
      out.set(name, method === 8 ? new Uint8Array(inflateRawSync(raw)) : raw);
    }
    p += 46 + nameLen + extra + comment;
  }
  return out;
}

/** A zip of the entries (deflated), in their order, each dated EXPORT_DATE: what readZip reads back. */
export function writeZip(entries: Map<string, Uint8Array>): Uint8Array {
  const local: Uint8Array[] = [], central: Uint8Array[] = [];
  let offset = 0;
  for (const [name, data] of entries) {
    const n = new TextEncoder().encode(name), body = deflateRawSync(data), crc = crc32(data);
    const header = (size: number, sig: number) => {
      const h = new Uint8Array(size), dv = new DataView(h.buffer);
      dv.setUint32(0, sig, true);
      return { h, dv };
    };
    const l = header(30 + n.length, 0x04034b50);
    l.dv.setUint16(4, 20, true); l.dv.setUint16(6, 0x0800, true); l.dv.setUint16(8, 8, true); l.dv.setUint16(12, 0x21, true);
    l.dv.setUint32(14, crc, true); l.dv.setUint32(18, body.length, true); l.dv.setUint32(22, data.length, true); l.dv.setUint16(26, n.length, true);
    l.h.set(n, 30);
    const c = header(46 + n.length, 0x02014b50);
    c.dv.setUint16(4, 20, true); c.dv.setUint16(6, 20, true); c.dv.setUint16(8, 0x0800, true); c.dv.setUint16(10, 8, true); c.dv.setUint16(14, 0x21, true);
    c.dv.setUint32(16, crc, true); c.dv.setUint32(20, body.length, true); c.dv.setUint32(24, data.length, true); c.dv.setUint16(28, n.length, true);
    c.dv.setUint32(42, offset, true);
    c.h.set(n, 46);
    local.push(l.h, body);
    central.push(c.h);
    offset += l.h.length + body.length;
  }
  const size = central.reduce((a, c) => a + c.length, 0);
  const end = new Uint8Array(22), dv = new DataView(end.buffer);
  dv.setUint32(0, 0x06054b50, true); dv.setUint16(8, entries.size, true); dv.setUint16(10, entries.size, true);
  dv.setUint32(12, size, true); dv.setUint32(16, offset, true);
  return Buffer.concat([...local, ...central, end]);
}
