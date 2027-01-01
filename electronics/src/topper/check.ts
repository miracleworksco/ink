// Topper spec resolution, opening placement, wire/layer clearance checks, tweezer reliefs, and Union-Find netlist verification.

import { buildFilletedPath, colToX, computeLegHoleDims, distToOpening, endpointToStrip, endpointToXY, epKey, isValidRailColumn, rowToY, samplePath, waypointToXY } from "./geometry.ts";
import { buildBomRecord, formatEp, inferRole, loadPresetRegistry, resolveBreadboard, resolveColor, resolveKit, slug } from "./presets.ts";
import { DEFAULT_PLATE, ROW_INDEX, type BreadboardSpec, type CheckTopperOptions, type GridEndpoint, type JumperKit, type Layer2PlateInfo, type OpeningRect, type PlateOptions, type ResolvedWire, type TopperBomRecord, type TopperCheckResult, type TopperProblem, type TopperSpec, type TweezerRelief } from "./types.ts";

function validateEndpoint(ep: GridEndpoint, label: string, board: BreadboardSpec, problems: TopperProblem[]) {
  if (ep.rail) {
    if (!isValidRailColumn(ep.col, board)) {
      problems.push({
        severity: "error",
        code: "missing_rail_hole",
        message: `${label} lands on ${ep.rail} column ${ep.col}, which has NO rail contact hole on ${board.name} (5-hole rail groups skip multiples of ${board.rail_group_size + 1})`,
      });
    }
  } else {
    if (ep.col < 1 || ep.col > board.columns) {
      problems.push({ severity: "error", code: "col_out_of_range", message: `${label} column ${ep.col} out of range 1..${board.columns}` });
    }
    if (!ep.row || !(ep.row in ROW_INDEX)) {
      problems.push({ severity: "error", code: "invalid_row", message: `${label} has invalid row "${ep.row}" (expected a..j)` });
    }
  }
}

function buildOpenings(spec: TopperSpec, board: BreadboardSpec, problems: TopperProblem[]): OpeningRect[] {
  const openings: OpeningRect[] = [];
  for (const mod of spec.modules ?? []) {
    const x0 = colToX(Math.min(mod.window.col_start, mod.window.col_end), board);
    const x1 = colToX(Math.max(mod.window.col_start, mod.window.col_end), board);
    const y0 = rowToY(mod.window.row_start, board);
    const y1 = rowToY(mod.window.row_end, board);
    const sx = Math.abs(x1 - x0) + 2 * (mod.window.pad_x_mm ?? 1.8);
    const sy = Math.abs(y1 - y0) + 2 * (mod.window.pad_y_mm ?? 1.8);
    const cy = 0.5 * (y0 + y1);
    openings.push({ name: mod.name, kind: "rect", cx: 0.5 * (x0 + x1), cy, sx, sy, r: mod.window.corner_r_mm ?? 0.6, crosses_trench: cy - sy * 0.5 < 1.5 && cy + sy * 0.5 > -1.5 });
  }
  for (const conn of spec.connectors ?? []) {
    const pts = conn.pins.map((p) => {
      validateEndpoint(p.at, `${conn.name}.${p.name}`, board, problems);
      return endpointToXY(p.at, board);
    });
    const xs = pts.map((p) => p[0]), ys = pts.map((p) => p[1]);
    const cx = 0.5 * (Math.min(...xs) + Math.max(...xs));
    const cy = 0.5 * (Math.min(...ys) + Math.max(...ys));
    const sx = conn.slot_w_mm ?? Math.max(...xs) - Math.min(...xs) + 3.2;
    const sy = conn.slot_h_mm ?? Math.max(...ys) - Math.min(...ys) + 3.2;
    openings.push({ name: conn.name, kind: "rect", cx, cy, sx, sy, r: 0.4, crosses_trench: cy - sy * 0.5 < 1.5 && cy + sy * 0.5 > -1.5 });
  }
  for (const pas of spec.passives ?? []) {
    if (pas.kind === "electrolytic-cap" && pas.pos && pas.neg) {
      validateEndpoint(pas.pos, `${pas.name}.pos`, board, problems);
      validateEndpoint(pas.neg, `${pas.name}.neg`, board, problems);
      const pPos = endpointToXY(pas.pos, board), pNeg = endpointToXY(pas.neg, board);
      const dia = pas.pocket_dia_mm ?? (pas.dia_mm ?? 8.0) + 1.0;
      openings.push({ name: pas.name, kind: "circle", cx: 0.5 * (pPos[0] + pNeg[0]), cy: 0.5 * (pPos[1] + pNeg[1]), sx: dia, sy: dia, r: dia * 0.5, crosses_trench: false });
    } else if (pas.kind === "upright-resistor" && pas.body_at && pas.lead_at) {
      validateEndpoint(pas.body_at, `${pas.name}.body`, board, problems);
      validateEndpoint(pas.lead_at, `${pas.name}.lead`, board, problems);
      const pb = endpointToXY(pas.body_at, board), pl = endpointToXY(pas.lead_at, board);
      openings.push({ name: pas.name, kind: "rect", cx: 0.5 * (pb[0] + pl[0]), cy: 0.5 * (pb[1] + pl[1]), sx: Math.abs(pl[0] - pb[0]) + 2.6, sy: Math.abs(pl[1] - pb[1]) + 2.6, r: 1.1, crosses_trench: false });
    }
  }
  return openings;
}

export function resolveAndCheckTopper(
  spec: TopperSpec,
  opts: CheckTopperOptions = {},
): { check: TopperCheckResult; kit: JumperKit; board: BreadboardSpec } {
  if (!spec || typeof spec !== "object" || Array.isArray(spec)) {
    throw new Error("topper spec must be a JSON object");
  }
  if (!spec.nets || typeof spec.nets !== "object" || Array.isArray(spec.nets)) {
    throw new Error("topper spec must define a nets object");
  }
  const registry = loadPresetRegistry();
  const { kit, source: kitSource } = resolveKit(spec.kit, opts.kitOverride, registry, opts.benchPath, opts.root);
  const { board, source: boardSource } = resolveBreadboard(spec.breadboard, opts.breadboardOverride, registry, opts.benchPath, opts.root);
  const plate: Required<PlateOptions> = { ...DEFAULT_PLATE, ...(spec.plate ?? {}) };
  const problems: TopperProblem[] = [];

  if (spec.max_layers !== undefined && spec.max_layers !== 1 && spec.max_layers !== 2) {
    problems.push({ severity: "error", code: "invalid_max_layers", message: `spec max_layers must be 1 or 2 (got ${String(spec.max_layers)})` });
  }
  const effectiveMaxLayers: 1 | 2 = opts.maxLayers ?? (spec.max_layers === 1 || spec.max_layers === 2 ? spec.max_layers : 2);
  const specWires = spec.wires ?? [];
  const hasLayer2 = specWires.some((w) => w.layer === 2);
  const layers: 1 | 2 = hasLayer2 ? 2 : 1;
  if (hasLayer2 && effectiveMaxLayers < 2) {
    problems.push({
      severity: "error",
      code: "max_layers_exceeded",
      message: `spec uses 2 layers (${specWires.filter((w) => w.layer === 2).length} Layer 2 wire(s)), exceeding max_layers=${effectiveMaxLayers}`,
    });
  }

  const channelWidth = kit.wire_diameter_mm + plate.channel_clearance_mm;
  const channelHW = channelWidth * 0.5;
  if (plate.floor_mm > plate.thickness_mm - channelWidth + 0.05) {
    problems.push({
      severity: "warning",
      code: "channel_shallow",
      message: `wire OD ${kit.wire_diameter_mm} mm + clearance ${plate.channel_clearance_mm} mm needs ${channelWidth.toFixed(2)} mm depth, leaving ${(plate.thickness_mm - channelWidth).toFixed(2)} mm floor under ${plate.thickness_mm} mm plate`,
    });
  }
  plate.floor_mm = Math.round(Math.max(0.45, Math.min(plate.floor_mm, plate.thickness_mm - channelWidth)) * 100) / 100;

  if (hasLayer2) {
    const minL1Thickness = Math.ceil((plate.floor_mm + channelHW + kit.wire_diameter_mm * 0.5 + 0.1) * 20) / 20;
    if (plate.thickness_mm < minL1Thickness) plate.thickness_mm = Math.round(minL1Thickness * 100) / 100;
  }

  const legPenetration = kit.leg_length_mm - (plate.floor_mm + channelHW);
  if (legPenetration < 2.5) {
    problems.push({
      severity: "error",
      code: "leg_too_short",
      message: `kit leg length ${kit.leg_length_mm} mm leaves only ${legPenetration.toFixed(2)} mm inside breadboard clips (need >= 2.5 mm)`,
    });
  }

  let layer2Plate: Layer2PlateInfo | undefined;
  let layer2LegLength = kit.leg_length_mm;
  if (hasLayer2) {
    const floor2 = 0.45;
    const thickness2 = Math.max(plate.thickness_mm, Math.ceil((floor2 + channelWidth + 0.05) * 20) / 20);
    const z2Rel = plate.thickness_mm + floor2 + channelHW;
    layer2LegLength = kit.kind === "continuous" ? Math.max(kit.leg_length_mm, Math.ceil((z2Rel + 3.0) * 2) / 2) : kit.leg_length_mm;
    const legPenL2 = layer2LegLength - z2Rel;
    if (legPenL2 < 2.5) {
      problems.push({
        severity: "error",
        code: "layer2_leg_too_short",
        message: `2-layer stack requires Layer 2 wire legs to reach ${z2Rel.toFixed(2)} mm down to breadboard face; kit leg length ${layer2LegLength.toFixed(2)} mm leaves only ${legPenL2.toFixed(2)} mm in breadboard clips (need >= 2.5 mm)`,
      });
    }
    layer2Plate = {
      thickness_mm: Math.round(thickness2 * 100) / 100,
      floor_mm: floor2,
      skirt_height_mm: Math.round((plate.thickness_mm + 1.4) * 100) / 100,
      skirt_wall_mm: plate.skirt_wall_mm,
      z_offset_mm: plate.thickness_mm,
      pass_through_holes: 0,
      leg_length_mm: Math.round(layer2LegLength * 100) / 100,
      leg_penetration_mm: Math.round(legPenL2 * 100) / 100,
      key_y_mm: Math.round(Math.min(8.0, Math.max(4.0, board.width_mm * 0.16)) * 100) / 100,
      color_rgb: [0.24, 0.3, 0.39],
    };
  }

  const openings = buildOpenings(spec, board, problems);
  const wires: ResolvedWire[] = [];
  const wireSamples: [number, number][][] = [];
  const usedHoles = new Map<string, string>();
  const maxX = board.length_mm * 0.5 + plate.skirt_wall_mm - channelHW - 0.5;
  const maxY = board.width_mm * 0.5 + plate.skirt_wall_mm - channelHW - 0.5;

  for (const w of specWires) {
    if (w.layer !== undefined && w.layer !== 1 && w.layer !== 2) {
      problems.push({ severity: "error", code: "invalid_layer", message: `wire ${w.name} has invalid layer ${String(w.layer)} (expected 1 or 2)` });
    }
    const wireLayer: 1 | 2 = w.layer === 2 ? 2 : 1;
    validateEndpoint(w.from, `wire ${w.name} from`, board, problems);
    validateEndpoint(w.to, `wire ${w.name} to`, board, problems);
    for (const [endLabel, ep] of [["from", w.from], ["to", w.to]] as const) {
      const hk = epKey(ep);
      const prev = usedHoles.get(hk);
      if (prev) {
        problems.push({ severity: "error", code: "duplicate_hole", message: `wire ${w.name} (${endLabel}) shares breadboard hole ${formatEp(ep)} with ${prev}` });
      } else {
        usedHoles.set(hk, `${w.name} (${endLabel})`);
      }
    }
    const fromXY = endpointToXY(w.from, board);
    const toXY = endpointToXY(w.to, board);
    const pts: [number, number][] = [fromXY, ...(w.waypoints ?? []).map((wp) => waypointToXY(wp, board)), toXY];
    const path = buildFilletedPath(pts, w.fillet_mm ?? Math.max(kit.min_bend_radius_mm, 3.0));
    const samples = samplePath(path.pieces);
    wireSamples.push(samples);

    for (const [sx, sy] of samples) {
      if (Math.abs(sx) > maxX || Math.abs(sy) > maxY) {
        problems.push({ severity: "error", code: "wire_out_of_bounds", message: `wire ${w.name} at (${sx.toFixed(1)}, ${sy.toFixed(1)}) breaches topper perimeter (±${maxX.toFixed(1)}, ±${maxY.toFixed(1)})` });
        break;
      }
    }

    const bendOk = path.minRadius === null || path.minRadius + 1e-3 >= kit.min_bend_radius_mm;
    if (!bendOk) {
      problems.push({ severity: "error", code: "bend_radius_too_tight", message: `wire ${w.name} bend radius ${path.minRadius?.toFixed(2)} mm < kit min ${kit.min_bend_radius_mm} mm` });
    }

    let kitLen = Math.round(path.totalLength * 10) / 10;
    let errMm = 0;
    let matchOk = true;
    let color = resolveColor("grey");
    const role = (w.role ?? inferRole(w.net)).toLowerCase();

    if (kit.kind === "discrete" && kit.lengths && kit.lengths.length > 0) {
      let best = kit.lengths[0], bestErr = Math.abs(path.totalLength - best.length_mm);
      for (const entry of kit.lengths) {
        const e = Math.abs(path.totalLength - entry.length_mm);
        if (e < bestErr) { best = entry; bestErr = e; }
      }
      kitLen = best.length_mm;
      errMm = path.totalLength - best.length_mm;
      const tol = kit.length_tolerance_mm ?? 0.6;
      matchOk = Math.abs(errMm) <= tol;
      color = resolveColor(best.color, best.hex, best.rgb);
      if (!matchOk) {
        problems.push({
          severity: "error",
          code: "kit_length_mismatch",
          message: `wire ${w.name} routed length ${path.totalLength.toFixed(2)} mm does not fit ${kit.name} (nearest ${best.length_mm} mm, delta ${errMm >= 0 ? "+" : ""}${errMm.toFixed(2)} mm, tol ±${tol} mm)`,
        });
      }
    } else {
      const minL = kit.min_length_mm ?? 4.0, maxL = kit.max_length_mm ?? 200.0;
      matchOk = path.totalLength >= minL && path.totalLength <= maxL;
      if (!matchOk) {
        problems.push({ severity: "error", code: "spool_length_out_of_range", message: `wire ${w.name} routed length ${path.totalLength.toFixed(2)} mm outside spool range [${minL}, ${maxL}] mm` });
      }
      const rc = kit.role_colors?.[role] ?? kit.role_colors?.signal;
      color = resolveColor(rc?.color ?? "yellow", rc?.hex, rc?.rgb);
    }

    let anyFloorless = Boolean(w.floorless);
    const floorlessReasons = new Set<string>();
    if (w.floorless) {
      floorlessReasons.add("explicit");
      for (const p of path.pieces) p.floorless = true;
    } else {
      for (const p of path.pieces) {
        const pSamples = samplePath([p], 0.35);
        for (const op of openings) {
          for (const [sx, sy] of pSamples) {
            if (distToOpening(sx, sy, op) < channelHW + plate.min_wall_mm) {
              p.floorless = true;
              anyFloorless = true;
              floorlessReasons.add(op.name);
              break;
            }
          }
          if (p.floorless) break;
        }
      }
    }

    const wireLegLen = wireLayer === 2 ? layer2LegLength : kit.leg_length_mm;
    wires.push({
      name: w.name, net: w.net, role, layer: wireLayer, from: w.from, to: w.to, from_xy: fromXY, to_xy: toXY,
      from_strip: endpointToStrip(w.from), to_strip: endpointToStrip(w.to), pieces: path.pieces,
      routed_length_mm: Math.round(path.totalLength * 100) / 100, kit_length_mm: kitLen,
      leg_length_mm: Math.round(wireLegLen * 100) / 100, cut_length_mm: Math.round((kitLen + 2 * wireLegLen) * 10) / 10,
      length_error_mm: Math.round(errMm * 100) / 100, kit_match_ok: matchOk,
      color_name: color.color, color_hex: color.hex, color_rgb: color.rgb,
      min_bend_radius_mm: path.minRadius !== null ? Math.round(path.minRadius * 100) / 100 : null,
      bend_ok: bendOk, floorless: anyFloorless,
      floorless_reason: floorlessReasons.size > 0 ? `drops floor near ${[...floorlessReasons].join(", ")} to eliminate blind overhang` : null,
      bends_summary: path.bendsSummary, tweezer_reliefs: [],
    });
  }

  // Pairwise wire crossing / channel collision check (per layer) + Layer 2 drop-hole clearance.
  const crossings: TopperCheckResult["crossings"] = [];
  const requiredCenterDist = channelWidth + 0.4;
  const layer2Drops: { wire: string; xy: [number, number]; hx: number; hy: number }[] = [];
  for (const w of wires) {
    if (w.layer === 2) {
      const [hxFrom, hyFrom] = computeLegHoleDims(w.from, w.length_error_mm, channelWidth, board);
      const [hxTo, hyTo] = computeLegHoleDims(w.to, w.length_error_mm, channelWidth, board);
      layer2Drops.push({ wire: w.name, xy: w.from_xy, hx: hxFrom, hy: hyFrom }, { wire: w.name, xy: w.to_xy, hx: hxTo, hy: hyTo });
    }
  }
  if (layer2Plate) layer2Plate.pass_through_holes = layer2Drops.length;

  for (let i = 0; i < wires.length; i++) {
    for (let j = i + 1; j < wires.length; j++) {
      if (wires[i].layer !== wires[j].layer) continue;
      let minD = Infinity;
      for (const a of wireSamples[i]) for (const b of wireSamples[j]) {
        const d = Math.hypot(a[0] - b[0], a[1] - b[1]);
        if (d < minD) minD = d;
      }
      if (minD < requiredCenterDist) {
        crossings.push({ wire_a: wires[i].name, wire_b: wires[j].name, layer: wires[i].layer, min_distance_mm: Math.round(minD * 100) / 100, required_mm: Math.round(requiredCenterDist * 100) / 100 });
        problems.push({
          severity: "error",
          code: minD < kit.wire_diameter_mm ? "wire_crossing" : "channel_collision",
          message: `layer ${wires[i].layer} wires ${wires[i].name} and ${wires[j].name} come within ${minD.toFixed(2)} mm (need >= ${requiredCenterDist.toFixed(2)} mm)`,
        });
      }
    }
  }

  const requiredDropEdgeDist = channelHW + 0.4;
  for (const drop of layer2Drops) {
    const halfX = drop.hx * 0.5, halfY = drop.hy * 0.5;
    for (let i = 0; i < wires.length; i++) {
      if (wires[i].layer !== 1) continue;
      let minEdgeDist = Infinity;
      for (const p of wireSamples[i]) {
        const d = Math.hypot(Math.max(Math.abs(p[0] - drop.xy[0]) - halfX, 0), Math.max(Math.abs(p[1] - drop.xy[1]) - halfY, 0));
        if (d < minEdgeDist) minEdgeDist = d;
      }
      if (minEdgeDist < requiredDropEdgeDist) {
        problems.push({
          severity: "error",
          code: "layer2_drop_hits_layer1_wire",
          message: `layer 2 wire ${drop.wire} pass-through drop hole (${drop.hx.toFixed(2)}x${drop.hy.toFixed(2)} mm at (${drop.xy[0].toFixed(1)}, ${drop.xy[1].toFixed(1)})) leaves only ${(minEdgeDist - channelHW).toFixed(2)} mm rib to layer 1 wire ${wires[i].name} (need >= 0.40 mm)`,
        });
      }
    }
  }

  // Auto-place tweezer reliefs on floored straight runs >= 8.5 mm.
  const allReliefs: TweezerRelief[] = [];
  for (let i = 0; i < wires.length; i++) {
    const w = wires[i];
    if (specWires[i].tweezer_reliefs === false || w.routed_length_mm < 11.0) continue;
    for (const piece of w.pieces) {
      if (piece.kind !== "line" || piece.floorless || piece.len < 8.5) continue;
      const dx = piece.bx - piece.ax, dy = piece.by - piece.ay;
      const horiz = Math.abs(dx) >= Math.abs(dy);
      const rw = horiz ? 2.5 : 3.0, rl = horiz ? 3.0 : 2.5;
      for (const u of piece.len >= 32 ? [0.33, 0.67] : [0.5]) {
        const bx = piece.ax + dx * u, by = piece.ay + dy * u;
        for (const shift of [0, 0.75, -0.75]) {
          const cx = horiz ? bx : bx + shift, cy = horiz ? by + shift : by;
          const clearOther = wireSamples.every((pts, idx) => idx === i || wires[idx].layer !== w.layer || pts.every((p) => Math.hypot(p[0] - cx, p[1] - cy) >= 2.1 + channelHW));
          const clearDropHoles = w.layer === 2 || layer2Drops.every((d) => Math.hypot(Math.max(Math.abs(cx - d.xy[0]) - d.hx * 0.5, 0), Math.max(Math.abs(cy - d.xy[1]) - d.hy * 0.5, 0)) >= 2.1);
          const clearOpen = openings.every((op) => distToOpening(cx, cy, op) >= 1.9);
          const clearEdge = Math.abs(cx) + rw * 0.5 < board.length_mm * 0.5 + plate.skirt_wall_mm - 0.8 && Math.abs(cy) + rl * 0.5 < board.width_mm * 0.5 + plate.skirt_wall_mm - 0.8;
          if (clearOther && clearDropHoles && clearOpen && clearEdge) {
            const rel: TweezerRelief = { wire: w.name, layer: w.layer, cx: Math.round(cx * 100) / 100, cy: Math.round(cy * 100) / 100, rw, rl };
            w.tweezer_reliefs.push(rel);
            allReliefs.push(rel);
            break;
          }
        }
      }
    }
  }

  // Union-Find electrical netlist verification over breadboard strips.
  const parent = new Map<string, string>();
  const find = (s: string): string => {
    let cur = s;
    while (parent.has(cur) && parent.get(cur) !== cur) cur = parent.get(cur)!;
    parent.set(s, cur);
    return cur;
  };
  for (const w of wires) {
    const ra = find(w.from_strip), rb = find(w.to_strip);
    if (ra !== rb) parent.set(ra, rb);
  }

  const pinStrip = new Map<string, string>();
  for (const mod of spec.modules ?? []) for (const p of mod.pins) pinStrip.set(`${mod.name}.${p.name}`, endpointToStrip({ col: p.col, row: p.row }));
  for (const conn of spec.connectors ?? []) for (const p of conn.pins) pinStrip.set(`${conn.name}.${p.name}`, endpointToStrip(p.at));
  for (const pas of spec.passives ?? []) {
    if (pas.pos) pinStrip.set(`${pas.name}.pos`, endpointToStrip(pas.pos));
    if (pas.neg) pinStrip.set(`${pas.name}.neg`, endpointToStrip(pas.neg));
    if (pas.body_at) pinStrip.set(`${pas.name}.1`, endpointToStrip(pas.body_at));
    if (pas.lead_at) pinStrip.set(`${pas.name}.2`, endpointToStrip(pas.lead_at));
  }

  const netResults: TopperCheckResult["nets"] = [];
  const rootToNet = new Map<string, string>();
  for (const [netName, pins] of Object.entries(spec.nets)) {
    const roots = new Set<string>();
    for (const pinRef of pins) {
      const strip = pinStrip.get(pinRef) ?? (pinRef.startsWith("rail:") || pinRef.startsWith("col") ? pinRef : undefined);
      if (!strip) {
        problems.push({ severity: "error", code: "unknown_pin", message: `net "${netName}" references unknown pin "${pinRef}"` });
        continue;
      }
      const r = find(strip);
      roots.add(r);
      const prevNet = rootToNet.get(r);
      if (prevNet && prevNet !== netName) {
        problems.push({ severity: "error", code: "net_short", message: `electrical SHORT between nets "${prevNet}" and "${netName}" through breadboard strip ${strip}` });
      } else {
        rootToNet.set(r, netName);
      }
    }
    const connected = roots.size <= 1 && pins.length > 0;
    if (!connected) {
      problems.push({ severity: "error", code: "net_open", message: `net "${netName}" is NOT fully connected (${roots.size} disconnected strip groups across [${pins.join(", ")}])` });
    }
    netResults.push({ name: netName, pins, connected, strip_groups: roots.size });
  }

  const pickMap = new Map<string, { length_mm: number; color: string; hex: string; count: number; wires: string[] }>();
  for (const w of wires) {
    const k = `${w.kit_length_mm}:${w.color_name}`;
    const cur = pickMap.get(k) ?? { length_mm: w.kit_length_mm, color: w.color_name, hex: w.color_hex, count: 0, wires: [] };
    cur.count += 1;
    cur.wires.push(w.name);
    pickMap.set(k, cur);
  }
  const kit_summary = [...pickMap.values()].sort((a, b) => b.length_mm - a.length_mm);

  const bomPassives: Record<string, TopperBomRecord> = {};
  for (const pas of spec.passives ?? []) {
    const pid = `part-${slug(pas.name)}`;
    if ((pas.kind === "electrolytic-cap" && pas.pos && pas.neg) || (pas.kind === "upright-resistor" && pas.body_at && pas.lead_at)) {
      bomPassives[pid] = { name: pas.label ?? (pas.kind === "electrolytic-cap" ? "Electrolytic Capacitor" : "Through-Hole Resistor"), family: pas.kind === "electrolytic-cap" ? "capacitor" : "resistor", cots: true };
    }
  }
  const bomConnectors: Record<string, TopperBomRecord> = {};
  for (const conn of spec.connectors ?? []) {
    bomConnectors[`conn-${slug(conn.name)}`] = { name: conn.label ?? `${conn.pins.length}-pin Dupont Connector`, family: "connector", cots: true };
  }
  const bom: TopperCheckResult["bom"] = {
    breadboard: buildBomRecord({ name: board.name, family: "breadboard", vendor: board.vendor, sku: board.sku, mpn: board.mpn, url: board.url }),
    jumper_kit: buildBomRecord({ name: kit.name, family: "wiring", vendor: kit.vendor, sku: kit.sku, mpn: kit.mpn, url: kit.url }),
    ...(Object.keys(bomPassives).length > 0 ? { passives: bomPassives } : {}),
    ...(Object.keys(bomConnectors).length > 0 ? { connectors: bomConnectors } : {}),
  };

  const hasErrors = problems.some((p) => p.severity === "error");
  const check: TopperCheckResult = {
    ok: !hasErrors, passed: !hasErrors, name: spec.name, title: spec.title ?? spec.name, layers,
    kit: { id: kit.id, name: kit.name, kind: kit.kind, source: kitSource, wire_diameter_mm: kit.wire_diameter_mm, leg_length_mm: kit.leg_length_mm },
    breadboard: { id: board.id, name: board.name, source: boardSource, columns: board.columns, length_mm: board.length_mm, width_mm: board.width_mm, rail_gap_mm: board.rail_gap_mm },
    plate, ...(layer2Plate ? { layer2_plate: layer2Plate } : {}),
    wires, openings, tweezer_reliefs: allReliefs, nets: netResults, crossings, problems, kit_summary, bom,
  };
  return { check, kit, board };
}

export function checkTopper(spec: TopperSpec, opts: CheckTopperOptions = {}): TopperCheckResult {
  return resolveAndCheckTopper(spec, opts).check;
}
