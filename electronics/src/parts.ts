// Part search and import. The suppliers (JLCPCB/LCSC, DigiKey, Mouser, TI) are asked
// by Ink's server, under the user's Ink account (supplier-cloud.ts). The open
// libraries (the tscircuit registry, KiCad footprints, datasheet names) need no
// account and go through the vendored `tsci search`. Every source is a live web
// service: one that fails is named in sourceErrors with why, never silently empty.

import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { r6 } from "./geom.ts";
import { fpgaPackage } from "./fpga.ts";
import type { CircuitJson, El } from "./bridge.ts";
import { buildBoard, registerCleanup, scope, tsci, writeAtomic } from "./runner.ts";
import { selectedSku, supplierHash } from "./runner/supplier.ts";
import { refuseOffline, searchSuppliers, withSuppliers } from "./supplier-cloud.ts";
import { type Supplier, SUPPLIERS } from "./supplier-lookup.ts";

export const SOURCES = ["jlcpcb", "tscircuit", "kicad", "digikey", "mouser", "ti", "datasheets"] as const;
export type Source = (typeof SOURCES)[number];

/** Results per source: jlcsearch answers up to 100, the MCP schema says 50; asking more is clamped, never an HTTP 400. */
export const MAX_LIMIT = 50;

export interface PartRow {
  source: string;
  id: string; // what to import or cite: C165948, a registry package, kicad:<path>
  mpn: string | null;
  name: string | null;
  package: string | null;
  stock: number | null;
  price: number | null;
  lcsc: string | null;
  has3dModel: boolean | null; // null: the source does not say
  description?: string;
  datasheetUrl?: string;
  pinout?: string;
  raw?: unknown;
}

const alnum = (s: string) => s.toLowerCase().replace(/[^a-z0-9]/g, "");

/** Exact part number or id first, then those starting with the query, then containing it, then the rest (each kept in order). */
function rankRows(rows: PartRow[], q: string): PartRow[] {
  const n = alnum(q);
  const score = (r: PartRow) => {
    const keys = [r.mpn, r.id, r.lcsc, r.name].filter((v): v is string => !!v).map(alnum);
    if (keys.some((k) => k === n)) return 0;
    if (keys.some((k) => k.startsWith(n))) return 1;
    if (keys.some((k) => k.includes(n))) return 2;
    return 3;
  };
  return rows.map((r, i) => [r, score(r), i] as const).sort((a, b) => a[1] - b[1] || a[2] - b[2]).map(([r]) => r);
}

/** An LCSC number as `C<digits>`, whether given with its C or without. */
const lcscId = (v: unknown) => (v != null ? `C${String(v).replace(/^C/i, "")}` : null);
const short = (s: unknown, n = 90) => (typeof s === "string" && s ? (s.length > n ? `${s.slice(0, n - 1)}…` : s) : undefined);

function jlcRow(c: Record<string, any>, verbose: boolean): PartRow {
  const lcsc = lcscId(c.lcsc);
  return {
    source: "jlcpcb", id: lcsc ?? String(c.mfr ?? "?"), mpn: c.mfr ?? null, name: c.mfr ?? null, package: c.package ?? null,
    stock: typeof c.stock === "number" ? c.stock : null, price: typeof c.price === "number" ? c.price : null, lcsc,
    has3dModel: null, ...(short(c.description) ? { description: short(c.description) } : {}),
    ...(c.is_basic ? { basic: true } : {}), ...(verbose ? { raw: c } : {}),
  } as PartRow;
}

/** LCSC numbers a registry package cites ("Generated from JLCPCB part number C165948"). */
const citedLcsc = (r: PartRow) => [...(typeof (r.raw as any)?.description === "string" ? (r.raw as any).description : r.description ?? "").matchAll(/JLCPCB part number (C\d+)/gi)].map((m) => m[1].toUpperCase());

function otherRow(c: Record<string, any>, verbose: boolean): PartRow {
  const s = String(c.source ?? "?");
  const pick = (...ks: string[]) => { for (const k of ks) if (c[k] != null && c[k] !== "") return c[k]; return null; };
  if (s === "kicad") return { source: s, id: `kicad:${String(c.path).replace(/\.kicad_mod$/, "").replace(/\.pretty/, "")}`, mpn: null, name: String(c.path), package: null, stock: null, price: null, lcsc: null, has3dModel: null, ...(verbose ? { raw: c } : {}) };
  if (s === "tscircuit") return { source: s, id: String(c.name ?? "?"), mpn: null, name: c.name ?? null, package: null, stock: null, price: null, lcsc: null, has3dModel: null, ...(short(c.description) ? { description: short(c.description) } : {}), ...(verbose ? { raw: c } : {}) };
  const mpn = pick("mpn", "manufacturer_part_number", "mfr", "part_number", "chip_name", "name");
  return {
    source: s, id: String(pick("id", "digikey_part_number", "mouser_part_number", "supplier_part_number", "digikey_product_number", "mouser_product_number", "mpn", "mfr", "chip_name", "name") ?? "?"), mpn, name: pick("name", "chip_name", "mpn"),
    package: pick("package", "package_type"), stock: typeof pick("stock", "quantity_available") === "number" ? pick("stock", "quantity_available") : null,
    price: typeof pick("price", "unit_price") === "number" ? pick("price", "unit_price") : null, lcsc: lcscId(pick("lcsc")),
    ...(c.datasheet_url ? { datasheetUrl: c.datasheet_url } : {}),
    has3dModel: typeof c.has_3d_model === "boolean" ? c.has_3d_model : null,
    ...(short(pick("description")) ? { description: short(pick("description")) } : {}), ...(verbose ? { raw: c } : {}),
  };
}

// A vendor prefix defeats part-number indices. Keep package, speed and
// temperature suffixes intact, and leave unrelated free-text queries alone.
function partNumber(query: string) {
  return query.replace(/^(?:(?:AMD(?:\s*\/\s*Xilinx)?|Xilinx)\s+(?=XC7[ASZ]\d)|Efinix\s+(?=Ti?\d+F\d))/i, "");
}

export async function searchParts(o: { query: string; sources?: Source[]; limit?: number; verbose?: boolean }) {
  const query = partNumber(o.query.trim());
  if (!query) throw new Error("give a query, e.g. \"usb-c 16pin\" or \"C720477\"");
  const sources = o.sources?.length ? [...new Set(o.sources)] : (["jlcpcb", "tscircuit"] as Source[]);
  for (const s of sources) if (!SOURCES.includes(s)) throw new Error(`unknown source "${s}" (one of ${SOURCES.join(", ")})`);
  const asked = Number.isFinite(o.limit) ? Math.floor(o.limit!) : 10;
  const limit = Math.max(1, Math.min(MAX_LIMIT, asked));
  const verbose = !!o.verbose;
  refuseOffline("part search, which asks live services,");
  const sourceErrors: { source: string; message: string }[] = [];
  const failed = () => sourceErrors.some((e) => e.source === "jlcpcb");
  const rows: PartRow[] = [];
  const jobs: Promise<void>[] = [];
  let retriedAs: string | undefined;
  const suppliers = sources.filter((s): s is Supplier => (SUPPLIERS as readonly string[]).includes(s));
  if (suppliers.length) {
    jobs.push(searchSuppliers({ query, sources: suppliers, limit })
      .then((a) => {
        for (const s of suppliers) rows.push(...(a.found[s] ?? []).map((c) => (s === "jlcpcb" ? jlcRow(c, verbose) : otherRow({ ...c, source: s }, true))));
        sourceErrors.push(...a.sourceErrors);
        retriedAs = a.retriedAs;
      })
      .catch((e) => { sourceErrors.push(...suppliers.map((source) => ({ source, message: (e as Error).message }))); }));
  }
  const rest = sources.filter((s) => !(suppliers as string[]).includes(s));
  if (rest.length) {
    jobs.push(tsci(["search", ...query.split(/\s+/), "--json", ...rest.map((s) => `--${s}`)], process.cwd(), 60_000).then((r) => {
      let parsed: { results?: Record<string, any>[]; errors?: { source: string; message: string }[] };
      try {
        parsed = JSON.parse(r.stdout.slice(r.stdout.indexOf("{")));
      } catch {
        const why = (r.stderr || r.stdout).replace(/\x1b\[[0-9;]*[A-Za-z]/g, "").trim().slice(0, 400) || "no output";
        for (const s of rest) sourceErrors.push({ source: s, message: `tsci search failed (exit ${r.code}): ${why}` });
        return;
      }
      sourceErrors.push(...(parsed.errors ?? []));
      rows.push(...(parsed.results ?? []).map((c) => otherRow(c, true)));
    }));
  }
  await Promise.all(jobs);
  // A part number can still be missing from the first page under every spelling, while a
  // registry package generated from the part cites its LCSC number, which jlcsearch finds.
  if (sources.includes("jlcpcb") && !failed()) {
    const have = new Set(rows.filter((r) => r.source === "jlcpcb").map((r) => r.id));
    const cited = [...new Set(rows.filter((r) => r.source === "tscircuit").flatMap(citedLcsc))].filter((c) => !have.has(c)).slice(0, 3);
    const found = await Promise.all(cited.map((c) => searchSuppliers({ query: c, sources: ["jlcpcb"], limit: 1 }).then((a) => a.found.jlcpcb ?? [], () => [])));
    rows.push(...found.flat().map((c) => jlcRow(c, verbose)));
  }
  const results: PartRow[] = [];
  for (const s of sources) results.push(...rankRows(rows.filter((r) => r.source === s), query).slice(0, limit));
  for (const row of results) {
    const pkg = fpgaPackage(row.mpn ?? undefined);
    if (pkg) row.pinout = pkg.pinout;
  }
  const down = new Set(sourceErrors.map((e) => e.source));
  const empty = sources.filter((s) => !down.has(s) && !results.some((r) => r.source === s));
  const exact = results.some((r) => [r.mpn, r.id, r.lcsc].some((v) => v && alnum(v) === alnum(query)));
  return {
    ok: down.size < sources.length,
    query: o.query.trim(), sources, ...(query !== o.query.trim() ? { searchedAs: query } : {}),
    ...(asked !== limit ? { limitClampedTo: limit } : {}),
    ...(retriedAs ? { retriedAs: `JLCPCB found nothing for "${query}"; these are for "${retriedAs}"` } : {}),
    ...(!exact && /\d/.test(query) && !/\s/.test(query) ? { noExactMatch: results.length ? `no result has the part number ${query}: these are only similar` : `nothing found for ${query}: JLCPCB's search misses some part numbers, so try fewer characters of it or its LCSC number (C...)` } : {}),
    results: rankRows(results, query).filter((r, i, all) => all.indexOf(r) === i).map((r) => (verbose || !r.raw ? r : (({ raw, ...x }) => x)(r))),
    ...(sourceErrors.length ? { sourceErrors } : {}),
    ...(empty.length ? { noResultsFrom: empty } : {}),
  };
}

// ---------------------------------------------------------------- import

/** What `importPart` is asked for: a JLCPCB/LCSC part or a tscircuit registry package. */
export function parsePartQuery(raw: string, source?: "jlcpcb" | "tscircuit"): { source: "jlcpcb" | "tscircuit"; query: string } {
  const q = raw.trim();
  if (!q) throw new Error("give a part: an LCSC number (C165948), jlcpcb:<query>, or registry:<package>");
  const m = q.match(/^(jlcpcb|lcsc|registry|tscircuit|kicad):\s*(.+)$/i);
  if (m) {
    const kind = m[1].toLowerCase();
    if (kind === "kicad") throw new Error(`KiCad footprints are not imported: use one directly as a footprint, footprint="kicad:${m[2]}" (find them with search --sources kicad)`);
    if (kind === "registry" || kind === "tscircuit") return { source: "tscircuit", query: m[2].trim() };
    return { source: "jlcpcb", query: partNumber(m[2].trim()) };
  }
  if (source) return { source, query: source === "jlcpcb" ? partNumber(q) : q };
  if (/^C\d+$/i.test(q)) return { source: "jlcpcb", query: q.toUpperCase() };
  if (/^\d+$/.test(q)) throw new Error(`"${q}" is a bare number, not an LCSC part number: write C${q} if you mean LCSC part C${q}, or jlcpcb:${q} to search JLCPCB for it (a maker's number like Phoenix Contact 1715721 is not an LCSC number)`);
  throw new Error(`"${q}" is not an LCSC part number (C followed by digits): find one with search, or say where to look: jlcpcb:${q} or registry:${q}`);
}

/** Pin names a `tsci import`ed .tsx defines: the pinLabels keys and every label. */
function pinNames(text: string): Set<string> {
  const block = text.match(/const pinLabels = \{([\s\S]*?)\}\s*as const/)?.[1] ?? "";
  const names = new Set<string>();
  for (const m of block.matchAll(/(\w+)\s*:\s*\[([^\]]*)\]/g)) {
    names.add(m[1]);
    for (const l of m[2].matchAll(/"([^"]+)"/g)) names.add(l[1]);
  }
  return names;
}

/**
 * Repair what `tsci import` writes that does not compile: an internallyConnectedPins naming
 * pins the part does not have (seen: C2837531 4-pin tact switch, pins pin1..pin4 but
 * [["A","B"],["C","D"]]). Which pins are joined is not guessed: the prop is removed, saying so.
 */
export function fixImportedTsx(text: string): { text: string; warnings: string[] } {
  const warnings: string[] = [];
  const names = pinNames(text);
  const out = text.replace(/^([ \t]*)internallyConnectedPins=\{(\[[\s\S]*?\])\}\s*$/m, (line, indent: string, json: string) => {
    let groups: unknown;
    try { groups = JSON.parse(json); } catch { return line; }
    const bad = Array.isArray(groups) ? groups.flat().map(String).filter((p) => !names.has(p) && !names.has(p.replace(/^pin/, ""))) : [];
    if (!names.size || !bad.length) return line;
    const msg = `internallyConnectedPins=${json} names pins this part does not have (${bad.join(", ")}; it has ${[...names].filter((n) => /^pin\d+$/.test(n)).join(", ") || [...names].join(", ")}); removed, set it from the datasheet`;
    warnings.push(msg);
    return `${indent}/* ink-electronics: ${msg.replace(/\*\//g, "* /")} */`;
  });
  return { text: out, warnings };
}

/**
 * Record in an imported .tsx the lookup that wrote it: `data-ink-supplier-lookup`, the hash binding
 * its supplier number to the part record the import built (src/runner/supplier.ts). The build
 * carries it to export, which then counts the number as looked up, and says it is stale when the
 * number or the part changes. Null where the file has no props spread to put it before.
 */
export function stampLookup(text: string, hash: string): string | null {
  const unstamped = text.replace(/^[ \t]*data-ink-supplier-lookup="[^"]*"[ \t]*\n/m, "");
  // The element's own props spread on a line of its own: `{...props}`, or `{...restProps}` once `name` is taken out.
  const at = unstamped.match(/^([ \t]*)\{\.\.\.\w+\}[ \t]*$/m);
  if (!at || at.index === undefined) return null;
  return `${unstamped.slice(0, at.index)}${at[1]}data-ink-supplier-lookup="${hash}"\n${unstamped.slice(at.index)}`;
}

/** Compile the component alone on a board, offline: does it build, and how tall is it measured. `record` is shown its source_component. */
export async function smokeCheck(file: string, symbol: string, record?: (sc: El, circuit: CircuitJson) => void) {
  const dir = mkdtempSync(join(tmpdir(), "ink-electronics-smoke-"));
  const release = registerCleanup(() => rmSync(dir, { recursive: true, force: true }));
  try {
    mkdirSync(join(dir, "imports"));
    copyFileSync(file, join(dir, "imports", basename(file)));
    const board = join(dir, "smoke.tsx");
    writeFileSync(board, `import { ${symbol} } from "./imports/${basename(file).replace(/\.tsx$/, "")}"\nexport default () => (\n  <board width="80mm" height="80mm">\n    <${symbol} name="U1" pcbX={0} pcbY={0} />\n  </board>\n)\n`);
    const r = await buildBoard({
      file: board, write: false, contract: null, partsEngine: false, routing: false,
      circuit: (cj) => { const sc = cj.find((e) => e.type === "source_component" && e.name === "U1"); if (sc && record) record(sc, cj); },
    });
    const p = r.parts.find((x) => x.name === "U1");
    // Unconnected pins are expected on a board of one part (pins marked mustBeConnected included):
    // they are the board's to wire, not the component's fault. Anything else is.
    const floating = r.drc.errors.filter((e) => /not_connected|must_be_connected|trace_missing/.test(e.type));
    const errors = r.drc.errors.filter((e) => !floating.includes(e)).map((e) => `${e.type}: ${e.message}`);
    return {
      ok: !!p && errors.length === 0, errors,
      ...(floating.length ? { unconnectedPins: floating.length } : {}),
      ...(p ? {
        height: p.height, heightSource: p.heightSource, heightNote: p.heightNote,
        // The part's whole envelope: footprint and model, x by y on the board, height above it, leads below.
        box: { width: r6(p.box.x1 - p.box.x0), depth: r6(p.box.y1 - p.box.y0), height: p.height, protrusion: p.protrusion },
      } : { log: r.log }),
    };
  } catch (e) {
    return { ok: false, errors: [(e as Error).message.split("\n").slice(0, 12).join("\n")] };
  } finally {
    release();
  }
}

/**
 * Smoke-check an imported file and, where it was looked up by LCSC number (`lcsc`) and the part it
 * builds carries that number, record the lookup in the file (stampLookup). `looked`: recorded.
 */
export async function smokeAndRecord(file: string, symbol: string, lcsc: string | null) {
  let hash: string | undefined;
  const smoke = await smokeCheck(file, symbol, (sc, circuit) => {
    if (lcsc && selectedSku(sc)?.toUpperCase() === lcsc.toUpperCase()) hash = supplierHash(sc, circuit);
  });
  const stamped = smoke.ok && hash ? stampLookup(readFileSync(file, "utf8"), hash) : null;
  if (stamped) writeAtomic(file, stamped);
  return { smoke, looked: !!stamped };
}

/**
 * `tsci import`: a ready-to-use component .tsx (footprint, part numbers, the maker's 3D model).
 * A JLCPCB part is looked up through the user's Ink account; a registry package needs none.
 * It runs in a directory of its own (so concurrent imports never see each other's files), is
 * repaired where tscircuit's output would not compile, smoke-checked, then written to
 * <dir>/imports/<Name>.tsx (or outDir/<Name>.tsx).
 */
export async function importPart(o: { query: string; dir: string; outDir?: string; source?: "jlcpcb" | "tscircuit"; root?: string | null }) {
  const want = parsePartQuery(o.query, o.source);
  const dest = resolve(o.outDir ?? join(o.dir, "imports"));
  // Before any network: the destination itself, symlinks resolved (an imports/ linking out of the root).
  scope(o.root)(dest);
  refuseOffline("part import, which asks live services (parts already in imports/ and local KiCad footprints need none),");
  const work = mkdtempSync(join(tmpdir(), "ink-electronics-import-"));
  const release = registerCleanup(() => rmSync(work, { recursive: true, force: true }));
  try {
    const run = (env: Record<string, string> = {}) => tsci(["import", ...want.query.split(/\s+/), `--${want.source}`], work, 120_000, undefined, undefined, undefined, env);
    const [r, failure] = want.source === "jlcpcb" ? await withSuppliers(async ({ env, failure }) => [await run(env), failure()] as const) : [await run(), undefined];
    const plain = (r.stdout + r.stderr).replace(/\x1b\[[0-9;]*[A-Za-z]/g, "");
    const log = plain.trim().split("\n").slice(-8).join("\n");
    const made = plain.match(/Imported (\S+\.tsx)/)?.[1];
    if (r.code !== 0 || !made || !existsSync(made)) {
      const pkg = want.source === "jlcpcb" && fpgaPackage(want.query);
      return { ok: false, query: o.query, source: want.source, error: `tsci import found nothing to write (exit ${r.code})${failure ? `: ${failure}` : ""}`, log,
        ...(pkg ? { ...pkg, fix: "Search DigiKey for the ordering code. Use the manufacturer's drawing and pinout to label a verified footprint by ball for ERC." } : {}) };
    }
    const { text, warnings } = fixImportedTsx(readFileSync(made, "utf8"));
    const pkg = fpgaPackage(text.match(/manufacturerPartNumber="([^"]+)"/)?.[1]);
    const symbol = text.match(/export const (\w+)/)?.[1];
    mkdirSync(dest, { recursive: true });
    const file = join(dest, basename(made));
    scope(o.root)(file);
    const replaced = existsSync(file);
    writeAtomic(file, text);
    const { smoke, looked } = symbol
      ? await smokeAndRecord(file, symbol, want.source === "jlcpcb" ? want.query : null)
      : { smoke: { ok: false, errors: ["the imported file exports no component"] }, looked: false };
    const spec = o.outDir ? file.replace(/\.tsx$/, "") : `./imports/${basename(made, ".tsx")}`;
    return {
      ok: smoke.ok, query: o.query, source: want.source, file, ...(replaced ? { replaced: true } : {}),
      symbol, usage: symbol ? `import { ${symbol} } from "${spec}"  then  <${symbol} name="U1" pcbX={0} pcbY={0} />` : undefined,
      smoke, ...pkg, ...(looked ? { supplierLookup: want.query } : {}), ...(warnings.length ? { warnings } : {}), log,
    };
  } finally {
    release();
  }
}
