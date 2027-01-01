// Contract data has its own electrical units. Keep it out of the Ink lexer,
// preserving all other source bytes (including exact numbers and line numbers).
import { randomUUID } from "node:crypto";
import { atomText, head, resolveDef, type ModuleEnv, type SExpr } from "./sexpr.ts";

type Form = Extract<SExpr, { t: "list" }>;
const isForm = (e: SExpr): e is Form => e.t === "list";
function effortClause(e: Form): Form | undefined {
  if (head(e) === "effort-limits") return e;
  if (head(e) === "optional" && e.items.length === 2 && isForm(e.items[1]) && head(e.items[1]) === "effort-limits") return e.items[1];
}
const motion = (e: SExpr) => head(e) === "turn" || head(e) === "slide";

// The original hardware API also accepts flat wiring sketches: the child
// names and drive symbols are labels with no CAD definitions. Recognize
// that dialect *before* loading, never as a recovery from an Ink error.
function wiringSketch(forms: SExpr[], metadata: SExpr[], defs: ModuleEnv): Form | undefined {
  const assemblies = forms.filter(isForm).filter(f => head(f) === "assembly");
  if (!defs.importsOnlyDefinitions || assemblies.length !== 1 ||
      forms.some(f => !["import", "def", "body", "assembly"].includes(head(f) ?? ""))) return;
  const asm = assemblies[0];
  if (asm.items[1]?.t !== "sym" || !asm.items.slice(2).every(f => ["instance", "frame"].includes(head(f) ?? ""))) return;
  const instances = asm.items.slice(2).filter(isForm).filter(f => head(f) === "instance");
  const drives = instances.flatMap(i => i.items.filter(isForm).filter(motion));
  if (!drives.length || drives.some(d => d.items[2]?.t !== "sym" || resolveDef(d.items[2].v, defs))) return;
  if (forms.some(f => head(f) === "body") && !instances.some(i => i.items[3] && motion(i.items[3]))) return;
  const electrical = (e: SExpr): boolean => e.t === "list" ? e.items.some(electrical) : e.t === "num" && /^(m?V|m?A|ohm)$/.test(e.unit);
  if (metadata.some(electrical)) return asm;
}

// A sketch can import just a placement, even from a cyclic set of metadata
// files. Substitute the referenced definitions in their original scopes,
// leaving the actual expression and transform evaluation to Ink.
function expand(e: SExpr, defs: ModuleEnv, drives: Set<string>, seen = new Set<string>()): string {
  if (head(e) === "frame-of" || (e.t === "sym" && drives.has(e.v))) {
    throw new Error("a placement or limit that depends on a joint requires a complete Ink model");
  }
  if (isForm(e)) return `(${e.items.map(x => expand(x, defs, drives, seen)).join(" ")})`;
  if (e.t === "str") return JSON.stringify(e.v);
  const d = e.t === "sym" && resolveDef(e.v, defs);
  if (!d) return atomText(e)!;
  if (seen.has(d.key)) throw new Error(`cyclic sketch placement: ${d.key}`);
  return expand(d.expr, d.env, drives, new Set([...seen, d.key]));
}

export function modelSource(source: string, forms: SExpr[], spans: Map<SExpr, [number, number]>, metadata: SExpr[], defs: ModuleEnv) {
  const key = "hw-" + randomUUID();
  const lengths = new Map<string, Form>();
  // The kernel reports package clause names but not their values. Ask it
  // for the pair as instance facts, evaluated in the same assembly scope.
  let probesEffort = false;
  const effort = (e: Form, print: (expr: SExpr) => string) => {
    if (e.items.length !== 3 && !(e.items.length === 4 && head(e.items[3]) === "accuracy")) {
      throw new Error("expected (effort-limits LO HI [(accuracy x)])");
    }
    probesEffort = true;
    return `(fact ${key}-lo ${print(e.items[1])}) (fact ${key}-hi ${print(e.items[2])})`;
  };
  const sketch = wiringSketch(forms, metadata, defs);
  if (sketch) {
    const drives = new Set(sketch.items.slice(2).filter(isForm).flatMap(f =>
      f.items.filter(isForm).filter(motion).map(m => atomText(m.items[2])!)));
    const print = (e: SExpr) => expand(e, defs, drives);
    const clauses = sketch.items.slice(2).filter(isForm).map(f => {
      if (head(f) === "frame") return `(frame ${atomText(f.items[1])} ${print(f.items[2])})`;
      const args = f.items.slice(3);
      if (args[0] && motion(args[0])) args.unshift({ t: "list", items: [{ t: "sym", v: "at" }] });
      const clauses = args.map(e => {
        const limits = isForm(e) && effortClause(e);
        if (limits) return effort(limits, print);
        if (isForm(e) && motion(e)) return `(${e.items.map(atomText).join(" ")})`;
        return print(e);
      });
      return `(instance ${atomText(f.items[1])} ${key} ${clauses.join(" ")})`;
    });
    // Empty children provide only their declared coordinate systems. Drive
    // values aren't available in a sketch, so never expose a moving placement.
    const params = [...drives].map(d => `(param ${d} 0)`).join("\n");
    return { key, lengths, probesEffort, sketch: true, text: `(import "std")\n(assembly ${key})\n${params}\n(assembly root\n${clauses.join("\n")})` };
  }

  const edits: [number, number, string][] = [];
  const replace = (form: SExpr, text: string) => {
    const [start, end] = spans.get(form)!;
    edits.push([start, end, text + source.slice(start, end).replace(/[^\n]/g, "")]);
  };
  const original = (x: SExpr) => isForm(x) ? source.slice(...spans.get(x)!) : x.t === "str" ? JSON.stringify(x.v) : atomText(x)!;
  const probes: string[] = [];
  const endstopValues = (e: SExpr) => {
    if (!isForm(e)) return;
    if (head(e) !== "endstop") return e.items.forEach(endstopValues);
    for (const field of e.items.slice(2).filter(isForm)) {
      const expr = field.items[1];
      if (!["frame-offset", "position", "hysteresis"].includes(head(field) ?? "") || !expr || expr.t === "num") continue;
      // Probe a length in the model's own scope, including its imported
      // functions and overrides. The move checks units and converts to mm.
      const name = key + "-length-" + lengths.size;
      lengths.set(name, field);
      probes.push(`(def ${name} (nth (get (at (move ${original(expr)} 0 0)) "origin") 0))`);
    }
  };
  for (const form of metadata) {
    endstopValues(form);
    replace(form, "");
  }
  const visit = (e: SExpr) => {
    if (!isForm(e) || head(e) === "data" || metadata.includes(e)) return;
    if (head(e) === "instance") {
      const clauses = e.items.slice(3).filter(isForm);
      const efforts = clauses.filter(effortClause);
      if (efforts.length > 1 || (efforts.length && !clauses.some(motion))) throw new Error("expected one effort-limits on a joint");
      if (efforts.length) replace(efforts[0], effort(effortClause(efforts[0])!, original));
    }
    e.items.forEach(visit);
  };
  forms.forEach(visit);
  for (const [start, end, replacement] of edits.sort((a, b) => b[0] - a[0])) {
    source = source.slice(0, start) + replacement + source.slice(end);
  }
  return { key, lengths, probesEffort, sketch: false, text: [source, ...probes].join("\n") };
}
