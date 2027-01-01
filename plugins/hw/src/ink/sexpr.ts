// S-expression parser, unit conversions, module/import resolution, and numeric expression evaluator for .ink files.

import { readFileSync, statSync } from "node:fs";
import { dirname, isAbsolute, resolve } from "node:path";
import type { Inside } from "@electronics/scope.ts";

export type SExpr =
  | { t: "list"; items: SExpr[] }
  | { t: "sym"; v: string }
  | { t: "str"; v: string }
  | { t: "num"; v: number; unit: string };

const NUM = /^([+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?)([A-Za-z%°Ω*/^.][A-Za-z0-9%°Ω*/^.]*)?$/;

/** Parse .ink source into S-expressions (`;` comments, strings, numbers with unit suffixes). */
export function parseSexprs(src: string, spans?: Map<SExpr, [number, number]>): SExpr[] {
  let i = 0;
  const n = src.length;
  const loc = (pos: number): string => {
    let line = 1, col = 1;
    for (let k = 0; k < pos && k < n; k++) {
      if (src[k] === "\n") { line++; col = 1; } else col++;
    }
    return `line ${line}:${col}`;
  };
  const skip = () => {
    while (i < n) {
      const ch = src[i];
      if (ch === ";") { while (i < n && src[i] !== "\n") i++; }
      else if (/\s/.test(ch)) i++;
      else break;
    }
  };
  const read = (): SExpr => {
    skip();
    if (i >= n) throw new Error("unexpected end of .ink source");
    const ch = src[i];
    if (ch === "(" || ch === "[") {
      const openAt = i, close = ch === "(" ? ")" : "]";
      i++;
      const items: SExpr[] = [];
      for (;;) {
        skip();
        if (i >= n) throw new Error(`unclosed ${ch} opened at ${loc(openAt)} in .ink source`);
        if (src[i] === close) { i++; break; }
        if (src[i] === ")" || src[i] === "]") throw new Error(`mismatched ${src[i]} at ${loc(i)} (offset ${i})`);
        items.push(read());
      }
      const list: SExpr = { t: "list", items };
      spans?.set(list, [openAt, i]);
      return list;
    }
    if (ch === ")" || ch === "]") throw new Error(`unexpected ${ch} at ${loc(i)} (offset ${i})`);
    if (ch === '"') {
      const openAt = i;
      i++;
      let s = "";
      while (i < n && src[i] !== '"') {
        if (src[i] === "\\" && i + 1 < n) { const e = src[i + 1]; s += e === "n" ? "\n" : e === "t" ? "\t" : e; i += 2; }
        else s += src[i++];
      }
      if (i >= n) throw new Error(`unterminated string opened at ${loc(openAt)} in .ink source`);
      i++;
      return { t: "str", v: s };
    }
    if (ch === "'") { i++; return read(); }
    let tok = "";
    while (i < n && !/[\s()[\];"]/.test(src[i])) tok += src[i++];
    const m = tok.match(NUM);
    return m ? { t: "num", v: Number(m[1]), unit: m[2] ?? "" } : { t: "sym", v: tok };
  };
  const out: SExpr[] = [];
  for (;;) {
    skip();
    if (i >= n) break;
    out.push(read());
  }
  return out;
}

export const head = (e: SExpr) => (e.t === "list" && e.items[0]?.t === "sym" ? e.items[0].v : undefined);
export const atomText = (e: SExpr | undefined) => (e?.t === "sym" || e?.t === "str" ? e.v : e?.t === "num" ? `${e.v}${e.unit}` : undefined);

export type Quantity = "length" | "angle" | "torque" | "current" | "voltage" | "power" | "resistance" | "frequency" | "capacitance" | "speed" | "temperature" | "ratio";

const UNITS: Record<Quantity, Record<string, number>> = {
  length: { "": 1, mm: 1, cm: 10, m: 1000, um: 1e-3, in: 25.4 },
  angle: { "": 1, deg: 1, "°": 1, rad: 180 / Math.PI, rev: 360, turn: 360 },
  torque: { "": 1, "N*m": 1, Nm: 1, "N.m": 1, "N*mm": 1e-3, Nmm: 1e-3, "mN*m": 1e-3, mNm: 1e-3, "kgf*cm": 0.0980665, "oz*in": 0.00706155176, "g*cm": 9.80665e-5 },
  current: { "": 1, mA: 1, A: 1000, uA: 1e-3 },
  voltage: { "": 1, V: 1, mV: 1e-3 },
  power: { "": 1, W: 1, mW: 1e-3 },
  resistance: { "": 1, mohm: 1e-3, mOhm: 1e-3, "mΩ": 1e-3, ohm: 1, Ohm: 1, ohms: 1, "Ω": 1, kohm: 1e3, kOhm: 1e3, k: 1e3, "kΩ": 1e3, Mohm: 1e6, MOhm: 1e6 },
  frequency: { "": 1, Hz: 1, kHz: 1000 },
  capacitance: { "": 1, pF: 1, nF: 1000 },
  speed: { "": 1, rpm: 1, "rev/s": 60, "deg/s": 1 / 6, "rad/s": 60 / (2 * Math.PI), "rev/min": 1 },
  temperature: { "": 1, C: 1, degC: 1, "°C": 1 },
  ratio: { "": 1 },
};

interface DefEntry {
  expr: SExpr;
  env?: ModuleEnv;
}

export interface ModuleEnv {
  id: string;
  dir?: string;
  defs: Map<string, DefEntry>;
  imports: Map<string, ModuleEnv>;
  unqualifiedImports: ModuleEnv[];
  importsOnlyDefinitions: boolean;
}

export const round6 = (x: number) => {
  const r = Math.round(x * 1e6) / 1e6;
  return Object.is(r, -0) ? 0 : r;
};

function isRegularFile(p: string): boolean {
  try { return statSync(p).isFile(); } catch { return false; }
}

function resolveImportFile(spec: string, baseDir: string | undefined, searchPaths: string[], inside?: Inside): string | undefined {
  const expand = (p: string) => (p.endsWith(".ink") ? [p] : [p, `${p}.ink`]);
  const localCandidates: string[] = [];
  if (isAbsolute(spec)) localCandidates.push(...expand(spec));
  else if (baseDir) localCandidates.push(...expand(resolve(baseDir, spec)));
  for (const cand of localCandidates) {
    if (isRegularFile(cand)) {
      inside?.(cand);
      return cand;
    }
  }
  // If an explicit relative/absolute path would escape the root, refuse even before checking searchPaths.
  if (inside && (isAbsolute(spec) || spec.startsWith("."))) {
    for (const cand of localCandidates) inside(cand);
  }
  const searchCandidates: string[] = [];
  if (!isAbsolute(spec)) {
    for (const d of searchPaths) searchCandidates.push(...expand(resolve(d, spec)));
  }
  return searchCandidates.find(isRegularFile);
}

export function loadModuleEnv(forms: SExpr[], id: string, dir: string | undefined, searchPaths: string[], cache: Map<string, ModuleEnv>, inside?: Inside): ModuleEnv {
  const env: ModuleEnv = { id, dir, defs: new Map(), imports: new Map(), unqualifiedImports: [], importsOnlyDefinitions: true };
  cache.set(id, env);
  for (const f of forms) {
    if (f.t !== "list") continue;
    const h = head(f);
    if (((h === "def" && f.items.length === 3) || (h === "param" && f.items.length >= 3)) && f.items[1].t === "sym" && f.items[1].v !== "hw-contract") {
      env.defs.set(f.items[1].v, { expr: f.items[2] });
    }
  }
  for (const f of forms) {
    if (f.t !== "list" || head(f) !== "import") continue;
    const spec = f.items[1]?.t === "str" ? f.items[1].v : undefined;
    if (spec === "std") continue;
    if (!spec) { env.importsOnlyDefinitions = false; continue; }
    let alias: string | undefined, restStart = 2;
    if (f.items[2]?.t === "sym" && f.items[2].v === "as" && f.items[3]?.t === "sym") {
      alias = f.items[3].v;
      restStart = 4;
    }
    const file = resolveImportFile(spec, dir, searchPaths, inside);
    if (!file) { env.importsOnlyDefinitions = false; continue; }
    let mod = cache.get(file);
    if (!mod) {
      let imported: SExpr[];
      try {
        imported = parseSexprs(readFileSync(file, "utf8"));
      } catch { env.importsOnlyDefinitions = false; continue; }
      mod = loadModuleEnv(imported, file, dirname(file), searchPaths, cache, inside);
      if (imported.some(f => !["import", "def", "param"].includes(head(f) ?? ""))) mod.importsOnlyDefinitions = false;
    }
    if (!mod.importsOnlyDefinitions) env.importsOnlyDefinitions = false;
    const overrides = f.items.slice(restStart).filter((x): x is { t: "list"; items: SExpr[] } => x.t === "list" && x.items.length >= 2 && x.items[0].t === "sym");
    if (overrides.length) {
      const cloned: ModuleEnv = { ...mod, defs: new Map(mod.defs) };
      for (const ov of overrides) cloned.defs.set((ov.items[0] as { t: "sym"; v: string }).v, { expr: ov.items[1], env });
      mod = cloned;
    }
    if (alias) env.imports.set(alias, mod);
    else env.unqualifiedImports.push(mod);
  }
  return env;
}

export function resolveDef(name: string, env: ModuleEnv, visited = new Set<ModuleEnv>()): { expr: SExpr; env: ModuleEnv; key: string } | undefined {
  if (visited.has(env)) return undefined;
  visited.add(env);
  const dot = name.indexOf(".");
  if (dot > 0) {
    const mod = env.imports.get(name.slice(0, dot));
    return mod ? resolveDef(name.slice(dot + 1), mod, new Set()) : undefined;
  }
  const hit = env.defs.get(name);
  if (hit) return { expr: hit.expr, env: hit.env ?? env, key: `${env.id}:${name}` };
  for (const mod of env.unqualifiedImports) {
    const sub = resolveDef(name, mod, visited);
    if (sub) return sub;
  }
  return undefined;
}

function resolveVec(e: SExpr | undefined, env: ModuleEnv, seen: Set<string>): { items: SExpr[]; env: ModuleEnv } | undefined {
  if (!e) return undefined;
  if (e.t === "list" && head(e) === "vec") return { items: e.items.slice(1), env };
  if (e.t === "sym") {
    const d = resolveDef(e.v, env);
    if (!d || seen.has(d.key)) return undefined;
    seen.add(d.key);
    const r = resolveVec(d.expr, d.env, seen);
    seen.delete(d.key);
    return r;
  }
  return undefined;
}

/** Evaluate a numeric S-expression (literal, symbol/imported def, pi, +, -, *, /, neg, abs, nth) in the requested unit. */
function evalNumExpr(e: SExpr | undefined, env: ModuleEnv, q: Quantity, what: string, seen = new Set<string>()): number {
  if (!e) throw new Error(`${what}: expected a number, got nothing`);
  if (e.t === "num") {
    const unit = q === "length" || q === "angle" ? e.unit.replace(/\/rev$/, "") : e.unit;
    const f = UNITS[q][unit];
    if (f === undefined) throw new Error(`${what}: unit "${e.unit}" is not a ${q} unit (${Object.keys(UNITS[q]).filter(Boolean).join(", ")})`);
    return e.v * f;
  }
  if (e.t === "sym") {
    if (e.v === "pi" || e.v === "PI") return Math.PI;
    const d = resolveDef(e.v, env);
    if (d) {
      if (seen.has(d.key)) throw new Error(`${what}: cyclic def "${e.v}"`);
      seen.add(d.key);
      const val = evalNumExpr(d.expr, d.env, q, what, seen);
      seen.delete(d.key);
      return val;
    }
    throw new Error(`${what}: expected a number, got ${e.v}`);
  }
  if (e.t === "list" && e.items.length >= 2 && e.items[0].t === "sym") {
    const op = e.items[0].v, args = e.items.slice(1);
    const ev = (x: SExpr, qq: Quantity = q) => evalNumExpr(x, env, qq, what, seen);
    if (op === "neg" && args.length === 1) return -ev(args[0]);
    if (op === "abs" && args.length === 1) return Math.abs(ev(args[0]));
    if (op === "sqrt" && args.length === 1) {
      const v = ev(args[0], "ratio");
      if (v < 0) throw new Error(`${what}: sqrt of negative number ${v}`);
      return Math.sqrt(v);
    }
    if (op === "min") return Math.min(...args.map((x) => ev(x)));
    if (op === "max") return Math.max(...args.map((x) => ev(x)));
    if (op === "+") return args.reduce((a, x) => a + ev(x), 0);
    if (op === "-") return args.length === 1 ? -ev(args[0]) : args.slice(1).reduce((a, x) => a - ev(x), ev(args[0]));
    if (op === "*") return args.reduce((a, x) => a * ev(x), 1);
    if (op === "/" && args.length >= 2) {
      return args.slice(1).reduce((a, x) => {
        const d = ev(x);
        if (d === 0) throw new Error(`${what}: division by zero`);
        return a / d;
      }, ev(args[0]));
    }
    if (op === "nth" && args.length === 2) {
      const vec = resolveVec(args[0], env, seen);
      const idx = Math.trunc(ev(args[1], "ratio"));
      if (vec && idx >= 0 && idx < vec.items.length) return evalNumExpr(vec.items[idx], vec.env, q, what, seen);
    }
  }
  throw new Error(`${what}: expected a number, got ${atomText(e) ?? "a list"}`);
}

export function numIn(e: SExpr | undefined, q: Quantity, what: string, env: ModuleEnv): number {
  const v = evalNumExpr(e, env, q, what);
  return e?.t === "num" ? v : round6(v);
}

/** Property lists of a form: (key v...) children, as key -> values. */
export function props(items: SExpr[]): Map<string, SExpr[]> {
  const m = new Map<string, SExpr[]>();
  for (const it of items) {
    const h = head(it);
    if (h && it.t === "list") m.set(h, it.items.slice(1));
  }
  return m;
}

export function parseBool(e: SExpr | undefined, what: string): boolean {
  const t = atomText(e)?.toLowerCase();
  if (t === "true" || t === "#t" || t === "yes" || t === "1") return true;
  if (t === "false" || t === "#f" || t === "no" || t === "0") return false;
  throw new Error(`${what}: expected true or false, got ${t ?? "nothing"}`);
}
