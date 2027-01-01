// Topper .ink generator, markdown assembly sheet, and CLI file writer.

import { randomUUID } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join, relative, resolve } from "node:path";
import { scope } from "../scope.ts";
import { generateAssemblyHtml, generateAssemblySvg } from "../topper-sheet.ts";
import { resolveAndCheckTopper } from "./check.ts";
import { computeLegHoleDims, endpointToXY } from "./geometry.ts";
import { formatEp, resolveColor, slug, TOPPER_INK_LIB } from "./presets.ts";
import { TOPPER_GENERATED_MARK, type BreadboardSpec, type JumperKit, type ModuleSpec, type OpeningRect, type PathPiece, type ResolvedWire, type TopperCheckResult, type TopperSpec, type WriteTopperOptions } from "./types.ts";

function writeAtomic(path: string, data: string) {
  const tmp = join(dirname(path), `.${basename(path)}.${randomUUID()}.tmp`);
  try {
    writeFileSync(tmp, data);
    renameSync(tmp, path);
  } catch (e) {
    rmSync(tmp, { force: true });
    throw e;
  }
}

export function readTopperSpec(specFile: string, root?: string | null): { absSpec: string; spec: TopperSpec } {
  const inside = scope(root);
  const absSpec = resolve(inside(specFile)!);
  if (!existsSync(absSpec)) throw new Error(`no topper spec at ${absSpec}`);
  let raw: unknown;
  try {
    raw = JSON.parse(readFileSync(absSpec, "utf8"));
  } catch (e) {
    throw new Error(`${absSpec} is not valid JSON: ${(e as Error).message}`);
  }
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw new Error(`${absSpec} must be a JSON object`);
  }
  return { absSpec, spec: raw as TopperSpec };
}

const f = (n: number) => (Math.abs(n) < 1e-6 ? "0" : Number(n.toFixed(4)).toString());
const pieceExpr = (p: PathPiece) =>
  p.kind === "line"
    ? `(vec 0 ${f(p.ax)} ${f(p.ay)} ${f(p.bx)} ${f(p.by)})`
    : `(vec 1 ${f(p.cx)} ${f(p.cy)} ${f(p.r)} ${f(p.a0)} ${f(p.sweep)})`;
const rgbExpr = ([r, g, b]: readonly number[]) => `(vec ${f(r)} ${f(g)} ${f(b)})`;
const openingExpr = (op: OpeningRect, plate: string, zBot: string) =>
  op.kind === "circle"
    ? `(bbt-circle-opening ${f(op.cx)} ${f(op.cy)} ${f(op.r)} ${plate} chan-chamfer ${zBot})`
    : `(bbt-rect-opening ${f(op.cx)} ${f(op.cy)} ${f(op.sx)} ${f(op.sy)} ${f(op.r)} ${plate} chan-chamfer ${zBot})`;
const paintedBody = (id: string, spec: string) =>
  `(body ${id} (shape (paint-shape ${id}-cs)) (attr color (paint ${id}-cs 1)) (attr metallic (paint ${id}-cs 2)) (attr roughness (paint ${id}-cs 3))${spec})`;

function generateTopperInk(
  spec: TopperSpec,
  check: TopperCheckResult,
  kit: JumperKit,
  board: BreadboardSpec,
  outDir: string,
  specDir: string,
  reportFileName?: string,
  root?: string | null,
): string {
  const inside = scope(root);
  const pl = check.plate;
  const libRel = relative(outDir, TOPPER_INK_LIB).replaceAll("\\", "/");
  const hw = (check.kit.wire_diameter_mm + pl.channel_clearance_mm) * 0.5;
  const zc = pl.floor_mm + hw;
  const insR = check.kit.wire_diameter_mm * 0.5;
  const condR = kit.conductor_diameter_mm * 0.5;
  const topPosOuter = board.rail_polarity.top_outer === "+" ? 1 : 0;
  const botPosOuter = board.rail_polarity.bot_outer === "+" ? 1 : 0;

  const lines: string[] = [];
  lines.push(`; ${TOPPER_GENERATED_MARK} (${spec.name})`);
  lines.push(`; Breadboard: ${board.name} (${board.length_mm}x${board.width_mm}x${board.height_mm} mm, rail gap ${board.rail_gap_mm} mm)`);
  lines.push(`; Jumper kit: ${check.kit.name} (wire OD ${check.kit.wire_diameter_mm} mm, leg ${check.kit.leg_length_mm} mm)`);
  lines.push(`(import "std")`);
  lines.push(`(import "${libRel}")`);

  const modImports: { mod: ModuleSpec; alias: string; body: string }[] = [];
  for (const mod of spec.modules ?? []) {
    if (!mod.catalog_ink) continue;
    let importPath: string;
    if (/[\\"\r\n]/.test(mod.catalog_ink)) {
      throw new Error(`invalid catalog_ink path "${mod.catalog_ink}" on module "${mod.name}"`);
    }
    if (mod.catalog_ink.startsWith("parts/")) {
      if (mod.catalog_ink.split("/").some((seg) => seg === "" || seg === "." || seg === "..")) {
        throw new Error(`invalid catalog_ink path "${mod.catalog_ink}" on module "${mod.name}"`);
      }
      importPath = mod.catalog_ink;
    } else {
      const resolvedInk = resolve(specDir, mod.catalog_ink);
      inside(resolvedInk);
      importPath = relative(outDir, resolvedInk).replaceAll("\\", "/");
    }
    const alias = `m-${slug(mod.name)}`;
    lines.push(`(import "${importPath}" as ${alias})`);
    modImports.push({ mod, alias, body: mod.catalog_body ?? "part" });
  }
  if (reportFileName) lines.push(`(def topper-bom (get (read-json "${reportFileName}") "bom"))`);
  lines.push("");

  lines.push(`(def bb-L ${f(board.length_mm)})`);
  lines.push(`(def bb-W ${f(board.width_mm)})`);
  lines.push(`(def bb-H ${f(board.height_mm)})`);
  lines.push(`(def plate-t ${f(pl.thickness_mm)})`);
  lines.push(`(def floor-t ${f(pl.floor_mm)})`);
  lines.push(`(def skirt-h ${f(pl.skirt_height_mm)})`);
  lines.push(`(def skirt-wall ${f(pl.skirt_wall_mm)})`);
  lines.push(`(def fit-clear ${f(pl.fit_clearance_mm)})`);
  lines.push(`(def chan-hw ${f(hw)})`);
  lines.push(`(def wire-zc ${f(zc)})`);
  lines.push(`(def chan-chamfer ${f(pl.chamfer_mm)})`);
  lines.push("");

  // 1. Breadboard body.
  lines.push(`(def bb-cs (bbt-breadboard-components bb-L bb-W bb-H ${board.columns} ${f(board.pitch_mm)} ${board.rail_groups} ${f(board.rail_gap_mm)} ${f(board.rail_pitch_mm)} ${f(board.rail_x_offset_mm)} ${f(board.trench_width_mm)} ${f(board.trench_depth_mm)} ${topPosOuter} ${botPosOuter}))`);
  lines.push(`(body breadboard`);
  lines.push(`  (shape (bbt-paint-shape bb-cs))`);
  lines.push(`  (attr color (bbt-paint bb-cs 1))`);
  lines.push(`  (attr metallic (bbt-paint bb-cs 2))`);
  lines.push(`  (attr roughness (bbt-paint bb-cs 3))`);
  lines.push(`  (attr material "abs")`);
  if (reportFileName) lines.push(`  (attr spec (get topper-bom "breadboard"))`);
  lines.push(`)`);
  lines.push("");

  // 2. Wire piece vectors.
  for (const w of check.wires) {
    lines.push(`; Wire ${w.name} (${w.net}): ${w.kit_length_mm} mm ${w.color_name}, routed ${w.routed_length_mm} mm [${w.bends_summary}]`);
    lines.push(`(def path-${slug(w.name)} (vec ${w.pieces.map(pieceExpr).join(" ")}))`);
  }
  lines.push("");

  // 3. Topper blank + cuts (Layer 1 + optional Layer 2).
  const l2 = check.layer2_plate;
  const l1Wires = check.wires.filter((w) => w.layer === 1);
  const l2Wires = check.wires.filter((w) => w.layer === 2);
  const out1L = board.length_mm + 2 * (pl.fit_clearance_mm + pl.skirt_wall_mm);
  const out1W = board.width_mm + 2 * (pl.fit_clearance_mm + pl.skirt_wall_mm);

  const blankExpr = `(bbt-topper-blank bb-L bb-W plate-t skirt-h skirt-wall fit-clear ${f(pl.corner_radius_mm)} ${f(pl.flex_corner_gap_mm)} ${f(pl.rib_width_mm)} ${f(pl.rib_depth_mm)} ${f(board.length_mm - 6.0)})`;
  if (l2) {
    lines.push(`(def out1-L ${f(out1L)})`);
    lines.push(`(def out1-W ${f(out1W)})`);
    lines.push(`(def plate2-t ${f(l2.thickness_mm)})`);
    lines.push(`(def floor2-t ${f(l2.floor_mm)})`);
    lines.push(`(def skirt2-h ${f(l2.skirt_height_mm)})`);
    lines.push(`(def wire2-zc ${f(l2.floor_mm + hw)})`);
    lines.push(`(def key-y ${f(l2.key_y_mm)})`);
    lines.push(`(def topper-blank (min ${blankExpr} (bbt-layer-key-rib out1-L plate-t skirt-h key-y 3.0 0.8)))`);
  } else {
    lines.push(`(def topper-blank ${blankExpr})`);
  }

  const legHoles = (target: string[], w: ResolvedWire, plateSym: string) => {
    for (const [ep, [x, y]] of [[w.from, w.from_xy], [w.to, w.to_xy]] as const) {
      const [hx, hy] = computeLegHoleDims(ep, w.length_error_mm, hw * 2, board);
      target.push(`(bbt-leg-hole ${f(x)} ${f(y)} ${f(hx)} ${f(hy)} ${plateSym} 0.35)`);
    }
  };
  const reliefs = (target: string[], layer: 1 | 2, floorSym: string, plateSym: string) => {
    for (const rel of check.tweezer_reliefs) {
      if (rel.layer === layer) target.push(`(bbt-tweezer-relief ${f(rel.cx)} ${f(rel.cy)} ${f(rel.rw)} ${f(rel.rl)} ${floorSym} ${plateSym} 0.25)`);
    }
  };
  const minDef = (name: string, exprs: string[]) => lines.push(`(def ${name}`, `  (min`, ...exprs.map((c) => `    ${c}`), `  ))`);
  const plaBody = (name: string, shape: string, rgb: readonly number[]) =>
    lines.push(`(body ${name}`, `  (shape ${shape})`, `  (attr color ${rgbExpr(rgb)})`, `  (attr roughness 0.42)`, `  (attr material "pla"))`, "");

  const emitWireCuts = (target: string[], ws: ResolvedWire[], floorSym: string, plateSym: string) => {
    for (const w of ws) {
      const id = slug(w.name);
      const floored = w.pieces.filter((p) => !p.floorless);
      const floorlessPcs = w.pieces.filter((p) => p.floorless);
      if (floored.length === w.pieces.length) {
        target.push(`(bbt-channel-cut (bbt-path-2d path-${id}) chan-hw ${floorSym} ${plateSym} 0.25 0)`);
      } else if (floorlessPcs.length === w.pieces.length) {
        target.push(`(bbt-channel-cut (bbt-path-2d path-${id}) chan-hw ${floorSym} ${plateSym} 0.25 1)`);
      } else {
        target.push(`(bbt-channel-cut (bbt-path-2d (vec ${floored.map(pieceExpr).join(" ")})) chan-hw ${floorSym} ${plateSym} 0.25 0)`);
        target.push(`(bbt-channel-cut (bbt-path-2d (vec ${floorlessPcs.map(pieceExpr).join(" ")})) chan-hw ${floorSym} ${plateSym} 0.25 1)`);
      }
      legHoles(target, w, plateSym);
    }
  };

  const cutExprs: string[] = [];
  if (pl.use_snap_notches && board.snap_tabs?.length) {
    const sideNum = { right: 0, left: 1, top: 2, bottom: 3 } as const;
    for (const tab of board.snap_tabs) {
      cutExprs.push(`(bbt-snap-notch bb-L bb-W skirt-wall fit-clear skirt-h ${sideNum[tab.side]} ${f(tab.pos_mm)} ${f(tab.width_mm)})`);
    }
  }
  const zBotOpen = -(pl.rib_depth_mm + 0.5);
  for (const op of check.openings) cutExprs.push(openingExpr(op, "plate-t", f(zBotOpen)));
  emitWireCuts(cutExprs, l1Wires, "floor-t", "plate-t");
  for (const w of l2Wires) legHoles(cutExprs, w, "plate-t");
  reliefs(cutExprs, 1, "floor-t", "plate-t");

  if (cutExprs.length > 0) {
    minDef("topper-cuts", cutExprs);
    lines.push(`(def topper-local (subtract topper-blank topper-cuts))`);
  } else {
    lines.push(`(def topper-local topper-blank)`);
  }
  lines.push("");

  plaBody("topper", "(move topper-local 0 0 bb-H)", pl.color_rgb);
  plaBody("topper-print", "(bbt-flip-for-print topper-local plate-t)", pl.color_rgb);

  if (l2) {
    const corner2R = Math.round((pl.corner_radius_mm + pl.fit_clearance_mm + l2.skirt_wall_mm) * 100) / 100;
    lines.push(`(def topper-layer2-blank (bbt-layer2-blank out1-L out1-W plate2-t skirt2-h skirt-wall fit-clear ${f(corner2R)} ${f(pl.flex_corner_gap_mm)}))`);
    const l2Cuts: string[] = [`(bbt-layer-key-slot out1-L fit-clear skirt-wall skirt2-h key-y 3.0 0.8 0.2)`];
    for (const op of check.openings) l2Cuts.push(openingExpr(op, "plate2-t", "-0.6"));
    emitWireCuts(l2Cuts, l2Wires, "floor2-t", "plate2-t");
    reliefs(l2Cuts, 2, "floor2-t", "plate2-t");
    minDef("topper-layer2-cuts", l2Cuts);
    lines.push(`(def topper-layer2-local (subtract topper-layer2-blank topper-layer2-cuts))`);
    lines.push("");

    plaBody("topper-layer2", "(move topper-layer2-local 0 0 (+ bb-H plate-t))", l2.color_rgb);
    plaBody("topper-layer2-print", "(bbt-flip-for-print topper-layer2-local plate2-t)", l2.color_rgb);
  }

  // 4. 3D color-coded jumper wires: one physical body per jumper, grouped into a layer assembly
  // so verify checks each wire against the topper, modules, breadboard, and every other wire.
  const emitWireAssembly = (asmName: string, ws: ResolvedWire[], zExpr: string) => {
    if (!ws.length) return;
    const wSpec = reportFileName ? ` (attr spec (get topper-bom "jumper_kit"))` : "";
    const insts: string[] = [];
    for (const w of ws) {
      const id = `wire-${slug(w.name)}`;
      lines.push(`(def ${id}-cs (bbt-jumper-wire-components path-${slug(w.name)} ${f(w.from_xy[0])} ${f(w.from_xy[1])} ${f(w.to_xy[0])} ${f(w.to_xy[1])} ${zExpr} ${f(insR)} ${f(condR)} ${f(w.leg_length_mm)} ${rgbExpr(w.color_rgb)}))`);
      lines.push(paintedBody(id, wSpec));
      insts.push(`  (instance ${id} ${id})`);
    }
    lines.push(`(assembly ${asmName}`);
    lines.push(...insts);
    lines.push(`)`);
    lines.push("");
  };
  emitWireAssembly("wires", l1Wires, "(+ bb-H wire-zc)");
  emitWireAssembly("wires-layer2", l2Wires, "(+ bb-H plate-t wire2-zc)");

  // 5. Passive & connector 3D bodies.
  const extraBodies: string[] = [];
  for (const pas of spec.passives ?? []) {
    const pid = `part-${slug(pas.name)}`;
    const pSpec = reportFileName ? ` (attr spec (get (get topper-bom "passives") "${pid}"))` : "";
    if (pas.kind === "electrolytic-cap" && pas.pos && pas.neg) {
      const pPos = endpointToXY(pas.pos, board), pNeg = endpointToXY(pas.neg, board);
      lines.push(`(def ${pid}-cs (bbt-electrolytic-cap ${f(pPos[0])} ${f(pPos[1])} ${f(pNeg[0])} ${f(pNeg[1])} bb-H ${f(pas.dia_mm ?? 8.0)} ${f(pas.height_mm ?? 11.5)} 4.5))`);
      lines.push(paintedBody(pid, pSpec));
      extraBodies.push(pid);
    } else if (pas.kind === "upright-resistor" && pas.body_at && pas.lead_at) {
      const pb = endpointToXY(pas.body_at, board), plPt = endpointToXY(pas.lead_at, board);
      const b = (pas.bands ?? ["brown", "black", "red", "gold"]).map((c) => rgbExpr(resolveColor(c).rgb));
      lines.push(`(def ${pid}-cs (bbt-upright-resistor ${f(pb[0])} ${f(pb[1])} ${f(plPt[0])} ${f(plPt[1])} bb-H 4.5 ${b[0]} ${b[1]} ${b[2]} ${b[3]}))`);
      lines.push(paintedBody(pid, pSpec));
      extraBodies.push(pid);
    }
  }
  for (const conn of spec.connectors ?? []) {
    const cid = `conn-${slug(conn.name)}`;
    const pts = conn.pins.map((p) => endpointToXY(p.at, board));
    const xs = pts.map((p) => p[0]), ys = pts.map((p) => p[1]);
    const cx = 0.5 * (Math.min(...xs) + Math.max(...xs)), cy = 0.5 * (Math.min(...ys) + Math.max(...ys));
    const alongY = conn.kind === "dupont-vertical" ? 1 : 0;
    const cols = conn.pins
      .map((p, idx) => rgbExpr(p.wire_color ?? (idx === 0 ? [0.18, 0.2, 0.21] : idx === 1 ? [0.84, 0.19, 0.19] : idx === 2 ? [0.16, 0.5, 0.73] : [0.15, 0.68, 0.38])))
      .join(" ");
    lines.push(`(def ${cid}-cs (bbt-dupont-plug ${f(cx)} ${f(cy)} ${conn.pins.length} ${f(board.pitch_mm)} ${alongY} bb-H 4.5 (vec ${cols})))`);
    const cSpec = reportFileName ? ` (attr spec (get (get topper-bom "connectors") "${cid}"))` : "";
    lines.push(paintedBody(cid, cSpec));
    extraBodies.push(cid);
  }
  if (extraBodies.length) lines.push("");

  // 6. Assemblies.
  lines.push(`(assembly root`);
  lines.push(`  (instance breadboard breadboard)`);
  lines.push(`  (instance topper topper)`);
  if (l1Wires.length > 0) lines.push(`  (instance wires wires)`);
  if (l2) lines.push(`  (instance topper-layer2 topper-layer2)`);
  if (l2Wires.length > 0) lines.push(`  (instance wires-layer2 wires-layer2)`);
  for (const eb of extraBodies) lines.push(`  (instance ${eb} ${eb})`);
  for (const { mod, alias, body } of modImports) {
    const plPos = mod.place;
    const inst = `mod-${slug(mod.name)}`;
    if (plPos) {
      const rot = plPos.rot_z ? `(rot-z ${f(plPos.rot_z)}) ` : "";
      lines.push(`  (instance ${inst} ${alias}.${body} (at ${rot}(move ${f(plPos.x)} ${f(plPos.y)} ${f(board.height_mm + plPos.z)})))`);
    } else {
      lines.push(`  (instance ${inst} ${alias}.${body})`);
    }
  }
  lines.push(`)`);
  lines.push("");
  lines.push(`(assembly print (instance topper topper-print))`);
  if (l2) {
    lines.push(`(assembly print-layer2 (instance topper-layer2 topper-layer2-print))`);
    lines.push(`(assembly topper-only (instance topper topper) (instance topper-layer2 topper-layer2))`);
  } else {
    lines.push(`(assembly topper-only (instance topper topper))`);
  }
  lines.push("");

  // 7. Geometric require probes.
  const outHalfX = board.length_mm * 0.5 + pl.fit_clearance_mm + pl.skirt_wall_mm;
  const outHalfY = board.width_mm * 0.5 + pl.fit_clearance_mm + pl.skirt_wall_mm;
  lines.push(`; Geometric verification probes`);
  lines.push(`(require topper-width-metal (subset (probe 0 ${f(outHalfY - 0.15)} (+ bb-H (* 0.5 plate-t))) (shape-of topper)))`);
  lines.push(`(require topper-width-clear (disjoint (shape-of topper) (probe 0 ${f(outHalfY + 0.15)} (+ bb-H (* 0.5 plate-t)))))`);
  lines.push(`(require topper-length-metal (subset (probe ${f(outHalfX - 0.15)} 0 (+ bb-H (* 0.5 plate-t))) (shape-of topper)))`);
  lines.push(`(require topper-length-clear (disjoint (shape-of topper) (probe ${f(outHalfX + 0.15)} 0 (+ bb-H (* 0.5 plate-t)))))`);
  lines.push(`(require print-bed-seated (subset (probe 0 ${f(outHalfY - 0.5)} 0.15) (shape-of topper-print)))`);
  lines.push(`(require print-bed-clear (disjoint (shape-of topper-print) (probe 0 ${f(outHalfY - 0.5)} -0.15)))`);
  if (l2) {
    const out2HalfX = outHalfX + pl.fit_clearance_mm + l2.skirt_wall_mm;
    const out2HalfY = outHalfY + pl.fit_clearance_mm + l2.skirt_wall_mm;
    lines.push(`(require topper-layer2-width-metal (subset (probe 0 ${f(out2HalfY - 0.15)} (+ bb-H plate-t (* 0.5 plate2-t))) (shape-of topper-layer2)))`);
    lines.push(`(require topper-layer2-width-clear (disjoint (shape-of topper-layer2) (probe 0 ${f(out2HalfY + 0.15)} (+ bb-H plate-t (* 0.5 plate2-t)))))`);
    lines.push(`(require topper-layer2-length-metal (subset (probe ${f(out2HalfX - 0.15)} 0 (+ bb-H plate-t (* 0.5 plate2-t))) (shape-of topper-layer2)))`);
    lines.push(`(require topper-layer2-length-clear (disjoint (shape-of topper-layer2) (probe ${f(out2HalfX + 0.15)} 0 (+ bb-H plate-t (* 0.5 plate2-t)))))`);
    lines.push(`(require print-layer2-bed-seated (subset (probe 0 ${f(out2HalfY - 0.5)} 0.15) (shape-of topper-layer2-print)))`);
    lines.push(`(require print-layer2-bed-clear (disjoint (shape-of topper-layer2-print) (probe 0 ${f(out2HalfY - 0.5)} -0.15)))`);
    lines.push(`(require topper-layers-mating-clear (disjoint (shape-of topper) (move (shape-of topper-layer2) 0 0 0.05)))`);
  }
  lines.push("");

  return lines.join("\n");
}

function generateAssemblyMarkdown(spec: TopperSpec, check: TopperCheckResult): string {
  const isTwoLayer = check.layers === 2;
  const lines: string[] = [];
  lines.push(`# ${check.title} — Breadboard Topper Assembly Sheet\n`);
  lines.push(`- **Breadboard:** ${check.breadboard.name} (${check.breadboard.length_mm} × ${check.breadboard.width_mm} mm, rail gap ${check.breadboard.rail_gap_mm} mm)`);
  lines.push(`- **Jumper kit:** ${check.kit.name} (wire OD ${check.kit.wire_diameter_mm} mm, leg ${check.kit.leg_length_mm} mm${check.layer2_plate ? `, Layer 2 leg ${check.layer2_plate.leg_length_mm} mm -> ${check.layer2_plate.leg_penetration_mm} mm clip engagement` : ""})`);
  lines.push(`- **Layers:** ${check.layers}${isTwoLayer ? ` (Layer 1 base plate + snap-on Layer 2 upper plate, ${check.layer2_plate?.pass_through_holes ?? 0} pass-through holes)` : " (single-layer)"}`);
  lines.push(
    isTwoLayer
      ? `- **Print orientation:** \`topper-print\` (Layer 1) and \`topper-layer2-print\` (Layer 2) flat face-down on the build plate (0 supports, 0 blind overhangs)`
      : `- **Print orientation:** \`topper-print\` top-face-down on the build plate (0 supports, 0 blind overhangs)`,
  );
  lines.push(`- **Verification:** ${check.passed ? "PASS" : "FAIL"} (${check.nets.length} nets verified, ${check.crossings.length} crossings, ${check.tweezer_reliefs.length} tweezer reliefs)\n`);

  lines.push(`## Kit Wire Pick-List\n`);
  lines.push(`| Kit Length | Color | Qty | Wires |`);
  lines.push(`| ---: | --- | ---: | --- |`);
  for (const k of check.kit_summary) lines.push(`| ${k.length_mm} mm | ${k.color} | ${k.count} | ${k.wires.join(", ")} |`);
  lines.push("");

  const pushWireTable = (title: string, ws: ResolvedWire[]) => {
    lines.push(`## ${title}\n`);
    lines.push(`| Wire | Net | Kit Wire | Routed | Leg | From → To | Shape / Bends |`);
    lines.push(`| --- | --- | --- | ---: | ---: | --- | --- |`);
    for (const w of ws) {
      lines.push(`| ${w.name} | ${w.net} | ${w.kit_length_mm} mm ${w.color_name} | ${w.routed_length_mm.toFixed(1)} mm | ${w.leg_length_mm.toFixed(1)} mm | ${formatEp(w.from)} → ${formatEp(w.to)} | ${w.bends_summary} |`);
    }
    lines.push("");
  };

  if (isTwoLayer) {
    pushWireTable("Step 1 — Layer 1 Base Plate Wires", check.wires.filter((w) => w.layer === 1));
    pushWireTable("Step 2 — Snap Layer 2 Upper Plate & Install Layer 2 Wires", check.wires.filter((w) => w.layer === 2));
  } else {
    lines.push(`## Wire Routing & Bend Table\n`);
    lines.push(`| Wire | Net | Kit Wire | Routed | From → To | Shape / Bends |`);
    lines.push(`| --- | --- | --- | ---: | --- | --- |`);
    for (const w of check.wires) {
      lines.push(`| ${w.name} | ${w.net} | ${w.kit_length_mm} mm ${w.color_name} | ${w.routed_length_mm.toFixed(1)} mm | ${formatEp(w.from)} → ${formatEp(w.to)} | ${w.bends_summary} |`);
    }
    lines.push("");
  }

  if (spec.bringup_checks?.length) {
    lines.push(`## Bring-Up Checklist\n`);
    for (const c of spec.bringup_checks) lines.push(`- ${c}`);
    lines.push("");
  }
  return lines.join("\n");
}

export function writeTopperOutputs(
  spec: TopperSpec,
  check: TopperCheckResult,
  kit: JumperKit,
  board: BreadboardSpec,
  absSpec: string,
  opts: WriteTopperOptions = {},
): TopperCheckResult {
  if (opts.write === false) return check;

  const inside = scope(opts.root);
  const outDir = resolve(opts.outDir ?? dirname(absSpec));
  inside(outDir);
  const base = slug(spec.name || basename(absSpec, ".json"));
  const inkPath = join(outDir, `${base}.ink`);
  const svgPath = join(outDir, `${base}-assembly.svg`);
  const htmlPath = join(outDir, `${base}-assembly.html`);
  const mdPath = join(outDir, `${base}-assembly.md`);
  const reportPath = join(outDir, `${base}-report.json`);
  const routedSpecPath = opts.writeRoutedSpec ? join(outDir, `${base}.routed.spec.json`) : null;
  for (const p of [inkPath, svgPath, htmlPath, mdPath, reportPath, ...(routedSpecPath ? [routedSpecPath] : [])]) {
    inside(p);
  }
  mkdirSync(outDir, { recursive: true });

  if (existsSync(inkPath)) {
    const firstLine = readFileSync(inkPath, "utf8").split("\n")[0] ?? "";
    if (!firstLine.includes(TOPPER_GENERATED_MARK)) {
      throw new Error(`refusing to overwrite hand-authored ${inkPath} (missing "${TOPPER_GENERATED_MARK}" header)`);
    }
  }
  if (routedSpecPath && resolve(routedSpecPath) === resolve(absSpec)) {
    throw new Error(`refusing to overwrite input spec ${absSpec}; pass --out DIR to write routed outputs elsewhere`);
  }

  const inkSrc = generateTopperInk(spec, check, kit, board, outDir, dirname(absSpec), `${base}-report.json`, opts.root);
  const svg = generateAssemblySvg(spec, check, board);
  const html = generateAssemblyHtml(spec, check, board);
  const md = generateAssemblyMarkdown(spec, check);

  writeAtomic(inkPath, inkSrc);
  writeAtomic(svgPath, svg);
  writeAtomic(htmlPath, html);
  writeAtomic(mdPath, md);
  const files: Record<string, string> = { ink: inkPath, svg: svgPath, html: htmlPath, md: mdPath, report: reportPath };
  const reportFiles: Record<string, string> = {
    ink: basename(inkPath),
    svg: basename(svgPath),
    html: basename(htmlPath),
    md: basename(mdPath),
    report: basename(reportPath),
  };
  if (routedSpecPath) {
    writeAtomic(routedSpecPath, JSON.stringify(spec, null, 2) + "\n");
    files.routed_spec = routedSpecPath;
    reportFiles.routed_spec = basename(routedSpecPath);
  }
  check.files = files;
  writeAtomic(reportPath, JSON.stringify({ ...check, files: reportFiles }, null, 2) + "\n");
  return check;
}

export function runTopper(specFile: string, opts: WriteTopperOptions = {}): TopperCheckResult {
  const { absSpec, spec } = readTopperSpec(specFile, opts.root);
  const { check, kit, board } = resolveAndCheckTopper(spec, opts);
  return writeTopperOutputs(spec, check, kit, board, absSpec, opts);
}
