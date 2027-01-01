// The fab manifest: what an export's files were made from, so a packager can prove they still
// belong to the board it is about to order (`ink buy` checks it before copying anything).

import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { basename, dirname, extname, isAbsolute, join, relative, resolve, sep } from "node:path";
import type { FabMeasures } from "../erc/dfm.ts";
import { NOT_CHECKED } from "./open.ts";
import { projectOf, writeAtomic } from "./tsci.ts";

export const MANIFEST_SCHEMA = "ink-electronics/fab-manifest@1";

export const sha256 = (data: string | Uint8Array) => createHash("sha256").update(data).digest("hex");

/**
 * The compiled design's digest: sha256 of its Circuit JSON text with the value of each
 * "source_filesystem_md5_hash" emptied. tscircuit hashes every source-like file in the board's
 * folder into that field, so a build's own summary changed it for the next compile of the same
 * board; every other record is the same, byte for byte. A build here now writes the hash of what
 * it was compiled from (build.ts), so the file itself is the same too, but a circuit tscircuit's
 * own CLI wrote, or an older build's, is still one design by this digest. `ink buy` computes it
 * the same way.
 */
export const designDigest = (text: string | Uint8Array) =>
  sha256((typeof text === "string" ? text : new TextDecoder().decode(text)).replace(/"source_filesystem_md5_hash":"[^"]*"/g, '"source_filesystem_md5_hash":""'));

export interface Digest { file: string; sha256: string }
export const digests = (files: string[]): Digest[] => files.map((file) => ({ file, sha256: sha256(readFileSync(file)) }));

const LOADERS: Record<string, "tsx" | "ts" | "jsx" | "js"> = { ".tsx": "tsx", ".ts": "ts", ".mts": "ts", ".cts": "ts", ".jsx": "jsx", ".js": "js", ".mjs": "js", ".cjs": "js" };

/**
 * What a board's text says its compile will load: the board, and every file it imports or
 * requires by a written specifier, transitively, each resolved as Bun resolves it (an extension
 * left off, a directory's index, a JSON file, a tsconfig path), packages left out. A build takes
 * their digests before it compiles; the files the compile then says it loaded (compileTsx) must be
 * among these, unchanged, for the build to be known by its sources. A specifier worked out as the
 * board runs is not here, and such a build is never reused.
 */
export function importedFiles(entry: string, inside?: (file: string) => void): string[] {
  const seen = new Set<string>();
  const visit = (file: string) => {
    if (seen.has(file)) return;
    inside?.(file);
    seen.add(file);
    const loader = LOADERS[extname(file).toLowerCase()];
    if (!loader) return;
    let imports: { path: string }[];
    try { imports = new Bun.Transpiler({ loader }).scanImports(readFileSync(file, "utf8")); } catch { return; }
    for (const { path } of imports) {
      if (isAbsolute(path) || path.startsWith("./") || path.startsWith("../")) inside?.(resolve(dirname(file), path));
      let hit: string;
      try { hit = Bun.resolveSync(path, dirname(file)); } catch { continue; }
      if (isAbsolute(hit) && !hit.split(sep).includes("node_modules") && existsSync(hit)) visit(hit);
    }
  };
  visit(resolve(entry));
  return [...seen];
}

const CONFIG = ["package.json", "tsconfig.json", "jsconfig.json", "bunfig.toml", "bun.lock", "bun.lockb", "package-lock.json", "yarn.lock", "pnpm-lock.yaml", "tscircuit.config.json", "tscircuit.config.ts", "tscircuit.config.js"];

/**
 * The configuration and lockfiles that are there now in the folders of these files and every folder
 * above them: what decides how their modules are transpiled and resolved (a tsconfig's jsx and
 * paths, a package.json's type, the packages a lockfile pins) and how tscircuit builds the project.
 */
export function configFiles(files: string[]): string[] {
  const dirs = new Set<string>();
  for (const file of files) {
    for (let dir = dirname(resolve(file)); !dirs.has(dir); dir = dirname(dir)) dirs.add(dir);
  }
  return [...dirs].sort().flatMap((dir) => CONFIG.map((name) => join(dir, name)).filter((p) => existsSync(p)));
}

/** A .env the board's folder or its project holds: Bun and tscircuit read it into the compile, and no digest here says what for. */
export const envFiles = (entry: string): string[] =>
  [...new Set([dirname(resolve(entry)), projectOf(resolve(entry))])].flatMap((dir) => [".env", ".env.local"].map((name) => join(dir, name)).filter((p) => existsSync(p)));

export interface ManifestInput {
  name: string;
  outDir: string;
  /** The board file exported (.tsx or .circuit.json). */
  file: string;
  /** The exact routed Circuit JSON every check ran on and every file was made from. */
  circuitText: string;
  /** What that circuit was made from, the board's own file first, as digested when it was built (a .circuit.json: itself). */
  sources: Digest[];
  contractHash: string | null;
  contract: { file: string | null; fileSha256?: string } | null;
  /** What the export left open, each with what would settle it. */
  open: string[];
  /** DRC, contract, routing and ERC all passed: false only for an allowFailing export. */
  checksPassed: boolean;
  status: Record<string, unknown>;
  /** Outer copper as ERC rated it; inner copper too on a board with inner layers. */
  stackup: { layers: number; thicknessMm: number; copperWeightOz: number | null; copperWeightSource: string | null; innerCopperWeightOz?: number | null; innerCopperWeightSource?: string };
  /** The smallest trace, gap and drill measured on the exported copper: what a fab's capability is checked against. */
  measured: FabMeasures;
  /** Parts whose pick-and-place rotation the assembler's data could not confirm, by designator. */
  cplRotationUnverified: string[];
  /** Each file written, with the digest of the bytes written. */
  artifacts: Record<string, Digest>;
}

/**
 * Write <name>-fab-manifest.json beside the exported files; its path. It reads nothing back: every
 * digest is of what the export held while it checked and converted, never of a file as it is now.
 */
export function writeFabManifest(m: ManifestInput): string {
  const path = join(m.outDir, `${m.name}-fab-manifest.json`);
  const rel = (p: string) => relative(m.outDir, p) || basename(p);
  const saved = m.file.endsWith(".json");
  const shown = rel(m.file);
  const manifest = {
    schema: MANIFEST_SCHEMA,
    board: m.name,
    checksPassed: m.checksPassed,
    open: m.open,
    notChecked: NOT_CHECKED,
    status: m.status,
    design: {
      // A saved .circuit.json is its own revision; a .tsx's is the Circuit JSON its build writes.
      circuitSha256: designDigest(m.circuitText),
      contractHash: m.contractHash,
      contract: m.contract?.file ? { file: rel(m.contract.file), sha256: m.contract.fileSha256 ?? null } : null,
      sources: m.sources.map((s) => ({ file: rel(s.file), sha256: s.sha256 })),
    },
    stackup: m.stackup,
    measured: m.measured,
    assembly: { cplRotationUnverified: m.cplRotationUnverified },
    artifacts: Object.fromEntries(Object.entries(m.artifacts).map(([k, a]) => [k, { file: rel(a.file), sha256: a.sha256 }])),
    // Run from this manifest's directory.
    reexport: saved ? `ink pcb export ${shown}` : `ink pcb build ${shown} && ink pcb export ${shown}`,
  };
  writeAtomic(path, JSON.stringify(manifest, null, 2) + "\n");
  return path;
}
