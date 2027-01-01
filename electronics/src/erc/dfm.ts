// Screen the actual drills and copper in Circuit JSON, in finished millimetres.
import { Point, Polygon, Segment } from "@flatten-js/core";
import { boardOf, boardRect, byType, type CircuitJson, type El } from "../bridge/types.ts";
import { BoxGrid, r6 } from "../geom.ts";
import { type Copper, copperGap, inset, layerStack, viaLayers, padOrPour, type Shape } from "./copper.ts";
import { pourNeck } from "./pour.ts";
import { checkArtwork } from "./artwork.ts";
import type { ErcDiagnostic, Fabricator } from "./types.ts";

// Published capability tables (links and scope in GUIDE). Preserve stricter
// recorded board rules. Services do not all specify every clearance.
function rules(b: El, fab?: Fabricator) {
  const multi = b.num_layers > 2;
  const jlc = fab === "jlcpcb", osh = fab === "oshpark", way = fab === "pcbway";
  const ring = osh ? multi ? 0.1016 : 0.127 : way ? 0.15 : 0.05;
  const space = osh ? multi ? 0.127 : 0.1524 : jlc && multi ? 0.09 : 0.1;
  return {
    via: ring, pth: jlc ? multi ? 0.15 : 0.18 : fab ? ring : 0.1,
    viaGap: Math.max(b.min_via_hole_edge_to_via_hole_edge_clearance ?? 0.1, way ? 0.2794 : jlc ? 0.2 : 0),
    holeGap: Math.max(b.min_plated_hole_drill_edge_to_drill_edge_clearance ?? 0.15, way ? 0.4064 : jlc ? 0.45 : 0),
    edge: Math.max(b.min_board_edge_clearance ?? 0.2, osh ? 0.381 : 0),
    npth: Math.max(b.min_trace_to_hole_edge_clearance ?? 0.2, jlc ? 0.2 : 0),
    track: Math.max(b.min_trace_width ?? 0, space), space,
    // OSH Park's drill limit depends on the ordered stackup.
    viaDrill: osh && b.num_layers ? (b.num_layers === 6 ? 0.2032 : 0.254) : jlc || way ? 0.15 : 0,
    copper: Math.max(b.min_pad_edge_to_pad_edge_clearance ?? 0, jlc ? 0.2 : space),
  };
}

export interface Drill extends Shape {
  id: string;
  via: boolean;
  plated: boolean;
  layers: string[];
  root?: string;
  land?: Shape;
  component?: string;
}

export function boardDrills(cj: CircuitJson, roots: Map<El, string>): Drill[] {
  const stack = layerStack(cj);
  const seen = new Set<string>();
  const result: Drill[] = [];
  function add(p: El, root?: string, inline = false) {
    const via = p.type === "pcb_via", plated = p.type !== "pcb_hole";
    const x = p.x + (p.hole_offset_x ?? 0), y = p.y + (p.hole_offset_y ?? 0);
    if (!Number.isFinite(x) || !Number.isFinite(y)) return;
    const d = p.hole_diameter;
    const rectangular = p.hole_shape === "rect" || p.hole_shape === "square";
    const drill = padOrPour({ x, y, shape: rectangular ? "rect" : d ? "circle" : "pill",
      radius: d ? d / 2 : undefined, width: d ?? p.hole_width, height: d ?? p.hole_height,
      ccw_rotation: p.hole_ccw_rotation ?? p.ccw_rotation });
    if (!drill) return;
    const layers = via ? viaLayers(p, stack) : stack;
    // A route's via is the recorded pcb_via at the same point, when there is one.
    const key = JSON.stringify([x, y]);
    if (inline && seen.has(key)) return;
    if (via) seen.add(key);
    const id = p[p.type + "_id"] ?? p.type + "-" + cj.indexOf(p);
    result.push({ ...drill, id, root, via, plated, layers, component: p.pcb_component_id, land: plated ? padOrPour(p) : undefined });
  }
  for (const p of cj) if (["pcb_via", "pcb_plated_hole", "pcb_hole"].includes(p.type)) add(p, roots.get(p));
  for (const t of byType(cj, "pcb_trace")) {
    for (const [i, p] of (t.route ?? []).entries()) {
      if (p.route_type !== "via") continue;
      add({ ...p, type: "pcb_via", pcb_via_id: `${t.pcb_trace_id}[${i}]`, hole_diameter: p.hole_diameter ?? p.via_hole_diameter,
        outer_diameter: p.outer_diameter ?? p.via_diameter, from_layer: p.from_layer ?? t.route[i - 1]?.layer,
        to_layer: p.to_layer ?? t.route[i + 1]?.layer }, roots.get(t), true);
    }
  }
  return result;
}

/** The smallest copper and drill features measured on the routed board, as a fab's capability table states them. */
export interface FabMeasures {
  /** Narrowest routed wire (a tapered one at its narrow end); null with no wires. */
  minTraceMm: number | null;
  /** Narrowest gap between copper of two nets on one layer, searched to spaceSearchedMm; null: none that close. */
  minSpaceMm: number | null;
  spaceSearchedMm: number;
  /** Smallest drill (a slot's width); null with no holes. */
  minDrillMm: number | null;
}

const SPACE_SEARCH_MM = 2;

/** The smallest trace, gap and drill on the board's own copper and holes (never its design rules). */
export function measureFab(copper: Copper[], holes: Drill[], spacing?: {
  reach: number; inspect: (a: Copper, b: Copper, gap: number) => void;
}): FabMeasures {
  const widths = copper.filter(c => c.traceWidthMm && !c.insidePad).map(c => c.traceWidthMm!);
  const drills = holes.map(h => h.core instanceof Polygon ? Math.min(h.core.box.xmax - h.core.box.xmin, h.core.box.ymax - h.core.box.ymin) + 2 * h.radius : 2 * h.radius);
  // Touching copper of two nets is a short (DRC's) or one net drawn twice, never a gap a fab etches.
  const sweep = copper.map(c => {
    const b = c.core.box;
    return { c, x0: b.xmin - c.radius, y0: b.ymin - c.radius, x1: b.xmax + c.radius, y1: b.ymax + c.radius };
  }).sort((a, b) => a.c.layer.localeCompare(b.c.layer) || a.x0 - b.x0);
  // Index per layer using exact sweep index so candidate pruning preserves sweep order and tie-breaking.
  const byLayer = new Map<string, { items: typeof sweep; grid: BoxGrid<number> }>();
  for (const item of sweep) {
    let entry = byLayer.get(item.c.layer);
    if (!entry) byLayer.set(item.c.layer, (entry = { items: [], grid: new BoxGrid<number>(4) }));
    const idx = entry.items.length;
    entry.items.push(item);
    entry.grid.add(idx, item.x0, item.y0, item.x1, item.y1, idx);
  }
  let space = SPACE_SEARCH_MM;
  let found = false;
  for (const { items, grid } of byLayer.values()) {
    for (let i = 0; i < items.length; i++) {
      const a = items[i];
      const reach0 = Math.max(space, spacing?.reach ?? 0);
      const candidates = grid.query(a.x0, a.y0, a.x1, a.y1, reach0);
      for (const j of candidates) {
        if (j <= i) continue;
        const b = items[j];
        const reach = Math.max(space, spacing?.reach ?? 0);
        if (b.x0 > a.x1 + reach) break;
        if (a.c.root === b.c.root) continue;
        const gap = copperGap(a.c, b.c, reach);
        if (spacing && gap < spacing.reach) spacing.inspect(a.c, b.c, gap);
        if (gap > 1e-9 && gap < space) { space = gap; found = true; }
      }
    }
  }
  const least = (list: number[]) => list.length ? r6(Math.min(...list)) : null;
  return { minTraceMm: least(widths), minSpaceMm: found ? r6(space) : null, spaceSearchedMm: SPACE_SEARCH_MM, minDrillMm: least(drills) };
}

export function boardOutline(cj: CircuitJson): Point[] {
  if (byType(cj, "pcb_board").length !== 1) return [];
  const b = boardOf(cj);
  const outline = b.outline ?? (b.width > 0 && b.height > 0 ? boardRect(b) : []);
  return outline.map(p => new Point(p.x, p.y));
}

export function cutoutShapes(c: El): Shape[] {
  if (c.shape !== "path") {
    const shape = padOrPour(c);
    return shape ? [shape] : [];
  }
  if (!(c.slot_width > 0) || c.slot_length !== undefined || (c.slot_corner_radius ?? c.slot_width / 2) !== c.slot_width / 2) return [];
  const points: Point[] = (c.route ?? []).map((p: El) => new Point(p.x, p.y));
  return points.slice(1).map((p, i) => ({ core: new Segment(points[i], p), radius: c.slot_width / 2 }));
}

/** The fab whose limits the board's preset asks for. */
export function fabOf(cj: CircuitJson): Fabricator | undefined {
  const preset = String(byType(cj, "pcb_board")[0]?.fabricator_preset ?? byType(cj, "pcb_fabricator_extra_charge_warning")[0]?.fabricator_preset ?? "").toLowerCase();
  return preset.startsWith("jlc") ? "jlcpcb" : preset.startsWith("oshpark") ? "oshpark" : preset.startsWith("pcbway") ? "pcbway" : undefined;
}

export function checkDfm(cj: CircuitJson, copper: Copper[], holes: Drill[], board: string, fab: Fabricator | undefined,
  errors: ErcDiagnostic[], warnings: ErcDiagnostic[], weights: { outerOz?: number; innerOz?: number } = {}): FabMeasures {
  const b = byType(cj, "pcb_board")[0] ?? {};
  fab ??= fabOf(cj);
  const limits = rules(b, fab);
  // A layer's narrowest track is its own foil's: JLCPCB etches 2 oz no finer than 0.15 mm on a
  // multilayer board and 0.16 mm on a two-layer one (its 1 oz figures are 0.09 and 0.1 mm), inner
  // layers by the inner weight. Other services' 2 oz figures are not recorded here.
  const outerOz = weights.outerOz ?? b.copper_weight_oz ?? b.copper_oz;
  const innerOz = weights.innerOz ?? b.inner_copper_weight_oz;
  const ozOf = (layer?: string) => layer?.startsWith("inner") ? innerOz : outerOz;
  const trackOn = (layer?: string) => fab === "jlcpcb" && (ozOf(layer) ?? 1) >= 2 ? Math.max(limits.track, b.num_layers > 2 ? 0.15 : 0.16) : limits.track;
  const foilNote = (layer?: string) => trackOn(layer) > limits.track ? ` for ${ozOf(layer)} oz copper` : "";
  function check(code: string, features: string[], actual: number, minimum: number, fix: string, layer?: string) {
    if (actual + 1e-9 >= minimum) return;
    // Keep a real deficit visible when six decimals would round it up to the limit.
    const clearanceMm = r6(actual) < minimum ? r6(actual) : Number(actual.toFixed(9));
    errors.push({ code, features, board, category: "manufacturing", severity: "error", layer,
      clearanceMm, requiredClearanceMm: minimum,
      message: `${board}: ${features.join(" to ")}${layer ? " on " + layer : ""} measures ${clearanceMm} mm, below the ${minimum} mm ${fab ?? "board"} minimum.`, fix });
  }
  const pads = new Map(byType(cj, "pcb_smtpad").map(p => [p.pcb_smtpad_id ?? "pcb_smtpad-" + cj.indexOf(p), p]));
  // A raw EasyEDA footprint has no package string. Recognize round land arrays
  // by component, and check the actual edge gap at their pitch, not a pitch ban.
  const balls = new Set<string>();
  const round = copper.filter(c => c.core instanceof Point && pads.get(c.id)?.pcb_component_id);
  for (const [component, group] of Map.groupBy(round, c => pads.get(c.id)!.pcb_component_id)) {
    if (group.length < 2) continue;
    const small: string[] = [];
    for (const { id, radius, layer } of group) {
      balls.add(id);
      if (fab !== "jlcpcb") continue; // Only JLC publishes these land and finish limits.
      const d = 2 * radius;
      check("ERC_BGA_PAD", [id], d, 0.2, "Check the ball land diameter against the package drawing.", layer);
      if (d >= 0.2 && d <= 0.25) small.push(id);
    }
    if (small.length) warnings.push({
      code: "ERC_BGA_FINISH", board, features: small, category: "manufacturing", severity: "warning",
      message: `${board}: ${small.length} round lands on ${component} are 0.20–0.25 mm in diameter. Confirm ENIG for these BGA pads.`,
    });
  }
  const outline = boardOutline(cj);
  const edge = outline.length ? new Polygon(outline) : undefined;
  const cuts = byType(cj, "pcb_cutout").flatMap(c => cutoutShapes(c).map(shape => ({ id: c.pcb_cutout_id, shape })));
  const pairKey = (layer: string, a: string, b: string) => JSON.stringify([layer, ...[a, b].sort()]);
  // Avoid a second spacing report for a pair already held to the same or
  // greater clearance by the high-voltage check, or failing drill clearance.
  const reported = new Map<string, number>();
  for (const e of errors) {
    if (e.code === "ERC_HIGH_VOLTAGE_CLEARANCE" && e.layer && e.features?.length === 2) {
      reported.set(pairKey(e.layer, e.features[0], e.features[1]), e.requiredClearanceMm!);
    }
  }
  // The board's routing setback also applies at milled edges, even with no
  // metal there. Component lands can deliberately overhang (edge connectors).
  if (b.min_board_edge_clearance > 0) {
    const nearest = new Map<string, { gap: number; feature: string; trace: Copper }>();
    for (const trace of copper) {
      if (!trace.traceWidthMm) continue;
      const key = JSON.stringify([trace.id, trace.layer]);
      const record = (gap: number, feature: string) => {
        if (gap < (nearest.get(key)?.gap ?? b.min_board_edge_clearance)) nearest.set(key, { gap, feature, trace });
      };
      if (edge) record(inset({ core: edge, radius: 0 }, trace), "outline");
      for (const cut of cuts) record(copperGap(trace, cut.shape, b.min_board_edge_clearance), cut.id);
    }
    for (const { gap, feature, trace } of nearest.values()) {
      check("ERC_TRACE_EDGE", [trace.id, feature], gap, b.min_board_edge_clearance, "Reroute the trace away from the routed edge.", trace.layer);
    }
  }
  const holeGrid = new BoxGrid<number>(4);
  for (const [i, h] of holes.entries()) {
    const hb = h.core.box;
    holeGrid.add(i, hb.xmin - h.radius, hb.ymin - h.radius, hb.xmax + h.radius, hb.ymax + h.radius, i);
  }
  const copperByLayer = new Map<string, BoxGrid<number>>();
  for (const [ci, c] of copper.entries()) {
    let g = copperByLayer.get(c.layer);
    if (!g) copperByLayer.set(c.layer, (g = new BoxGrid<number>(4)));
    const cb = c.core.box;
    g.add(ci, cb.xmin - c.radius, cb.ymin - c.radius, cb.xmax + c.radius, cb.ymax + c.radius, ci);
  }
  const maxHoleGap = Math.max(limits.viaGap, limits.holeGap);
  for (const [i, h] of holes.entries()) {
    if (h.via && limits.viaDrill) check("ERC_VIA_DRILL", [h.id], 2 * h.radius, limits.viaDrill,
      fab !== "jlcpcb" ? `Use a drill of at least ${limits.viaDrill} mm.` :
      "Use a 0.15 mm or larger drill. Confirm special processing for 0.10 mm on boards up to 1 mm with ENIG or OSP.");
    if (!h.via && fab === "jlcpcb") check("ERC_DRILL_SIZE", [h.id], 2 * h.radius, h.plated ? 0.15 : 0.5, h.plated ? "Use a hole of 0.15 mm or more." : "Use a hole of 0.5 mm or more, or plate it.");
    if (h.land) check("ERC_ANNULAR_RING", [h.id], inset(h.land, h), h.via ? limits.via : limits.pth, "Enlarge the land or centre the drill.");
    const move = "Move the drill away from the routed edge.";
    // The generic board rule cannot decide an overhanging connector's
    // off-board tooling. A selected service always checks every drill.
    if (edge && (fab || !h.component || h.core.vertices.some(p => edge.contains(p)) || h.core.distanceTo(edge)[0] <= h.radius)) {
      check("ERC_DRILL_EDGE", [h.id], inset({ core: edge, radius: 0 }, h), limits.edge, move);
    }
    for (const cut of cuts) check("ERC_DRILL_EDGE", [h.id, cut.id], copperGap(h, cut.shape, limits.edge), limits.edge, move);
    const hb = h.core.box;
    const hx0 = hb.xmin - h.radius, hy0 = hb.ymin - h.radius, hx1 = hb.xmax + h.radius, hy1 = hb.ymax + h.radius;
    for (const j of holeGrid.query(hx0, hy0, hx1, hy1, maxHoleGap)) {
      if (j >= i) break;
      const k = holes[j];
      if (!k.layers.some(l => h.layers.includes(l))) continue;
      const min = h.via && k.via ? limits.viaGap : limits.holeGap;
      check("ERC_DRILL_SPACING", [k.id, h.id], copperGap(h, k, min), min, "Move the holes apart.");
    }
    // Query union of drill expanded by its largest applicable rule limit and (for via-in-pad) its land.
    const maxMin = Math.max(
      limits.copper,
      !h.plated ? limits.npth : 0,
      fab === "jlcpcb" && h.plated && !h.via ? 0.3 : 0,
      fab === "oshpark" && h.plated ? 0.254 : 0,
    );
    let qx0 = hx0 - maxMin, qy0 = hy0 - maxMin, qx1 = hx1 + maxMin, qy1 = hy1 + maxMin;
    if (h.land) {
      const lb = h.land.core.box;
      qx0 = Math.min(qx0, lb.xmin - h.land.radius);
      qy0 = Math.min(qy0, lb.ymin - h.land.radius);
      qx1 = Math.max(qx1, lb.xmax + h.land.radius);
      qy1 = Math.max(qy1, lb.ymax + h.land.radius);
    }
    const nearCopper: number[] = [];
    for (const layer of h.layers) {
      const g = copperByLayer.get(layer);
      if (!g) continue;
      for (const ci of g.query(qx0, qy0, qx1, qy1, 0)) nearCopper.push(ci);
    }
    if (nearCopper.length > 1) nearCopper.sort((a, b) => a - b);
    const worst = new Map<string, { gap: number; min: number; layer: string }>();
    let prevCi = -1;
    for (const ci of nearCopper) {
      if (ci === prevCi) continue;
      prevCi = ci;
      const c = copper[ci];
      if (c.id === h.id || !h.layers.includes(c.layer)) continue;
      if (h.via && (fab || b.type || balls.has(c.id)) && pads.has(c.id) && copperGap(h.land ?? h, c, 0) === 0) {
        warnings.push({
          code: "ERC_VIA_IN_PAD", board, features: [h.id, c.id], layer: c.layer, category: "manufacturing", severity: "warning",
          message: `${board}: via ${h.id} overlaps solder pad ${c.id} on ${c.layer}. ` + (copperGap(h, c, 0) === 0
            ? "Confirm a filled and plated-over via or move the drill off the land."
            : "Check the solder mask between the drill and the pad or move the via clear."),
        });
      }
      if (h.plated && h.root === c.root) continue;
      let min = limits.copper;
      if (!h.plated && (c.traceWidthMm || fab)) min = limits.npth;
      if (fab === "jlcpcb" && h.plated && !h.via) min = Math.max(min, c.layer.startsWith("inner") ? 0.3 : 0.28);
      if (fab === "oshpark" && h.plated && c.layer.startsWith("inner")) min = Math.max(min, 0.254);
      const gap = copperGap(h, c, min), old = worst.get(c.id);
      if (gap < min && (!old || min - gap > old.min - old.gap)) worst.set(c.id, { gap, min, layer: c.layer });
    }
    for (const [id, { gap, min, layer }] of worst) {
      if (gap + 1e-9 < min) reported.set(pairKey(layer, h.id, id), Infinity);
      check("ERC_DRILL_COPPER", [h.id, id], gap, min, "Move the drill or reroute the copper.", layer);
    }
  }
  for (const c of copper) {
    if (!c.pour || !(c.core instanceof Polygon)) continue;
    const neck = pourNeck(c.core, trackOn(c.layer));
    if (neck) check("ERC_POUR_NECK", [c.id], neck.width, trackOn(c.layer), "Widen the copper web.", c.layer);
  }
  for (const s of byType(cj, "pcb_thermal_spoke")) {
    check("ERC_THERMAL_SPOKE", [s.pcb_thermal_spoke_id], s.spoke_count > 0 && s.spoke_thickness > 0 ? s.spoke_thickness : 0, trackOn(s.layer), "Widen the thermal spokes or use a solid connection.", s.layer);
  }
  // Keep the worst deficit. A narrower wire on a thinner layer can pass
  // while the wider one on heavy foil fails.
  const narrowest = new Map<string, Copper>();
  for (const c of copper) {
    if (!c.traceWidthMm || c.insidePad) continue;
    const old = narrowest.get(c.id);
    if (!old || c.traceWidthMm - trackOn(c.layer) < old.traceWidthMm! - trackOn(old.layer)) narrowest.set(c.id, c);
  }
  for (const [id, c] of narrowest) {
    const track = trackOn(c.layer);
    if (c.traceWidthMm! + 1e-9 >= track) continue;
    errors.push({ code: "ERC_TRACE_WIDTH", features: [id], board, category: "manufacturing", severity: "error", layer: c.layer,
      traceWidthMm: r6(c.traceWidthMm!), requiredWidthMm: track,
      message: `${board}: trace ${id} on ${c.layer} is ${r6(c.traceWidthMm!)} mm wide, below the ${track} mm ${fab ?? "board"} minimum track${foilNote(c.layer)}.`,
      fix: `Widen it to at least ${track} mm.` });
  }
  checkArtwork(cj, board, errors, warnings, fab);
  const padGap = Math.max(fab === "jlcpcb" ? 0.15 : limits.space, b.min_pad_edge_to_pad_edge_clearance ?? 0);
  const wireGap = b.min_trace_to_trace_edge_clearance ?? 0;
  const landGap = b.min_trace_to_pad_edge_clearance ?? 0;
  // Keep checking the full service spacing even after finding a smaller gap.
  return measureFab(copper, holes, {
    reach: Math.max(0.16, padGap, wireGap, landGap),
    inspect(a, c, gap) {
      const layer = a.layer;
      const etched = fab === "jlcpcb" && (ozOf(layer) ?? 1) >= 2 ? (b.num_layers > 2 ? 0.15 : 0.16) : limits.space;
      const pad = pads.has(a.id) ? a : pads.has(c.id) ? c : undefined;
      const min = pads.has(a.id) && pads.has(c.id) ? padGap
        : pad ? Math.max(landGap, etched, balls.has(pad.id) ? 0 : 0.1) : Math.max(wireGap, etched);
      // Loose geometry can include a route through an unassigned pad.
      // A routed BGA escape still fails when the gap closes completely.
      if (gap + 1e-9 >= min || (gap <= 1e-9 && !fab && !balls.has(a.id) && !balls.has(c.id))) return;
      const key = pairKey(layer, a.id, c.id);
      if ((reported.get(key) ?? 0) >= min) return;
      reported.set(key, min);
      const ids = [a.id, c.id].sort();
      const pitch = balls.has(a.id) && balls.has(c.id) ? `Round lands at ${r6(a.core.distanceTo(c.core)[0])} mm pitch. ` : "";
      check("ERC_COPPER_SPACING", ids, gap, min, pitch + "Check the footprint and reroute the escape to clear adjacent copper.", layer);
    },
  });
}
