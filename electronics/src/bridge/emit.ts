// Self-contained .ink board emission: PCB slab, surface paint, 3D parts, keepouts, and frames.

import { uniqueName } from "../geom.ts";
import { boardSurface, isThroughVia } from "../pcb-sdf.ts";
import { boardOutline, boxField, boxVec, cutout2d, hole2d } from "./cutouts.ts";
import { contextOf, drawParts, modelsOf, portFrame, pinTips, portOf } from "./ports.ts";
import { boardWiring, isConnector } from "./wiring.ts";
import { boardOf, byType, COLORS, CONNECTOR_ROLES, doNotBuild, ESTIMATED_COLOR, ESTIMATED_HEIGHT_MM, GENERATED_MARK, ident, isMeasured, ledColor, mountingHoles, num, oneLine, str, type Box, type CircuitJson, type InkOptions, type InkResult, type Part } from "./types.ts";

/** cos and sin of deg (in [0, 360)), exact at a multiple of 90. */
export function turnOf(deg: number): [number, number] {
  const right = Math.abs(deg / 90 - Math.round(deg / 90)) < 1e-9, a = (deg * Math.PI) / 180;
  return right ? [Math.round(Math.cos(a)), Math.round(Math.sin(a))] : [Math.cos(a), Math.sin(a)];
}

/**
 * Field f, built in a part's own frame, read from the board's: its origin at (x, y) on the top
 * face (top) or the bottom face turned over about its x axis, its x along (c, s).
 */
export function warpFromPart(f: string, x: number, y: number, c: number, s: number, top: boolean): string {
  const dx = x ? `(- x ${num(x)})` : "x", dy = y ? `(- y ${num(y)})` : "y";
  const lin = (k1: number, k2: number) => {
    const term = (k: number, d: string) => (Math.abs(k) < 1e-12 ? null : k === 1 ? d : k === -1 ? `(neg ${d})` : `(* ${num(k)} ${d})`);
    const ts = [term(k1, dx), term(k2, dy)].filter((v): v is string => !!v);
    return ts.length === 2 ? `(+ ${ts[0]} ${ts[1]})` : ts[0] ?? "0";
  };
  return top ? `(warp ${f} ${lin(c, s)} ${lin(-s, c)} (- z thickness))` : `(warp ${f} ${lin(c, s)} ${lin(s, -c)} (neg z))`;
}

function placed(f: string, p: Part): string {
  const top = p.layer === "top";
  const [c, s] = turnOf(((top ? p.rotation : p.rotation + 180) % 360 + 360) % 360);
  return `(max ${warpFromPart(f, p.x, p.y, c, s, top)} (box-field comp-${p.ident}-box))`;
}

/** A self-contained .ink of the board: PCB, component envelopes, frames, and (component-keepout allowance). */
export function circuitJsonToInk(cj: CircuitJson, parts: Part[], o: InkOptions): InkResult {
  const b = boardOf(cj);
  const t = b.thickness;
  const unsupported: string[] = [];
  const outline = boardOutline(b);
  const drills: string[] = [];
  const holes: InkResult["holes"] = [];
  const used = new Set<string>();
  const free = (id: string) => !used.has(id) && !used.has(`${id}-bottom`);
  const take = (id: string) => { used.add(id); used.add(`${id}-bottom`); return id; };
  const board = mountingHoles(cj);
  const named = new Map<string, string>();
  for (const h of board) {
    const given = o.holeNames ? o.holeNames.get(h.pcb_hole_id) : h.ink_feature_name;
    if (given === undefined) continue;
    named.set(h.pcb_hole_id, take(uniqueName(ident(given), (s) => !free(s), "-")));
  }
  let n = 0;
  for (const h of board) {
    let name = named.get(h.pcb_hole_id);
    if (!name) {
      do name = `H${++n}`; while (!free(name));
      take(name);
    }
    const g = hole2d(h);
    if (!g) { unsupported.push(`${h.pcb_hole_id}: hole shape ${h.hole_shape} not drawn`); continue; }
    drills.push(`  ${g} ; mount-${name}`);
    holes.push({ name, id: h.pcb_hole_id, x: h.x, y: h.y, diameter: typeof h.hole_diameter === "number" ? h.hole_diameter : null });
  }
  for (const h of [...byType(cj, "pcb_hole").filter((h) => h.pcb_component_id), ...byType(cj, "pcb_plated_hole")]) {
    const g = hole2d(h);
    if (g) drills.push(`  ${g}`);
    else unsupported.push(`${h.pcb_hole_id ?? h.pcb_plated_hole_id}: hole shape ${h.hole_shape ?? h.shape} not drawn`);
  }
  for (const v of byType(cj, "pcb_via")) {
    if (!(v.hole_diameter > 0)) continue;
    if (!isThroughVia(v)) {
      unsupported.push(`${v.pcb_via_id}: blind/buried via drill not drawn`);
      continue;
    }
    drills.push(`  (move (circle-2d ${num(v.hole_diameter / 2)}) ${num(v.x)} ${num(v.y)} 0)`);
  }
  for (const c of byType(cj, "pcb_cutout")) {
    const g = cutout2d(c);
    if (g) drills.push(`  ${g} ; cutout`);
    else unsupported.push(`${c.pcb_cutout_id}: ${c.shape} cutout not drawn`);
  }
  const estimated = parts.filter((p) => p.heightSource === "estimated");
  const declared = parts.filter((p) => p.heightSource === "declared");
  const external = parts.filter((p) => p.heightSource === "external");
  const measured = parts.filter(isMeasured);
  const models = modelsOf(parts, o.glb ?? null, t);
  const mouths = parts.filter((p) => isConnector(p, o.roles?.get(p.name))).map((part) => ({ part, mouth: portOf(part, b, models.get(part.id), contextOf(cj, part, t), o.portDirections?.get(part.name)), tips: pinTips(part, models.get(part.id), t) }));
  const ports = mouths.filter(({ part }) => CONNECTOR_ROLES.includes(o.roles?.get(part.name) ?? "")).map((m) => m.mouth);
  const L: string[] = [];
  L.push(`; ${oneLine(o.name)}.ink: ${GENERATED_MARK} from ${oneLine(o.source)} (tscircuit ${oneLine(o.tscircuitVersion)}).`);
  for (const message of doNotBuild(cj)) L.push(`; ${oneLine(message)}`);
  L.push(`; Do not edit: change the .tsx (or board-contract.json) and rebuild.`);
  L.push(`;`);
  L.push(`; Frame: x, y are tscircuit's PCB coordinates (for <board width height>, the board`);
  L.push(`; centre is the origin). PCB bottom face z = 0, top face z = ${num(t)}. The top side is +z.`);
  L.push(`; Frames: center (board centre, mid-plane), top (top face, z up), bottom (bottom face,`);
  L.push(`; z down), mount-<name> (each mounting hole, on the top face, z up; -bottom: bottom face,`);
  L.push(`; z down), comp-<name> (each component's origin on the face it sits on, z out of the`);
  L.push(`; board, x along its footprint's own +x: pin 1 to pin 2 of a two-pin part), port-<name>`);
  L.push(`; (each contract connector's mouth, z the way a plug goes out of it, from the contract,`);
  L.push(`; footprint or model. Sideways, y is up. With no direction, Ink guesses from the`);
  L.push(`; envelope's face toward a board edge within 2 mm, else its top face).`);
  L.push(`; Ports: every connector, by its name in lower case, its pins by their labels, and what the`);
  L.push(`; board's nets and declarations say they do (ink spec --section Ports).`);
  L.push(`;`);
  L.push(`; Drawn: the PCB's copper, solder mask, its openings and silkscreen as paint on its faces`);
  L.push(`; (its shape stays the plate), and each measured part piece by piece from its 3D model.`);
  L.push(`; Envelopes (comp-<name>-box, component-keepout) are the bounding boxes of those models,`);
  L.push(`; each over its model's whole height, the part inside the board's thickness included.`);
  if (estimated.length) {
    L.push(`; ESTIMATED HEIGHTS (not measurements; drawn orange): ${oneLine(estimated.map((p) => p.name).join(", "))}.`);
    for (const p of estimated) L.push(`;   ${oneLine(p.name)}: ${oneLine(p.heightNote)}`);
  } else if (declared.length) L.push(`; No height is estimated, but not every one was measured: the DECLARED ones below were taken from the .tsx.`);
  else if (external.length) L.push(`; Every onboard component height was measured from a 3D model; EXTERNAL 3D MODELS below omit placeholder boxes.`);
  else L.push(`; Every component height was measured from a 3D model.`);
  if (external.length) {
    L.push(`; EXTERNAL 3D MODELS (no placeholder box emitted; attach real catalog model to comp-<name>): ${oneLine(external.map((p) => p.name).join(", "))}.`);
    for (const p of external) L.push(`;   ${oneLine(p.name)}: ${oneLine(p.heightNote)}`);
  }
  for (const p of declared) L.push(`; DECLARED HEIGHT: ${oneLine(p.name)}: ${oneLine(p.heightNote)}`);
  for (const p of parts) if (p.leadsUnmodeled) L.push(`; LEADS NOT MODELLED: ${oneLine(p.name)}: ${oneLine(p.leadsUnmodeled)}`);
  for (const p of parts) if (p.leadsDeclared) L.push(`; DECLARED LEADS: ${oneLine(p.name)}: ${oneLine(p.leadsDeclared.note)}`);
  const wiring = boardWiring(cj, mouths, o.electrical ?? {}, new Set(["center", "top", "bottom"]));
  if (wiring.unsaid.length) {
    L.push(`; UNSAID: the board does not say what these pins carry: ${oneLine(wiring.unsaid.join("; "))}.`);
    L.push(`;   In the .tsx: providesPower and providesVoltage on a connector's pin where power comes onto the board, or on the part`);
    L.push(`;   that makes it; requiresGround on its return; isOutput where a signal comes onto the board, isInput where it leaves;`);
    L.push(`;   data-ink-runs="on" or "off" on a transistor.`);
  }
  for (const { mouth: q } of mouths) {
    if (q.source === "board-edge" || q.source === "board-face") L.push(`; UNVERIFIED: ${q.name} direction guessed. Set portDirection in the board contract.`);
  }
  for (const u of unsupported) L.push(`; NOT DRAWN: ${oneLine(u)}`);
  L.push(`(import "std")`);
  L.push(``);
  L.push(`; sha256 of board-contract.json (canonical JSON), or "none": compare with the contract's to know this file is current.`);
  L.push(`(def contract-hash ${str(o.contractHash ?? "none")})`);
  L.push(`(def thickness ${num(t)})`);
  L.push(`(def outline ${outline})`);
  L.push(drills.length ? `(def drills (min\n${drills.join("\n")}\n  1e6))` : `(def drills 1e6)`);
  L.push(`(def pcb (extrude-z (subtract outline drills) 0 thickness))`);
  L.push(``);
  const surface = boardSurface(cj);
  L.push(...surface.defs);
  L.push(``);
  L.push(`; Mounting holes, (vec x y diameter) each (diameter 0 for a non-round hole), in the order of mounting-hole-names.`);
  L.push(`(def mounting-hole-names (vec ${holes.map((h) => str(h.name)).join(" ")}))`);
  L.push(`(def mounting-holes (vec ${holes.map((h) => `(vec ${num(h.x)} ${num(h.y)} ${num(h.diameter ?? 0)})`).join(" ")}))`);
  L.push(``);
  L.push(`; Each component's envelope, (vec x0 x1 y0 y1 z0 z1) in mm, in the order of component-names;`);
  L.push(`; also one def per component, comp-<name>-box.`);
  L.push(`(def component-names (vec ${parts.map((p) => str(p.name)).join(" ")}))`);
  L.push(`(def component-boxes (vec ${parts.map((p) => boxVec(p.box)).join(" ")}))`);
  for (const p of parts) L.push(`(def comp-${p.ident}-box ${boxVec(p.box)}) ; ${oneLine(p.name)}: ${p.heightSource}`);
  L.push(``);
  const pinned = (o.pinned ?? []).map((name) => parts.find((p) => p.name === name)).filter((p): p is Part => !!p);
  const pinVec = (p: Part) => `(vec ${num(p.x)} ${num(p.y)} ${p.layer === "top" ? "thickness" : "0"} ${num(p.rotation)})`;
  L.push(`; Each contract-pinned component where it is on the board, (vec x y z rotation): its origin on the face`);
  L.push(`; it sits on and its rotation in degrees; pin-<name> each, and pins in the order of pin-names.`);
  L.push(`(def pin-names (vec ${pinned.map((p) => str(p.name)).join(" ")}))`);
  L.push(`(def pins (vec ${pinned.map(pinVec).join(" ")}))`);
  for (const p of pinned) L.push(`(def pin-${p.ident} ${pinVec(p)}) ; ${oneLine(p.name)}, ${p.layer}`);
  L.push(``);
  const drawnParts = drawParts(cj, parts, o.glb ?? null, models);
  const pieces: string[] = [];
  const measuredPieces: string[] = [];
  for (const p of parts) {
    const add = (line: string) => { pieces.push(line); if (p.heightSource !== "estimated") measuredPieces.push(line); };
    const role = o.roles?.get(p.name);
    const why = `${p.layer}, ${p.heightSource}${p.color ? `, ${p.color}` : ""}${role ? `, role ${role}` : ""}`;
    if (p.heightSource === "external" || (p.doNotPlace && p.height === 0 && p.protrusion === 0)) {
      const reason = p.heightSource === "external"
        ? `3D body omitted (mount external model at comp-${p.ident})`
        : "3D body omitted (do_not_place)";
      const note = `  ; ${oneLine(p.name)}: ${oneLine(why)}, ${reason}`;
      pieces.push(note);
      measuredPieces.push(note);
      continue;
    }
    if (o.omitPlaceholders && p.heightSource === "estimated") {
      pieces.push(`  ; ${oneLine(p.name)}: ${oneLine(why)}, visual placeholder omitted (--omit-placeholders; envelope stays in component-keepout/estimated-keepout)`);
      continue;
    }
    const look = p.heightSource === "estimated" ? ESTIMATED_COLOR : p.ftype === "simple_led" ? ledColor(p.color) : COLORS[p.ftype] ?? "(vec 0.3 0.3 0.32) 0 0.5";
    const drawn = drawnParts.get(p.id)?.pieces ?? [];
    if (!drawn.length) {
      add(`  (component (tag comp-${p.ident} ${boxField(p.box)}) ${look}) ; ${oneLine(p.name)}: ${oneLine(why)}, its envelope`);
      continue;
    }
    add(`  ; ${oneLine(p.name)}: ${oneLine(why)}, ${drawn.length} piece(s) of its model`);
    const byLook = new Map<string, string[]>();
    for (const d of drawn) byLook.set(d.look, [...(byLook.get(d.look) ?? []), d.field]);
    for (const [lk, fs] of byLook) add(`  (component (tag comp-${p.ident} ${placed(fs.length === 1 ? fs[0] : `(min ${fs.join(" ")})`, p)}) ${lk})`);
  }
  L.push(`; A part's pieces are built in its own frame (origin on the face it sits on, z out of the board)`);
  L.push(`; and warped to where its comp- frame is.`);
  L.push(`; An envelope's field from its numbers: (box-field comp-USB1-box).`);
  L.push(`(fn box-field (b) (emax (slab-x (nth b 0) (nth b 1)) (slab-y (nth b 2) (nth b 3)) (slab-z (nth b 4) (nth b 5))))`);
  const partsVec = (ls: string[]) => `(vec\n  (component (tag pcb pcb) ${surface.color} ${surface.metallic} ${surface.roughness})\n${ls.join("\n")}${ls.length ? "\n" : ""}  )`;
  L.push(`(def board-parts ${partsVec(pieces)})`);
  L.push(`; board-measured-parts omits orange estimated placeholder boxes (keeps the PCB and every measured or declared part).`);
  L.push(`(def board-measured-parts ${partsVec(measuredPieces)})`);
  L.push(``);
  const keepoutBoxes = (fn: string, boxes: Box[]) => boxes.length
    ? `(fn ${fn} (allowance) (- (min\n${boxes.map((bx) => `  ${boxField(bx)}`).join("\n")}\n  1e6) allowance))`
    : `(fn ${fn} (allowance) 1e6)`;
  const onboardKeepout = parts.filter((p) => p.heightSource !== "external" && !(p.doNotPlace && p.height === 0 && p.protrusion === 0));
  const externalLeadBoxes = external.filter((p) => p.leadsDeclared?.addedBox).map((p) => p.leadsDeclared!.addedBox!);
  L.push(`; Occupied component space grown by allowance (mm), in the board's frame. Place it where`);
  L.push(`; the board is to claim clearance from it:`);
  L.push(`;   (require lid-clear (clearance (shape-of root/lid) (place (pcb.component-keepout 0) (frame-of root/board)) 0.5))`);
  L.push(`; component-keepout is every onboard part (omits externalModel placeholders); measured-keepout`);
  L.push(`; only parts whose height was read off a 3D model, estimated-keepout the rest (estimated or`);
  L.push(`; declared heights: not measurements), plus any far-side lead volume added by declared leadProtrusion.`);
  L.push(keepoutBoxes("component-keepout", [...onboardKeepout.map((p) => p.box), ...externalLeadBoxes]));
  L.push(keepoutBoxes("measured-keepout", measured.map((p) => p.leadsDeclared?.modelBox ?? p.box)));
  L.push(keepoutBoxes("estimated-keepout", [
    ...estimated.map((p) => p.box),
    ...declared.map((p) => p.box),
    ...measured.filter((p) => p.leadsDeclared?.addedBox).map((p) => p.leadsDeclared!.addedBox!),
    ...externalLeadBoxes,
  ]));
  L.push(``);
  const frames: string[] = [];
  frames.push(`  (frame center (at (move ${num(b.center.x)} ${num(b.center.y)} ${num(t / 2)})))`);
  frames.push(`  (frame top (at (move ${num(b.center.x)} ${num(b.center.y)} thickness)))`);
  frames.push(`  (frame bottom (at (rot-x 180) (move ${num(b.center.x)} ${num(b.center.y)} 0)))`);
  for (const h of holes) {
    frames.push(`  (frame mount-${h.name} (at (move ${num(h.x)} ${num(h.y)} thickness)))`);
    frames.push(`  (frame mount-${h.name}-bottom (at (rot-x 180) (move ${num(h.x)} ${num(h.y)} 0)))`);
  }
  for (const p of parts) {
    frames.push(p.layer === "top"
      ? `  (frame comp-${p.ident} (at (rot-z ${num(p.rotation)}) (move ${num(p.x)} ${num(p.y)} thickness)))`
      : `  (frame comp-${p.ident} (at (rot-x 180) (rot-z ${num((p.rotation + 180) % 360)}) (move ${num(p.x)} ${num(p.y)} 0)))`);
  }
  for (const q of ports) frames.push(portFrame(q));
  const meta = [
    `(source ${str(o.source)})`,
    `(tscircuit ${str(o.tscircuitVersion)})`,
    `(contract-hash ${str(o.contractHash ?? "none")})`,
    `(estimated-height-components (${estimated.map((p) => str(p.name)).join(" ")}))`,
    `(declared-height-components (${declared.map((p) => str(p.name)).join(" ")}))`,
    `(external-model-components (${external.map((p) => str(p.name)).join(" ")}))`,
    `(estimated-height-mm ${ESTIMATED_HEIGHT_MM})`,
    `(not-drawn ${unsupported.length})`,
  ];
  L.push(`(body board (shape (paint-shape board-parts))`);
  L.push(`  (attr color (paint board-parts 1))`);
  L.push(`  (attr metallic (paint board-parts 2))`);
  L.push(`  (attr roughness (paint board-parts 3))`);
  L.push(`  (attr electronics (data ${meta.join(" ")}))`);
  L.push([...frames, ...wiring.clauses].join("\n") + ")");
  L.push(`(assembly root (instance board board))`);
  L.push(``);
  return { ink: L.join("\n"), unsupported, holes, ports, pinsUnsaid: wiring.unsaid };
}
