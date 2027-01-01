// Some board inputs never go through the module loader. In particular, a
// footprint="./custom.kicad_mod" is opened by tscircuit's footprint parser.
import { createHash } from "node:crypto";
import { lstatSync, readdirSync, readFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import type { CircuitJson } from "../bridge.ts";
import { scope } from "../scope.ts";
import { sha256, type Digest } from "./manifest.ts";
import { projectOf } from "./tsci.ts";

const OUTPUTS = [".board-summary.json", ".circuit.json", ".ink", ".glb", ".step", "-gerbers.zip", "-bom.csv", "-cpl.csv", "-kicad.zip", "-fab-manifest.json"];

/** A missing digest always means compile again. Bound the work even when
 * the board is in a monorepo, and never follow links out of the project. */
export function projectDigest(file: string, root: string | null | undefined, outDir: string, name: string, sources: Digest[]): string | undefined {
  try {
    const project = projectOf(file);
    const base = resolve(root ?? project);
    const inside = scope(base);
    inside(file);
    for (const source of sources) inside(source.file);
    inside(project);
    const outputs = new Set(OUTPUTS.map((s) => resolve(outDir, name + s)));
    const hash = createHash("sha256");
    let entries = 4096, bytes = 64 << 20;
    function visit(dir: string) {
      for (const leaf of readdirSync(dir).sort()) {
        if (--entries < 0) throw new Error("too many project entries");
        const path = join(dir, leaf);
        const st = lstatSync(path);
        if (st.isDirectory()) {
          if (["node_modules", ".git", ".hg", ".svn"].includes(leaf)) continue;
          if (!visit(path)) return false;
          continue;
        }
        if (!st.isFile()) throw new Error("not a regular project file");
        if (outputs.has(path)) continue;
        if ((bytes -= st.size) < 0) throw new Error("project too large");
        const data = readFileSync(path);
        if (data.length !== st.size) throw new Error("project file changed");
        // An inherited configuration may resolve into another project or package.
        if ((leaf === "tsconfig.json" || leaf === "jsconfig.json") && (Bun.JSONC.parse(data.toString()) as { extends?: unknown }).extends) return false;
        hash.update(JSON.stringify([relative(base, path), sha256(data)]));
      }
      return true;
    }
    if (visit(base)) return hash.digest("hex");
  } catch { /* unreadable, changing or out of bounds */ }
}

/** A library or URL footprint can change independently of the project.
 * Inspect the resolved prop, including a value constructed by the board. */
export function externalFootprint(cj: CircuitJson) {
  return cj.some(({ footprint }) => typeof footprint === "string" &&
    (/^([a-z][a-z\d+.-]*:|[/\\])/i.test(footprint) || footprint.split(/[\\/]/).includes("..")));
}
