// Zero-dependency project-root path scoping shared by CLI, runner, and topper.

import { existsSync, lstatSync, readlinkSync, realpathSync } from "node:fs";
import { basename, dirname, join, resolve, sep } from "node:path";

/** The real path of p, resolving existing paths, broken symlinks, or the nearest existing ancestor joined with the rest. */
export function real(p: string, seen = new Set<string>()): string {
  const abs = resolve(p);
  if (existsSync(abs)) return realpathSync(abs);
  try {
    const st = lstatSync(abs);
    if (st.isSymbolicLink()) {
      if (seen.has(abs)) throw new Error(`symlink loop at ${abs}`);
      seen.add(abs);
      const target = readlinkSync(abs);
      const base = real(dirname(abs), seen);
      return real(resolve(base, target), seen);
    }
  } catch (e: any) {
    if (e?.code !== "ENOENT" && e?.code !== "ENOTDIR") throw e;
  }
  const parent = dirname(abs);
  return parent === abs ? abs : join(real(parent, seen), basename(abs));
}

/**
 * Resolve the project root boundary. Environment roots (INK_PLUGIN_ROOT, INK_ELECTRONICS_ROOT)
 * act as outer boundaries that may only be narrowed, never widened:
 *   - If both INK_PLUGIN_ROOT and INK_ELECTRONICS_ROOT are set, INK_ELECTRONICS_ROOT must lie inside INK_PLUGIN_ROOT.
 *   - If an environment root and explicit (--root) are both set, explicit must lie inside the environment root.
 */
export function resolveRoot(explicit?: string | null, env: Record<string, string | undefined> = process.env): string | undefined {
  const pluginRoot = env.INK_PLUGIN_ROOT || undefined;
  const elecRoot = env.INK_ELECTRONICS_ROOT || undefined;
  let envRoot: string | undefined;
  if (pluginRoot && elecRoot) {
    scope(pluginRoot)(elecRoot);
    envRoot = elecRoot;
  } else {
    envRoot = elecRoot ?? pluginRoot;
  }
  const explicitRoot = explicit || undefined;
  if (envRoot && explicitRoot) {
    scope(envRoot)(explicitRoot);
    return explicitRoot;
  }
  return explicitRoot ?? envRoot;
}

/**
 * A path checker for a project root (--root / INK_ELECTRONICS_ROOT / INK_PLUGIN_ROOT): inside(path)
 * throws unless path, symlinks resolved, is in it. No root: everything is inside.
 */
export function scope(root?: string | null) {
  if (!root) return (p: string | undefined) => p;
  if (!existsSync(root)) throw new Error(`root ${root} does not exist`);
  const r = realpathSync(resolve(root));
  return (p: string | undefined) => {
    if (p === undefined) return p;
    const q = real(p);
    if (q !== r && !q.startsWith(r.endsWith(sep) ? r : r + sep)) throw new Error(`${p} is outside the project root ${r}`);
    return p;
  };
}
export type Inside = ReturnType<typeof scope>;
