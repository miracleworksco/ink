// Board pin metadata for the pin-safety linter: which pins are wired to flash
// or PSRAM, input-only, boot-strapping, shared with the USB console, and how
// much current a pin or chip package may carry. Read from the catalog's
// mcu-metadata.json files when they exist (via INK_PATH or a sibling catalog/),
// non-destructively enriched with datasheet-verified built-in profiles
// (src/boards/) for missing limits, aliases, errata, and non-header reserved
// silicon pins, and falling back to BUILTIN_BOARDS for boards not in the files.

import { existsSync, readFileSync, statSync } from "node:fs";
import { delimiter, join, resolve } from "node:path";
import { BUILTIN_BOARDS, type BoardCatalog, type BoardMeta, type GpioBankLimit, type PinCapability, type PinFlag, type PinMeta } from "./boards/index.ts";

export { BUILTIN_BOARDS, type BoardCatalog, type BoardMeta, type GpioBankLimit, type PinCapability, type PinFlag, type PinMeta };

export const INK_ROOT = resolve(import.meta.dir, "..", "..", "..");

function defaultCatalogPaths(): string[] {
  const roots = [
    ...(process.env.INK_PATH ?? "").split(delimiter).filter(Boolean),
    join(INK_ROOT, "catalog"),
  ];
  return [...new Set(roots)].flatMap((root) => ["board", "sbc"].map((kind) => join(root, "parts", kind, "mcu-metadata.json")));
}

interface PinLookup {
  byName: Map<string, PinMeta>;
  byGpio: Map<number, PinMeta>;
}

const PIN_INDEX_CACHE = new WeakMap<BoardMeta, PinLookup>();

function getPinIndex(board: BoardMeta): PinLookup {
  let idx = PIN_INDEX_CACHE.get(board);
  if (!idx) {
    const byName = new Map<string, PinMeta>();
    const byGpio = new Map<number, PinMeta>();
    for (const p of board.pins) {
      const nk = p.name.toUpperCase();
      if (!byName.has(nk)) byName.set(nk, p);
      if (p.aliases) {
        for (const a of p.aliases) {
          const ak = a.toUpperCase();
          if (!byName.has(ak)) byName.set(ak, p);
        }
      }
      if (p.gpio !== undefined && !byGpio.has(p.gpio)) byGpio.set(p.gpio, p);
    }
    idx = { byName, byGpio };
    PIN_INDEX_CACHE.set(board, idx);
  }
  return idx;
}

/** Find a pin on a board by name or alias (case-insensitive), else by GPIO number. */
export function findPin(board: BoardMeta, mcuPin: string, gpioNumber?: number): PinMeta | undefined {
  const idx = getPinIndex(board);
  const k = mcuPin.trim().toUpperCase();
  const byName = idx.byName.get(k);
  if (byName) return byName;
  if (gpioNumber !== undefined) return idx.byGpio.get(gpioNumber);
  return undefined;
}

// ---------------------------------------------------------------------------
// Loading mcu-metadata.json (tolerant of the shapes a catalog might use)

const asArray = (v: unknown): string[] => (Array.isArray(v) ? v.map(String) : typeof v === "string" ? [v] : []);
const num = (v: unknown): number | undefined => (typeof v === "number" && Number.isFinite(v) ? v : undefined);

function normalizePin(raw: any, key?: string): PinMeta | undefined {
  if (!raw || typeof raw !== "object") return undefined;
  const name = String(raw.name ?? raw.pin ?? key ?? "");
  if (!name) return undefined;
  const gotchaFlags: string[] = [];
  const gotchaNotes: string[] = [];
  if (Array.isArray(raw.gotchas)) {
    for (const g of raw.gotchas) {
      if (typeof g === "string") gotchaFlags.push(g);
      else if (g && typeof g === "object" && typeof g.code === "string") {
        gotchaFlags.push(g.code);
        if (typeof g.summary === "string" && g.summary) gotchaNotes.push(g.summary);
      }
    }
  }
  const p: PinMeta = {
    name,
    capabilities: [...asArray(raw.capabilities), ...asArray(raw.functions)].map((s) => s.toLowerCase()),
    flags: [...asArray(raw.flags), ...asArray(raw.constraints), ...asArray(raw.warnings), ...asArray(raw.reserved), ...gotchaFlags].map((s) => s.toLowerCase()),
  };
  const gpio = num(raw.gpio) ?? num(raw.gpioNumber) ?? num(raw.gpio_number);
  if (gpio !== undefined) p.gpio = gpio;
  const aliases = [...asArray(raw.aliases), ...asArray(raw.labels)];
  if (typeof raw.headerPin === "string" && raw.headerPin) { p.headerPin = raw.headerPin; aliases.push(raw.headerPin); }
  if (typeof raw.signal === "string" && raw.signal) aliases.push(raw.signal);
  const gpioMatch = name.match(/^GPIO(\d+)$/i);
  if (gpioMatch) aliases.push(`IO${gpioMatch[1]}`);
  const uniqAliases = [...new Set(aliases.filter((a) => a.toUpperCase() !== name.toUpperCase()))];
  if (uniqAliases.length) p.aliases = uniqAliases;
  const maxMa = num(raw.maxCurrentMa) ?? num(raw.max_current_ma);
  if (maxMa !== undefined) p.maxCurrentMa = maxMa;
  const maxSinkMa = num(raw.maxSinkCurrentMa) ?? num(raw.max_sink_current_ma);
  if (maxSinkMa !== undefined) p.maxSinkCurrentMa = maxSinkMa;
  const maxSourceMa = num(raw.maxSourceCurrentMa) ?? num(raw.max_source_current_ma);
  if (maxSourceMa !== undefined) p.maxSourceCurrentMa = maxSourceMa;
  if (typeof raw.fiveVoltTolerant === "boolean") p.fiveVoltTolerant = raw.fiveVoltTolerant;
  else if (typeof raw.five_volt_tolerant === "boolean") p.fiveVoltTolerant = raw.five_volt_tolerant;
  if (raw.inputOnly === true || raw.input_only === true) p.flags.push("input-only");
  if (typeof raw.notes === "string" && raw.notes) p.notes = raw.notes;
  else if (gotchaNotes.length) p.notes = gotchaNotes.join("; ");
  if (!p.capabilities.length) p.capabilities = p.flags.includes("input-only") ? ["input"] : ["input", "output"];
  p.flags = [...new Set(p.flags)];
  return p;
}

function normalizeBoard(raw: any, key: string | undefined, source: string): BoardMeta | undefined {
  if (!raw || typeof raw !== "object") return undefined;
  const boardId = String(raw.boardId ?? raw.board_id ?? raw.id ?? key ?? "");
  const logic = num(raw.logicVoltageV) ?? num(raw.logic_voltage_v) ?? num(raw.logicVoltage);
  if (!boardId || logic === undefined) return undefined;
  const rawPins = raw.pins ?? raw.gpio ?? raw.gpios ?? [];
  const pins = (Array.isArray(rawPins) ? rawPins.map((p) => normalizePin(p)) : Object.entries(rawPins).map(([k, v]) => normalizePin(v, k))).filter((p): p is PinMeta => !!p);
  const b: BoardMeta = {
    boardId,
    aliases: asArray(raw.aliases),
    mcu: String(raw.mcu ?? raw.chip ?? ""),
    logicVoltageV: logic,
    fiveVoltTolerant: raw.fiveVoltTolerant === true || raw.five_volt_tolerant === true,
    pins,
    source,
  };
  const max = num(raw.maxPinCurrentMa) ?? num(raw.max_pin_current_ma);
  const rec = num(raw.recommendedPinCurrentMa) ?? num(raw.recommended_pin_current_ma);
  const sink = num(raw.maxSinkCurrentMa) ?? num(raw.max_sink_current_ma);
  const src = num(raw.maxSourceCurrentMa) ?? num(raw.max_source_current_ma);
  const total = num(raw.maxTotalCurrentMa) ?? num(raw.max_total_current_ma);
  const onboard3v3 = num(raw.onboard3v3BudgetMa) ?? num(raw.onboard_3v3_budget_ma);
  if (max !== undefined) b.maxPinCurrentMa = max;
  if (rec !== undefined) b.recommendedPinCurrentMa = rec;
  if (sink !== undefined) b.maxSinkCurrentMa = sink;
  if (src !== undefined) b.maxSourceCurrentMa = src;
  if (total !== undefined) b.maxTotalCurrentMa = total;
  if (onboard3v3 !== undefined) b.onboard3v3BudgetMa = onboard3v3;
  if (Array.isArray(raw.gpioBanks ?? raw.gpio_banks)) {
    const banks: GpioBankLimit[] = [];
    for (const gb of (raw.gpioBanks ?? raw.gpio_banks)) {
      if (!gb || typeof gb !== "object") continue;
      const bankMax = num(gb.maxCurrentMa) ?? num(gb.max_current_ma);
      if (typeof gb.name !== "string" || !gb.name || bankMax === undefined) continue;
      const bank: GpioBankLimit = { name: gb.name, maxCurrentMa: bankMax };
      if (Array.isArray(gb.pins)) bank.pins = gb.pins.map(String);
      const range = gb.gpioRange ?? gb.gpio_range;
      if (Array.isArray(range) && range.length === 2 && Number.isFinite(range[0]) && Number.isFinite(range[1])) {
        bank.gpioRange = [Number(range[0]), Number(range[1])];
      }
      banks.push(bank);
    }
    if (banks.length) b.gpioBanks = banks;
  }
  return b;
}

/** Parse one mcu-metadata.json: { boards: [...] }, [...], or { "<boardId>": {...} }. */
export function parseCatalogMetadata(raw: unknown, source = "inline"): BoardMeta[] {
  if (Array.isArray(raw)) return raw.map((b) => normalizeBoard(b, undefined, source)).filter((b): b is BoardMeta => !!b);
  if (raw && typeof raw === "object") {
    const o = raw as Record<string, unknown>;
    if (Array.isArray(o.boards)) return parseCatalogMetadata(o.boards, source);
    if (o.boards && typeof o.boards === "object") return Object.entries(o.boards).map(([k, v]) => normalizeBoard(v, k, source)).filter((b): b is BoardMeta => !!b);
    const single = normalizeBoard(o, undefined, source);
    if (single && (o.pins || o.gpio)) return [single];
    return Object.entries(o).map(([k, v]) => normalizeBoard(v, k, source)).filter((b): b is BoardMeta => !!b);
  }
  return [];
}

const ENRICHABLE_ERRATA_FLAGS = new Set(["pulldown-errata", "no-current-source"]);
const RESERVED_SILICON_FLAGS = new Set(["flash-reserved", "psram-reserved", "onboard-shared"]);

function dedupCaseInsensitive(values: string[], exclude?: string): string[] {
  const seen = new Set<string>();
  if (exclude) seen.add(exclude.toUpperCase());
  const out: string[] = [];
  for (const v of values) {
    const k = v.toUpperCase();
    if (!seen.has(k)) {
      seen.add(k);
      out.push(v);
    }
  }
  return out;
}

/**
 * Non-destructively enrich a catalog board with datasheet-verified facts from a
 * matching built-in profile. Catalog values always take precedence when present;
 * only missing limits, missing aliases, silicon errata flags, and non-header
 * reserved silicon pins (e.g. ESP32-S3 GPIO26-34 flash/PSRAM, Teensy 4.1 D42-54
 * microSD/QSPI) are filled in.
 */
function enrichCatalogBoard(cat: BoardMeta, builtin: BoardMeta): BoardMeta {
  const builtinByName = new Map<string, PinMeta>();
  const builtinByGpio = new Map<number, PinMeta>();
  for (const bp of builtin.pins) {
    builtinByName.set(bp.name.toUpperCase(), bp);
    if (bp.gpio !== undefined && !builtinByGpio.has(bp.gpio)) builtinByGpio.set(bp.gpio, bp);
  }

  const presentNames = new Set<string>();
  const presentGpios = new Set<number>();
  const enrichedPins: PinMeta[] = cat.pins.map((cp) => {
    presentNames.add(cp.name.toUpperCase());
    if (cp.gpio !== undefined) presentGpios.add(cp.gpio);
    const bp = builtinByName.get(cp.name.toUpperCase()) ?? (cp.gpio !== undefined ? builtinByGpio.get(cp.gpio) : undefined);
    if (!bp) return cp;
    const mergedAliases = dedupCaseInsensitive([...(cp.aliases ?? []), ...(bp.aliases ?? [])], cp.name);
    const extraFlags = bp.flags.filter((f) => ENRICHABLE_ERRATA_FLAGS.has(f) && !cp.flags.includes(f));
    const next: PinMeta = {
      ...cp,
      ...(mergedAliases.length ? { aliases: mergedAliases } : {}),
      ...(extraFlags.length ? { flags: [...cp.flags, ...extraFlags] } : {}),
    };
    if (next.maxSinkCurrentMa === undefined && bp.maxSinkCurrentMa !== undefined) next.maxSinkCurrentMa = bp.maxSinkCurrentMa;
    if (next.maxSourceCurrentMa === undefined && bp.maxSourceCurrentMa !== undefined) next.maxSourceCurrentMa = bp.maxSourceCurrentMa;
    if (next.fiveVoltTolerant === undefined && bp.fiveVoltTolerant !== undefined) next.fiveVoltTolerant = bp.fiveVoltTolerant;
    return next;
  });

  // Add non-header reserved silicon pins missing from full catalog boards (not tiny test fixtures).
  if (cat.pins.length >= 10) {
    for (const bp of builtin.pins) {
      if (bp.headerPin) continue;
      if (!bp.flags.some((f) => RESERVED_SILICON_FLAGS.has(f))) continue;
      if (presentNames.has(bp.name.toUpperCase()) || (bp.gpio !== undefined && presentGpios.has(bp.gpio))) continue;
      enrichedPins.push({ ...bp, capabilities: [...bp.capabilities], flags: [...bp.flags], ...(bp.aliases ? { aliases: [...bp.aliases] } : {}) });
    }
  }

  const mergedBoard: BoardMeta = {
    ...cat,
    aliases: dedupCaseInsensitive([...cat.aliases, ...builtin.aliases], cat.boardId),
    pins: enrichedPins,
  };
  if (mergedBoard.maxPinCurrentMa === undefined && builtin.maxPinCurrentMa !== undefined) mergedBoard.maxPinCurrentMa = builtin.maxPinCurrentMa;
  if (mergedBoard.recommendedPinCurrentMa === undefined && builtin.recommendedPinCurrentMa !== undefined) mergedBoard.recommendedPinCurrentMa = builtin.recommendedPinCurrentMa;
  if (mergedBoard.maxSinkCurrentMa === undefined && builtin.maxSinkCurrentMa !== undefined) mergedBoard.maxSinkCurrentMa = builtin.maxSinkCurrentMa;
  if (mergedBoard.maxSourceCurrentMa === undefined && builtin.maxSourceCurrentMa !== undefined) mergedBoard.maxSourceCurrentMa = builtin.maxSourceCurrentMa;
  if (mergedBoard.maxTotalCurrentMa === undefined && builtin.maxTotalCurrentMa !== undefined) mergedBoard.maxTotalCurrentMa = builtin.maxTotalCurrentMa;
  if (mergedBoard.onboard3v3BudgetMa === undefined && builtin.onboard3v3BudgetMa !== undefined) mergedBoard.onboard3v3BudgetMa = builtin.onboard3v3BudgetMa;
  if (mergedBoard.gpioBanks === undefined && builtin.gpioBanks !== undefined) {
    mergedBoard.gpioBanks = builtin.gpioBanks.map((gb) => ({
      ...gb,
      ...(gb.pins ? { pins: [...gb.pins] } : {}),
      ...(gb.gpioRange ? { gpioRange: [...gb.gpioRange] as [number, number] } : {}),
    }));
  }
  return mergedBoard;
}

function makeCatalog(boards: BoardMeta[]): BoardCatalog {
  const exactMap = new Map<string, BoardMeta>();
  const lowerMap = new Map<string, BoardMeta>();
  for (const b of boards) {
    if (!exactMap.has(b.boardId)) exactMap.set(b.boardId, b);
    const lk = b.boardId.toLowerCase();
    if (!lowerMap.has(lk)) lowerMap.set(lk, b);
    for (const a of b.aliases) {
      const ak = a.toLowerCase();
      if (!lowerMap.has(ak)) lowerMap.set(ak, b);
    }
  }
  return {
    boards,
    resolve(idOrAlias: string) {
      const exact = exactMap.get(idOrAlias);
      if (exact) return exact;
      return lowerMap.get(idOrAlias.trim().toLowerCase());
    },
  };
}

export interface CatalogOptions {
  /** mcu-metadata.json files to read (default: the catalog's, where they exist). */
  paths?: string[];
  /** Add the built-in boards the files do not cover (default true). */
  builtin?: boolean;
}

let cachedDefaultCatalog: { sig: string; catalog: BoardCatalog } | undefined;

function defaultCatalogSignature(paths: string[]): string {
  return paths.map((p) => {
    try {
      const st = statSync(p);
      return `${p}:${st.mtimeMs}:${st.size}`;
    } catch {
      return `${p}:missing`;
    }
  }).join("|");
}

/** The board catalog: metadata files first (enriched with built-in datasheet rules), then built-in boards they do not cover. */
export function loadBoardCatalog(opts: CatalogOptions = {}): BoardCatalog {
  const isDefault = opts.paths === undefined && opts.builtin !== false;
  if (isDefault) {
    const paths = defaultCatalogPaths();
    const sig = defaultCatalogSignature(paths);
    if (cachedDefaultCatalog && cachedDefaultCatalog.sig === sig) {
      return cachedDefaultCatalog.catalog;
    }
    const catalog = loadBoardCatalogUncached(paths, true);
    cachedDefaultCatalog = { sig, catalog };
    return catalog;
  }
  return loadBoardCatalogUncached(opts.paths ?? defaultCatalogPaths(), opts.builtin !== false);
}

function loadBoardCatalogUncached(paths: string[], includeBuiltin: boolean): BoardCatalog {
  const builtinById = new Map(BUILTIN_BOARDS.map((b) => [b.boardId, b]));
  const boards: BoardMeta[] = [];
  const seenIds = new Set<string>();
  for (const path of paths) {
    if (!existsSync(path)) continue;
    let raw: unknown;
    try {
      raw = JSON.parse(readFileSync(path, "utf8"));
    } catch (e) {
      throw new Error(`${path}: not valid JSON (${(e as Error).message})`);
    }
    for (const b of parseCatalogMetadata(raw, path)) {
      if (!seenIds.has(b.boardId)) {
        seenIds.add(b.boardId);
        const builtinMatch = includeBuiltin ? builtinById.get(b.boardId) : undefined;
        boards.push(builtinMatch ? enrichCatalogBoard(b, builtinMatch) : b);
      }
    }
  }
  if (includeBuiltin) {
    for (const b of BUILTIN_BOARDS) {
      if (!seenIds.has(b.boardId)) {
        seenIds.add(b.boardId);
        boards.push(b);
      }
    }
  }
  return makeCatalog(boards);
}
