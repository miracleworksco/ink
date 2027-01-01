import { boardOf, boardRect, type CircuitJson } from "../bridge.ts";
import { boardDrills } from "../erc/dfm.ts";
import { layerStack, padOrPour, traceSegments } from "../erc/copper.ts";
import { BoxGrid, distPointToSeg, pointInPoly, segToSegDist, signedPolyDist, type Pt2 } from "../geom.ts";
import { lineAlphabet } from "./gerber-font.ts";

const coordinate = /^(?:G0([123]))?X(-?\d{1,10})Y(-?\d{1,10})(?:I(-?\d{1,10})J(-?\d{1,10}))?D0([123])\*$/;
type Stroke = { a: Pt2; b: Pt2; radius: number; rect?: Pt2[] };
type Aperture = { shape: string; params: number[] };

// Read only the absolute millimetre dialect emitted by the pinned exporter
// (linear strokes, G75 circular arcs outside regions, C/R/O and the exporter's
// pill/roundrect macros, and linear G36...G37 filled regions). Never silently
// treat an unsupported drawing as empty space: `unsupported` names the first
// line read as nothing.
function artwork(bytes: Uint8Array | undefined) {
  const text = new TextDecoder().decode(bytes);
  const apertures = new Map<string, Aperture>();
  const strokes: Stroke[] = [];
  let pos: Pt2 | undefined;
  let tool: Aperture | undefined;
  let interp: 1 | 2 | 3 = 1;
  let multiQuad = false;
  let inMacro = false;
  let unsupported = bytes ? undefined : "missing";
  if (!unsupported && (!text.includes("%FSLAX46Y46*%") || !text.includes("%MOMM*%"))) unsupported = "not absolute millimetres (FSLAX46Y46, MOMM)";
  let region: Pt2[][] | undefined;
  const lines = text.split(/\r?\n/);
  const refuse = (i: number) => { unsupported ??= `line ${i + 1}: ${lines[i].slice(0, 40)}`; };
  const closeRegion = (i: number) => {
    if (!region?.length) refuse(i);
    for (const c of region ?? []) {
      // A closed contour of at least three distinct corners: drop the repeated start.
      const ring = c.slice(0, -1);
      const end = c[c.length - 1];
      const area2 = ring.reduce((sum, p, j) => sum + p.x * c[j + 1].y - p.y * c[j + 1].x, 0);
      if (ring.length < 3 || end.x !== c[0].x || end.y !== c[0].y || !Number.isFinite(area2) || area2 === 0) refuse(i);
      else strokes.push({ a: ring[0], b: ring[0], radius: 0, rect: ring });
    }
    region = undefined;
  };
  const flash = (b: Pt2, t: Aperture | undefined, i: number) => {
    if (!t) { refuse(i); return; }
    const p = t.params;
    if (t.shape === "C" && p.length === 1 && p[0] > 0) {
      strokes.push({ a: b, b, radius: p[0] / 2 });
    } else if (t.shape === "R" && p.length === 2 && p[0] > 0 && p[1] > 0) {
      const w = p[0] / 2, h = p[1] / 2;
      const rect = [[-w, -h], [w, -h], [w, h], [-w, h]].map(([x, y]) => ({ x: b.x + x, y: b.y + y }));
      strokes.push({ a: b, b, radius: 0, rect });
    } else if (t.shape === "O" && p.length === 2 && p[0] > 0 && p[1] > 0) {
      const [w, h] = p;
      if (w > h) {
        const off = (w - h) / 2;
        strokes.push({ a: { x: b.x - off, y: b.y }, b: { x: b.x + off, y: b.y }, radius: h / 2 });
      } else if (h > w) {
        const off = (h - w) / 2;
        strokes.push({ a: { x: b.x, y: b.y - off }, b: { x: b.x, y: b.y + off }, radius: w / 2 });
      } else {
        strokes.push({ a: b, b, radius: w / 2 });
      }
    } else if (t.shape === "HORZPILL" && p.length === 4 && p[2] > 0 && p[3] >= 0 && Math.abs(p[1] - p[2]) < 1e-6 && Math.abs(p[3] - (p[0] - p[2]) / 2) < 1e-6) {
      const off = p[3];
      strokes.push({ a: { x: b.x - off, y: b.y }, b: { x: b.x + off, y: b.y }, radius: p[2] / 2 });
    } else if (t.shape === "VERTPILL" && p.length === 4 && p[2] > 0 && p[3] >= 0 && Math.abs(p[0] - p[2]) < 1e-6 && Math.abs(p[3] - (p[1] - p[2]) / 2) < 1e-6) {
      const off = p[3];
      strokes.push({ a: { x: b.x, y: b.y - off }, b: { x: b.x, y: b.y + off }, radius: p[2] / 2 });
    } else if (t.shape === "ROTATEDPILL" && p.length === 3 && p[0] > 0) {
      const [d, dx, dy] = p;
      strokes.push({ a: { x: b.x - dx, y: b.y - dy }, b: { x: b.x + dx, y: b.y + dy }, radius: d / 2 });
    } else if (t.shape === "ROUNDRECT" && p.length === 9 && p[0] >= 0) {
      const r = p[0];
      const rect = [[p[1], p[2]], [p[3], p[4]], [p[5], p[6]], [p[7], p[8]]].map(([x, y]) => ({ x: b.x + x, y: b.y + y }));
      strokes.push({ a: b, b, radius: r, rect });
    } else {
      refuse(i);
    }
  };
  const arcStrokes = (a: Pt2, b: Pt2, ci: number, cj: number, dir: 2 | 3, radius: number, i: number) => {
    const cx = a.x + ci, cy = a.y + cj;
    const r1 = Math.hypot(a.x - cx, a.y - cy), r2 = Math.hypot(b.x - cx, b.y - cy);
    if (!Number.isFinite(r1) || r1 <= 1e-6 || Math.abs(r1 - r2) > Math.max(0.01, 1e-3 * r1)) { refuse(i); return; }
    const a0 = Math.atan2(a.y - cy, a.x - cx), a1 = Math.atan2(b.y - cy, b.x - cx);
    let sweep = a1 - a0;
    if (dir === 2) { if (sweep >= -1e-9) sweep -= 2 * Math.PI; }
    else { if (sweep <= 1e-9) sweep += 2 * Math.PI; }
    const maxStep = Math.min(Math.PI / 36, 2 * Math.acos(Math.max(0, 1 - 0.001 / r1)));
    const steps = Math.max(4, Math.ceil(Math.abs(sweep) / Math.max(maxStep, 1e-3)));
    let prev = a;
    for (let s = 1; s <= steps; s++) {
      const next = s === steps ? b : { x: cx + r1 * Math.cos(a0 + (sweep * s) / steps), y: cy + r1 * Math.sin(a0 + (sweep * s) / steps) };
      strokes.push({ a: prev, b: next, radius });
      prev = next;
    }
  };
  lines.forEach((line, i) => {
    if (inMacro) {
      if (line.endsWith("*%")) inMacro = false;
      return;
    }
    if (line.startsWith("%AM")) {
      if (!line.endsWith("*%")) inMacro = true;
      return;
    }
    if (line === "G36*") { region ? refuse(i) : (region = []); return; }
    if (line === "G37*") { region ? closeRegion(i) : refuse(i); return; }
    if (line === "G75*") { if (region) refuse(i); else multiQuad = true; return; }
    if (line === "G74*") { if (region) refuse(i); else multiQuad = false; return; }
    if (line === "G01*") { interp = 1; return; }
    if (line === "G02*" || line === "G03*") {
      if (region) refuse(i);
      else interp = line === "G02*" ? 2 : 3;
      return;
    }
    const def = line.match(/^%ADD(\d+)(\w+),(-?[\d.]+(?:X-?[\d.]+)*)\*%$/);
    if (def) {
      const params = def[3].split("X").map(Number);
      if (params.every(Number.isFinite)) apertures.set(def[1], { shape: def[2], params });
      return;
    }
    const select = line.match(/^D(\d+)\*$/);
    if (select) { tool = apertures.get(select[1]); return; }
    const op = line.match(coordinate);
    if (!op) {
      if (/^(X|Y|G0?[23](?!\d)|G3[67]|%LPC)/.test(line) || (region && line && !/^(G04|G01\*$)/.test(line))) refuse(i);
      return;
    }
    if (op[1]) {
      const nextInterp = Number(op[1]) as 1 | 2 | 3;
      if (region && nextInterp !== 1) { refuse(i); return; }
      interp = nextInterp;
    }
    const b = { x: +op[2] / 1e6, y: +op[3] / 1e6 };
    const hasIJ = op[4] !== undefined && op[5] !== undefined;
    const a = op[6] === "3" ? b : pos;
    pos = b;
    if (region) {
      if (hasIJ || interp !== 1) refuse(i);
      else if (op[6] === "2") region.push([b]);
      else if (op[6] === "1" && region.length) region[region.length - 1].push(b);
      else refuse(i);
      return;
    }
    if (op[6] === "2") {
      if (hasIJ) refuse(i);
      return;
    }
    if (op[6] === "3") {
      if (hasIJ) refuse(i);
      else flash(b, tool, i);
      return;
    }
    // op[6] === "1"
    if (a && tool?.shape === "C" && tool.params.length === 1 && tool.params[0] > 0) {
      if (interp === 1) {
        if (hasIJ) refuse(i);
        else strokes.push({ a, b, radius: tool.params[0] / 2 });
      } else if (multiQuad && hasIJ) {
        arcStrokes(a, b, +op[4] / 1e6, +op[5] / 1e6, interp, tool.params[0] / 2, i);
      } else {
        refuse(i);
      }
    } else {
      refuse(i);
    }
  });
  if (region || inMacro) refuse(lines.length - 1);
  return { strokes, unsupported };
}

function overlaps({ a, b, radius }: Stroke, pad: Stroke) {
  const r = pad.rect;
  if (r) return pointInPoly(a, r) || r.some((p, i) => segToSegDist(a, b, p, r[(i + 1) % r.length]).dist <= radius + pad.radius);
  if (pad.a === pad.b) return distPointToSeg(pad.a, a, b) <= radius + pad.radius;
  return segToSegDist(a, b, pad.a, pad.b).dist <= radius + pad.radius;
}

function strokeBounds(s: Stroke): [number, number, number, number] {
  let x0 = Math.min(s.a.x, s.b.x), x1 = Math.max(s.a.x, s.b.x);
  let y0 = Math.min(s.a.y, s.b.y), y1 = Math.max(s.a.y, s.b.y);
  if (s.rect) {
    for (const p of s.rect) {
      if (p.x < x0) x0 = p.x;
      if (p.x > x1) x1 = p.x;
      if (p.y < y0) y0 = p.y;
      if (p.y > y1) y1 = p.y;
    }
  }
  return [x0 - s.radius, y0 - s.radius, x1 + s.radius, y1 + s.radius];
}

export function silkWarnings(circuit: CircuitJson, zip: Map<string, Uint8Array>) {
  const warnings: string[] = [];
  for (const e of circuit) {
    if (e.type !== "pcb_silkscreen_text") continue;
    const missing = [...new Set<string>(e.text)].filter(c => c !== " " && !lineAlphabet[c]?.length);
    if (missing.length) warnings.push(`Gerber silkscreen drops ${JSON.stringify(missing)} from "${e.text}".`);
  }
  const edges = artwork(zip.get("Edge_Cuts.gbr"));
  const edgeGrid = new BoxGrid<Stroke>(2);
  for (const e of edges.strokes) {
    const [x0, y0, x1, y1] = strokeBounds(e);
    edgeGrid.add(e, x0, y0, x1, y1);
  }
  for (const side of ["F", "B"]) {
    const layer = side + "_SilkScreen.gbr";
    const silk = artwork(zip.get(layer));
    const mask = artwork(zip.get(side + "_Mask.gbr"));
    // Silk and outline are read as strokes only: a filled shape in either is not checked.
    const why = [[layer, silk.unsupported ?? (silk.strokes.some(s => s.rect) ? "filled shapes" : undefined)],
      [side + "_Mask.gbr", mask.unsupported], ["Edge_Cuts.gbr", edges.unsupported ?? (!edges.strokes.length ? "no outline"
        : edges.strokes.some(s => s.rect) ? "filled shapes" : undefined)]].filter(([, w]) => w).map(([f, w]) => `${f} ${w}`);
    if (why.length)
      warnings.push(`${layer}: cannot fully check silkscreen against outline and mask (unsupported artwork: ${why.join("; ")}).`);
    const maskGrid = new BoxGrid<Stroke>(2);
    for (const p of mask.strokes) {
      const [x0, y0, x1, y1] = strokeBounds(p);
      maskGrid.add(p, x0, y0, x1, y1);
    }
    // Odd-even containment across all profile loops, including cutouts.
    // Check the whole swept stroke, not just the endpoints or label anchor.
    const outside = silk.strokes.find((s) => {
      const { a, b, radius } = s;
      const [x0, y0, x1, y1] = strokeBounds(s);
      for (const { a: p, b: q } of edgeGrid.query(x0, y0, x1, y1, 0)) {
        if (segToSegDist(a, b, p, q).dist < radius) return true;
      }
      let inside = false;
      for (const { a: p, b: q } of edges.strokes) {
        if ((p.y > a.y) !== (q.y > a.y) && a.x < (q.x - p.x) * (a.y - p.y) / (q.y - p.y) + p.x) inside = !inside;
      }
      return !inside;
    });
    const hit = silk.strokes.find((s) => {
      const [x0, y0, x1, y1] = strokeBounds(s);
      return maskGrid.query(x0, y0, x1, y1, 0).some(p => overlaps(s, p));
    });
    const near = (s: Stroke) => `near (${s.a.x.toFixed(3)}, ${s.a.y.toFixed(3)}) mm`;
    if (outside) warnings.push(`${layer}: silkscreen outside the board outline ${near(outside)}.`);
    if (hit) warnings.push(`${layer}: silkscreen crosses a solder mask opening ${near(hit)}.`);
  }
  return warnings;
}

// Match at FSLAX46 resolution. The exporter rounds after scaling (including
// negative half steps). Segment direction and the order of objects don't matter.
function pointKey(x: number, y: number) {
  return `(${+(x * 1e6).toFixed(0)},${+(y * 1e6).toFixed(0)})`;
}

function edgeKey(a: string, b: string, region: boolean) {
  return (region ? "pad edge " : "trace ") + (a < b ? a + "-" + b : b + "-" + a);
}

function expectedFeatures(circuit: CircuitJson) {
  const layers = new Map<string, Map<string, number>>();
  function add(layer: string, key: string) {
    let counts = layers.get(layer);
    if (!counts) layers.set(layer, counts = new Map());
    counts.set(key, (counts.get(key) ?? 0) + 1);
  }
  for (const e of circuit) {
    if (e.type === "pcb_trace" && Array.isArray(e.route)) {
      for (const { a, b, wire } of traceSegments(e.route))
        add(wire.layer, edgeKey(pointKey(a.x, a.y), pointKey(b.x, b.y), false));
    } else if (e.type === "pcb_smtpad") {
      // Rotated rectangles without a positive corner_radius and polygons are
      // drawn as filled regions with square corners: the exporter ignores
      // rect_border_radius. The other pad shapes use one flash at the pad centre.
      if (e.shape === "polygon" || (e.shape === "rotated_rect" && !(e.corner_radius > 0))) {
        const ring: Pt2[] | undefined = e.shape === "polygon" ? e.points
          : padOrPour({ ...e, rect_border_radius: 0, corner_radius: 0 })?.core.vertices;
        if (!ring?.length) continue;
        const keys = ring.map(p => pointKey(p.x, p.y));
        keys.forEach((p, i) => add(e.layer, edgeKey(p, keys[(i + 1) % keys.length], true)));
      } else add(e.layer, "pad " + pointKey(e.x, e.y));
    }
  }
  return layers;
}

/**
 * Verify multi-layer Gerber copper stackup (F_Cu, In1_Cu..In{N-2}_Cu, B_Cu), Gerber framing,
 * inner-plane/trace artwork presence, balanced G36/G37 regions, and PTH/NPTH Excellon drill parity.
 * A complete export additionally requires the auxiliary layers and exact drill geometry.
 */
export function gerberStackupWarnings(circuit: CircuitJson, zip: Map<string, Uint8Array>, scope: "stackup" | "archive" = "stackup"): string[] {
  const warnings: string[] = [];
  const hasBoard = circuit.some((e) => e.type === "pcb_board");
  const board = hasBoard ? boardOf(circuit) : undefined;
  const numLayers = board?.numLayers ?? 2;
  const outline = board && (board.outline ?? boardRect(board));
  if (!outline || !outline.every(p => Number.isFinite(p.x) && Number.isFinite(p.y)))
    warnings.push("Gerber archive has no finite board outline for checking coordinates.");
  const drills = boardDrills(circuit, new Map());
  const features = expectedFeatures(circuit);

  // Determine which Circuit JSON copper layers actually carry authored or routed copper features.
  const requiredArtwork = new Set(["Edge_Cuts.gbr"]);
  const layersWithCopper = new Set<string>();
  for (const drill of drills) if (drill.plated) {
    layersWithCopper.add(drill.layers[0]);
    layersWithCopper.add(drill.layers[drill.layers.length - 1]);
  }
  for (const e of circuit) {
    const side = e.layer === "top" ? "F" : e.layer === "bottom" ? "B" : null;
    if (side) {
      if (e.type === "pcb_solder_paste") requiredArtwork.add(side + "_Paste.gbr");
      if (e.type === "pcb_smtpad" && !e.is_covered_with_solder_mask) requiredArtwork.add(side + "_Mask.gbr");
      if (e.type === "pcb_silkscreen_path" && e.route?.length > 1) requiredArtwork.add(side + "_SilkScreen.gbr");
    }
    if (e.type === "pcb_copper_pour" && typeof e.layer === "string") layersWithCopper.add(e.layer);
    else if (e.type === "pcb_smtpad" && typeof e.layer === "string") layersWithCopper.add(e.layer);
    else if (e.type === "pcb_copper_text") {
      const l = typeof e.layer === "object" ? e.layer?.name : e.layer;
      if (typeof l === "string") layersWithCopper.add(l);
    } else if (e.type === "pcb_trace" && Array.isArray(e.route)) {
      for (const pt of e.route) if (pt?.route_type === "wire" && typeof pt.layer === "string") layersWithCopper.add(pt.layer);
    }
  }

  type CopperSpec = { file: string; alts: string[]; cjLayer: string; index: number; pos: "Top" | "Inr" | "Bot" };
  const expectedCopper: CopperSpec[] = [{ file: "F_Cu.gbr", alts: ["F.Cu.gbr", "GTL.gbr"], cjLayer: "top", index: 1, pos: "Top" }];
  if (numLayers >= 2) {
    for (let k = 1; k <= numLayers - 2; k++) {
      expectedCopper.push({ file: `In${k}_Cu.gbr`, alts: [`In${k}.Cu.gbr`, `G${k}.gbr`], cjLayer: `inner${k}`, index: k + 1, pos: "Inr" });
    }
    expectedCopper.push({ file: "B_Cu.gbr", alts: ["B.Cu.gbr", "GBL.gbr"], cjLayer: "bottom", index: numLayers, pos: "Bot" });
  }

  const copper = new Map<string, CopperSpec>();
  for (const spec of expectedCopper) {
    const key = [spec.file, ...spec.alts].find(k => zip.has(k));
    if (key) copper.set(key, spec);
    else warnings.push(`Gerber archive is missing required ${numLayers}-layer copper file ${spec.file}.`);
  }
  const functions = new Map([["Edge_Cuts.gbr", "Profile,NP"]]);
  for (const [side, pos] of [["F", "Top"], ["B", "Bot"]]) {
    functions.set(side + "_Mask.gbr", "Soldermask," + pos);
    functions.set(side + "_Paste.gbr", "Paste," + pos);
    functions.set(side + "_SilkScreen.gbr", "Legend," + pos);
  }
  if (scope === "archive") {
    for (const name of functions.keys()) if (!zip.has(name)) warnings.push(`Gerber archive is missing ${name}.`);
  }
  for (const [name, spec] of copper) functions.set(name, `Copper,L${spec.index},${spec.pos}`);
  for (const [key, raw] of zip) {
    if (!/\.gbr$/i.test(key)) continue;
    const spec = copper.get(key);
    const lines = new TextDecoder().decode(raw).split(/\r?\n/).map(l => l.trim()).filter(Boolean);
    if (!lines.length) {
      warnings.push(`${key}: Gerber file is empty.`);
      continue;
    }
    if (lines.filter(l => l.startsWith("%FS")).join() !== "%FSLAX46Y46*%" ||
        lines.filter(l => l.startsWith("%MO")).join() !== "%MOMM*%" || lines.indexOf("M02*") !== lines.length - 1)
      warnings.push(`${key}: Gerber is missing required RS-274X framing (FSLAX46Y46, MOMM, or M02*).`);
    const fn = lines.filter(l => l.startsWith("%TF.FileFunction,")).join().match(/^%TF\.FileFunction,([^*]+)\*%$/)?.[1];
    const expected = functions.get(key);
    if (!spec && (fn?.startsWith("Copper,") || /^(?:In\d+[._]Cu|[FB][._]Cu|G(?:TL|BL|\d+))\.gbr$/i.test(key)))
      warnings.push(`${key}: unexpected copper file for a ${numLayers}-layer stackup.`);
    else if (expected && fn !== expected)
      warnings.push(`${key}: FileFunction declares ${fn ?? "nothing"} (expected ${expected.replace(/^Copper,/, "")} for a ${numLayers}-layer stackup).`);

    let depth = 0, mismatch = false, hasArtwork = false, complete = true;
    const needed = spec && features.get(spec.cjLayer);
    const smdTools = new Set<string>();
    let smd = false;
    let prev: string | undefined;
    for (const [i, line] of lines.entries()) {
      // A coincident via or plated land cannot stand in for an SMT pad.
      if (needed?.size && lines[i - 1] === "%TA.AperFunction,SMDPad,CuDef*%") {
        const tool = line.match(/^%ADD(\d+)/);
        if (tool) smdTools.add(tool[1]);
      }
      if (needed?.size && line.startsWith("D")) smd = smdTools.has(line.slice(1, -1));
      if (line === "G36*") { if (depth++) mismatch = true; continue; }
      if (line === "G37*") { if (--depth !== 0) mismatch = true; continue; }
      if (!/^(?:G0?[123])?[XYIJ]/.test(line)) continue;
      const op = line.match(coordinate);
      if (!op) {
        warnings.push(`${key}: invalid Gerber coordinate ${line.slice(0, 60)}.`);
        complete = false;
        break;
      }
      // I/J are offsets to arc centres, not board coordinates. Half a unit
      // of rounding on each axis is less than one unit in the 4.6 format.
      const p = { x: +op[2] / 1e6, y: +op[3] / 1e6 };
      if (outline && !pointInPoly(p, outline) && signedPolyDist(p, outline) > 1e-6) {
        warnings.push(`${key}: coordinate (${p.x}, ${p.y}) mm outside the board outline.`);
        complete = false;
        break;
      }
      if (op[6] !== "2") hasArtwork = true;
      if (needed?.size) {
        // Match each expected feature once. Pours, plated lands and copper
        // lettering can contribute additional drawing commands.
        const next = `(${+op[2]},${+op[3]})`;
        const feature = op[6] === "3" && smd ? "pad " + next
          : op[6] === "1" && prev && (!depth || smd) ? edgeKey(prev, next, depth > 0) : "";
        const count = needed.get(feature);
        if (count === 1) needed.delete(feature);
        else if (count) needed.set(feature, count - 1);
        prev = next;
      }
    }
    if (spec && needed?.size && hasArtwork && complete)
      warnings.push(`${key}: copper geometry mismatch, missing ${needed.keys().next().value} nm on ${spec.cjLayer}.`);
    if (mismatch || depth !== 0) warnings.push(`${key}: unbalanced G36/G37 filled copper region block.`);
    if (!hasArtwork && spec && layersWithCopper.has(spec.cjLayer))
      warnings.push(`${key}: board has copper on ${spec.cjLayer}, but exported Gerber contains no copper artwork.`);
    if (!hasArtwork && requiredArtwork.has(key)) warnings.push(`${key}: missing expected artwork.`);
  }

  warnings.push(...drillWarnings(circuit, zip, drills, outline, scope === "archive"));
  return warnings;
}

function drillWarnings(circuit: CircuitJson, zip: Map<string, Uint8Array>, drills: ReturnType<typeof boardDrills>,
                       outline: Pt2[] | undefined, checkGeometry: boolean) {
  const warnings: string[] = [];
  const stack = layerStack(circuit);
  const numLayers = stack.length;
  const expected = new Map<string, string[]>();
  function expectHit(span: string, hit: string) {
    const list = expected.get(span) ?? [];
    list.push(hit);
    expected.set(span, list);
  }
  for (const d of drills) {
    const span = d.plated ? `L${stack.indexOf(d.layers[0]) + 1}-L${stack.indexOf(d.layers.at(-1)!) + 1}` : "NPTH";
    const [start, end] = d.core.vertices;
    expectHit(span, drillKey(d.radius * 2, start, end));
  }
  for (const e of circuit) {
    if (e.type === "pcb_cutout" && e.shape === "circle" && outline && signedPolyDist(e.center, outline) <= -e.radius)
      expectHit("NPTH", drillKey(e.radius * 2, e.center));
    if (["pcb_via", "pcb_hole", "pcb_plated_hole"].includes(e.type)) {
      if (![e.x, e.y, e.hole_offset_x ?? 0, e.hole_offset_y ?? 0].every(Number.isFinite))
        warnings.push(`${e[e.type + "_id"] ?? e.type}: invalid source drill position.`);
      const diameter = e.hole_diameter ?? Math.min(e.hole_width, e.hole_height);
      if (!Number.isFinite(diameter) || diameter <= 0)
        warnings.push(`${e[e.type + "_id"] ?? e.type}: invalid source drill diameter.`);
    }
  }
  for (const [name, data] of zip) {
    if (!/\.(drl|xln)$/i.test(name)) continue;
    const text = new TextDecoder().decode(data);
    const fn = text.match(/TF\.FileFunction,(Plated|NonPlated),(\d+),(\d+),(PTH|NPTH)\s*$/m);
    if (!fn || (fn[1] === "NonPlated") !== (fn[4] === "NPTH")) {
      warnings.push(`${name}: invalid Excellon plating or layer declaration.`);
      continue;
    }
    const span = `L${fn[2]}-L${fn[3]}`;
    const key = fn[4] === "NPTH" ? "NPTH" : span;
    if (!expected.has(key) || (key === "NPTH" && span !== `L1-L${numLayers}`) ||
        (/^drill[-_]/i.test(name) && name !== (key === "NPTH" ? "drill_npth.drl" : `drill-${span}.drl`)))
      warnings.push(`${name}: drill layer span ${span} does not match ${numLayers}-layer board.`);
    const hits = drillHits(text, outline);
    const wanted = expected.get(key) ?? [];
    expected.delete(key);
    if (typeof hits === "string") warnings.push(`${name}: ${hits}`);
    else if (hits.length !== wanted.length)
      warnings.push(`${name}: found ${hits.length} drill hits, expected ${wanted.length}.`);
    else if (checkGeometry) {
      wanted.sort();
      hits.sort();
      const i = wanted.findIndex((w, i) => w !== hits[i]);
      if (i >= 0) warnings.push(`${name}: drill mismatch in mm, expected ${wanted[i]}, found ${hits[i]}.`);
    }
  }
  for (const key of expected.keys()) warnings.push(key === "NPTH"
    ? "Gerber archive is missing a non-plated (NPTH) Excellon drill file for board mounting holes."
    : `Gerber archive is missing a plated (PTH) Excellon drill file for board vias/plated holes (${key}).`);
  return warnings;
}

// Compare the multiset of physical holes per span at the output precision.
// A missing hole replaced with a duplicate would pass a count alone.
function drillKey(diameter: number, start: Pt2, end?: Pt2) {
  const point = (p: Pt2, digits: number) => `X${+p.x.toFixed(digits)}Y${+p.y.toFixed(digits)}`;
  return `D${+diameter.toFixed(6)} ${point(start, 4)}` + (end ? " G85" + point(end, 3) : "");
}

// Absolute, decimal millimetres from the pinned exporter. A G85 continues
// the previous hit to the other end of a slot with the same selected tool.
function drillHits(text: string, outline: Pt2[] | undefined): string[] | string {
  const lines = text.split(/\r?\n/).map(l => l.trim()).filter(l => l && !l.startsWith(";"));
  const split = lines.indexOf("%");
  if (lines[0] !== "M48" || lines.at(-1) !== "M30" || split < 2 || !lines.slice(1, split).includes("METRIC"))
    return "malformed Excellon drill header or trailer.";
  const tools = new Map<string, number>();
  for (const line of lines.slice(1, split)) {
    if (line === "METRIC" || line === "FMAT,2") continue;
    const tool = line.match(/^T(\d+)C(\d+(?:\.\d+)?)$/);
    if (!tool || tools.has(tool[1]) || !Number.isFinite(+tool[2]) || +tool[2] <= 0)
      return `invalid drill tool or diameter ${line.slice(0, 60)}.`;
    tools.set(tool[1], +tool[2]);
  }
  const hits: string[] = [];
  let selected: number | undefined, start: Pt2 | undefined;
  for (const line of lines.slice(split + 1, -1)) {
    if (line === "G90" || line === "G05") continue;
    if (line.startsWith("T")) {
      selected = tools.get(line.slice(1));
      if (!selected) return `undefined drill tool ${line}.`;
      start = undefined;
      continue;
    }
    const hit = line.match(/^(G85)?X(-?\d+(?:\.\d+)?)Y(-?\d+(?:\.\d+)?)$/);
    if (!hit || !selected || (hit[1] && !start) || !Number.isFinite(+hit[2]) || !Number.isFinite(+hit[3]))
      return `invalid drill hit ${line.slice(0, 60)}.`;
    const p = { x: +hit[2], y: +hit[3] };
    // G85 endpoints have three decimals, ordinary hits four.
    if (outline && signedPolyDist(p, outline) > (hit[1] ? 0.001 : 0.0001))
      return `drill coordinate (${p.x}, ${p.y}) mm outside the board outline.`;
    if (hit[1] && start) {
      hits[hits.length - 1] = drillKey(selected, start, p);
      start = undefined;
    } else {
      hits.push(drillKey(selected, p));
      start = p;
    }
  }
  return hits.length ? hits : "Excellon drill file has no drill hits.";
}
