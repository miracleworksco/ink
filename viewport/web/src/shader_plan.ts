// Which passes a scene compiles, from its manifest alone (`shaderPlan`), and the passes made of them
// (`Passes`): what the player draws a frame with.

import type { SceneManifest } from './bundle';
import { stackCapOf } from './nav';
import {
  EYE_WITH_SEEDS,
  LAMP_WITH_SEEDS,
  PLAN_SHEETS_WGSL,
  RAW_PASSES,
  buildInterpWgsl,
  buildShadePaintInterpWgsl,
  buildLitChanging,
  buildLitFormulaMarch,
  buildLitFormulaBin,
  formulaGroupWgsl,
  formulaGroupLut,
  formulaMineIds,
  buildLitGround,
  buildLitParked,
  buildLitSheets,
  buildLitShade,
  bindingsOf,
} from './shaders';

/** A compiled pass and its bind group (null till bound: `Renderer.bindPass`). */
export interface Pass {
  label?: string;
  pipeline: GPUComputePipeline;
  bindings: number[];
  group: GPUBindGroup | null;
}

/** A pass to compile (`shaderPlan`). */
export interface PassJob {
  label: string;
  entry: string;
  code: string;
  bindings: number[];
}

/** What of a scene's payload its passes' code depends on (`shaderPlan`). */
export interface PlanFlags {
  useGeoHi: boolean;
  opsReg64: boolean;
  hasClear: boolean;
}

export type ShaderPlan = ReturnType<typeof shaderPlan>;

export function sameFlags(a: PlanFlags, b: PlanFlags): boolean {
  return a.useGeoHi === b.useGeoHi && a.opsReg64 === b.opsReg64 && a.hasClear === b.hasClear;
}

export interface FormulaPasses {
  eyeAgain: Pass;
  lampAgain: Pass;
  planMarch: Pass;
  planWalk: Pass;
  leaveEye: Pass;
  leaveLamp: Pass;
  planBin: Pass;
  planGroups: Pass;
  /** Before a march of boxes the walk binned by group as it parked them (`directBin`): `fplan_direct`. */
  planDirect: Pass;
  marches: Pass[];
  /** Where several groups' shaders march, each its group's boxes alone: the passes binning them (`fbin_count`, `fbin_scatter`). */
  bin: [Pass, Pass] | null;
  /**
   * The walk bins its boxes by group as it parks them (2 to F_DIRECT_GROUPS groups' shaders, their formulas'
   * groups at the end of `fmem`: lit/formula_walk.wgsl `f_direct_bin`): no `fbin_*` passes, no `bin`.
   */
  directBin: boolean;
  settle: Pass;
  normals: Pass[];
  /** Same group indices and bins, with a sampled march for the interpreter's group. */
  moving?: { marches: Pass[]; normals: Pass[] };
}

/** A scene's passes (`WebGpuPlayer.loadBundle`): each null till made (a moving picture's after the first picture, AO's when it is on). */
export interface Passes {
  eye: Pass | null;
  /** A moving picture's eye: its rays in singles (`FAST_F32`), never a resting picture's or a pick's. */
  eyeFast: Pass | null;
  /** A moving picture's later walks of the eye among the formulas' rounds (`eye_again`, `FAST_F32`), as `eyeFast`. */
  eyeAgainFast: Pass | null;
  /** The lamp's later walks of a moving picture's parked quads, in singles as `lampFast` is. */
  lampAgainFast: Pass | null;
  /**
   * A frame's clears as dispatches in its one compute pass (shaders.ts `CLEAR_WGSL`): `left`'s and the formulas'
   * counters, `left`'s alone, the formulas' alone, the painted pixels' count.
   */
  clears: { frame: Pass; left: Pass; fatom: Pass; painted: Pass | null } | null;
  /** The clear walls (`sheets_tiled`: a group a tile the eye's pass listed), a resting picture's and a moving one's. */
  sheets: Pass | null;
  sheetsPaint: Pass | null;
  sheetsFast: Pass | null;
  sheetsFastPaint: Pass | null;
  /** The clear walls where an override changes a part's look (`sheetsOverrideJob`, made when first asked for). */
  sheetsOverride: Pass | null;
  /** Between the eye's pass and the clear walls': the tiles to draw (`plan_sheets`). */
  planSheets: Pass | null;
  lamp: Pass | null;
  lampFast: Pass | null;
  ao: Pass | null;
  aoFast: Pass | null;
  /** The floor's map's rays (ground.ts), made after the first picture. */
  ground: Pass | null;
  /** The shade without AO and with. */
  shade: [Pass, Pass | null] | null;
  /**
   * A scene with paint: its painted pixels, which the shade leaves (shade.wgsl `//Y:`), drawn with
   * their paint 32 a group (`shade_paint`, without AO and with), after `plan_paint` plans the groups.
   */
  shadePaint: [Pass, Pass | null] | null;
  planPaint: Pass | null;
  formula: FormulaPasses | null;
}

export function noPasses(): Passes {
  return {
    eye: null, eyeFast: null, eyeAgainFast: null, lampAgainFast: null, clears: null,
    sheets: null, sheetsPaint: null, sheetsFast: null, sheetsFastPaint: null, sheetsOverride: null, planSheets: null,
    lamp: null, lampFast: null, ao: null, aoFast: null, ground: null, shade: null, shadePaint: null, planPaint: null, formula: null,
  };
}

/** Every pass made, each once (to bind them all again: `Renderer.rebindAll`). */
export function allPasses(p: Passes): Pass[] {
  const out: Pass[] = [];
  const add = (...ps: (Pass | null | undefined)[]) => {
    for (const x of ps) if (x) out.push(x);
  };
  add(p.eye, p.eyeFast, p.eyeAgainFast, p.lampAgainFast);
  if (p.clears) add(p.clears.frame, p.clears.left, p.clears.fatom, p.clears.painted);
  add(p.sheets, p.sheetsPaint, p.sheetsFast, p.sheetsFastPaint, p.sheetsOverride, p.planSheets, p.lamp, p.lampFast, p.ao, p.aoFast, p.ground);
  add(...(p.shade ?? []), ...(p.shadePaint ?? []), p.planPaint);
  const f = p.formula;
  if (f) {
    add(f.eyeAgain, f.lampAgain, f.planMarch, f.planWalk, f.leaveEye, f.leaveLamp, f.settle, f.planBin, f.planGroups, f.planDirect);
    add(...f.marches, ...(f.bin ?? []), ...f.normals);
  }
  if (f?.moving) add(f.moving.marches.at(-1), f.moving.normals.at(-1));
  return out;
}

const TINT_SAFE_SWITCH_CASES = 12_000; // Chrome Tint hard limit is 16,383 cases per switch

function exceedsTintSwitchLimit(code: string | null | undefined): boolean {
  if (!code || code.length < 150_000) return false;
  let count = 0;
  let pos = 0;
  while ((pos = code.indexOf('case ', pos)) !== -1) {
    count++;
    if (count > TINT_SAFE_SWITCH_CASES) return true;
    pos += 5;
  }
  return false;
}

function job(label: string, entry: string, code: string, bindings = bindingsOf(code)): PassJob {
  return { label, entry, code, bindings };
}

// A fixed library per device arithmetic mode. Stack arrays need compile-time sizes. Keep a
// compact moving walk (less shared memory) and one that covers the format's full 19/8 limits.
// Keep the common walk free of both overflow texture fetches and the spilled Boolean
// stack. A single wide fallback covers either overflow (makeGeoHi supplies an empty texel).
const compact = { treeStack: 12, brickDepth: 3 };
const thinGlass = { treeStack: 4, brickDepth: 3 };
const sheetsBindings = [0, 1, 2, 4, 5, 7, 20, 21, 25, 40, 42];

function makeLibrary(fused: boolean, wide: boolean) {
  const walk = { geoHi: wide, opsReg64: !wide, bounded: false };
  const jobs: PassJob[] = [];
  const add = (j: PassJob) => { jobs.push(j); return j; };
  const both = <T>(make: (flag: boolean) => T) => {
    const off = make(false), on = make(true);
    return (flag: boolean) => flag ? on : off;
  };
  const eye = { ...walk, deferNormal: true, eyeRay: true };
  const lamp = { ...walk, needNormal: false, canCap: false, useLod: false };
  const ao = { ...lamp, bounded: true, canCap: true };
  const walls = { ...walk, useLod: false };
  const scene = both((parked) => {
    const ray = (label: string, entry: string, source: string, spec: typeof walk, marks: string[] = []) =>
      add(job(label, entry, parked
        ? buildLitParked(fused, source, spec, entry, marks)
        : buildLitChanging(fused, source, null, marks, spec, entry)));
    // Register resting first-picture passes before moving passes so `warmBase` warms
    // first-frame shaders before camera-drag shaders.
    const eyePass = ray('eye', 'eye', EYE_WITH_SEEDS, eye, parked ? [] : ['//DEPTH:']);
    const lampPass = both((seed) => ray('lamp', 'lamp', seed ? LAMP_WITH_SEEDS : RAW_PASSES.lamp, lamp));
    const eyeAgain = parked ? ray('eye_again', 'eye_again', RAW_PASSES.eye, eye) : null;
    const lampAgain = parked ? ray('lamp_again', 'lamp_again', RAW_PASSES.lamp, lamp) : null;
    const moving = (small: boolean, lean: boolean) => {
      const spec = { fastF32: true, ...(small ? { treeStack: stackCapOf(127) } : lean ? compact : {}) };
      const front = { ...eye, ...spec, useLod: !small };
      const shadow = { ...lamp, ...spec };
      return {
        eyeFast: ray('eye-fast', 'eye', EYE_WITH_SEEDS, front),
        lampFast: ray('lamp-fast', 'lamp_half', small ? RAW_PASSES.lamp : LAMP_WITH_SEEDS, shadow, ['//M:', ...(parked ? ['//QM:'] : [])]),
        eyeAgainFast: parked ? ray('eye_again-fast', 'eye_again', RAW_PASSES.eye, front) : null,
        lampAgainFast: parked ? ray('lamp_again-fast', 'lamp_again', RAW_PASSES.lamp, shadow) : null,
      };
    };
    const full = moving(false, false);
    return {
      eye: eyePass,
      lamp: lampPass,
      eyeAgain,
      lampAgain,
      small: wide ? full : moving(true, false), compact: wide ? full : moving(false, true), full,
    };
  });
  const glassBindings = wide ? sheetsBindings : sheetsBindings.filter((b) => b !== 5);
  const glass = (spec: typeof walk & { clearDull?: boolean }) => both((split) => both((fast) =>
    add(job(fast ? 'sheets-fast' : 'sheets', 'sheets_tiled',
      buildLitSheets(fused, null, fast, false, spec, split, 'sheets_tiled'), glassBindings))));
  const sheets = glass(walls);
  const thin = wide ? () => sheets : both((clearDull) => glass({ ...walls, ...thinGlass, clearDull }));
  const shade = both((paint) => both((withAo) => add(job(withAo ? 'shade-ao' : 'shade-no-ao', 'shade',
    buildLitShade(fused, null, withAo, walk, true, paint), [0, 1, 7, 20, 21, 25, 26, 28, 29, 30, 33, 40, 41, 42, 2]))));
  const plan = buildLitParked(fused, '', walk);
  const control = (entry: string, bindings: number[]) => add(job(entry, entry, plan, bindings));
  return {
    jobs, scene, sheets, thin, shade,
    planSheets: add(job('plan-sheets', 'plan_sheets', PLAN_SHEETS_WGSL, [42, 54])),
    planPaint: add(job('plan-paint', 'plan_paint', PLAN_SHEETS_WGSL, [42, 54])),
    ground: add(job('ground-cast', 'ground_cast', buildLitGround(fused, lamp))),
    ao: add(job('ao', 'ao', buildLitChanging(fused, RAW_PASSES.ao, null, ['//G:'], ao, 'ao'))),
    aoFast: both((lean) => add(job('ao-fast', 'ao_half', buildLitChanging(fused, RAW_PASSES.ao, null, ['//M:', '//G:'],
      { ...ao, ...(lean && !wide ? compact : {}), fastF32: true }, 'ao_half')))),
    march: control('fplan_march', [52, 54]),
    walk: control('fplan_walk', [49, 52, 54]),
    leaveEye: control('fleave_eye', [0, 21, 40, 41, 42, 49, 50, 52]),
    leaveLamp: control('fleave_lamp', [0, 21, 40, 41, 42, 49, 50, 52]),
    bin: control('fplan_bin', [52, 54]),
    groups: control('fplan_groups', [52, 54]),
    direct: control('fplan_direct', [49, 52, 54]),
  };
}

function libraryOf(fused: boolean) {
  const single = makeLibrary(fused, false);
  const wide = makeLibrary(fused, true);
  return { single, wide, jobs: [...single.jobs, ...wide.jobs] };
}

const libraries = new Map<boolean, ReturnType<typeof libraryOf>>();
export function baseShaders(fused: boolean) {
  let library = libraries.get(fused);
  if (!library) libraries.set(fused, library = libraryOf(fused));
  return library;
}

/**
 * The passes a scene's manifest takes, compiled (`loadBundle`) or begun before its payload is
 * read (`prewarm`): with its geometry past Bank 0 (`useGeoHi`), its ops in 64 registers
 * (`buildOpsReg64`) and clear instances (`hasClear`). `lodSet`: `setLod` asked for a size, so the
 * eye's passes take LOD proxies whatever the scene.
 */
export function shaderPlan(m: SceneManifest, { useGeoHi, opsReg64, hasClear }: PlanFlags, fused: boolean, lodSet: boolean, sharedPaint = false) {
  const hasFormulas = m.has_moving && m.marched > 0;
  // Guard against Chrome Tint's 16,383 switch-case limit on pre-exported giant bundles.
  const interpCode = m.has_moving && m.interp ? buildInterpWgsl(m.interp) : null;
  // `shade_paint` & `sheets_paint`: groups of 32, one register file per lane.
  const shadePaintInterpCode = m.has_moving && m.interp ? buildShadePaintInterpWgsl(m.interp, sharedPaint) : null;
  const rawGroups = m.compiled_groups && m.compiled_groups.length > 0 ? m.compiled_groups : null;
  const safeGroups =
    rawGroups &&
    (!interpCode || rawGroups.length <= 32) &&
    rawGroups.every((g) => !exceedsTintSwitchLimit(g))
      ? rawGroups
      : null;
  // (Hybrid models leave their largest formulas to the interpreter: no groups without it.)
  const compiledGroups =
    safeGroups && (!m.hybrid || (interpCode && m.hybrid.ids.length <= TINT_SAFE_SWITCH_CASES)) ? safeGroups : null;
  // The interpreter marching only the formulas the compiled groups leave (bundle.rs `hybrid`).
  const hybridCode = compiledGroups && m.hybrid ? buildInterpWgsl(m.hybrid, m.hybrid.ids) : null;
  const movingHybrid = hybridCode && m.hybrid?.moving && !exceedsTintSwitchLimit(m.hybrid.moving) ? m.hybrid.moving : null;
  const fastTexts = compiledGroups ? (hybridCode ? [...compiledGroups, hybridCode] : compiledGroups) : null;
  // Several groups' shaders march each their group's boxes alone (lit/mod.rs `Marches::bin`): the group of each formula.
  const fastBins = fastTexts ? formulaGroupWgsl(fastTexts.map(formulaMineIds)) : null;
  // (2 to F_DIRECT_GROUPS of them: the walk bins its boxes as it parks them, no `fbin_*` passes.)
  const directLut = fastBins ? formulaGroupLut(fastTexts!.map(formulaMineIds)) : null;
  const safeEmpty = m.compiled_empty && !exceedsTintSwitchLimit(m.compiled_empty) ? m.compiled_empty : null;
  // Settling charges each formula's own step cost: the hybrid interpreter's knows which are its own.
  const fastSettle = hybridCode ?? safeEmpty;
  const safePaint =
    m.compiled_paint &&
    (!shadePaintInterpCode || m.compiled_paint.length <= 128_000) &&
    !exceedsTintSwitchLimit(m.compiled_paint)
      ? m.compiled_paint
      : null;
  const compiledChars = compiledGroups ? compiledGroups.reduce((s, g) => s + g.length, 0) : 0;
  const deferCompiled = Boolean(fastTexts && interpCode && (fastTexts.length > 1 || compiledChars > 250_000));
  const initialFormulaTexts = deferCompiled
    ? [interpCode!]
    : (fastTexts ?? (interpCode ? [interpCode] : []));
  const settleText = (!deferCompiled && compiledGroups && fastSettle) ? fastSettle : interpCode;
  const hasAnyPaint = m.looks.some((l) => l[7] !== 0);
  const paintText = m.has_moving && hasAnyPaint ? (safePaint ?? shadePaintInterpCode) : null;
  // Include formula code in sheets whenever the model has formulas so dynamic ghost/clear
  // overrides on formula-backed parts never vanish.
  const clearNeedsFormulas = hasFormulas || Boolean(m.clear_needs_formulas);
  // A clear part's paint (a shell's transmission field over its opaque faceplate: sheets.wgsl)
  // wants code with a real `changing_paint`: the compiled groups' is a stub.
  const clearPainted = clearPaintedOf(m);
  const inlineFormulaText = !clearNeedsFormulas
    ? null
    : clearPainted && (interpCode || (!hasFormulas && safePaint))
      ? (interpCode ?? safePaint)
      : (!deferCompiled && compiledGroups && compiledGroups.length === 1 && !hybridCode ? compiledGroups[0] : interpCode);
  // Where only the paint needs formulas, leave it to the dense 32-lane sheets_paint pass.
  const clearHasFormulas = clearHasFormulasOf(m);
  const splitSheets = !clearHasFormulas && clearPainted && paintText !== null;
  const sheetsSupportsFormulas = !hasFormulas || Boolean(inlineFormulaText);
  const parked = hasFormulas && initialFormulaTexts.length > 0;
  const usingInterp = parked && (deferCompiled || !compiledGroups);
  const library = baseShaders(fused);
  const base = useGeoHi || !opsReg64 ? library.wide : library.single;
  const rays = base.scene(parked);
  const { lean, small, seed, leanGlass, dull } = walkFlags(m, sheetsSupportsFormulas);
  const eyeLod = !small || lodSet;
  const glass = (leanGlass ? base.thin(dull) : base.sheets)(splitSheets);
  const shade = base.shade(paintText !== null);

  // Only passes that embed a formula or paint program depend on the scene. Keep their
  // original one-bank specialization and the interpreter/compiled group upgrade path.
  const baseSpec = { geoHi: useGeoHi, bounded: false, opsReg64 };
  const withGeoHi = (bindings: number[]) => useGeoHi ? bindings : bindings.filter((b) => b !== 5);
  const formulaSheets = (fast: boolean, override = false) =>
    job(override ? 'sheets-override' : fast ? 'sheets-fast' : 'sheets', 'sheets_tiled',
      buildLitSheets(fused, inlineFormulaText, fast, hasFormulas, { ...baseSpec, useLod: false }, false, 'sheets_tiled'), withGeoHi(sheetsBindings));
  const sheetsOverrideJob = clearHasFormulas ? null : inlineFormulaText ? formulaSheets(false, true) : base.sheets(false)(false);
  const sheets = (fast: boolean) => clearHasFormulas && inlineFormulaText ? formulaSheets(fast) : glass(fast);
  const sheetsPaint = (fast: boolean) => job(fast ? 'sheets-fast-paint' : 'sheets-paint', 'sheets_paint',
    buildLitSheets(fused, paintText, fast, false, { ...baseSpec, useLod: false }, false, 'sheets_paint'), withGeoHi(sheetsBindings));
  const grained = m.looks.some((l) => (l[6] & 3) !== 0);
  const shadePaintJob = (ao: boolean) => paintText === null ? null : job(ao ? 'shade-paint-ao' : 'shade-paint-no-ao', 'shade_paint',
    buildLitShade(fused, paintText, ao, baseSpec, grained), [0, 1, 7, 20, 21, 25, 26, 28, 29, 30, 33, 40, 42, ...withGeoHi([2, 4, 5])]);
  const jobs = [rays.eye, sheets(false), rays.lamp(seed), shade(false), base.planSheets];
  const paintAt = paintText === null ? null : jobs.length;
  if (paintText !== null) jobs.push(shadePaintJob(false)!, base.planPaint);
  const sheetsPaintAt = splitSheets ? jobs.length : null;
  if (splitSheets) jobs.push(sheetsPaint(false));
  const moving = {
    ...(!eyeLod ? rays.small : lean ? rays.compact : rays.full),
    sheetsFast: hasClear ? sheets(true) : null,
    sheetsFastPaint: hasClear && splitSheets ? sheetsPaint(true) : null,
  };
  const aoJobs = { ao: base.ao, aoFast: base.aoFast(lean), shade: shade(true), shadePaint: shadePaintJob(true) };
  const groundJob = base.ground;

  const nGroups = parked ? initialFormulaTexts.length : 0;
  const initialBins = parked && settleText ? formulaGroupWgsl(initialFormulaTexts.map(formulaMineIds)) : null;
  // (The compiled groups from the first: binned as the walk parks them where they are few enough.)
  const initialDirect = Boolean(initialBins && directLut && !deferCompiled);
  const formulaBase = jobs.length;
  if (parked && settleText) {
    const settleCode = buildLitFormulaMarch(fused, settleText, 0, baseSpec);
    jobs.push(
      rays.eyeAgain!, rays.lampAgain!, base.march, base.walk, base.leaveEye, base.leaveLamp,
      job('fsettle', 'fsettle', settleCode, withGeoHi(SETTLE_BINDINGS)),
      base.bin, base.groups, base.direct,
    );
    // (The settling's size is written by `fplan_march`, `fplan_groups` and `fplan_direct`: no `fplan_settle`.)
    jobs.push(...marchJobs(fused, initialFormulaTexts, initialBins, !initialDirect, baseSpec, withGeoHi, ''));
  }

  return {
    jobs, moving, aoJobs, groundJob, nGroups, formulaBase, paintAt, sheetsPaintAt, sheetsOverrideJob, eyeLod,
    parked, settleText, deferCompiled, fastTexts, fastSettle, fastBins, directLut, initialBins, initialDirect, hybridCode, movingHybrid, baseSpec, withGeoHi,
    sheetsSupportsFormulas, usingInterp,
  };
}

const SETTLE_BINDINGS = [0, 1, 4, 5, 7, 20, 21, 40, 41, 42, 49, 50, 52];

/**
 * Each formula group's march and normals (`fmarch`, `fnormal`) from its text, then where several
 * groups' shaders march (`bins`) and the walk does not bin their boxes itself (`binPasses`), the
 * passes binning them (`fbin_count`, `fbin_scatter`). `suffix`: the moving passes' labels' ('-fast').
 */
function marchJobs(
  fused: boolean,
  texts: readonly string[],
  bins: string | null,
  binPasses: boolean,
  spec: { geoHi: boolean; bounded: boolean; opsReg64: boolean },
  withGeoHi: (bindings: number[]) => number[],
  suffix: string,
  firstGroup = 0,
): PassJob[] {
  const jobs: PassJob[] = [];
  texts.forEach((text, i) => {
    const g = firstGroup + i;
    const code = buildLitFormulaMarch(fused, text, 0, spec, bins ? g : null);
    jobs.push(
      { label: `fmarch${suffix}-${g}`, entry: 'fmarch', code, bindings: withGeoHi([0, 2, 4, 5, 7, 20, 40, 41, 42, 49, 50, 52]) },
      { label: `fnormal${suffix}-${g}`, entry: 'fnormal', code, bindings: withGeoHi([0, 2, 4, 5, 7, 20, 21, 40, 41, 49, 50, 52]) },
    );
  });
  if (bins && binPasses) {
    const bindings = withGeoHi([4, 5, 7, 49, 50, 52]);
    for (const entry of ['fbin_count', 'fbin_scatter'] as const) {
      jobs.push({ label: `${entry}${suffix}`, entry, code: buildLitFormulaBin(fused, bins, entry, spec), bindings });
    }
  }
  return jobs;
}

/** The formulas' passes made of a plan's first jobs (`compiled`, in `plan.jobs`' order), or none. */
export function formulaPassesOf(plan: ShaderPlan, compiled: Pass[]): FormulaPasses | null {
  const { parked, settleText, nGroups, formulaBase: at } = plan;
  if (!parked || !settleText) return null;
  const marches: Pass[] = [];
  const normals: Pass[] = [];
  for (let g = 0; g < nGroups; g++) {
    marches.push(compiled[at + 10 + g * 2]);
    normals.push(compiled[at + 11 + g * 2]);
  }
  const binAt = at + 10 + nGroups * 2;
  return {
    eyeAgain: compiled[at],
    lampAgain: compiled[at + 1],
    planMarch: compiled[at + 2],
    planWalk: compiled[at + 3],
    leaveEye: compiled[at + 4],
    leaveLamp: compiled[at + 5],
    settle: compiled[at + 6],
    planBin: compiled[at + 7],
    planGroups: compiled[at + 8],
    planDirect: compiled[at + 9],
    marches,
    bin: plan.initialBins && !plan.initialDirect ? [compiled[binAt], compiled[binAt + 1]] : null,
    directBin: plan.initialDirect,
    normals,
  };
}

/**
 * Where a scene first draws its formulas with the interpreter (`deferCompiled`): the compiled groups'
 * passes, made in the background (`WebGpuPlayer.loadBundle`) to take its place (`upgradeFormula`).
 */
export function upgradeJobs(plan: ShaderPlan, fused: boolean): PassJob[] | null {
  const { deferCompiled, fastTexts, fastSettle, settleText, fastBins, directLut, baseSpec, withGeoHi } = plan;
  if (!deferCompiled || !fastTexts) return null;
  return [
    { label: 'fsettle-fast', entry: 'fsettle', code: buildLitFormulaMarch(fused, fastSettle ?? settleText!, 0, baseSpec), bindings: withGeoHi(SETTLE_BINDINGS) },
    ...marchJobs(fused, fastTexts, fastBins, !directLut, baseSpec, withGeoHi, '-fast'),
    ...(plan.movingHybrid ? marchJobs(fused, [plan.movingHybrid], fastBins, false, baseSpec, withGeoHi, '-moving', fastTexts.length - 1) : []),
  ];
}

/** `f` drawing with the compiled groups' passes (`made`, in `upgradeJobs`' order). */
export function upgradeFormula(f: FormulaPasses, plan: ShaderPlan, made: Pass[]): void {
  const n = plan.fastTexts!.length;
  f.settle = made[0];
  f.marches = Array.from({ length: n }, (_, g) => made[1 + g * 2]);
  f.normals = Array.from({ length: n }, (_, g) => made[2 + g * 2]);
  f.bin = plan.fastBins && !plan.directLut ? [made[1 + 2 * n], made[2 + 2 * n]] : null;
  f.directBin = Boolean(plan.directLut);
  if (plan.movingHybrid && made.at(-2) && made.at(-1)) {
    f.moving = {
      marches: [...f.marches.slice(0, -1), made.at(-2)!],
      normals: [...f.normals.slice(0, -1), made.at(-1)!],
    };
  }
}

/** Whether a clear body is drawn from formulas, not its paint alone (bundle.rs; older bundles: `clear_needs_formulas`). */
function clearHasFormulasOf(m: SceneManifest): boolean {
  return m.clear_has_formulas ?? Boolean(m.clear_needs_formulas);
}

/** The fixed passes this scene can use. Keep delta validation and selection in step.
 * The small sheets pass only draws the original clear tree. Overrides have their own full walk. */
function walkFlags(m: SceneManifest, overrides: boolean) {
  const n = m.instances.length;
  const clear = m.instances.reduce((count, inst) => count + Number(inst.clear), 0);
  const lean = stackCapOf(n) <= compact.treeStack && brickDepthOf(m, false, overrides) <= compact.brickDepth;
  const leanGlass = clear <= thinGlass.treeStack && brickDepthOf(m, true, overrides) <= thinGlass.brickDepth;
  const dull = leanGlass && m.instances.some((inst) => {
    const look = m.looks[inst.look];
    return inst.clear && look[5] < 0.3 && look[7] === 0;
  });
  return { lean, small: n < 128, seed: n < 65535 && n - clear >= 128, leanGlass, dull };
}

/**
 * Room for a body's walk back up its tree of blocks (shader.wgsl `BRICK_DEPTH`): the deepest body an instance
 * in the clear bodies' tree (`clear`), or the solid ones', may show at any time (`moving_parts`' windows); any
 * instance's where an override may move it from one tree to the other (`overrides`). At least 1.
 */
function brickDepthOf(m: SceneManifest, clear: boolean, overrides: boolean): number {
  const slots = new Map<number, number[]>();
  for (const mp of m.moving_parts) slots.set(mp.body, mp.bodies);
  let most = 1;
  for (const inst of m.instances) {
    if (!overrides && inst.clear !== clear) continue;
    for (const b of [m.shown[inst.body], ...(slots.get(inst.body) ?? [])]) most = Math.max(most, m.bodies[b]?.depth ?? 8);
  }
  return most;
}

function clearPaintedOf(m: SceneManifest): boolean {
  return m.instances.some((inst) => inst.clear && (m.looks[inst.look]?.[7] ?? 0) !== 0);
}

/**
 * What a scene's passes are made for that its manifest's changing fields can change
 * (`WebGpuPlayer.applyDelta`): `overrides`, whether its clear walls take overrides of formula parts.
 */
export function passFlagsOf(m: SceneManifest, hasClear: boolean, overrides: boolean): string {
  const grained = m.looks.some((l) => (l[6] & 3) !== 0);
  const painted = m.looks.some((l) => l[7] !== 0);
  return [
    grained, painted, hasClear, Boolean(m.clear_needs_formulas), clearHasFormulasOf(m), clearPaintedOf(m),
    ...Object.values(walkFlags(m, overrides)),
  ].join();
}
