// Reuse only a build we wrote. A project can supply both a circuit and a summary
// with matching digests, so keep the summary's own digest outside the project.
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, utimesSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { scope, type Inside } from "../scope.ts";
import type { BuildOptions } from "./build.ts";
import { configFiles, digests, envFiles, importedFiles, sha256, type Digest } from "./manifest.ts";
import { cacheDir, projectOf, ROOT, TOOLCHAIN, writeAtomic } from "./tsci.ts";

export function rememberSummary(text: string) {
  const dir = cacheDir("builds");
  if (!dir || process.env.INK_ELECTRONICS_CALL) return;
  try {
    mkdirSync(dir, { recursive: true });
    writeAtomic(join(dir, sha256(text)), "");
    // Same lifetime and sampling rate as the route cache.
    if (Math.random() < 0.02) {
      for (const file of readdirSync(dir)) {
        if (!/^[a-f0-9]{64}$/.test(file)) continue;
        const path = join(dir, file);
        try { if (Date.now() - statSync(path).mtimeMs > 30 * 86_400_000) rmSync(path); } catch { /* another sweep */ }
      }
    }
  } catch { /* no cache: the next export recompiles */ }
}

export function knownSummary(hash: string) {
  if (process.env.INK_ELECTRONICS_CALL) return hash === process.env.INK_ELECTRONICS_BUILD_SHA256;
  const dir = cacheDir("builds");
  if (!dir || !existsSync(join(dir, hash))) return false;
  try { utimesSync(join(dir, hash), new Date(), new Date()); } catch { /* read-only cache */ }
  return true;
}

// Cover the actual plugin and installed library versions as well as the lock.
// A project's own node_modules can shadow any of these, even the JSX runtime.
// Leave those installs to a fresh compile.
function installation() {
  const h = createHash("sha256").update(TOOLCHAIN);
  const add = (file: string) => h.update(JSON.stringify([file, sha256(readFileSync(join(ROOT, file)))]));
  add("bin/ink-electronics");
  add("package.json");
  add("bun.lock");
  const code = readdirSync(join(ROOT, "src"), { recursive: true, withFileTypes: true });
  for (const file of code.filter((f) => f.isFile()).map((f) => relative(ROOT, join(f.parentPath, f.name))).sort()) add(file);
  const visited = new Set<string>();
  const packages = (dir: string) => {
    const path = realpathSync(join(ROOT, dir));
    if (visited.has(path)) return;
    visited.add(path);
    for (const name of readdirSync(join(ROOT, dir)).sort()) {
      if (name.startsWith(".")) continue;
      const pkg = join(dir, name);
      if (name.startsWith("@")) packages(pkg);
      else {
        add(join(pkg, "package.json"));
        const nested = join(pkg, "node_modules");
        if (existsSync(join(ROOT, nested))) packages(nested);
      }
    }
  };
  packages("node_modules");
  return h.digest("hex");
}

// Only names from the live import graph are opened. The whole-project digest
// also catches a newly shadowed import even if Bun remembers the old path.
export function currentSources(file: string, root?: string | null): Digest[] {
  const inside = scope(root ?? projectOf(file));
  const [, ...rest] = importedFiles(file, inside);
  return sourceDigests([file, ...rest.sort()], inside);
}

export function sourceDigests(modules: string[], inside: Inside) {
  for (const file of modules) inside(file);
  // An ancestor config outside --root prevents reuse (inputDigest below).
  // It must neither be opened here nor prevent a fresh build.
  const configs = configFiles(modules).filter((file) => {
    try { inside(file); return true; } catch { return false; }
  });
  return digests([...modules, ...configs]);
}

export function inputDigest(o: BuildOptions, sources: Digest[], contract: { file: string | null; fileSha256?: string } | null) {
  try {
    if (envFiles(sources[0].file).length) return;
    const root = resolve(o.root ?? projectOf(sources[0].file));
    const inside = scope(root);
    for (const config of configFiles(sources.map((s) => s.file))) inside(config);
    const pinned = realpathSync(join(ROOT, "node_modules"));
    const seen = new Set<string>();
    for (const { file } of sources) {
      inside(file);
      for (let dir = dirname(file); !seen.has(dir); dir = dirname(dir)) {
        seen.add(dir);
        const modules = join(dir, "node_modules");
        if (existsSync(modules) && realpathSync(modules) !== pinned) return;
      }
    }
    if (contract?.file) inside(contract.file);
    if (process.env.NODE_PATH || process.env.TSCIRCUIT_BAKED_ASSET_SERVER_DIR || process.env.TSCIRCUIT_BAKED_ASSET_SERVER_BASE_URL) return;
    const options = process.env.BUN_OPTIONS;
    // A preload is code too. Leave unrecognised invocation options to the compiler.
    const preload = options?.match(/^--preload (\/[^\s]+)$/)?.[1];
    if (options && !preload) return;
    return sha256(JSON.stringify({
      installation: installation(),
      sources: sources.map(({ file, sha256 }) => [relative(root, file), sha256]),
      contract: contract?.file ? [relative(root, contract.file), contract.fileSha256] : null,
      externalModels: o.externalModels ?? [], omitPlaceholders: !!o.omitPlaceholders,
      options, preload: preload && sha256(readFileSync(preload)),
    }));
  } catch { return; } // Unknown installation or an input outside the project.
}
