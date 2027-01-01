// A board's 3D model files: made absolute and scoped, then exported to one GLB in a pooled worker.

import { randomUUID } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createRequire } from "node:module";
import { homedir, tmpdir } from "node:os";
import { isAbsolute, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import type { CircuitJson } from "../bridge.ts";
import type { Inside } from "../scope.ts";
import { childEnv } from "../supplier-cloud.ts";
import { isOffline } from "../supplier-lookup.ts";
import { activeGlbWorkers, CLI, effectiveTimeoutMs, ensureSignalHooks, idleGlbWorkers, registerCleanup, requireCli, ROOT, tail } from "./tsci.ts";

const MODEL_URLS = ["model_obj_url", "model_stl_url", "model_3mf_url", "model_gltf_url", "model_glb_url", "model_step_url", "model_wrl_url"];
/** A URL (any scheme), not a path. */
const SCHEME = /^[a-z][a-z0-9+.-]*:/i;

/** Each cad_component's model URLs through f (undefined: leave it); a component nothing changed in stays the same object. */
function mapModelUrls(cj: CircuitJson, f: (u: string) => string | undefined): CircuitJson {
  return cj.map((e) => {
    if (e.type !== "cad_component") return e;
    let changed = false;
    const c = { ...e };
    for (const k of MODEL_URLS) {
      const u = c[k];
      if (typeof u !== "string" || !u) continue;
      const v = f(u);
      if (v === undefined) continue;
      c[k] = v;
      changed = true;
    }
    return changed ? c : e;
  });
}

/**
 * A cadModel given as a relative path is relative to the board's .tsx: make it absolute, so the
 * GLB export (run elsewhere), and every later inspect, export or check of the .circuit.json, finds it.
 */
export function absolutizeModels(cj: CircuitJson, sourceDir: string): CircuitJson {
  return mapModelUrls(cj, (u) => (SCHEME.test(u) || isAbsolute(u) ? undefined : resolve(sourceDir, u)));
}

/** A model loaded separately is another input not covered by the source graph. */
export function hasModelFiles(cj: CircuitJson) {
  return cj.some((e) => e.type === "cad_component" && MODEL_URLS.some((k) => !!e[k]));
}

/** With a root, every model file a board draws (not a web URL) must lie inside it. */
export function checkModels(cj: CircuitJson, inside: Inside) {
  for (const e of cj) {
    if (e.type !== "cad_component") continue;
    for (const k of MODEL_URLS) {
      const u = e[k];
      if (typeof u !== "string" || !u || /^https?:/i.test(u)) continue;
      inside(/^file:/i.test(u) ? fileURLToPath(u) : u);
    }
  }
}

/** Convert absolute local model paths to file:// URLs and tag URLs with an export-scoped fragment to bust loader caches. */
function prepareModelUrls(cj: CircuitJson, nonce: string): CircuitJson {
  const bust = (u: string) => (u.includes("#") ? `${u}&ink-export=${nonce}` : `${u}#ink-export=${nonce}`);
  return mapModelUrls(cj, (u) => {
    if (!SCHEME.test(u)) return isAbsolute(u) ? bust(pathToFileURL(u).href) : undefined;
    return /^(?:https?|file):/i.test(u) ? bust(u) : undefined;
  });
}

const DEFAULT_REGISTRY_API_URL = "https://registry-api.tscircuit.com";
const NPMRC_AUTH_TOKEN = /^\/\/npm\.tscircuit\.com\/:_authToken=(.+)$/m;

/** Mirror @tscircuit/cli's registry URL and session token resolution (env, Conf config.json, cwd/home .npmrc). */
function resolveTsciRegistry(): { projectBaseUrl: string; authHeaders?: Record<string, string> } {
  const cfgDir = process.env.TSCIRCUIT_CONFIG_DIR
    || (process.platform === "darwin"
      ? join(homedir(), "Library", "Preferences", "tscircuit-nodejs")
      : process.platform === "win32"
        ? join(process.env.APPDATA || join(homedir(), "AppData", "Roaming"), "tscircuit-nodejs", "Config")
        : join(process.env.XDG_CONFIG_HOME || join(homedir(), ".config"), "tscircuit-nodejs"));
  let cfg: Record<string, unknown> = {};
  try {
    const cfgPath = join(cfgDir, "config.json");
    if (existsSync(cfgPath)) cfg = JSON.parse(readFileSync(cfgPath, "utf8"));
  } catch { /* ignore unreadable config */ }
  const projectBaseUrl = typeof cfg.registryApiUrl === "string" && cfg.registryApiUrl ? cfg.registryApiUrl : DEFAULT_REGISTRY_API_URL;
  let token = process.env.TSCIRCUIT_TOKEN || (typeof cfg.sessionToken === "string" ? cfg.sessionToken : "");
  if (!token) {
    for (const d of [...new Set([process.cwd(), homedir()])]) {
      const p = join(d, ".npmrc");
      if (!existsSync(p)) continue;
      try {
        const m = readFileSync(p, "utf8").match(NPMRC_AUTH_TOKEN);
        if (m?.[1]?.trim()) { token = m[1].trim(); break; }
      } catch { /* ignore unreadable .npmrc */ }
    }
  }
  return { projectBaseUrl, ...(token ? { authHeaders: { Authorization: `Bearer ${token}` } } : {}) };
}

let glbWorkerUrl: string | null = null;

function getGlbWorkerUrl(): string {
  if (!glbWorkerUrl) {
    requireCli();
    const cliPkg = join(ROOT, "node_modules", "@tscircuit", "cli", "package.json");
    const modPath = createRequire(existsSync(cliPkg) ? cliPkg : CLI).resolve("circuit-json-to-gltf");
    // Suppress stray console output and scope Authorization headers to the configured registry origin.
    const src = `
      const noop = () => {};
      console.log = noop; console.info = noop; console.debug = noop; console.warn = noop; console.error = noop;
      const origFetch = globalThis.fetch.bind(globalThis);
      let allowedAuthOrigin = null;
      globalThis.fetch = (input, init) => {
        if (init?.headers) {
          const rawUrl = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
          let sameOrigin = false;
          if (allowedAuthOrigin) {
            try { sameOrigin = new URL(rawUrl).origin === allowedAuthOrigin; } catch {}
          }
          if (!sameOrigin) {
            const headers = new Headers(init.headers);
            if (headers.has("authorization")) {
              headers.delete("authorization");
              return origFetch(input, { ...init, headers });
            }
          }
        }
        return origFetch(input, init);
      };
      let modP;
      self.onmessage = async (e) => {
        if (e.data?.warm) { modP ??= import(${JSON.stringify(modPath)}).catch((err) => { modP = undefined; throw err; }); modP.catch(() => {}); return; }
        const { id, cj, opts, tmp } = e.data;
        if (tmp) process.env.TMPDIR = process.env.TMP = process.env.TEMP = tmp;
        try {
          try { allowedAuthOrigin = opts?.projectBaseUrl ? new URL(opts.projectBaseUrl).origin : null; } catch { allowedAuthOrigin = null; }
          modP ??= import(${JSON.stringify(modPath)});
          const mod = await modP;
          mod.clearGLBCache?.();
          mod.clearOBJCache?.();
          mod.clearSTLCache?.();
          const raw = await mod.convertCircuitJsonToGltf(cj, { ...opts, modelCache: new Map() });
          const glb = raw instanceof ArrayBuffer
            ? new Uint8Array(raw)
            : new Uint8Array(raw.buffer.slice(raw.byteOffset, raw.byteOffset + raw.byteLength));
          self.postMessage({ id, ok: true, glb }, [glb.buffer]);
        } catch (err) {
          const message = err instanceof Error ? err.message : String(err);
          const stack = err instanceof Error ? err.stack : undefined;
          const code = typeof err?.code === "string" ? err.code : undefined;
          const path = typeof err?.path === "string" ? err.path : undefined;
          self.postMessage({ id, ok: false, message, stack, code, path });
        } finally {
          allowedAuthOrigin = null;
        }
      };
    `;
    glbWorkerUrl = URL.createObjectURL(new Blob([src], { type: "application/javascript" }));
  }
  return glbWorkerUrl;
}

/** A GLB worker with an environment of its own: each conversion points its temp folder at one runGlbWorker removes. */
const newGlbWorker = () => new Worker(getGlbWorkerUrl(), { env: childEnv() as Record<string, string> });

/** Start a GLB worker loading circuit-json-to-gltf now (about 0.3 s), while the board compiles, for exportGlb to take. */
export function prewarmGlb() {
  if (idleGlbWorkers.length) return;
  ensureSignalHooks();
  const worker = newGlbWorker();
  worker.postMessage({ warm: true });
  (worker as any).unref?.();
  idleGlbWorkers.push(worker);
}

/**
 * Run circuit-json-to-gltf in a pooled Bun Worker so:
 * - INK_DEADLINE genuinely cancels conversion and in-flight fetches via worker.terminate().
 * - Per-export model caches are cleared (and STEP exports discard the worker so module-private stepCache never leaks).
 * - Console suppression stays isolated from the main thread.
 */
async function runGlbWorker(cj: CircuitJson, opts: Record<string, unknown>, limitMs: number, reuseWorker: boolean): Promise<Uint8Array> {
  ensureSignalHooks();
  const worker = idleGlbWorkers.pop() ?? newGlbWorker();
  (worker as any).ref?.();
  activeGlbWorkers.add(worker);
  const id = randomUUID();
  // circuit-json-to-gltf writes the font it draws the board's textures with to `<tmp>/resvg-font-XXXXXX/`
  // and removes the file but never the folder (two a board): the conversion gets a temp folder removed after it.
  const tmp = mkdtempSync(join(tmpdir(), "ink-electronics-glb-"));
  const releaseTmp = registerCleanup(() => rmSync(tmp, { recursive: true, force: true }));
  return new Promise<Uint8Array>((resolveP, rejectP) => {
    let settled = false;
    const finish = (keep: boolean) => {
      clearTimeout(timer);
      worker.onmessage = null;
      worker.onerror = null;
      activeGlbWorkers.delete(worker);
      if (keep && reuseWorker && idleGlbWorkers.length < 2) {
        (worker as any).unref?.();
        idleGlbWorkers.push(worker);
      } else {
        try { worker.terminate(); } catch { /* already terminated */ }
      }
      releaseTmp();
    };
    const fail = (err: Error) => {
      if (settled) return;
      settled = true;
      finish(false);
      rejectP(err);
    };
    const timer = setTimeout(() => fail(new Error(`GLB export timed out (INK_DEADLINE exceeded after ${limitMs} ms)`)), limitMs);
    timer.unref?.();
    worker.onmessage = (e: MessageEvent) => {
      const msg = e.data;
      if (!msg || msg.id !== id || settled) return;
      settled = true;
      finish(true);
      if (msg.ok) {
        resolveP(msg.glb instanceof Uint8Array ? msg.glb : new Uint8Array(msg.glb));
      } else {
        const err: any = new Error(msg.message ?? "circuit-json-to-gltf failed");
        for (const k of ["stack", "code", "path"]) if (msg[k]) err[k] = msg[k];
        rejectP(err);
      }
    };
    worker.onerror = (e: ErrorEvent) => fail(new Error(e.message || "GLB worker failed"));
    worker.postMessage({ id, cj, opts, tmp });
  });
}

/**
 * Export Circuit JSON to GLB via circuit-json-to-gltf in a pooled worker (avoiding a second
 * Bun/tscircuit startup), for component height measurement and `<name>.glb`. One model URL that
 * cannot be fetched fails the whole conversion (a 404 only empties that part), so such a model is
 * dropped and the conversion retried: the other parts are still measured, that one is an estimate
 * saying why.
 */
export async function exportGlb(cj: CircuitJson, timeoutMs = 600_000) {
  const problems = new Map<string, string>();
  let current = cj;
  const bare = (u: string) => u.replace(/[?#].*$/, "");
  const matchUrl = (candidate: string, reported: string) => {
    const a = bare(candidate), b = bare(reported);
    if (a === b) return true;
    try {
      if (isAbsolute(a) && /^file:/i.test(b)) return a === fileURLToPath(b);
      if (/^file:/i.test(a) && isAbsolute(b)) return fileURLToPath(a) === b;
    } catch { /* ignore malformed file URL */ }
    return false;
  };
  if (isOffline()) current = cj.map((e) => {
    const far = e.type === "cad_component" && MODEL_URLS.map((k) => e[k]).find((u) => typeof u === "string" && /^https?:/i.test(u));
    if (!far) return e;
    problems.set(e.pcb_component_id, `its 3D model was not fetched (INK_OFFLINE is set): ${bare(far)}`);
    return Object.fromEntries(Object.entries(e).filter(([k, v]) => !MODEL_URLS.includes(k) || !/^https?:/i.test(String(v)))) as typeof e;
  });
  const gltfOpts: Record<string, unknown> = { format: "glb", ...resolveTsciRegistry() };
  const hasStep = cj.some((e) => e.type === "cad_component" && typeof e.model_step_url === "string" && e.model_step_url);
  for (let attempt = 0; attempt < 8; attempt++) {
    const limitMs = effectiveTimeoutMs(timeoutMs);
    const nonce = randomUUID().slice(0, 12);
    try {
      const glb = await runGlbWorker(prepareModelUrls(current, nonce), gltfOpts, limitMs, !hasStep);
      if (glb.byteLength > 0) return { glb, problems, failure: "" };
      return { glb: null, problems, failure: "circuit-json-to-gltf returned an empty GLB" };
    } catch (err: any) {
      const msg = err instanceof Error ? `${err.message}${err.stack ? `\n${err.stack}` : ""}` : String(err);
      if (msg.includes("INK_DEADLINE exceeded")) throw err;
      const url: string | undefined = (typeof err?.path === "string" && err.path)
        || msg.match(/path:\s*"([^"]+)"/)?.[1]
        || msg.match(/(?:https?|file):\/\/[^\s"')]+/)?.[0];
      const bad = url ? current.filter((e) => e.type === "cad_component" && MODEL_URLS.some((k) => typeof e[k] === "string" && matchUrl(e[k], url))) : [];
      if (!bad.length) return { glb: null, problems, failure: tail(msg, 10) };
      const code = (typeof err?.code === "string" && /^E[A-Z]{3,}[A-Z_]*$/.test(err.code) ? err.code : null)
        ?? msg.match(/(E[A-Z]{3,}[A-Z_]*|HTTP \d{3})/)?.[1]
        ?? "fetch failed";
      const why = `${code}: ${bare(url!)}`;
      for (const c of bad) problems.set(c.pcb_component_id, `its 3D model could not be fetched (${why})`);
      current = current.map((e) => (bad.includes(e) ? Object.fromEntries(Object.entries(e).filter(([k]) => !MODEL_URLS.includes(k))) : e));
    }
  }
  return { glb: null, problems, failure: "too many unreachable 3D models" };
}
