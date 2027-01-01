// Preset registry, bench lookup, color resolution, BOM metadata, and net role inference.

import { existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { scope, type Inside } from "../scope.ts";
import type { BreadboardSpec, GridEndpoint, JumperKit, TopperBomRecord, TopperSpec } from "./types.ts";

const HERE = dirname(fileURLToPath(import.meta.url));
const LIB_DIR = resolve(HERE, "../../lib");
const KITS_PATH = join(LIB_DIR, "breadboard-kits.json");
export const TOPPER_INK_LIB = join(LIB_DIR, "breadboard-topper.ink");

const NAMED_COLORS: Record<string, { hex: string; rgb: [number, number, number] }> = {
  red: { hex: "#d63031", rgb: [0.84, 0.19, 0.19] },
  orange: { hex: "#e67e22", rgb: [0.9, 0.49, 0.13] },
  yellow: { hex: "#f1c40f", rgb: [0.95, 0.77, 0.06] },
  green: { hex: "#27ae60", rgb: [0.15, 0.68, 0.38] },
  blue: { hex: "#2980b9", rgb: [0.16, 0.5, 0.73] },
  purple: { hex: "#8e44ad", rgb: [0.56, 0.27, 0.68] },
  violet: { hex: "#8e44ad", rgb: [0.56, 0.27, 0.68] },
  brown: { hex: "#8d5524", rgb: [0.55, 0.33, 0.14] },
  grey: { hex: "#95a5a6", rgb: [0.58, 0.65, 0.65] },
  gray: { hex: "#95a5a6", rgb: [0.58, 0.65, 0.65] },
  white: { hex: "#f1f2f6", rgb: [0.93, 0.94, 0.96] },
  black: { hex: "#2d3436", rgb: [0.18, 0.2, 0.21] },
  gold: { hex: "#d4af37", rgb: [0.83, 0.69, 0.22] },
  silver: { hex: "#bdc3c7", rgb: [0.74, 0.76, 0.78] },
};

function hexToRgb(hex: string): [number, number, number] {
  const clean = hex.replace(/^#/, "").trim();
  if (/^[0-9a-fA-F]{6}$/.test(clean)) {
    return [
      Math.round((parseInt(clean.slice(0, 2), 16) / 255) * 1000) / 1000,
      Math.round((parseInt(clean.slice(2, 4), 16) / 255) * 1000) / 1000,
      Math.round((parseInt(clean.slice(4, 6), 16) / 255) * 1000) / 1000,
    ];
  }
  return [0.58, 0.65, 0.65];
}

export function resolveColor(colorName?: string, hex?: string, rgb?: [number, number, number]): { color: string; hex: string; rgb: [number, number, number] } {
  const key = (colorName ?? "").trim().toLowerCase();
  const named = NAMED_COLORS[key];
  const finalHex = hex ?? named?.hex ?? "#95a5a6";
  const finalRgb = rgb ?? named?.rgb ?? hexToRgb(finalHex);
  return { color: colorName ?? "grey", hex: finalHex, rgb: finalRgb };
}

export interface PresetRegistry {
  kits: Record<string, JumperKit>;
  breadboards: Record<string, BreadboardSpec>;
}

export function loadPresetRegistry(): PresetRegistry {
  return JSON.parse(readFileSync(KITS_PATH, "utf8")) as PresetRegistry;
}

/** Where a kit or board called `bench` is looked up, and what kind of file that is. */
interface BenchSource {
  path: string;
  /** `items`: a bench file, `{"items": [...]}`. `profile`: a Shop Profile, Markdown that names a preset. */
  kind: "items" | "profile";
}

const isJson = (p: string) => p.toLowerCase().endsWith(".json");
const inkHome = () => join(process.env.HOME || process.env.USERPROFILE || homedir(), ".ink");
/** A Shop Profile's file, its id filed as `ink bench` files it: lowercase letters and digits, dashes between. */
const profileFile = (id: string) =>
  join(inkHome(), "profiles", `${id.trim().toLowerCase().replace(/[^a-z0-9\-_ ./]/g, "").replace(/[-_ ./]+/g, "-").replace(/^-|-$/g, "") || "default"}.md`);

/**
 * The files `bench` reads, first that exists and holds what is asked for: as `ink bench` finds the
 * Shop Profile (`--bench FILE`, `INK_SHOP_PROFILE`, `INK_BENCH`, the project's `.ink/shop.md`, the
 * active profile), then the legacy `~/.ink/bench.json`, which `ink bench` migrated and kept. A file
 * given by flag or environment is the only one read.
 */
export function benchSources(explicit?: string, cwd = process.cwd()): BenchSource[] {
  const one = (path: string): BenchSource[] => [{ path: resolve(path), kind: isJson(path) ? "items" : "profile" }];
  const env = (k: string) => (process.env[k]?.trim() ? process.env[k]!.trim() : undefined);
  if (explicit?.trim()) return one(explicit.trim());
  const named = env("INK_SHOP_PROFILE");
  if (named) return one(/[\\/]/.test(named) || /\.(md|json)$/i.test(named) ? named : profileFile(named));
  if (env("INK_BENCH")) return one(env("INK_BENCH")!);
  const home = inkHome();
  const out: BenchSource[] = [];
  // A project's .ink/shop.md, nearest first; ~/.ink/shop.md is no project's.
  for (let dir = resolve(cwd); ; dir = dirname(dir)) {
    const shop = join(dir, ".ink", "shop.md");
    if (dir !== dirname(home) && existsSync(shop)) { out.push({ path: shop, kind: "profile" }); break; }
    if (dirname(dir) === dir) break;
  }
  if (!out.length) {
    let active = "default";
    try { active = readFileSync(join(home, "active-profile"), "utf8").split("\n")[0].trim() || "default"; } catch { /* no active profile: default */ }
    out.push({ path: profileFile(active), kind: "profile" });
  }
  out.push({ path: join(home, "bench.json"), kind: "items" });
  return out;
}

interface BenchItemRaw {
  id: string;
  name: string;
  category: string;
  vendor?: string;
  sku?: string;
  mpn?: string;
  url?: string;
  spec?: Record<string, any>;
}

type BenchItem = BenchItemRaw & { spec: Record<string, any> };

/** A bench file's items; a file that is not there, or empty, has none. One that is not JSON says so. */
function benchItems(path: string): BenchItemRaw[] {
  if (!existsSync(path)) return [];
  const raw = readFileSync(path, "utf8").trim();
  if (!raw) return [];
  let parsed: any;
  try {
    parsed = JSON.parse(raw);
  } catch (e) {
    throw new Error(`bench file ${path} is not JSON (${(e as Error).message}); it holds {"items": [{"id", "name", "category", "spec"}]}. A Shop Profile is a .md file`);
  }
  return Array.isArray(parsed?.items) ? parsed.items : [];
}

/** The presets a Shop Profile names: each id that stands in its text as a word of its own (`metric-140`). */
function profilePresets(path: string, presets: string[]): string[] {
  if (!existsSync(path)) return [];
  const text = readFileSync(path, "utf8").toLowerCase();
  return presets.filter((id) => new RegExp(`(^|[^a-z0-9-])${id.toLowerCase().replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}($|[^a-z0-9-])`).test(text));
}

/**
 * What `ref` ("bench", or "bench:<id>") names: a bench file's item (by id, else the first `isIt`
 * accepts), or the preset a Shop Profile names. Throws, saying where it looked and what to do, when
 * there is none, or when a profile names several and `ref` does not say which.
 */
function fromBench(ref: string, what: "jumper kit" | "breadboard", presets: string[], isIt: (it: BenchItemRaw) => boolean, benchPath?: string, root?: string): { item: BenchItem; path: string } | { preset: string; path: string } {
  const inside = scope(root);
  const targetId = ref.startsWith("bench:") ? ref.slice("bench:".length).trim().toLowerCase() : null;
  const sources = benchSources(benchPath && benchPath.trim() ? inside(resolve(benchPath))! : undefined);
  for (const { path, kind } of sources) {
    if (kind === "items") {
      const found = benchItems(path).find((it) => (targetId ? String(it.id).toLowerCase() === targetId : isIt(it)));
      if (found?.spec) return { item: found as BenchItem, path };
      continue;
    }
    const named = profilePresets(path, presets);
    const picked = targetId ? named.filter((id) => id.toLowerCase() === targetId) : named;
    if (picked.length > 1) throw new Error(`the Shop Profile (${path}) names ${picked.length} ${what}s (${picked.join(", ")}); say which with ${what === "jumper kit" ? "--kit" : "--breadboard"} NAME`);
    if (picked.length === 1) return { preset: picked[0], path };
  }
  const flag = what === "jumper kit" ? "--kit" : "--breadboard";
  const example = what === "jumper kit" ? `Breadboard jumper kit: ${presets[0]}` : `Breadboard: ${presets[0]}`;
  throw new Error(
    `no ${what} found for "${ref}"${targetId ? ` (id "${targetId}")` : ""}; looked in ${sources.map((x) => x.path).join(", ")}. `
    + `Give ${flag} PRESET (${presets.join(", ")}) or ${flag} FILE.json, or save one for every topper: name a preset in the Shop Profile `
    + `(ink bench remember "${example}"), or keep your own in a bench file (--bench FILE.json or INK_BENCH): `
    + `{"items": [{"id", "name", "category": "${what === "jumper kit" ? "wiring" : "breadboard"}", "spec"}]}`,
  );
}

/** True for a spec value that is a preset name, a path, or an inline object. */
const isRef = (v: unknown) => typeof v === "string" || (!!v && typeof v === "object" && !Array.isArray(v));

/** The JSON file `ref` names (it looks like a path, or is an existing file), or undefined. */
function fromFile<T>(ref: string, inside: Inside, root?: string): { value: T; source: string } | undefined {
  const abs = resolve(ref);
  if (!/[\\/]/.test(ref) && !ref.endsWith(".json") && !existsSync(abs)) return undefined;
  const p = root ? inside(abs)! : ref;
  return existsSync(p) ? { value: JSON.parse(readFileSync(p, "utf8")) as T, source: `file:${p}` } : undefined;
}

export function resolveKit(
  input: TopperSpec["kit"],
  override: string | undefined,
  registry: PresetRegistry,
  benchPath?: string,
  root?: string,
): { kit: JumperKit; source: string } {
  const inside = scope(root);
  const effective = override ?? input;
  const presets = Object.keys(registry.kits);
  if (!isRef(effective)) throw new Error(`missing or invalid jumper kit (presets: ${presets.join(", ")}, or "bench")`);
  if (typeof effective === "string") {
    if (effective === "bench" || effective.startsWith("bench:")) {
      const hit = fromBench(effective, "jumper kit", presets, (it) =>
        it.spec?.kind === "jumper_kit" ||
        (it.category === "wiring" && (Array.isArray(it.spec?.lengths_mm) || it.spec?.kind === "continuous" || it.spec?.continuous === true)), benchPath, root);
      if ("preset" in hit) return { kit: structuredClone(registry.kits[hit.preset]), source: `shop-profile:${hit.preset}` };
      const found = hit.item;
      const sp = found.spec;
      const lengthsRaw: any[] = Array.isArray(sp.lengths_mm) ? sp.lengths_mm : Array.isArray(sp.lengths) ? sp.lengths : [];
      const continuous = sp.kind === "continuous" || sp.continuous === true || lengthsRaw.length === 0;
      const colorMap: Record<string, string> = sp.colors && typeof sp.colors === "object" ? sp.colors : {};
      const kit: JumperKit = {
        id: found.id,
        name: found.name,
        kind: continuous ? "continuous" : "discrete",
        vendor: found.vendor,
        sku: found.sku,
        mpn: found.mpn,
        url: found.url,
        wire_diameter_mm: Number(sp.wire_diameter_mm ?? 1.3),
        conductor_diameter_mm: Number(sp.conductor_diameter_mm ?? 0.5),
        leg_length_mm: Number(sp.leg_length_mm ?? 6.0),
        min_bend_radius_mm: Number(sp.min_bend_radius_mm ?? 2.5),
        length_tolerance_mm: Number(sp.length_tolerance_mm ?? 0.6),
        min_length_mm: sp.min_length_mm !== undefined ? Number(sp.min_length_mm) : 4.0,
        max_length_mm: sp.max_length_mm !== undefined ? Number(sp.max_length_mm) : 200.0,
        lengths: continuous
          ? undefined
          : lengthsRaw.map((e) => {
              if (typeof e === "number") {
                const mapped = colorMap[String(e)] ?? colorMap[e.toFixed(2)] ?? "grey";
                return { length_mm: e, ...resolveColor(mapped) };
              }
              const c = resolveColor(e.color, e.hex, e.rgb);
              return { length_mm: Number(e.length_mm ?? e.mm), color: c.color, hex: c.hex, rgb: c.rgb };
            }),
        role_colors: sp.role_colors ?? registry.kits["spool-22awg"].role_colors,
      };
      return { kit, source: `bench:${found.id}` };
    }
    if (registry.kits[effective]) {
      return { kit: structuredClone(registry.kits[effective]), source: `preset:${effective}` };
    }
    const file = fromFile<JumperKit>(effective, inside, root);
    if (file) return { kit: file.value, source: file.source };
    throw new Error(`unknown jumper kit "${effective}" (presets: ${presets.join(", ")}, or "bench")`);
  }
  const base = effective.preset ? structuredClone(registry.kits[effective.preset]) : undefined;
  if (effective.preset && !base) throw new Error(`unknown kit preset "${effective.preset}"`);
  const merged = { ...(base ?? {}), ...effective } as JumperKit;
  if (!merged.id) merged.id = "custom-kit";
  if (!merged.name) merged.name = merged.id;
  if (!merged.kind) merged.kind = merged.lengths?.length ? "discrete" : "continuous";
  if (!merged.wire_diameter_mm) merged.wire_diameter_mm = 1.3;
  if (!merged.conductor_diameter_mm) merged.conductor_diameter_mm = 0.5;
  if (!merged.leg_length_mm) merged.leg_length_mm = 6.0;
  if (!merged.min_bend_radius_mm) merged.min_bend_radius_mm = 2.5;
  return { kit: merged, source: effective.preset ? `custom(${effective.preset})` : "inline" };
}

export function resolveBreadboard(
  input: TopperSpec["breadboard"],
  override: string | undefined,
  registry: PresetRegistry,
  benchPath?: string,
  root?: string,
): { board: BreadboardSpec; source: string } {
  const inside = scope(root);
  const effective = override ?? input;
  const presets = Object.keys(registry.breadboards);
  if (!isRef(effective)) throw new Error(`missing or invalid breadboard (presets: ${presets.join(", ")}, or "bench")`);
  if (typeof effective === "string") {
    if (effective === "bench" || effective.startsWith("bench:")) {
      const hit = fromBench(effective, "breadboard", presets, (it) => it.spec?.kind === "breadboard" || it.category === "breadboard", benchPath, root);
      if ("preset" in hit) return { board: structuredClone(registry.breadboards[hit.preset]), source: `shop-profile:${hit.preset}` };
      const found = hit.item;
      const sp = found.spec;
      const presetKey = typeof sp.preset === "string" && registry.breadboards[sp.preset] ? sp.preset : "half-400-dfrobot";
      const base = structuredClone(registry.breadboards[presetKey]);
      const board: BreadboardSpec = {
        ...base,
        ...sp,
        id: found.id,
        name: found.name,
        vendor: found.vendor,
        sku: found.sku,
        mpn: found.mpn,
        url: found.url,
        rail_polarity: { ...base.rail_polarity, ...(sp.rail_polarity ?? {}) },
      };
      return { board, source: `bench:${found.id}` };
    }
    if (registry.breadboards[effective]) {
      return { board: structuredClone(registry.breadboards[effective]), source: `preset:${effective}` };
    }
    const file = fromFile<BreadboardSpec>(effective, inside, root);
    if (file) return { board: file.value, source: file.source };
    throw new Error(`unknown breadboard "${effective}" (presets: ${presets.join(", ")}, or "bench")`);
  }
  const baseKey = effective.preset ?? "half-400-dfrobot";
  const base = registry.breadboards[baseKey];
  if (!base) throw new Error(`unknown breadboard preset "${baseKey}"`);
  const baseCopy = structuredClone(base);
  if (!effective.preset) {
    delete baseCopy.vendor;
    delete baseCopy.sku;
    delete baseCopy.mpn;
    delete baseCopy.url;
  }
  const merged: BreadboardSpec = {
    ...baseCopy,
    ...effective,
    rail_polarity: { ...base.rail_polarity, ...(effective.rail_polarity ?? {}) },
  };
  return { board: merged, source: effective.preset ? `custom(${effective.preset})` : "inline" };
}

export function inferRole(net: string): string {
  const n = net.toLowerCase();
  if (n.includes("gnd") || n.includes("vss")) return "gnd";
  if (n.includes("3v3") || n.includes("3.3")) return "v3v3";
  if (n.includes("12v") || n.includes("5v") || n.includes("vm") || n.includes("vcc") || n.includes("vin") || n.includes("vdd")) return "power";
  if (n.includes("uart") || n.includes("rx") || n.includes("tx") || n.includes("pdn") || n.includes("sda")) return "uart";
  if (n.includes("clk") || n.includes("scl") || n.includes("step") || n.includes("pwm")) return "clock";
  return "signal";
}

export function buildBomRecord(input: {
  name: string;
  family: string;
  vendor?: string;
  sku?: string;
  mpn?: string;
  url?: string;
}): TopperBomRecord {
  const rec: TopperBomRecord = { name: input.name, family: input.family, cots: true };
  if (input.vendor) {
    rec.manufacturer = input.vendor;
    const offer: { supplier: string; number?: string; url?: string } = { supplier: input.vendor };
    if (input.sku) offer.number = input.sku;
    if (input.url) offer.url = input.url;
    rec.suppliers = [offer];
  }
  if (input.mpn) rec.mpn = input.mpn;
  if (input.url) rec.url = input.url;
  return rec;
}

export const slug = (s: string): string => s.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "item";
export const formatEp = (ep: GridEndpoint): string => (ep.rail ? `${ep.rail}@c${ep.col}` : `c${ep.col}:${ep.row}`);
