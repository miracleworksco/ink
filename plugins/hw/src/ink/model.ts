// Only the placed tree rooted at Ink's default target contributes mechanics.
// In particular, an imported parameterized assembly's prototype is not a
// second copy of the assembly actually instantiated with the caller's values.
import { isDeepStrictEqual } from "node:util";
import { spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { rmSync, writeFileSync } from "node:fs";
import { delimiter, resolve } from "node:path";
import type { EndstopDraft, InkMechanics, JointInfo } from "./index.ts";
import { round6, type ModuleEnv, type SExpr } from "./sexpr.ts";
import { modelSource } from "./source.ts";

type Vec = [number, number, number];
type Matrix = [Vec, Vec, Vec];
interface Frame { origin: Vec; x: Vec; y: Vec; z: Vec }
interface Joint {
  kind: "turn" | "slide";
  axis: "x" | "y" | "z";
  anchor: Frame;
  drive: string;
  params: string[];
  limits?: [number, number];
}
interface Instance {
  name: string;
  child: string;
  rotation: Matrix;
  translation: Vec;
  joint?: Joint;
}
interface Part {
  name: string;
  instances?: Instance[];
  frames?: { name: string; frame: Frame }[];
}
interface Model {
  default_target: string;
  warnings?: string[];
  assemblies: Part[];
  bodies: Part[];
  facts?: { on: string; what: string; value: number; unit: string }[];
  defs: { name: string; value: unknown }[];
  params: { name: string; value: unknown; derived?: string }[];
}

// Use the provided text even when filePath names a different on-disk version.
// Re-open imports on each extraction. No cache can outlive an imported edit.
export function runInk(text: string, defs: ModuleEnv, searchPaths: string[], args: (file: string) => string[]) {
  // A sibling snapshot preserves read-json, relative imports and catalog
  // paths, including for unsaved buffers.
  const file = resolve(defs.dir ?? ".", `.hw-${randomUUID()}.ink`);
  const binary = process.env.INK_BIN || "ink";
  writeFileSync(file, text, { flag: "wx", mode: 0o600 });
  try {
    const result = spawnSync(binary, args(file), {
      encoding: "utf8", maxBuffer: 64 * 1024 * 1024,
      env: searchPaths.length ? { ...process.env, INK_PATH: searchPaths.join(delimiter) } : process.env,
    });
    if (result.error) throw new Error(`cannot run Ink (${result.error.message}). Install ink or set INK_BIN`);
    let answer;
    try { answer = JSON.parse(result.stdout); }
    catch { throw new Error(`ink ${args("")[0]} returned no model: ${result.stderr.trim() || "invalid JSON"}`); }
    if (result.status !== 0 || (answer?.ok ?? !answer?.error) !== true) {
      const at = answer?.error?.at;
      const path = at?.file && at.file !== file ? at.file : defs.id;
      throw new Error(`ink ${args("")[0]} ${path}${at?.line ? ":" + at.line : ""}: ${answer?.error?.message ?? result.stderr.trim()}`);
    }
    return answer;
  } finally {
    rmSync(file, { force: true });
  }
}

function check(text: string, defs: ModuleEnv, searchPaths: string[]): Model {
  const answer = runInk(text, defs, searchPaths, file => ["check", file, "--load", "--imports"]);
  if (!Array.isArray(answer.assemblies) || !Array.isArray(answer.bodies) || !Array.isArray(answer.params) || !Array.isArray(answer.defs) || !answer.default_target) {
    throw new Error("ink check did not return a resolved model");
  }
  const unresolved = (answer as Model).params.find(p => p.value === null && !p.derived);
  if (unresolved) throw new Error(`ink check could not resolve ${unresolved.name}`);
  return answer;
}

function vector(v: Vec, path: string): Vec {
  if (!Array.isArray(v) || v.length !== 3 || !v.every(Number.isFinite)) throw new Error(`invalid Ink placement for ${path}`);
  return v;
}
const dot = (a: Vec, b: Vec) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const rotate = (r: Matrix, v: Vec) => r.map(row => dot(row, v)) as Vec;
function place(t: Vec, r: Matrix, v: Vec): Vec {
  return rotate(r, v).map((x, i) => x + t[i]) as Vec;
}
function compose(a: Matrix, b: Matrix): Matrix {
  return a.map(row => row.map((_, j) => dot(row, [b[0][j], b[1][j], b[2][j]]))) as Matrix;
}

interface Named { path: string; name: string }
interface Location extends Named { point: Vec }
interface Motion extends Named { info: JointInfo; axis: Vec; origin: Vec; param?: string }

function select<T extends Named>(all: T[], ref: string, what: string): T {
  const matches = all.filter(m => m.path === ref || m.path.endsWith("/" + ref) || m.name === ref);
  if (!matches.length) throw new Error(`${what} ${ref} not found in .ink`);
  if (matches.length !== 1) throw new Error(`ambiguous ${what} ${ref}: use ${matches.map(m => m.path).join(" or ")}`);
  return matches[0];
}

export function readModel(source: string, forms: SExpr[], spans: Map<SExpr, [number, number]>, metadata: SExpr[], defs: ModuleEnv, searchPaths: string[]) {
  const { text, key, sketch, lengths, probesEffort } = modelSource(source, forms, spans, metadata, defs);
  const model = check(text, defs, searchPaths);
  // On a ratings error Ink omits all facts, including our local probes.
  // Imported package clauses have no such probes and cannot infer torque.
  if (probesEffort) {
    const failure = model.warnings?.find(w => w.includes("ratings are not read"));
    if (failure) throw new Error(`Ink could not resolve effort-limits: ${failure}`);
  }
  for (const [name, field] of lengths) {
    const value = model.defs.find(d => d.name === name)?.value;
    if (typeof value !== "number" || !Number.isFinite(value)) throw new Error("Ink could not resolve endstop position or offset");
    field.items[1] = { t: "num", v: round6(value), unit: "mm" };
  }
  return { model, key, sketch };
}

export function resolveModel(out: InkMechanics, { model, key, sketch }: ReturnType<typeof readModel>) {
  const parts = new Map([...model.assemblies, ...model.bodies].map(p => [p.name, p]));
  const frames: Location[] = [], instances: Location[] = [], motions: Motion[] = [];
  function walk(part: Part, path: string, r: Matrix, t: Vec) {
    for (const { name, frame } of part.frames ?? []) {
      frames.push({ name, path: path + "/" + name, point: place(t, r, vector(frame.origin, path)) });
    }
    for (const i of part.instances ?? []) {
      const here = path + "/" + i.name;
      const point = place(t, r, vector(i.translation, here));
      const child = parts.get(i.child);
      if (!child || !Array.isArray(i.rotation) || i.rotation.length !== 3) throw new Error(`incomplete Ink instance ${here}`);
      const rotation = compose(r, i.rotation.map(row => vector(row, here)) as Matrix);
      if (!sketch || !i.joint) instances.push({ name: i.name, path: here, point });
      if (i.joint) {
        const { drive, kind, axis, anchor, limits } = i.joint;
        if (typeof drive !== "string" || !drive || !Array.isArray(i.joint.params) || !["turn", "slide"].includes(kind) || !["x", "y", "z"].includes(axis) || !anchor) {
          throw new Error(`incomplete Ink joint ${here}`);
        }
        const name = drive.startsWith("(") || Number.isFinite(parseFloat(drive)) ? i.name : drive;
        const param = i.joint.params.find(p => p.endsWith("." + drive));
        const info: JointInfo = { name, kind, axis };
        if (limits !== undefined) {
          if (!Array.isArray(limits) || limits.length !== 2 || !limits.every(Number.isFinite) || limits[0] > limits[1]) {
            throw new Error(`invalid Ink limits for ${here}`);
          }
          info.limits = limits;
        }
        const effort = (end: string) => model.facts?.find(f => f.on === here && f.what === key + "-" + end);
        const lo = effort("lo"), hi = effort("hi");
        if (lo || hi) {
          const pair = [lo, hi].map(f => {
            if (!f || !Number.isFinite(f.value) || (f.unit && f.unit !== (kind === "turn" ? "N*mm" : "N"))) {
              throw new Error(`invalid Ink effort-limits for ${here}`);
            }
            if (kind === "turn" && !sketch && !f.unit) throw new Error(`effort-limits for ${here} need a torque unit (N*m or N*mm)`);
            return kind === "turn" && f.unit ? f.value / 1000 : f.value;
          });
          if (pair[0] > pair[1]) throw new Error(`inverted Ink effort-limits for ${here}`);
          info.effortLimits = [pair[0], pair[1]];
        }
        const origin: Vec = sketch ? [0, 0, 0] : place(t, r, vector(anchor.origin, here));
        motions.push({ name, param, path: here, info, origin, axis: rotate(r, vector(anchor[axis], here)) });
      }
      walk(child, here, rotation, point);
    }
  }
  const target = parts.get(model.default_target);
  if (target) walk(target, target.name, [[1, 0, 0], [0, 1, 0], [0, 0, 1]], [0, 0, 0]);
  else if (model.default_target !== "all bodies") throw new Error(`Ink target ${model.default_target} not found`);

  // Co-driven parts (e.g. a roller and coupler) may share one turn.
  // Different limits or multiple slide anchors need an explicit instance path.
  const groups = new Map<string, Motion[]>();
  for (const m of motions) {
    const group = groups.get(m.name) ?? [];
    groups.set(m.name, group);
    group.push(m);
  }
  for (const group of groups.values()) {
    const first = group[0];
    const parent = (m: Motion) => m.path.slice(0, m.path.lastIndexOf("/"));
    if (group.length === 1 || (first.info.kind === "turn" && group.every(m =>
      parent(m) === parent(first) && isDeepStrictEqual(m.info, first.info)))) {
      out.joints.push(first.info);
    } else {
      for (const m of group) out.joints.push({ ...m.info, name: m.path });
    }
  }
  const joint = (ref: string) => {
    if (out.joints.some(j => j.name === ref) && groups.has(ref)) return groups.get(ref)![0];
    const named = motions.filter(m => m.param === ref);
    if (named.length === 1) return named[0];
    return select(motions, ref, "joint");
  };
  for (const a of out.actuators) {
    for (const ref of [a.jointName, a.slideJointName]) {
      if (!ref) continue;
      const m = joint(ref);
      if (ref === a.slideJointName && m.info.kind !== "slide") throw new Error(`actuator ${a.name}: ${ref} is not a slide joint`);
      if (!out.joints.some(j => j.name === ref)) out.joints.push({ ...m.info, name: ref });
    }
  }
  const resolveStop = (e: EndstopDraft, loc: Location) => {
    const act = e.actuator ? out.actuators.find(a => a.name === e.actuator) : out.actuators.length === 1 ? out.actuators[0] : undefined;
    if (e.actuator && !act) throw new Error(`endstop ${e.name}: actuator ${e.actuator} is not declared`);
    const ref = act?.slideJointName ?? act?.jointName;
    const slides = motions.filter(m => m.info.kind === "slide");
    const slide = ref ? joint(ref) : slides.length === 1 ? slides[0] : undefined;
    if (!slide || slide.info.kind !== "slide") throw new Error(`endstop ${e.name}: ${loc.path} requires a unique slide joint on its actuator`);
    const relative = loc.point.map((x, i) => x - slide.origin[i]) as Vec;
    const derived = round6(dot(relative, slide.axis) + (e.frameOffset ?? 0));
    if (!Number.isFinite(derived)) throw new Error(`endstop ${e.name}: invalid position at ${loc.path}`);
    if (e.position !== undefined && Math.abs(e.position - derived) > 1e-6) {
      throw new Error(`endstop ${e.name}: declared position ${e.position} disagrees with ${loc.path} (${derived})`);
    }
    e.position = derived;
  };
  for (const e of out.endstops) {
    if (e.instanceName) resolveStop(e, select(instances, e.instanceName, `endstop ${e.name}: instance`));
    if (e.frameName) resolveStop(e, select(frames, e.frameName, `endstop ${e.name}: frame`));
  }
  for (const f of frames) {
    if (!f.name.startsWith("endstop-")) continue;
    const name = f.name.slice("endstop-".length);
    let e = out.endstops.find(e => e.name === name);
    if (!e) { e = { name }; out.endstops.push(e); }
    if (!e.frameName && !e.instanceName) resolveStop(e, select(frames, f.name, "frame"));
  }
}
