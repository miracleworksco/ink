// Assembles our shared WGSL shaders from viewport/src/ verbatim.
// Mirrors viewport/src/{frame.rs, interp/, shapes.rs}.

import shaderWgsl from '../../src/shader.wgsl?raw';
import commonWgsl from '../../src/lit/common.wgsl?raw';
import eyeWgsl from '../../src/lit/eye.wgsl?raw';
import sheetsWgsl from '../../src/lit/sheets.wgsl?raw';
import planSheetsWgsl from '../../src/lit/plan_sheets.wgsl?raw';
import veilFillWgsl from '../../src/lit/veil_fill.wgsl?raw';
import lampWgsl from '../../src/lit/lamp.wgsl?raw';
import aoWgsl from '../../src/lit/ao.wgsl?raw';
import groundWgsl from '../../src/lit/ground.wgsl?raw';
import shadeWgsl from '../../src/lit/shade.wgsl?raw';
import formulaWalkWgsl from '../../src/lit/formula_walk.wgsl?raw';
import formulaLiveWgsl from '../../src/lit/formula_live.wgsl?raw';
import formulaMarchWgsl from '../../src/lit/formula_march.wgsl?raw';
import interpWgslRaw from '../../src/interp.wgsl?raw';
import preludeWgsl from '../../src/prelude.wgsl?raw';
import gridsWgsl from '../../src/grids.wgsl?raw';
import crossTurnsWgsl from '../../src/cross_turns.wgsl?raw';
import crossSamplingWgsl from '../../src/cross_sampling.wgsl?raw';
import reprojSeedWgsl from '../../src/lit/reproj_seed.wgsl?raw';

import type { InterpConfig } from './bundle';

const TLAS_DEPTH = 19;
const BRICK_DEPTH = 8;
const F_REGS = 63;
const F_WIDE_MAX = 248;
const F_COST = 32;
const SLOPE_COST = 4;
const GRID_DESC = 12;

export function cut(text: string, on: string[]): string {
  const lines = text.split('\n');
  const out = new Array<string>(lines.length);
  for (let i = 0; i < lines.length; i++) {
    let l = lines[i];
    let changed = true;
    while (changed) {
      changed = false;
      for (const m of on) {
        if (l.startsWith(m)) {
          let rest = l.slice(m.length);
          if (rest.startsWith(' //')) rest = rest.slice(1);
          l = rest;
          changed = true;
          break;
        }
      }
    }
    out[i] = l;
  }
  return out.join('\n') + '\n';
}

const DECL = /^(?:@[A-Za-z_]\w*(?:\s*\([^)]*\))?\s*)*(fn|struct|var(?:\s*<[^>]*>)?|const|override|alias)\s+([A-Za-z_]\w*)/;
const IDENT = /[A-Za-z_]\w*/g;
/** A struct's member's name, declared (`name:`, in a struct) or read (`.name`): never a module-scope name it shares. */
const MEMBER = /[A-Za-z_]\w*\s*:/g;
const ACCESS = /\.\s*[A-Za-z_]\w*/g;

/**
 * `code` with only the module-scope declarations its entry points (`@compute`, `@vertex`,
 * `@fragment`) reach, each as written: a pass that shares `shader.wgsl`'s bindings and structs
 * but not its walk (the formulas' plan, the shade) leaves the walk's 1,300 lines out. A name
 * read anywhere in a kept declaration keeps that declaration, so what is cut is never read. (A struct's
 * members' names are not reads: `struct Meta { sky: u32 }` and `meta.sky` keep no `fn sky`.)
 * With `entry`, that entry point alone.
 */
export function liveWgsl(code: string, entry?: string): string {
  // Each declaration's text (with the comments before it), and that text without comments.
  const decls: { text: string; bare: string }[] = [];
  let from = 0;
  let bare = '';
  let depth = 0;
  for (let i = 0; i < code.length; i++) {
    const c = code[i];
    if (c === '/' && code[i + 1] === '/') {
      const end = code.indexOf('\n', i);
      i = end < 0 ? code.length : end - 1;
      continue;
    }
    if (c === '/' && code[i + 1] === '*') {
      // (Block comments nest in WGSL.)
      let open = 1;
      i += 2;
      for (; i < code.length && open > 0; i++) {
        if (code[i] === '/' && code[i + 1] === '*') open++, i++;
        else if (code[i] === '*' && code[i + 1] === '/') open--, i++;
      }
      i--;
      bare += ' ';
      continue;
    }
    bare += c;
    if (c === '{') depth++;
    else if (c === '}') depth--;
    if (depth === 0 && (c === ';' || c === '}')) {
      decls.push({ text: code.slice(from, i + 1), bare });
      from = i + 1;
      bare = '';
    }
  }
  const tail = code.slice(from);
  const byName = new Map<string, number>();
  const roots: number[] = [];
  // What each declaration reads: its text, less its members' names (a struct's own, and `.x`).
  const reads: string[] = decls.map((d) => d.bare.replace(ACCESS, '.'));
  for (let k = 0; k < decls.length; k++) {
    const b = decls[k].bare.trim();
    const m = DECL.exec(b);
    if (m && m[1] === 'struct') {
      const open = reads[k].indexOf('{');
      if (open >= 0) reads[k] = reads[k].slice(0, open) + reads[k].slice(open).replace(MEMBER, ':');
    }
    if (!m) {
      // (A directive, an assertion or a stray `;`: kept, and what it reads.)
      if (b !== '' && b !== ';') roots.push(k);
      continue;
    }
    if (byName.has(m[2])) throw new Error(`liveWgsl: ${m[2]} declared twice`);
    byName.set(m[2], k);
    if (m[1] === 'fn' && /@(?:compute|vertex|fragment)\b/.test(b.slice(0, m.index! + m[0].length)) && (entry === undefined || m[2] === entry)) roots.push(k);
  }
  const live = new Set<number>();
  while (roots.length > 0) {
    const k = roots.pop()!;
    if (live.has(k)) continue;
    live.add(k);
    for (const id of reads[k].match(IDENT) ?? []) {
      const at = byName.get(id);
      if (at !== undefined && !live.has(at)) roots.push(at);
    }
  }
  let out = '';
  for (let k = 0; k < decls.length; k++) if (live.has(k)) out += decls[k].text;
  return out + tail;
}

export interface ShaderSpec {
  geoHi?: boolean;
  bounded?: boolean;
  needNormal?: boolean;
  /** The eye's passes: a box's hit's normal put off to the walk's end (shader.wgsl `finish_normal`; frame.rs `Switches::defer_normal`). */
  deferNormal?: boolean;
  eyeRay?: boolean;
  seamWalls?: boolean;
  canCap?: boolean;
  opsReg64?: boolean;
  /** A moving picture's rays in singles alone (shader.wgsl `FAST_F32`): never a resting picture's. */
  fastF32?: boolean;
  sheetsFaces?: number;
  /** The faces the clear walls keep (sheets.wgsl `SHEETS_KEEP`): 16, moving and at rest alike. */
  sheetsKeep?: number;
  /** A pass that may be given a proxy's size (common.wgsl `USE_LOD`; frame.rs `Switches::no_lod`). */
  useLod?: boolean;
  /** Some clear body's look may be dull (sheets.wgsl `CLEAR_DULL`). */
  clearDull?: boolean;
  /** Threads per workgroup for `begin_group`/`end_group` (`GROUP_SIZE`, 64 by default). */
  groupSize?: number;
  /** Room for a walk's way back up its tree of bodies (common.wgsl `Leaves`): the deepest tree it walks, less one. */
  treeStack?: number;
  /** Room for a walk's way back up a body's tree of blocks (shader.wgsl `BRICK_DEPTH`): the deepest body it walks (at most 8). */
  brickDepth?: number;
}

/** Between the eye's pass and the clear walls': the tiles to draw (lit/plan_sheets.wgsl; frame.rs `PLAN_SHEETS`). */
export const PLAN_SHEETS_WGSL = planSheetsWgsl;
/** A moving picture's ghosts traced a pixel a block, given to the block's others (lit/veil_fill.wgsl; frame.rs `VEIL_FILL`). */
export const VEIL_FILL_WGSL = veilFillWgsl;

function firstHit(opts: ShaderSpec & { fused: boolean; changing?: boolean; parked?: boolean; ground?: boolean }): string {
  const header =
    `const MAXSTEPS: u32 = 4096u;\n` +
    `const TREE_STACK: u32 = ${opts.treeStack ?? TLAS_DEPTH}u;\n` +
    `const BRICK_DEPTH: u32 = ${opts.brickDepth ?? BRICK_DEPTH}u;\n` +
    `const SLICE: f32 = 1.0;\n` +
    `const SLICE_GROW: f32 = 8.0;\n` +
    `const SLICES: u32 = 3u;\n` +
    `const BY_AXIS: bool = false;\n` +
    `const BOUNDED: bool = ${opts.bounded ?? false};\n` +
    `const NEED_NORMAL: bool = ${opts.needNormal ?? true};\n` +
    `const DEFER_NORMAL: bool = ${opts.deferNormal ?? false};\n` +
    `const EYE_RAY: bool = ${opts.eyeRay ?? false};\n` +
    `const SEAM_WALLS: bool = ${opts.seamWalls ?? false};\n` +
    `const CAN_CAP: bool = ${opts.canCap ?? true};\n` +
    `const OPS_REG64: bool = ${opts.opsReg64 ?? false};\n` +
    `const FAST_F32: bool = ${opts.fastF32 ?? false};\n` +
    `const SHEETS_FACES: u32 = ${opts.sheetsFaces ?? 32}u;\n` +
    `const SHEETS_KEEP: u32 = ${opts.sheetsKeep ?? 16}u;\n` +
    `const USE_LOD: bool = ${opts.useLod ?? true};\n` +
    `const CLEAR_DULL: bool = ${opts.clearDull ?? true};\n` +
    `const GROUP_SIZE: u32 = ${opts.groupSize ?? 64}u;\n` +
    `const STACK_SHARED: bool = true;\n` +
    `const STACK_WORDS: u32 = ${(opts.treeStack ?? TLAS_DEPTH) * (opts.groupSize ?? 64)}u;\n`;
  const on: string[] = [opts.fused ? '//F:' : '//D:'];
  if (opts.geoHi) on.push('//H:');
  if (opts.changing) on.push('//K:');
  if (opts.parked) on.push('//Q:', '//LIVE:');
  if (opts.ground) on.push('//GROUND:');
  return header + cut(shaderWgsl, on);
}

/**
 * `code` with its walk's stack in the group's memory (common.wgsl `STACK_SHARED`), unless the formulas'
 * registers take that memory (interp.wgsl `fw`, 16 KiB of WebGPU's least 16 KiB): then each thread's own.
 */
export function placeStack(code: string): string {
  if (!code.includes('var<workgroup> fw')) return code;
  return code
    .replace('const STACK_SHARED: bool = true;\n', 'const STACK_SHARED: bool = false;\n')
    .replace(/const STACK_WORDS: u32 = \d+u;\n/, 'const STACK_WORDS: u32 = 1u;\n');
}

const ALL_MINE = 'fn changing_mine(k: u32) -> bool {\n  return true;\n}\n';

/**
 * The sizes most machines' formulas fit, and their paints', the least first. One within them is interpreted by theirs:
 * so the shaders most machines draw a first picture with are the same few texts, made once and ahead (`firstShaders`).
 */
export const COMMON_FORMULAS: readonly InterpConfig[] = [
  { wide: false, slots: 0, slope_slots: 0 },
  { wide: false, slots: 32, slope_slots: 32 },
  { wide: true, slots: 80, slope_slots: 80 },
];
export const COMMON_PAINTS: readonly InterpConfig[] = [
  { wide: false, paint_wide: false, paint_regs: 32 },
  { wide: false, paint_wide: false, paint_regs: F_REGS },
  { wide: true, paint_wide: true, paint_regs: F_REGS },
].map((c) => ({ ...c, slots: 0, slope_slots: 0, paint_slots: 0, paint_grids: false }));

/** With `mine`, the interpreter marches those formulas alone (interp.rs `wgsl_mine`), beside compiled groups. */
export function buildInterpWgsl(own: InterpConfig, mine?: number[]): string {
  const cfg = (mine ? null : COMMON_FORMULAS.find((c) => c.wide === own.wide && c.slots >= own.slots && c.slope_slots >= own.slope_slots)) ?? own;
  const text = interpText(cfg, F_REGS, 64, true);
  if (!mine) return text;
  if (!text.includes(ALL_MINE)) throw new Error("interp.wgsl's changing_mine");
  const marched =
    mine.length === 0
      ? 'fn changing_mine(k: u32) -> bool {\n  return false;\n}\n'
      : `fn changing_mine(k: u32) -> bool {\n  switch k {\n    case ${mine.map((k) => `${k}u`).join(', ')}: { return true; }\n    default: { return false; }\n  }\n}\n`;
  return text.replace(ALL_MINE, marched);
}

/**
 * The interpreter's text for `shade_paint` (interp.rs `Text::shade_paint`): its groups of 32
 * (shade.wgsl), the wide file only where a paint needs it, the paints' registers and spill slots,
 * their grids only where one reads one. (A bundle from before these were written: every register,
 * the formulas' slots, grids.)
 */
export function buildShadePaintInterpWgsl(cfg: InterpConfig, sharedPaint = false): string {
  const wide = cfg.wide && Boolean(cfg.paint_wide);
  const slots = cfg.paint_slots ?? cfg.slots;
  const grids = cfg.paint_grids ?? true;
  const own = Math.min(cfg.paint_regs ?? F_REGS, F_REGS);
  const common = slots === 0 && !grids ? COMMON_PAINTS.find((c) => c.wide === wide && c.paint_regs! >= own) : undefined;
  return interpText({ wide, slots, slope_slots: 0 }, common?.paint_regs ?? Math.max(own, 8), 32, grids, sharedPaint);
}

// (interp.rs `wgsl`.)
function interpText(cfg: InterpConfig, regs: number, lanes: number, grids: boolean, sharedPaint = false): string {
  const runIdx = interpWgslRaw.indexOf('// RUN:');
  const endIdx = interpWgslRaw.indexOf('// END');
  const spills = (s: string) => (cfg.slots > 0 ? s.replaceAll('//V:', '').replaceAll('//VP:', '') : s);
  const files = cfg.wide ? F_WIDE_MAX : 1;
  const slopePriv = cfg.wide ? F_WIDE_MAX : 1;
  const run = interpWgslRaw.slice(runIdx, endIdx);
  const loop = cfg.wide
    ? spills(run).replaceAll('fw_', 'fx_')
    : 'fn fx_run(at: u32, p: vec3f, pieces: u32) -> f32 {\n  return 1.0;\n}\n';
  // Dynamic indexing of private paint registers spills on Radeon. The two paint
  // passes can use the interpreter's existing column per lane (32 × 63 floats).
  const paintRegs =
    lanes === 32 && !sharedPaint
      ? 'var<private> fp_r: array<f32, F_REGS>;\nfn fp_get(r: u32) -> f32 {\n  return fp_r[f_reg(r)];\n}\nfn fp_set(r: u32, v: f32) {\n  fp_r[f_reg(r)] = v;\n}\n'
      : 'fn fp_get(r: u32) -> f32 {\n  return fw_get(r);\n}\nfn fp_set(r: u32, v: f32) {\n  fw_set(r, v);\n}\n';
  // (A paint's grid read, or none where no paint reads one: interp.rs `paint_grids`.)
  const paintGrids = grids
    ? 'fn fp_grid(id: u32, m: u32, q: vec3f) -> f32 {\n  return grid_value(id, m, q);\n}\n'
    : 'fn fp_grid(id: u32, m: u32, q: vec3f) -> f32 {\n  return 0.0;\n}\n';
  const gridsText = `const GRID_DESC: u32 = ${GRID_DESC}u;\n${gridsWgsl}`;
  return (
    `const F_REGS: u32 = ${regs}u;\n` +
    `const F_LANES: u32 = ${lanes}u;\n` +
    `const F_WIDE: u32 = ${files}u;\n` +
    `const F_SLOPE_PRIV: u32 = ${slopePriv}u;\n` +
    `const F_SPILL: u32 = ${Math.max(cfg.slots, 1)}u;\n` +
    `const F_SPILLD: u32 = ${Math.max(cfg.slope_slots, 1)}u;\n` +
    `const F_COST: u32 = ${F_COST}u;\n` +
    spills(interpWgslRaw) +
    loop +
    paintRegs +
    paintGrids +
    preludeWgsl +
    gridsText
  );
}

function crossSampling(): string {
  return (
    crossTurnsWgsl +
    `const CROSS_STEP: f32 = 0.02;\n` +
    `const CROSS_FINER: f32 = 8.0;\n` +
    `const CROSS_FINE_STEPS: f32 = 32768.0;\n` +
    `const CHANGING_SLOPE_COST: u32 = ${SLOPE_COST}u;\n` +
    `var<private> changing_unsure: bool = false;\n` +
    `var<private> changing_defer: bool = false;\n` +
    crossSamplingWgsl
  );
}

// Sanitize legacy exported formula WGSL where Rust's Debug for ±f32::MAX emitted
// 3.4028235e38 (which rounds above IEEE-754 f32::MAX and is rejected by Chrome Tint).
function sanitizeFormulaWgsl(code: string): string {
  return code.includes('3.4028235e38') ? code.replaceAll('3.4028235e38', '3.4028234e38') : code;
}

/** With `entry`, that entry point alone and what it reaches (`liveWgsl`): its bindings are `bindingsOf` the text. */
export function buildLitChanging(
  fused: boolean,
  own: string,
  changing: string | null,
  extraMarks: string[] = [],
  spec: ShaderSpec = {},
  entry?: string,
): string {
  const marks = changing ? ['//N:', '//K:', ...extraMarks] : ['//N:', ...extraMarks];
  const code = placeStack(
    firstHit({ fused, changing: changing !== null, ...spec }) +
    cut(commonWgsl + own, marks) +
    (changing ? sanitizeFormulaWgsl(changing) + crossSampling() : ''),
  );
  return entry === undefined ? code : liveWgsl(code, entry);
}

/**
 * The clear walls' pass (frame.rs `lit_sheets`): a resting picture's or a moving one's (`//M:`, in
 * singles; as many faces as at rest, so stopping shows no layer moving did not). `marches`: some clear or ghosted body is drawn from formulas
 * `changing` marches (`//X:`); else `changing` is at most a clear part's paint.
 * `leavePaint`: without either, each pixel that needs them is left to a pass that has them: `sheets_paint`,
 * or (any part made a ghost) `entry` `sheets_left`, which marches a body only from its first marched box on.
 */
export function buildLitSheets(
  fused: boolean,
  changing: string | null,
  moving: boolean,
  marches: boolean,
  spec: ShaderSpec = {},
  leavePaint = false,
  entry?: string,
): string {
  const marching = marches && changing !== null;
  const marks = [
    ...(moving ? ['//M:'] : []),
    marching ? '//X:' : '//NX:',
    ...(leavePaint ? ['//Y:', '//L:'] : []),
    ...(entry === 'sheets_left' ? ['//L:', '//XL:'] : []),
  ];
  const own: ShaderSpec = moving ? { fastF32: true } : {};
  return liveWgsl(
    buildLitChanging(fused, sheetsWgsl, changing, marks, {
      ...spec,
      needNormal: true,
      eyeRay: true,
      seamWalls: true,
      canCap: false,
      groupSize: marching ? 16 : 64,
      ...own,
    }),
    entry,
  );
}

/**
 * Shade pass only calls `changing_paint` (never `crossSampling`), keeping register pressure low.
 * `grain`: some look has a grain (looks.rs `Finish`), so the `//B:` lines are in (they read `insts`, binding 2).
 * `leavePaint`: a shade without paint (`paint` null) that leaves each painted pixel to `shade_paint`
 * (shade.wgsl `//Y:`), whose code is this with the paint: `shade_paint` alone.
 */
export function buildLitShade(fused: boolean, paint: string | null, withAo: boolean, spec: ShaderSpec = {}, grain = false, leavePaint = false): string {
  // (`//W:`: a moving picture's shade keeps what the display's history is keyed by: display.wgsl `hit_of`.)
  // (`//G:`: the floor's ambient shade, read from its map: lit/ground.wgsl, ground.ts.)
  const extra = [...(withAo ? ['//A:'] : []), ...(grain ? ['//B:'] : []), ...(leavePaint ? ['//Y:'] : []), '//I:', '//W:', '//G:'];
  const marks = paint ? ['//N:', '//K:', ...extra] : ['//N:', ...extra];
  const unitsFn = 'fn changing_units(steps: u32, points: u32) -> u32 {\n  return (steps * points + 255u) / 256u;\n}\n';
  return liveWgsl(
    placeStack(
      firstHit({ fused, changing: false, ...spec }) +
      commonWgsl +
      cut(shadeWgsl, marks) +
      (paint ? sanitizeFormulaWgsl(paint) + unitsFn : ''),
    ),
    paint ? 'shade_paint' : undefined,
  );
}

/** Floor shadows use fitted surfaces and the boxes enclosing formula surfaces (frame.rs `ground_text`). */
export function buildLitGround(fused: boolean, spec: ShaderSpec = {}): string {
  const code = firstHit({ fused, ground: true, ...spec }) + commonWgsl + groundWgsl;
  return liveWgsl(placeStack(cut(code, ['//CACHE:'])), 'ground_cast');
}

/** The bindings a pass's code declares (after `liveWgsl`: those its entry point reaches, which a bind group must give). */
export function bindingsOf(code: string): number[] {
  // (At a line's start: not one a mark left as a comment.)
  return [...code.matchAll(/^\s*@group\(0\)\s*@binding\((\d+)\)/gm)].map((m) => Number(m[1])).sort((a, b) => a - b);
}

/**
 * `own` (the eye's or the lamp's), its boxes left to the formulas' passes; with none, those passes' plan
 * (`fplan_*`, `fleave_*`). With `entry`, that entry point alone (`liveWgsl`). `extraMarks`: `own`'s lines
 * of a moving picture's pass parked too (the lamp's quads: `['//M:', '//QM:']`; frame.rs never builds them).
 */
export function buildLitParked(fused: boolean, own: string, spec: ShaderSpec = {}, entry?: string, extraMarks: string[] = []): string {
  return liveWgsl(
    placeStack(
      firstHit({ fused, parked: true, ...spec }) +
      commonWgsl +
      cut(formulaWalkWgsl, ['//Q:', '//LIVE:']) +
      cut(own, ['//Q:', ...extraMarks]),
    ),
    entry,
  );
}

/**
 * A formula march's text (frame.rs `lit_formula_march_group`); `group`: its shader's group in a march
 * binned by group (its boxes alone, lit/formula_march.wgsl `F_GROUP`), else every box offered.
 */
export function buildLitFormulaMarch(fused: boolean, changing: string, stage = 0, spec: ShaderSpec = {}, group: number | null = null): string {
  return placeStack(
    firstHit({ fused, ...spec }) +
    commonWgsl +
    `const F_STAGE: u32 = ${stage}u;\nconst F_GROUP: u32 = ${group ?? 0xffffffff}u;\n` +
    formulaWalkWgsl +
    formulaMarchWgsl +
    sanitizeFormulaWgsl(changing) +
    crossSampling(),
  );
}

/** The formulas (compiled/wgsl.rs) an entry of a march's text reads: a march their values, the normals their slopes. */
const READS = { fmarch: /^fn changing\d+\(/, fnormal: /^fn changing\d+_slope\(/ };
const FORMULA = /^fn changing\d+(?:_slope)?\(/;

/**
 * One entry of a formula march's text, `code`, alone. (A browser reads a text on the thread that draws, some 0.4 ms a
 * thousand characters: a group's, whole, is up to 1.4 million, of which its march reads 0.4.)
 */
export function marchWgsl(code: string, entry: 'fmarch' | 'fnormal'): string {
  // (Its formulas, most of it, are set aside, each from a line's start to the brace at one: `liveWgsl` looks at every
  // letter. The first of them stands there for all, by the names they read but their steps'.)
  let own = '';
  let first = '';
  const rest = code.split(/^(?=fn changing)/m).map((f) => {
    if (!FORMULA.test(f)) return f;
    const end = f.indexOf('\n}\n') + 3;
    if (!READS[entry].test(f)) return f.slice(end);
    own += f.slice(0, end);
    if (first !== '') return f.slice(end);
    first = f.slice(0, f.indexOf('(') + 1);
    return `${first}) { STANDS_FOR_ALL }\n${f.slice(end)}`;
  }).join('');
  if (first === '') return liveWgsl(code, entry);
  const names = [...new Set(own.match(/\b(?![vd]\d)[A-Za-z_]\w*/g))].join('; ');
  return liveWgsl(rest.replace('STANDS_FOR_ALL', names), entry).replace(`${first}) { ${names} }\n`, () => own);
}

/** The formulas of a group's text that read a moment: those of the parts that bend as the model plays. */
export function bendingIds(code: string): number[] {
  return code.split(/^(?=fn )/m).flatMap((f) => {
    const id = /^fn changing(\d+)\(/.exec(f);
    return id && f.includes('changing_moment(') ? [Number(id[1])] : [];
  });
}

/** A group's text with the formulas `ids` alone, and marked as marching those. */
export function formulasOf(code: string, ids: number[]): string {
  const own = new Set(ids);
  return code.split(/^(?=fn )/m).filter((f) => {
    const id = /^fn changing(\d+)(?:_slope)?\(/.exec(f);
    return !id || own.has(Number(id[1]));
  }).join('')
    .replace(/^.*\{ return changing(\d+)(?:_slope)?\(p, pieces\); \}\n/gm, (line, id) => (own.has(Number(id)) ? line : ''))
    .replace(/case [^:]*: \{ return true; \}/, `case ${ids.map((k) => `${k}u`).join(', ')}: { return true; }`);
}

/** The most shaders the parts in windows are asked by at a moment: each is a pass more a layer. */
const LIVE_SHADERS = 3;

/**
 * The ranges' text (shapes.rs `wgsl_ranges`) as one for each shape of part, LIVE_SHADERS at most, each saying whose cells it
 * asks (`ranged_mine`): a driver makes them side by side, and one of two shapes in over twice the time of either (an RTX
 * 3080, a harness's ribbon and its cores: 1.2 to 1.9 s, 0.7 each).
 */
export function rangesApart(ranges: string): string[] {
  const parts = ranges.split(/^(?=fn |const )/m);
  const shapeOf = (f: string) => /^fn changing(\d+)_ranged\(/.exec(f)?.[1];
  const shapes = parts.filter((f) => shapeOf(f) !== undefined).sort((a, b) => b.length - a.length);
  const listed = /while i < (\d+)u/.exec(ranges);
  if (shapes.length < 2 || !listed) return [ranges];
  // (The table's first words: a part's formula, its shape, and where its own words begin.)
  const table = [...ranges.matchAll(/^const RANGED\d+: [^(]*\(([^)]*)\)/gm)].flatMap((m) => m[1].split(', ').map((w) => Number.parseInt(w, 10)));
  const bins = Array.from({ length: Math.min(LIVE_SHADERS, shapes.length) }, () => ({ size: 0, own: new Set<string>() }));
  for (const f of shapes) {
    const least = bins.reduce((a, b) => (b.size < a.size ? b : a));
    least.size += f.length;
    least.own.add(shapeOf(f)!);
  }
  // (A part asked by none would be drawn nowhere: every one's shape is among the texts, or they are left as one.)
  const asked = Array.from({ length: Number(listed[1]) / 3 }, (_, i) => ({ id: table[3 * i], shape: String(table[3 * i + 1]) }));
  if (!asked.every(({ id, shape }) => Number.isInteger(id) && bins.some(({ own }) => own.has(shape)))) return [ranges];
  return bins.map(({ own }) => {
    const ids = asked.filter(({ shape }) => own.has(shape)).map(({ id }) => `${id}u`);
    const mine = `fn ranged_mine(k: u32) -> bool {\n  switch k {\n    case ${ids.join(', ')}: { return true; }\n    default: { return false; }\n  }\n}\n`;
    return parts.filter((f) => own.has(shapeOf(f) ?? '') || shapeOf(f) === undefined).join('')
      .replace(/^.*\{ return changing(\d+)_ranged\(.*\n/gm, (line, shape) => (own.has(shape) ? line : '')) + mine;
  });
}

/** Which cells of the parts in windows hold any of them at a moment (lit/formula_live.wgsl), by `ranges` (`compiled_ranges`), its `iv_round` in place of theirs. */
export function buildLitFormulaLive(fused: boolean, ranges: string, entry: 'flive' | 'flive_next', spec: ShaderSpec = {}): string {
  const at = ranges.indexOf('fn iv_round(');
  const own = at < 0 ? ranges : ranges.slice(0, at) + ranges.slice(ranges.indexOf('\n}\n', at) + 3);
  return liveWgsl(placeStack(firstHit({ fused, ...spec }) + commonWgsl + cut(formulaWalkWgsl, ['//LIVE:']) + formulaLiveWgsl + sanitizeFormulaWgsl(own) +
    (own.includes('fn ranged_mine(') ? '' : 'fn ranged_mine(k: u32) -> bool {\n  return true;\n}\n')), entry);
}

/** The most groups' shaders a march bins its boxes among (frame.rs `F_MAX_GROUPS`). */
export const F_MAX_GROUPS = 32;
/** The most formulas binning may tell apart, in one switch (shapes.rs `formula_group_wgsl`; Tint: 16,383 cases). */
const BIN_MOST_CASES = 12_000;

/**
 * The formulas a march shader's text marks its own (shapes.rs `Moving::text`, interp.rs `wgsl_mine`:
 * its `changing_mine`): null where it marks every one.
 */
export function formulaMineIds(code: string): number[] | null {
  const at = code.indexOf('fn changing_mine(k: u32) -> bool {');
  if (at < 0) return null;
  const body = code.slice(at, code.indexOf('\n}\n', at));
  if (/^\s*return true;/m.test(body)) return null;
  const cases = /case ([^:]*):/.exec(body);
  return cases ? cases[1].split(',').map((c) => Number.parseInt(c.trim(), 10)) : [];
}

/**
 * The group whose shader marches each formula a march's shaders mark theirs (shapes.rs
 * `formula_group_wgsl`): null where binning cannot tell the groups apart (one shader, more than
 * F_MAX_GROUPS, a formula two mark or one marks every formula, too many for one switch).
 */
export function formulaGroupWgsl(mines: (number[] | null)[]): string | null {
  if (mines.length < 2 || mines.length > F_MAX_GROUPS || mines.some((m) => m === null)) return null;
  const all = (mines as number[][]).flat();
  if (all.length > BIN_MOST_CASES || new Set(all).size !== all.length) return null;
  let out = 'fn formula_group(k: u32) -> u32 {\n  switch k {\n';
  (mines as number[][]).forEach((ids, g) => {
    if (ids.length > 0) out += `    case ${ids.map((k) => `${k}u`).join(', ')}: { return ${g}u; }\n`;
  });
  return out + '    default: { return 0xffffffffu; }\n  }\n}\n';
}

/** The most groups' shaders a walk bins its boxes among as it parks them (lit/formula_walk.wgsl `f_direct_bin`); past it, `fbin_*`. */
export const F_DIRECT_GROUPS = 8;

/**
 * What a walk bins its boxes by as it parks them (lit/formula_walk.wgsl `f_group_lut`): a byte a formula, its
 * group (0xff: none), four a word, and how many formulas they tell. Null where binning cannot tell the groups
 * apart (`formulaGroupWgsl`), they are more than F_DIRECT_GROUPS, or they mark no formula.
 */
export function formulaGroupLut(mines: (number[] | null)[]): { groups: number; count: number; words: Uint32Array<ArrayBuffer> } | null {
  if (mines.length < 2 || mines.length > F_DIRECT_GROUPS || mines.some((m) => m === null)) return null;
  const all = (mines as number[][]).flat();
  if (all.length === 0 || new Set(all).size !== all.length || all.some((k) => !Number.isInteger(k) || k < 0)) return null;
  const count = all.reduce((a, k) => Math.max(a, k), 0) + 1;
  const bytes = new Uint8Array(Math.ceil(count / 4) * 4).fill(0xff);
  (mines as number[][]).forEach((ids, g) => {
    for (const k of ids) bytes[k] = g;
  });
  // (Little-endian words, as the GPU reads them: formula k in byte k & 3 of word k >> 2.)
  const words = new Uint32Array(bytes.length / 4);
  for (let i = 0; i < words.length; i++) {
    words[i] = (bytes[4 * i] | (bytes[4 * i + 1] << 8) | (bytes[4 * i + 2] << 16) | (bytes[4 * i + 3] << 24)) >>> 0;
  }
  return { groups: mines.length, count, words };
}

/**
 * A frame's clears as dispatches (the player's one compute pass a frame: a `clearBuffer` would end it):
 * `left`'s counters (frame.rs `LEFT_BYTES`) and the formulas' (`fctl` and the groups', frame.rs
 * `FORMULA_CTL_BYTES`) with `clear_frame`, `left`'s alone with `clear_left`, the formulas' alone with
 * `clear_fatom`, and the painted pixels' count (common.wgsl `PAINTED`) with `clear_painted`.
 */
export const CLEAR_WGSL = `@group(0) @binding(42) var<storage, read_write> left: array<atomic<u32>>;
@group(0) @binding(52) var<storage, read_write> fatom: array<atomic<u32>>;
const LEFT_WORDS: u32 = 80u;
const CTL_WORDS: u32 = ${16 + 3 * F_MAX_GROUPS}u;
fn clear_left_words(lane: u32) {
  for (var i = lane; i < LEFT_WORDS; i += 64u) {
    atomicStore(&left[i], 0u);
  }
}
fn clear_fatom_words(lane: u32) {
  for (var i = lane; i < CTL_WORDS; i += 64u) {
    atomicStore(&fatom[i], 0u);
  }
}
@compute @workgroup_size(64)
fn clear_frame(@builtin(local_invocation_index) lane: u32) {
  clear_left_words(lane);
  clear_fatom_words(lane);
}
@compute @workgroup_size(64)
fn clear_left(@builtin(local_invocation_index) lane: u32) {
  clear_left_words(lane);
}
@compute @workgroup_size(64)
fn clear_fatom(@builtin(local_invocation_index) lane: u32) {
  clear_fatom_words(lane);
}
@compute @workgroup_size(1)
fn clear_painted() {
  atomicStore(&left[15u], 0u);
}
`;

/** The binning of a march's boxes by group (frame.rs `lit_formula_bin_with`): `entry` alone, `groups` `formulaGroupWgsl`'s. */
export function buildLitFormulaBin(fused: boolean, groups: string, entry: 'fbin_count' | 'fbin_scatter', spec: ShaderSpec = {}): string {
  return liveWgsl(placeStack(firstHit({ fused, parked: true, ...spec }) + commonWgsl + cut(formulaWalkWgsl, ['//Q:', '//J:', '//LIVE:']) + groups), entry);
}

/**
 * The eye's pass as drawn (frame.rs `eye_text`): with the moving picture's body guesses
 * (`//P:`, binding 32), written first by `REPROJ_SEED_WGSL` (lit/pre.rs). `RAW_PASSES.eye`,
 * without them, is the formula pass's `eye_again`. Marked pure so a bundle that uses no shader
 * (the desktop app's SpaceMouse device check) drops them.
 */
export const EYE_WITH_SEEDS = /* @__PURE__ */ cut(eyeWgsl, ['//P:']);
export const LAMP_WITH_SEEDS = /* @__PURE__ */ cut(lampWgsl, ['//P:']);
export const REPROJ_SEED_WGSL = /* @__PURE__ */ cut(reprojSeedWgsl, ['//W:']);

export const RAW_PASSES = {
  eye: eyeWgsl,
  sheets: sheetsWgsl,
  lamp: lampWgsl,
  ao: aoWgsl,
  shade: shadeWgsl,
};
