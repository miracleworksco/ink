// `tsci build ENTRY` for one board, without loading tscircuit's CLI: the CLI is a 54 MB bundle that
// takes about 2 s to load before it builds anything, three times a minute in an agent's loop.
// This is the CLI's own path for one file (@tscircuit/cli 0.1.2497: build -> buildFile ->
// generateCircuitJson, lib/shared/get-platform-config-with-cli-defaults.ts,
// register-static-asset-loaders.ts and the source filesystem hash), on the same packages (the
// project's own tscircuit and react, else this area's pinned ones), so it makes the same Circuit
// JSON, as the plugin's tests hold it to. Left out: what only writes debug files (autorouting artifacts, autorouter and
// solver diagnostics) and what a project config sets; compileTsx runs the CLI itself for a project
// with a tscircuit.config.* or .env (both of which the CLI reads), or a baked asset server.
//
// One difference, in where a cache lives: tscircuit keeps routes in the project's
// .tscircuit/cache under a key of their own (core version, solver options, a hash of the routing
// problem), and compileTsx removes a .tscircuit/ its build made. With --route-cache DIR (unless
// INK_NO_CACHE) routes are kept in DIR instead, so an unchanged board (or part of one) is not routed
// again; everything else tscircuit caches (supplier parts, which ask the network) stays as it was.
// Routes unused for 30 days are dropped now and then.
//
//   cwd: the board's directory; env: tsciEnv(); bun --no-install --preload tsci-footprint-preload.mjs
//   bun tsci-build.ts ENTRY PROJECT_DIR OUT.json [--disable-parts-engine] [--routing-disabled] [--disable-schematic] [--route-cache=DIR]

import { createHash, randomUUID } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { basename, dirname, extname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";

const [entry, projectDir, out, ...args] = process.argv.slice(2);
const routeCache = args.find((a) => a.startsWith("--route-cache="))?.slice("--route-cache=".length);
const flags = args.filter((a) => !a.startsWith("--route-cache="));

/** The CLI's importFromUserLand: the project's own copy of a package, else the one beside this tool. */
const userLand = (name: string) => {
  for (const from of [projectDir, import.meta.dir]) {
    try { return import(Bun.resolveSync(name, from)); } catch { /* not installed there */ }
  }
  return import(name);
};

// The CLI's source filesystem hash (written into the Circuit JSON's source_project_metadata).
const SOURCE_EXT = new Set([".tsx", ".ts", ".jsx", ".js", ".json", ".txt", ".md", ".obj", ".kicad_mod", ".kicad_pcb", ".kicad_pro", ".kicad_sch", ".kicad_sym"]);
const IGNORED_DIRS = new Set(["node_modules", "dist", "build", ".git"]);
function sourceFilesystemMd5(file: string): string {
  let root = dirname(resolve(file));
  while (!existsSync(join(root, "package.json")) && dirname(root) !== root) root = dirname(root);
  if (!existsSync(join(root, "package.json"))) {
    const rel = relative(process.cwd(), file);
    root = rel === "" || (!rel.startsWith("..") && !isAbsolute(rel)) ? process.cwd() : dirname(resolve(file));
  }
  const hash = createHash("md5");
  const visit = (dir: string) => {
    for (const e of readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      const p = join(dir, e.name);
      if (e.isDirectory()) { if (!IGNORED_DIRS.has(e.name) && !e.name.startsWith(".")) visit(p); continue; }
      if (!e.isFile() || e.name.endsWith(".circuit.json") || !SOURCE_EXT.has(extname(e.name).toLowerCase())) continue;
      const rel = relative(root, p).split(sep).join("/");
      const content = readFileSync(p);
      hash.update(`${Buffer.byteLength(rel)}:`).update(rel).update(`${content.byteLength}:`).update(content);
    }
  };
  visit(root);
  return hash.digest("hex");
}

/** The CLI's mergePlatformConfigs: later configs win, their loader and engine maps merged key by key. */
const MAPS = ["footprintLibraryMap", "footprintFileParserMap", "staticFileLoaderMap", "autorouterMap", "spiceEngineMap"];
const merge = (...configs: any[]) => configs.reduce((a, c) => ({ ...a, ...c, ...Object.fromEntries(MAPS.map((k) => [k, { ...a[k], ...c[k] }])) }), {});

/** The CLI's getPlatformConfigWithCliDefaults. */
async function platformConfig(command: Record<string, boolean> | undefined) {
  // The footprint preload has already loaded this re-export. Importing the
  // standalone eval bundle initializes a second copy of the platform.
  const { getPlatformConfig } = await import("tscircuit");
  const base = getPlatformConfig();
  const dirOf = (key: string) => (routeCache && key.startsWith("routes:") ? routeCache : join(projectDir, ".tscircuit", "cache"));
  const cachePath = (key: string) => {
    const safe = key.replace(/[^a-zA-Z0-9]/g, "_");
    return join(dirOf(key), `${safe.slice(safe.length - 10, safe.length)}-${createHash("md5").update(key).digest("hex")}.json`);
  };
  const autorouterThreads = (() => {
    if (process.env.INK_ELECTRONICS_ROUTER_THREADS === "1" || !Bun.semver.satisfies(Bun.version, ">=1.4.2")) return 1;
    const override = Number(process.env.INK_ELECTRONICS_ROUTER_THREADS);
    if (Number.isSafeInteger(override) && override >= 1) return override;
    // Cap at 4 (worker pool startup exceeds routing gains above 4) while never oversubscribing 1-2 core hosts.
    return Math.max(1, Math.min(4, availableParallelism()));
  })();
  const defaults = {
    ...base,
    autorouterThreads,
    checkAvailability: true,
    localCacheEngine: {
      getItem: (key: string) => {
        try {
          const p = cachePath(key);
          const text = readFileSync(p, "utf-8");
          if (dirOf(key) === routeCache) {
            try { utimesSync(p, new Date(), new Date()); } catch { /* read-only cache still hits */ }
          }
          return text;
        } catch { return null; }
      },
      setItem: (key: string, value: string) => {
        try {
          // Whole or not at all (renamed into place): builds side by side share the route cache.
          mkdirSync(dirOf(key), { recursive: true });
          const p = cachePath(key);
          const tmp = `${p}.${process.pid}-${randomUUID().slice(0, 8)}.tmp`;
          writeFileSync(tmp, value);
          renameSync(tmp, p);
        } catch { /* best effort, as the CLI */ }
      },
    },
    footprintFileParserMap: {
      ...base.footprintFileParserMap,
      kicad_mod: {
        loadFromUrl: async (url: string) => {
          let fetchUrl = url;
          if (url.startsWith("./") || url.startsWith("../")) fetchUrl = `file://${resolve(projectDir, url)}`;
          else if (url.startsWith("/")) {
            const local = resolve(projectDir, `.${url}`);
            fetchUrl = `file://${existsSync(url) || !existsSync(local) ? url : local}`;
          }
          return base.footprintFileParserMap!.kicad_mod.loadFromUrl(fetchUrl);
        },
      },
    },
  };
  return command ? merge(defaults, command) : defaults;
}

/** The CLI's registerStaticAssetLoaders: an imported model or KiCad file is its loader's value, else its path. */
function registerStaticAssets(config: any) {
  const textExt = new Set([".json", ".txt", ".md", ".obj", ".kicad_mod", ".kicad_pcb", ".kicad_pro", ".kicad_sch", ".kicad_sym"]);
  let baseUrl: string | null = null;
  try { baseUrl = JSON.parse(readFileSync(join(projectDir, "tsconfig.json"), "utf-8")).compilerOptions?.baseUrl ?? null; } catch { /* none */ }
  Bun.plugin({
    name: "tsci-static-assets",
    setup(build) {
      build.onLoad({ filter: /(\.glb|\.gltf|\.obj|\.step|\.kicad_mod|\.kicad_pcb|\.kicad_pro|\.kicad_sch|\.kicad_sym)$/i }, async (args) => {
        const ext = extname(args.path).toLowerCase();
        const loader = config.staticFileLoaderMap?.[ext.slice(1)] ?? config.staticFileLoaderMap?.[ext];
        if (loader) {
          const buf = readFileSync(args.path);
          const r = await loader(textExt.has(ext) ? buf.toString("utf-8") : buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength));
          return { exports: r && typeof r === "object" && r.__esModule ? r : { __esModule: true, default: r }, loader: "object" };
        }
        const from = baseUrl ? resolve(projectDir, baseUrl) : projectDir;
        return { exports: { __esModule: true, default: `./${relative(from, args.path).split(sep).join("/")}` }, loader: "object" };
      });
    },
  });
}

/** The CLI's build log of a board's DRC errors: at most ten of each type. */
function logErrors(cj: any[]) {
  const seen = new Map<string, number>();
  for (const e of cj) {
    const t = e?.type;
    if (!e || typeof e !== "object" || typeof e.warning_type === "string" || (typeof t === "string" && t.endsWith("_warning"))) continue;
    if (typeof e.error_type !== "string" && !(typeof t === "string" && t.endsWith("_error"))) continue;
    const type = e.error_type ?? t;
    const n = (seen.get(type) ?? 0) + 1;
    seen.set(type, n);
    if (n <= 10) console.error(e.message || JSON.stringify(e));
  }
  for (const [type, n] of seen) if (n > 10) console.error(`… ${n - 10} more ${type} not shown`);
}

const FLAG_MAP: Record<string, string> = {
  "--disable-parts-engine": "partsEngineDisabled",
  "--routing-disabled": "routingDisabled",
  "--disable-schematic": "schematicDisabled",
};

async function main() {
  const command = flags.length
    ? Object.fromEntries(flags.filter((f) => f in FLAG_MAP).map((f) => [FLAG_MAP[f], true]))
    : undefined;
  const config = await platformConfig(command);
  const sourceHash = sourceFilesystemMd5(entry);
  const React = await userLand("react");
  (globalThis as any).React = React;
  registerStaticAssets(config);
  const tscircuit = await userLand("tscircuit");
  const runner = new tscircuit.RootCircuit({ platform: config });
  const mod = await import(pathToFileURL(entry).href);
  let records: any[];
  if (Array.isArray(mod.circuitJson)) records = mod.circuitJson;
  else {
    const named = Object.keys(mod).find((k) => k[0] === k[0].toUpperCase());
    const Component = mod.default || (named ? mod[named] : undefined);
    if (!Component) throw new Error(`No component found in "${entry}". Make sure you export a component.`);
    runner.add(React.createElement(Component, {}));
    if (typeof runner.renderUntilSettled === "function") {
      const hadMetadata = Boolean(runner.db?.source_project_metadata?.list?.()?.length);
      await runner.renderUntilSettled();
      records = await runner.getCircuitJson();
      if (!hadMetadata) {
        // Match the CLI's source_project_metadata record byte for byte (renderUntilSettled inserts a
        // software_used_string-only stub before rendering).
        records = records.filter(
          (e) => !(e?.type === "source_project_metadata" && Object.keys(e).every((k) => k === "type" || k === "source_project_metadata_id" || k === "software_used_string")),
        );
      }
    } else {
      runner.render();
      while (!runner.isDoneRendering()) {
        await new Promise((r) => setTimeout(r, 100));
        runner.render();
      }
      runner.emit("renderComplete");
      records = await runner.getCircuitJson();
    }
  }
  let found = false;
  const cj = records.map((e) => (e.type === "source_project_metadata" ? ((found = true), { ...e, source_filesystem_md5_hash: sourceHash }) : e));
  if (!found) cj.push({ type: "source_project_metadata", source_filesystem_md5_hash: sourceHash });
  mkdirSync(dirname(out), { recursive: true });
  writeFileSync(out, JSON.stringify(cj));
  console.log(`Circuit JSON written to ${basename(out)}`);
  logErrors(cj);
  if (routeCache && existsSync(routeCache) && Math.random() < 0.02) {
    try {
      for (const f of readdirSync(routeCache)) {
        try { if (Date.now() - statSync(join(routeCache, f)).mtimeMs > 30 * 86_400_000) rmSync(join(routeCache, f)); } catch { /* another build took it */ }
      }
    } catch { /* unreadable cache dir */ }
  }
}

main().catch((e) => { console.error(e); process.exitCode = 1; });
