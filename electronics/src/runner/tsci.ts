// Running the vendored tscircuit CLI (node_modules/tscircuit, pinned in package.json): its child
// process, INK_DEADLINE timeouts, the cleanups run on SIGTERM/SIGINT, and `tsci build` of a board
// .tsx through a private staging copy, with a cross-process record of the builds sharing a
// tscircuit project directory (its dist/ and .tscircuit/).

import { AsyncLocalStorage } from "node:async_hooks";
import { createHash, randomUUID } from "node:crypto";
import { accessSync, constants, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, rmdirSync, statSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import type { CircuitJson } from "../bridge.ts";
import { contractToTsx, type Contract } from "../contract.ts";
import { real } from "../scope.ts";
import { childEnv, withSuppliers } from "../supplier-cloud.ts";

export const ROOT = resolve(import.meta.dir, "../..");
export const GUIDE = () => readFileSync(join(ROOT, "GUIDE.md"), "utf8");
export const CLI = join(ROOT, "node_modules", "tscircuit", "cli.mjs");
const SUPPLIER_GUARD = join(import.meta.dir, "..", "supplier-guard.ts");
const FOOTPRINT_PRELOAD = join(import.meta.dir, "..", "tsci-footprint-preload.mjs");
/** Where builds keep what they reuse, by kind (none with INK_NO_CACHE set): XDG_CACHE_HOME (if absolute, else ~/.cache)/ink-electronics/KIND. */
export const cacheDir = (kind: string): string | null => {
  if (process.env.INK_NO_CACHE !== undefined) return null;
  const xdg = process.env.XDG_CACHE_HOME;
  const base = xdg && isAbsolute(xdg) ? xdg : join(homedir(), ".cache");
  return join(base, "ink-electronics", kind);
};
export const TSCIRCUIT_VERSION: string = (() => {
  try { return JSON.parse(readFileSync(join(ROOT, "node_modules", "tscircuit", "package.json"), "utf8")).version; } catch { return "not installed"; }
})();

/**
 * What compiles a board besides its own files: this Bun, the compiler preload, the pinned tscircuit, and this area's
 * lockfile (every package the compile resolves from here). A build made by another is not reused.
 */
export const TOOLCHAIN: string = (() => {
  let lock = "";
  try { lock = readFileSync(join(ROOT, "bun.lock"), "utf8"); } catch { /* an install without its lockfile */ }
  return createHash("sha256").update(`${Bun.version}\n${TSCIRCUIT_VERSION}\n${lock}`).update(readFileSync(FOOTPRINT_PRELOAD)).update(readFileSync(join(import.meta.dir, "..", "footprint-names.ts"))).digest("hex");
})();

export interface Run { code: number; stdout: string; stderr: string }

const cleanups = new Set<() => void>();
const activeChildren = new Set<ReturnType<typeof Bun.spawn>>();
export const activeGlbWorkers = new Set<Worker>();
export const idleGlbWorkers: Worker[] = [];
let signalHooksInstalled = false;

function runCleanups() {
  for (const child of activeChildren) try { child.kill("SIGTERM"); } catch { /* already exited */ }
  activeChildren.clear();
  for (const w of activeGlbWorkers) try { w.terminate(); } catch { /* already exited */ }
  activeGlbWorkers.clear();
  while (idleGlbWorkers.length) try { idleGlbWorkers.pop()!.terminate(); } catch { /* already exited */ }
  for (const fn of [...cleanups]) {
    cleanups.delete(fn);
    try { fn(); } catch { /* best-effort cleanup */ }
  }
}

export function ensureSignalHooks() {
  if (signalHooksInstalled) return;
  signalHooksInstalled = true;
  for (const [sig, code] of [["SIGTERM", 143], ["SIGINT", 130]] as const) {
    process.on(sig, () => {
      runCleanups();
      process.exit(code);
    });
  }
}

/** Register a synchronous cleanup callback run on SIGTERM/SIGINT as well as when the returned release fn is called. */
export function registerCleanup(fn: () => void): () => void {
  ensureSignalHooks();
  cleanups.add(fn);
  let done = false;
  return () => {
    if (done) return;
    done = true;
    cleanups.delete(fn);
    fn();
  };
}

/** Compute the effective timeout in ms, capped by INK_DEADLINE (Unix epoch ms, Unix epoch s, or remaining s). */
export function effectiveTimeoutMs(defaultMs: number, env: Record<string, string | undefined> = process.env): number {
  const raw = env.INK_DEADLINE?.trim();
  if (!raw) return defaultMs;
  const v = Number(raw);
  if (!Number.isFinite(v)) return defaultMs;
  const nowMs = Date.now();
  const remainingMs = v <= 0 ? 0 : v > 1e12 ? v - nowMs : v >= 1e9 ? v * 1000 - nowMs : v * 1000;
  if (remainingMs <= 0) throw new Error("INK_DEADLINE exceeded");
  return Math.min(defaultMs, Math.max(1, Math.floor(remainingMs)));
}

/**
 * The environment a tsci child runs a board in. A board's own imports (react's JSX runtime for
 * every .tsx, tscircuit, ./board-contract.gen's) resolve from the board's directory up; a board
 * anywhere with no node_modules above it (/tmp, a user's folder) had Bun auto-install them from
 * npm at their latest versions, not the lockfile's, or fail offline. NODE_PATH (which Bun honors
 * after the node_modules walk, so a project's own install still wins) falls back to this area's
 * pinned install, and --no-install (tsciCmd) keeps Bun off the network whatever is missing.
 * The Ink account key is left out (childEnv): the child runs the board's code.
 */
function tsciEnv(): Record<string, string | undefined> {
  const env = childEnv();
  const nodePath = [env.NODE_PATH, join(ROOT, "node_modules")].filter(Boolean).join(process.platform === "win32" ? ";" : ":");
  return { ...env, NODE_PATH: nodePath, FORCE_COLOR: "0", NO_COLOR: "1" };
}

/** The tsci command line: Bun with auto-install off (see tsciEnv) and this tool's own bunfig.toml, never the project's, the supplier guard, the optional preload, the pinned CLI (or another script of its). */
function tsciCmd(args: string[], preload?: string, script = CLI): string[] {
  const deps = script === LEAN_BUILD && process.env.INK_TEST_COMPILER_BYTECODE === "1"
    ? ["--preload", join(ROOT, "node_modules/.compiler-deps/compiler-deps.js")] : [];
  return [process.execPath, `--config=${join(ROOT, "src", "bunfig.toml")}`, "--no-install", "--preload", SUPPLIER_GUARD, ...deps, ...(preload ? ["--preload", preload] : []), script, ...args];
}

export function requireCli() {
  if (!existsSync(CLI)) throw new Error(`tscircuit is not installed: run \`bun install --frozen-lockfile\` in ${ROOT}`);
}

export async function tsci(args: string[], cwd: string, timeoutMs = 600_000, preload?: string, script = CLI, tmp?: string, extra: Record<string, string> = {}): Promise<Run> {
  requireCli();
  const limitMs = effectiveTimeoutMs(timeoutMs);
  ensureSignalHooks();
  const env = { ...tsciEnv(), ...extra };
  // A temp folder the caller removes, for a child that leaves files in it (models.ts runGlbWorker says which).
  if (tmp) env.TMPDIR = env.TMP = env.TEMP = tmp;
  // Conf writes even on offline builds and exports. Scope any fallback to
  // this child so concurrent exports never share a store or alter the host.
  let releaseConfig: (() => void) | undefined;
  if (args[0] === "export" || args[0] === "build") {
    const config = env.TSCIRCUIT_CONFIG_DIR || env.XDG_CONFIG_HOME || join(homedir(), ".config");
    try {
      mkdirSync(config, { recursive: true });
      accessSync(config, constants.W_OK | constants.X_OK);
    } catch {
      const scratch = mkdtempSync(join(tmpdir(), "ink-tsci-config-"));
      releaseConfig = registerCleanup(() => rmSync(scratch, { recursive: true, force: true }));
      env.TSCIRCUIT_CONFIG_DIR = scratch;
    }
  }
  let p;
  try {
    p = Bun.spawn(tsciCmd(args, preload, script), { cwd, stdout: "pipe", stderr: "pipe", stdin: "ignore", env, timeout: limitMs });
    activeChildren.add(p);
    const [stdout, stderr, code] = await Promise.all([new Response(p.stdout).text(), new Response(p.stderr).text(), p.exited]);
    if (process.env.INK_DEADLINE && code !== 0 && (p.killed || p.signalCode === "SIGTERM")) {
      throw new Error(`tsci timed out (INK_DEADLINE exceeded after ${limitMs} ms)`);
    }
    return { code, stdout, stderr };
  } finally {
    if (p) activeChildren.delete(p);
    releaseConfig?.();
  }
}

export const tail = (s: string, n = 40) => s.trim().split("\n").slice(-n).join("\n");

/** A private temporary name beside path, renamed over it once whole (same directory: never across filesystems). */
const tmpBeside = (path: string) => `${path}.${process.pid}.${randomUUID().slice(0, 8)}.tmp`;

/** Write a file whole or not at all: readers (and concurrent writers of the same bytes) never see half of it. */
export function writeAtomic(path: string, data: string | Uint8Array) {
  const tmp = tmpBeside(path);
  writeFileSync(tmp, data);
  renameSync(tmp, path);
}

/** Copy, never rename: the source may be on another filesystem (/tmp is often a RAM disk). */
export function place(src: string, dest: string) {
  const tmp = tmpBeside(dest);
  copyFileSync(src, tmp);
  renameSync(tmp, dest);
}

/** The project root `tsci build FILE` run in cwd uses: the nearest ancestor of FILE with a package.json, else cwd. */
function tsciProjectDir(file: string, cwd: string): string {
  let dir = dirname(file);
  while (dir !== dirname(dir) && !existsSync(join(dir, "package.json"))) dir = dirname(dir);
  return existsSync(join(dir, "package.json")) ? dir : cwd;
}

/** The tscircuit project a board is built in. */
export const projectOf = (file: string) => tsciProjectDir(file, dirname(file));

/** Where `tsci build FILE` run in cwd writes circuit.json: tsci's own rule. */
function tsciOutput(file: string, cwd: string): string {
  const project = tsciProjectDir(file, cwd);
  const rel = relative(project, file).replace(/(\.board|\.circuit)?\.tsx$/, "");
  return join(project, "dist", rel, "circuit.json");
}

const TSCI_STATE_ROOT = join(tmpdir(), "ink-electronics-tsci");
const TSCI_LEASE_PREFIX = "lease-";

function pidAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try { process.kill(pid, 0); return true; }
  catch (e: any) { return e?.code === "EPERM"; }
}

/** Short synchronous cross-process lock (mkdirSync is atomic on POSIX/Windows), never held during tsci runs. */
function withProjectLock<T>(hash: string, fn: () => T): T {
  mkdirSync(TSCI_STATE_ROOT, { recursive: true });
  const lockDir = join(TSCI_STATE_ROOT, `${hash}.lock`);
  const pidFile = join(lockDir, "pid");
  // Dead: its owner's pid is gone, or (pidless) its creator died between mkdirSync and writeFileSync.
  const lockDead = () => existsSync(pidFile)
    ? (() => { const p = Number(readFileSync(pidFile, "utf8").trim()); return p > 0 && !pidAlive(p); })()
    : existsSync(lockDir) && Date.now() - statSync(lockDir).mtimeMs > 2_000;
  const deadline = Date.now() + 10_000;
  for (;;) {
    try {
      mkdirSync(lockDir);
      writeFileSync(pidFile, String(process.pid));
      break;
    } catch (e: any) {
      if (e?.code !== "EEXIST") throw e;
      try {
        if (lockDead()) {
          // Serialize dead-lock recovery and re-verify the lock is still dead before removing it.
          const reclaim = `${lockDir}.reclaim`;
          try {
            mkdirSync(reclaim);
            try {
              if (lockDead()) rmSync(lockDir, { recursive: true, force: true });
            } finally {
              rmSync(reclaim, { recursive: true, force: true });
            }
          } catch { /* another contender is reclaiming */ }
          continue;
        }
      } catch { /* lock dir vanished */ }
      if (Date.now() >= deadline) throw new Error(`timed out waiting for ink-electronics project lock ${lockDir}`);
      Bun.sleepSync(2);
    }
  }
  try {
    return fn();
  } finally {
    rmSync(lockDir, { recursive: true, force: true });
  }
}

function activeLeaseFiles(stateDir: string): string[] {
  if (!existsSync(stateDir)) return [];
  return readdirSync(stateDir).filter((f) => {
    if (!f.startsWith(TSCI_LEASE_PREFIX)) return false;
    const pid = Number(f.slice(TSCI_LEASE_PREFIX.length).split("-")[0]);
    const dead = pid > 0 && !pidAlive(pid);
    if (dead) rmSync(join(stateDir, f), { force: true });
    return !dead;
  });
}

type ProjectMeta = { distManaged?: boolean; cacheManaged?: boolean; subdirs?: string[] };

/**
 * Track dist/ and .tscircuit/ ownership for a project dir across concurrent in-process and
 * cross-process builds under a single cross-process lock. Lease metadata lives in tmpdir()
 * so pre-existing .tscircuit/ and dist/ directories are never modified or deleted, while
 * ones created by our builds are removed once the last active build finishes.
 */
function acquireTsciProject(project: string, tag: string, outDir?: string): () => void {
  const hash = createHash("sha256").update(real(project)).digest("hex").slice(0, 16);
  const stateDir = join(TSCI_STATE_ROOT, hash);
  const metaFile = join(stateDir, "meta.json");
  const leaseFile = join(stateDir, `${TSCI_LEASE_PREFIX}${process.pid}-${tag}`);
  const dist = join(project, "dist");
  const cache = join(project, ".tscircuit");
  const ancestors: string[] = [];
  if (outDir) {
    let d = dirname(outDir);
    while (d !== dist && d.startsWith(dist + sep)) {
      ancestors.push(d);
      d = dirname(d);
    }
  }
  withProjectLock(hash, () => {
    mkdirSync(stateDir, { recursive: true });
    const active = activeLeaseFiles(stateDir).length > 0;
    let meta: ProjectMeta = active ? {} : { distManaged: !existsSync(dist), cacheManaged: !existsSync(cache), subdirs: [] };
    if (active) try { meta = JSON.parse(readFileSync(metaFile, "utf8")); } catch { /* ignore */ }
    const subdirs = new Set(meta.subdirs ?? []);
    for (const d of ancestors) if (!existsSync(d)) subdirs.add(d);
    meta.subdirs = [...subdirs];
    writeAtomic(metaFile, JSON.stringify(meta));
    writeFileSync(leaseFile, "");
  });
  let released = false;
  return () => {
    if (released) return;
    released = true;
    withProjectLock(hash, () => {
      rmSync(leaseFile, { force: true });
      if (activeLeaseFiles(stateDir).length > 0) return;
      let meta: ProjectMeta | null = null;
      try { meta = JSON.parse(readFileSync(metaFile, "utf8")); } catch { /* missing */ }
      for (const d of [...(meta?.subdirs ?? [])].sort((a, b) => b.length - a.length)) {
        try { rmdirSync(d); } catch { /* non-empty or already removed */ }
      }
      if (meta?.distManaged) try { rmdirSync(dist); } catch { /* non-empty: keep user files */ }
      if (meta?.cacheManaged) rmSync(cache, { recursive: true, force: true });
      rmSync(stateDir, { recursive: true, force: true });
    });
  };
}

/** A board's relative imports (`from`, `import`, `import()`, `require()`), each specifier in group 3. */
const RELATIVE_IMPORT = /(\bfrom\s*|\bimport\s*\(\s*|\bimport\s+|\brequire\s*\(\s*)(["'])(\.{1,2}\/[^"'\n]*?)\2/g;
const CONTRACT_MODULE = /board-contract\.gen(\.[jt]sx?)?$/;
/** `tsci build` of one board without loading the CLI (tsci-build.ts), for a project that sets nothing the CLI would read. */
const LEAN_BUILD = join(import.meta.dir, "tsci-build.ts");
export const leanBuilds = (project: string) =>
  !process.env.TSCIRCUIT_BAKED_ASSET_SERVER_BASE_URL &&
  !process.env.TSCIRCUIT_BAKED_ASSET_SERVER_DIR &&
  !["tscircuit.config.json", "tscircuit.config.ts", "tscircuit.config.js", ".env", ".env.local"].some((f) => existsSync(join(project, f)));

/**
 * The same records in the same order however tscircuit's asynchronous work was timed. A diagnostic
 * (a `*_error` or `*_warning` record) joins the list when its lookup or check ends, and a supplier
 * search over the network ends before or after routing that a warm route cache answers at once: one
 * board compiled twice held the same records in two orders, so two digests. And a lookup that
 * fails (the parts search down, or no network) is given an id of ten random characters, so no two
 * builds of such a board were ever the same. Diagnostics go after every other record, by type then
 * content, their own counted or random ids numbered again in that order (nothing refers to one; an
 * id that says something, as a trace error's `overlap_...`, is kept); the rest, and
 * source_project_metadata last, stay as tscircuit wrote them.
 */
export function canonicalOrder(cj: CircuitJson): CircuitJson {
  const diagnostic = (e: CircuitJson[number]) => typeof e?.type === "string" && /_(error|warning)$/.test(e.type);
  const counted = (e: CircuitJson[number]) => new RegExp(`^${e.type}_(\\d+|[A-Za-z0-9]{10})$`).test(String(e[`${e.type}_id`] ?? ""));
  const keyed = cj.filter(diagnostic).map((e) => {
    const { [`${e.type}_id`]: id, ...rest } = e;
    return { e, key: JSON.stringify(counted(e) ? rest : e) };
  });
  keyed.sort((a, b) => (a.e.type < b.e.type ? -1 : a.e.type > b.e.type ? 1 : a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
  const next = new Map<string, number>();
  const diagnostics = keyed.map(({ e }) => {
    if (!counted(e)) return e;
    const n = next.get(e.type) ?? 0;
    next.set(e.type, n + 1);
    return { ...e, [`${e.type}_id`]: `${e.type}_${n}` };
  });
  const last = (e: CircuitJson[number]) => e?.type === "source_project_metadata";
  return [...cj.filter((e) => !diagnostic(e) && !last(e)), ...diagnostics, ...cj.filter(last)];
}

/**
 * Compile a board .tsx with `tsci build` (tsci-build.ts's copy of it, which loads no CLI, unless the
 * project sets something only the CLI reads, or cli), through a staging copy of it in a hidden
 * directory of its own beside the board (`.ink-electronics-<pid>-<id>/<board>.tsx`, its relative
 * imports pointed one level up, so they still resolve): its Circuit JSON lands in that directory
 * (the CLI's, in a dist/ directory no other build or check uses). With a contract, the copy imports a contract module of its own too (`contract.gen.tsx`
 * in the staging directory, from this run's contract) in place of the shared board-contract.gen.tsx,
 * so two checks of one board against different contracts at once never build from each other's.
 *
 * Staged in a hidden directory, never as hidden files: `tsci build` reads every source file under its
 * project directory (to hash them into the Circuit JSON), descending into every directory except
 * hidden ones, dist/, build/ and node_modules/. A staged file beside the board was listed by every
 * other build whose project held this folder, and a build that ended between that listing and the
 * read failed it on ENOENT. All of it is removed after.
 *
 * inputs: every file the compile loaded as a module (the board first), as the process itself lists
 * them when it ends (tsci-footprint-preload.mjs): what `import`, `require()` and `import()` really
 * resolved to, a JSON file and a directory's index among them. Left out: packages (node_modules,
 * pinned by lockfiles) and this tool's own code (TOOLCHAIN). The staged copies stand for the files
 * they were made from: the board, and the contract module it imports where that is on disk.
 * null: the process gave no whole list (it did not load the board itself), so nothing says what
 * the circuit was made from.
 */
const schematicOff = new AsyncLocalStorage<boolean>();

/** Compile any .tsx boards inside fn without laying out schematics (used by erc and simulate). */
export const withoutSchematic = <T>(fn: () => Promise<T>): Promise<T> => schematicOff.run(true, fn);

export async function compileTsx(file: string, o: { partsEngine?: boolean; routing?: boolean; cli?: boolean; schematic?: boolean; write?: boolean }, contract?: { c: Contract; file: string | null } | null): Promise<{ cj: CircuitJson; log: string; inputs: string[] | null }> {
  const dir = dirname(file);
  const tag = `.ink-electronics-${process.pid}-${randomUUID().slice(0, 8)}`;
  const stage = join(dir, tag);
  const entry = join(stage, basename(file));
  const project = tsciProjectDir(entry, dir);
  // The lean build writes its Circuit JSON in the staging directory: it makes no dist/.
  const lean = !o.cli && leanBuilds(project);
  const out = lean ? join(stage, "circuit.json") : tsciOutput(entry, dir);
  const releaseProject = acquireTsciProject(project, tag.slice(1), lean ? undefined : dirname(out));
  let text = readFileSync(file, "utf8");
  const release = registerCleanup(() => {
    rmSync(stage, { recursive: true, force: true });
    rmSync(dirname(out), { recursive: true, force: true });
    releaseProject();
  });
  try {
    mkdirSync(stage);
    const contractModules = new Set<string>();
    text = text.replace(RELATIVE_IMPORT, (_m, pre: string, q: string, spec: string) => {
      const staged = !!contract && CONTRACT_MODULE.test(spec);
      if (staged) contractModules.add(spec);
      return `${pre}${q}${staged ? "./contract.gen" : `../${spec.replace(/^\.\//, "")}`}${q}`;
    });
    if (contract) writeFileSync(join(stage, "contract.gen.tsx"), contractToTsx(contract.c, contract.file ? basename(contract.file) : "the contract given to this build"));
    writeFileSync(entry, text);
    const disableSchematic = o.schematic === false || (o.schematic !== true && (o.write === false || schematicOff.getStore() === true));
    const flags = [...(o.partsEngine === true ? [] : ["--disable-parts-engine"]), ...(o.routing === false ? ["--routing-disabled"] : [])];
    const leanFlags = [...flags, ...(disableSchematic ? ["--disable-schematic"] : [])];
    // Scope route cache per board real path: tscircuit's route key uses 32-bit FNV-1a, so
    // isolating each board prevents cross-board collisions across a shared user cache.
    const baseRoutes = cacheDir("routes");
    const routes = baseRoutes ? join(baseRoutes, createHash("sha256").update(real(file)).digest("hex").slice(0, 24)) : null;
    const listed = join(stage, "inputs.json");
    const listing = { INK_ELECTRONICS_INPUTS: listed, ...(contract?.c.electrical && { INK_ELECTRONICS_ELECTRICAL: JSON.stringify(contract.c.electrical) }) };
    const compile = (env: Record<string, string>) => lean
      ? tsci([entry, project, out, ...leanFlags, ...(routes ? [`--route-cache=${routes}`] : [])], dir, 600_000, FOOTPRINT_PRELOAD, LEAN_BUILD, undefined, { ...listing, ...env })
      : tsci(["build", entry, "--ignore-warnings", ...flags], dir, 600_000, FOOTPRINT_PRELOAD, undefined, undefined, { ...listing, ...env });
    const r = o.partsEngine === true ? await withSuppliers(({ env }) => compile(env)) : await compile({});
    const log = tail(r.stdout + "\n" + r.stderr).replaceAll(`${tag}/`, "").replaceAll(`${tag}${sep}`, "");
    if (!existsSync(out)) throw new Error(`tsci build produced no Circuit JSON (exit ${r.code}):\n${log}`);
    let inputs: string[] | null = null;
    try {
      // The process names real paths; say them as the board's own path is said.
      const realStage = realpathSync(stage), tool = realpathSync(join(ROOT, "src")) + sep;
      const loaded: string[] = JSON.parse(readFileSync(listed, "utf8")).filter((p: unknown) => typeof p === "string" && isAbsolute(p));
      if (loaded.includes(join(realStage, basename(file)))) {
        const others = loaded
          .filter((p) => !p.split(sep).includes("node_modules") && !p.startsWith(tool) && !p.startsWith(realStage + sep))
          .map((p) => resolve(stage, relative(realStage, p)));
        for (const spec of contractModules) {
          try { others.push(resolve(dir, relative(realpathSync(dir), realpathSync(Bun.resolveSync(spec, dir))))); } catch { /* the board's contract module is not on disk */ }
        }
        inputs = [file, ...[...new Set(others)].filter((p) => p !== file && existsSync(p)).sort()];
      }
    } catch { /* no list */ }
    return { cj: canonicalOrder(JSON.parse(readFileSync(out, "utf8"))), log, inputs };
  } finally {
    release();
  }
}
