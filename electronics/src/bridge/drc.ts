// DRC aggregation, pinout/copper-geometry validation, and actionable error enrichment.

import { distPointToSeg, maxOnSegment, segToSegDist, signedRoundedRectDist, type Pt2 } from "../geom.ts";
import { validateLanding } from "../landing.ts";
import { validatePinouts } from "../pinout.ts";
import { validateCopperAgainstBoardGeometry } from "./copper-check.ts";
import { byType, diagnosticMessage, doNotBuild, finitePos, r3, type CircuitJson, type Drc, type DrcError, type El } from "./types.ts";

const UNROUTED = new Set(["pcb_port_not_connected_error", "pcb_trace_missing_error"]);

interface TraceSeg {
  traceId: string;
  connKey?: string;
  layer: string;
  halfW: number;
  a: Pt2;
  b: Pt2;
}

interface CopperFeature {
  el: El;
  x: number;
  y: number;
  boundR: number;
  connKey?: string;
  pcbPortId?: string;
  pcbTraceId?: string;
  layers?: string[];
}

interface DrcContext {
  board?: El;
  /** Each component's pin names as traces select them (`.U1 > .VDD`), by component name. */
  pinNamesByComp: Map<string, string[]>;
  compNameByPcbId: Map<string, string>;
  compByPcbId: Map<string, El>;
  portById: Map<string, El>;
  viaById: Map<string, El>;
  traceSegsByTraceId: Map<string, TraceSeg[]>;
  traceSegsByLayer: Map<string, TraceSeg[]>;
  endpointPortIdsByTraceId: Map<string, Set<string>>;
  smtPads: CopperFeature[];
  throughFeatures: CopperFeature[];
}

function featureBoundRadius(el: El): number {
  const dims: number[] = [];
  for (const k of ["outer_diameter", "hole_diameter", "width", "height", "rect_pad_width", "rect_pad_height", "outer_width", "outer_height", "hole_width", "hole_height"]) {
    if (finitePos(el[k])) dims.push(el[k]);
  }
  if (finitePos(el.radius)) dims.push(el.radius * 2);
  if (dims.length === 0) return 0.5;
  return Math.hypot(Math.max(...dims) / 2, Math.max(...dims) / 2);
}

function padApproxRadius(el: El): number | null {
  if (finitePos(el.outer_diameter)) return el.outer_diameter / 2;
  if (finitePos(el.hole_diameter)) return el.hole_diameter / 2;
  if (finitePos(el.radius)) return el.radius;
  return null;
}

function segToRotatedRoundedRectGap(seg: TraceSeg, cx: number, cy: number, width: number, height: number, ccwDeg: number, cornerRadius: number): number {
  const hw = width / 2, hh = height / 2;
  const rad = ((Number.isFinite(ccwDeg) ? ccwDeg : 0) * Math.PI) / 180;
  const c = Math.cos(-rad), s = Math.sin(-rad);
  const toLocal = (p: Pt2): Pt2 => {
    const dx = p.x - cx, dy = p.y - cy;
    return { x: dx * c - dy * s, y: dx * s + dy * c };
  };
  const cr = Number.isFinite(cornerRadius) && cornerRadius > 0 ? cornerRadius : 0;
  return -maxOnSegment(toLocal(seg.a), toLocal(seg.b), (p) => -signedRoundedRectDist(p, hw, hh, cr)).val - seg.halfW;
}

function segToPadEdgeGap(seg: TraceSeg, el: El): number | null {
  const cx = el.x, cy = el.y;
  if (!Number.isFinite(cx) || !Number.isFinite(cy)) return null;
  const shape = typeof el.shape === "string" ? el.shape : "";
  if ((shape === "rect" || shape === "rotated_rect") && finitePos(el.width) && finitePos(el.height)) {
    return segToRotatedRoundedRectGap(seg, cx, cy, el.width, el.height, el.ccw_rotation ?? 0, el.corner_radius ?? 0);
  }
  if ((shape === "pill" || shape === "rotated_pill") && finitePos(el.width) && finitePos(el.height)) {
    return segToRotatedRoundedRectGap(seg, cx, cy, el.width, el.height, el.ccw_rotation ?? 0, Math.min(el.width, el.height) / 2);
  }
  if (finitePos(el.rect_pad_width) && finitePos(el.rect_pad_height)) {
    return segToRotatedRoundedRectGap(seg, cx, cy, el.rect_pad_width, el.rect_pad_height, el.rect_ccw_rotation ?? el.ccw_rotation ?? 0, el.rect_border_radius ?? 0);
  }
  if (finitePos(el.outer_width) && finitePos(el.outer_height)) {
    return segToRotatedRoundedRectGap(seg, cx, cy, el.outer_width, el.outer_height, el.ccw_rotation ?? 0, Math.min(el.outer_width, el.outer_height) / 2);
  }
  if (finitePos(el.hole_width) && finitePos(el.hole_height)) {
    const cr = shape === "rect" || shape === "rotated_rect" ? (el.corner_radius ?? 0) : Math.min(el.hole_width, el.hole_height) / 2;
    return segToRotatedRoundedRectGap(seg, cx, cy, el.hole_width, el.hole_height, el.ccw_rotation ?? 0, cr);
  }
  const r = padApproxRadius(el);
  if (r === null) return null;
  return distPointToSeg({ x: cx, y: cy }, seg.a, seg.b) - seg.halfW - r;
}

function buildDrcContext(cj: CircuitJson): DrcContext {
  const sourceNameById = new Map<string, string>();
  for (const sc of byType(cj, "source_component")) {
    if (typeof sc.source_component_id === "string" && typeof sc.name === "string") sourceNameById.set(sc.source_component_id, sc.name);
  }
  const sourcePortConnKey = new Map<string, string>();
  const pinNamesByComp = new Map<string, string[]>();
  for (const sp of byType(cj, "source_port").sort((a, b) => (a.pin_number ?? 0) - (b.pin_number ?? 0))) {
    const comp = sourceNameById.get(sp.source_component_id);
    if (comp && typeof sp.name === "string") pinNamesByComp.set(comp, [...(pinNamesByComp.get(comp) ?? []), sp.name]);
    if (typeof sp.source_port_id === "string" && typeof sp.subcircuit_connectivity_map_key === "string") {
      sourcePortConnKey.set(sp.source_port_id, sp.subcircuit_connectivity_map_key);
    }
  }
  const sourceTraceConnKey = new Map<string, string>();
  const sourceTracePortIds = new Map<string, string[]>();
  for (const st of byType(cj, "source_trace")) {
    if (typeof st.source_trace_id !== "string") continue;
    if (typeof st.subcircuit_connectivity_map_key === "string") sourceTraceConnKey.set(st.source_trace_id, st.subcircuit_connectivity_map_key);
    if (Array.isArray(st.connected_source_port_ids)) {
      sourceTracePortIds.set(st.source_trace_id, st.connected_source_port_ids);
      if (!sourceTraceConnKey.has(st.source_trace_id)) {
        for (const spid of st.connected_source_port_ids) {
          const k = sourcePortConnKey.get(spid);
          if (k) { sourceTraceConnKey.set(st.source_trace_id, k); break; }
        }
      }
    }
  }

  const compNameByPcbId = new Map<string, string>();
  const compByPcbId = new Map<string, El>();
  for (const pc of byType(cj, "pcb_component")) {
    if (typeof pc.pcb_component_id !== "string") continue;
    compByPcbId.set(pc.pcb_component_id, pc);
    const name = sourceNameById.get(pc.source_component_id) ?? pc.name;
    if (typeof name === "string" && name) compNameByPcbId.set(pc.pcb_component_id, name);
  }

  const portById = new Map<string, El>();
  const pcbPortConnKey = new Map<string, string>();
  const pcbPortIdsBySourcePortId = new Map<string, string[]>();
  for (const p of byType(cj, "pcb_port")) {
    if (typeof p.pcb_port_id !== "string") continue;
    portById.set(p.pcb_port_id, p);
    const k = typeof p.subcircuit_connectivity_map_key === "string"
      ? p.subcircuit_connectivity_map_key
      : (typeof p.source_port_id === "string" ? sourcePortConnKey.get(p.source_port_id) : undefined);
    if (k) pcbPortConnKey.set(p.pcb_port_id, k);
    if (typeof p.source_port_id === "string") {
      const list = pcbPortIdsBySourcePortId.get(p.source_port_id) ?? [];
      list.push(p.pcb_port_id);
      pcbPortIdsBySourcePortId.set(p.source_port_id, list);
    }
  }

  const traceSegsByTraceId = new Map<string, TraceSeg[]>();
  const traceSegsByLayer = new Map<string, TraceSeg[]>();
  const endpointPortIdsByTraceId = new Map<string, Set<string>>();
  const traceConnKeyById = new Map<string, string>();

  for (const t of byType(cj, "pcb_trace")) {
    const tid = typeof t.pcb_trace_id === "string" ? t.pcb_trace_id : "";
    const route: El[] = Array.isArray(t.route) ? t.route : [];
    const endPorts = new Set<string>();
    for (const pt of route) {
      if (typeof pt?.start_pcb_port_id === "string") endPorts.add(pt.start_pcb_port_id);
      if (typeof pt?.end_pcb_port_id === "string") endPorts.add(pt.end_pcb_port_id);
    }
    if (typeof t.source_trace_id === "string") {
      for (const spid of sourceTracePortIds.get(t.source_trace_id) ?? []) {
        for (const ppid of pcbPortIdsBySourcePortId.get(spid) ?? []) endPorts.add(ppid);
      }
    }
    if (tid) endpointPortIdsByTraceId.set(tid, endPorts);

    let connKey: string | undefined = typeof t.subcircuit_connectivity_map_key === "string"
      ? t.subcircuit_connectivity_map_key
      : (typeof t.source_trace_id === "string" ? sourceTraceConnKey.get(t.source_trace_id) : undefined);
    if (!connKey) {
      for (const ppid of endPorts) {
        const k = pcbPortConnKey.get(ppid);
        if (k) { connKey = k; break; }
      }
    }
    if (tid && connKey) traceConnKeyById.set(tid, connKey);

    const ownList = tid ? (traceSegsByTraceId.get(tid) ?? []) : [];
    for (let i = 0; i + 1 < route.length; i++) {
      const p1 = route[i], p2 = route[i + 1];
      if (!p1 || !p2) continue;
      if ((p1.route_type !== "wire" && p1.route_type !== "via") || (p2.route_type !== "wire" && p2.route_type !== "via")) continue;
      const wire = p1.route_type === "wire" ? p1 : p2.route_type === "wire" ? p2 : null;
      if (!wire || typeof wire.layer !== "string") continue;
      if (p1.route_type === "wire" && p2.route_type === "wire" && p1.layer !== p2.layer) continue;
      if (!Number.isFinite(p1.x) || !Number.isFinite(p1.y) || !Number.isFinite(p2.x) || !Number.isFinite(p2.y)) continue;
      const w = Math.max(
        finitePos(wire.width) ? wire.width : 0.15,
        finitePos(wire.start_width) ? wire.start_width : 0,
        finitePos(wire.end_width) ? wire.end_width : 0,
      );
      const seg: TraceSeg = { traceId: tid, connKey, layer: wire.layer, halfW: w / 2, a: { x: p1.x, y: p1.y }, b: { x: p2.x, y: p2.y } };
      ownList.push(seg);
      const layerList = traceSegsByLayer.get(seg.layer) ?? [];
      layerList.push(seg);
      traceSegsByLayer.set(seg.layer, layerList);
    }
    if (tid && !traceSegsByTraceId.has(tid)) traceSegsByTraceId.set(tid, ownList);
  }

  /** A pad's or plated hole's copper, its net from its own key else its port's. */
  const padFeature = (el: El, layers: string[] | undefined): CopperFeature => {
    const pcbPortId = typeof el.pcb_port_id === "string" ? el.pcb_port_id : undefined;
    const connKey = typeof el.subcircuit_connectivity_map_key === "string"
      ? el.subcircuit_connectivity_map_key
      : (pcbPortId ? pcbPortConnKey.get(pcbPortId) : undefined);
    return { el, x: el.x, y: el.y, boundR: featureBoundRadius(el), connKey, pcbPortId, layers };
  };
  const smtPads: CopperFeature[] = [];
  for (const pad of byType(cj, "pcb_smtpad")) {
    if (Number.isFinite(pad.x) && Number.isFinite(pad.y)) smtPads.push(padFeature(pad, typeof pad.layer === "string" ? [pad.layer] : undefined));
  }

  const viaById = new Map<string, El>();
  const throughFeatures: CopperFeature[] = [];
  for (const ph of byType(cj, "pcb_plated_hole")) {
    if (Number.isFinite(ph.x) && Number.isFinite(ph.y)) throughFeatures.push(padFeature(ph, Array.isArray(ph.layers) ? ph.layers : undefined));
  }
  for (const v of byType(cj, "pcb_via")) {
    if (typeof v.pcb_via_id === "string") viaById.set(v.pcb_via_id, v);
    if (!Number.isFinite(v.x) || !Number.isFinite(v.y)) continue;
    const pcbTraceId = typeof v.pcb_trace_id === "string" ? v.pcb_trace_id : undefined;
    const connKey = typeof v.subcircuit_connectivity_map_key === "string"
      ? v.subcircuit_connectivity_map_key
      : (pcbTraceId ? traceConnKeyById.get(pcbTraceId) : undefined);
    throughFeatures.push({ el: v, x: v.x, y: v.y, boundR: featureBoundRadius(v), connKey, pcbTraceId, layers: Array.isArray(v.layers) ? v.layers : undefined });
  }
  for (const h of byType(cj, "pcb_hole")) {
    if (!Number.isFinite(h.x) || !Number.isFinite(h.y)) continue;
    throughFeatures.push({ el: h, x: h.x, y: h.y, boundR: featureBoundRadius(h) });
  }

  return { board: byType(cj, "pcb_board")[0], pinNamesByComp, compNameByPcbId, compByPcbId, portById, viaById, traceSegsByTraceId, traceSegsByLayer, endpointPortIdsByTraceId, smtPads, throughFeatures };
}

function enrichDrcError(e: El, ctx: DrcContext): DrcError {
  const type = String(e.type ?? "pcb_error");
  const message = diagnosticMessage(e);
  const out: DrcError = { type, message };

  // A trace naming a part or pin the board does not have: say what it does have (tscircuit's "It has no ports" is wrong for a chip).
  const sel = type === "source_trace_not_connected_error" ? /Component "\.([^\s">]+) > " (not found|found, but does not have pin "([^"]*)")/.exec(message) : null;
  if (sel) {
    const pins = ctx.pinNamesByComp.get(sel[1]);
    if (sel[3] !== undefined && pins?.length) out.hint = `${sel[1]} has no pin ${sel[3]}: its pins are ${pins.join(", ")}${pins.every((n) => /^pin\d+$/.test(n)) ? "" : ` (or pin1..pin${pins.length})`}`;
    else if (sel[3] === undefined) out.hint = `no component is named ${sel[1]}: the board has ${[...ctx.pinNamesByComp.keys()].join(", ") || "none that built"}`;
  }

  const ptObj = e.center ?? e.pcb_center ?? e.component_center;
  let pt: Pt2 | null = ptObj && Number.isFinite(ptObj.x) && Number.isFinite(ptObj.y) ? { x: ptObj.x, y: ptObj.y } : null;
  if (!pt && Array.isArray(e.pcb_via_ids) && e.pcb_via_ids.length > 0) {
    const vs = e.pcb_via_ids.map((id: string) => ctx.viaById.get(id)).filter((v): v is El => !!v && Number.isFinite(v.x) && Number.isFinite(v.y));
    if (vs.length > 0) pt = { x: vs.reduce((s, v) => s + v.x, 0) / vs.length, y: vs.reduce((s, v) => s + v.y, 0) / vs.length };
  }
  if (!pt) {
    const cids: string[] = [
      ...(typeof e.pcb_component_id === "string" ? [e.pcb_component_id] : []),
      ...(Array.isArray(e.pcb_component_ids) ? e.pcb_component_ids : []),
    ];
    const cs = cids.map((id) => ctx.compByPcbId.get(id)).filter((c): c is El => !!c && Number.isFinite(c.center?.x) && Number.isFinite(c.center?.y));
    if (cs.length > 0) pt = { x: cs.reduce((s, c) => s + c.center.x, 0) / cs.length, y: cs.reduce((s, c) => s + c.center.y, 0) / cs.length };
  }
  if (pt) out.at = [r3(pt.x), r3(pt.y)];

  const refs: string[] = [];
  const addRef = (r?: string) => { if (r && !refs.includes(r)) refs.push(r); };
  if (typeof e.pcb_component_id === "string") addRef(ctx.compNameByPcbId.get(e.pcb_component_id));
  if (Array.isArray(e.pcb_component_ids)) for (const cid of e.pcb_component_ids) addRef(ctx.compNameByPcbId.get(cid));
  if (Array.isArray(e.pcb_port_ids)) {
    for (const pid of e.pcb_port_ids) {
      const p = ctx.portById.get(pid);
      if (p?.pcb_component_id) addRef(ctx.compNameByPcbId.get(p.pcb_component_id));
    }
  }
  for (const m of message.matchAll(/\bnet\.[A-Za-z0-9_+-]+/g)) addRef(m[0]);
  if (refs.length > 0) out.refs = refs;

  const boardNum = (k: string, fallback: number) => (finitePos(ctx.board?.[k]) ? ctx.board![k] : fallback);
  const traceClr = boardNum("min_trace_to_pad_edge_clearance", 0.1);
  const holeClr = boardNum("min_trace_to_hole_edge_clearance", 0.2);
  const edgeClr = boardNum("min_board_edge_clearance", 0.2);
  const viaClr = boardNum("min_via_hole_edge_to_via_hole_edge_clearance", 0.1);

  if (Number.isFinite(e.actual_clearance)) {
    out.actualClearanceMm = r3(e.actual_clearance);
  } else {
    const gm = message.match(/\(gap:\s*([+-]?\d+(?:\.\d+)?)\s*mm\)/i);
    if (gm) out.actualClearanceMm = r3(Number(gm[1]));
  }
  if (Number.isFinite(e.minimum_clearance)) {
    out.requiredClearanceMm = r3(e.minimum_clearance);
  }

  /** The hint: where and by how much, then what to do (none when neither is known). */
  const hint = (loc: string, clr: string, todo: string) => {
    const prefix = [loc, clr].filter(Boolean).join(" — ");
    if (prefix) out.hint = `${prefix}: ${todo}`;
  };
  const errId = String(e.pcb_trace_error_id ?? e.pcb_error_id ?? "");
  const isTraceBoardEdgeError = type === "pcb_trace_error" && (/trace_too_close_to_board/i.test(errId) || /board edge/i.test(message));
  const isTraceClearanceError = type === "pcb_trace_error" && !isTraceBoardEdgeError && (errId.startsWith("overlap_") || /overlaps with|too close to/i.test(message));

  if (isTraceBoardEdgeError) {
    out.requiredClearanceMm ??= r3(edgeClr);
    const loc = out.at ? `at (${out.at[0]}, ${out.at[1]}) mm` : "";
    const clr = out.actualClearanceMm !== undefined ? `gap ${out.actualClearanceMm} mm < required ${out.requiredClearanceMm} mm` : "";
    hint(loc, clr, "keep trace further from the board edge");
  } else if (isTraceClearanceError) {
    out.requiredClearanceMm ??= r3(/\b(pcb_hole|non-plated|hole)\b/i.test(message) ? holeClr : traceClr);
    if (pt && typeof e.pcb_trace_id === "string") {
      const ownSegs = ctx.traceSegsByTraceId.get(e.pcb_trace_id) ?? [];
      const ownEndPorts = ctx.endpointPortIdsByTraceId.get(e.pcb_trace_id);
      let bestSeg: TraceSeg | null = null, bestDist = Infinity;
      for (const s of ownSegs) {
        const d = distPointToSeg(pt, s.a, s.b);
        if (d < bestDist) { bestDist = d; bestSeg = s; }
      }
      const nearbyOwn = ownSegs.filter((s) => distPointToSeg(pt!, s.a, s.b) <= 1.0);
      // Pads first, then plated holes, vias and holes (a pad has no pcbTraceId).
      const copper = [...ctx.smtPads, ...ctx.throughFeatures];
      let minGap = Infinity, minGapLayer: string | undefined;
      for (const segA of nearbyOwn) {
        const ownKey = segA.connKey;
        for (const segB of ctx.traceSegsByLayer.get(segA.layer) ?? []) {
          if (segB.traceId === segA.traceId) continue;
          if (ownKey && segB.connKey && ownKey === segB.connKey) continue;
          if (distPointToSeg(pt, segB.a, segB.b) > 1.5 + segB.halfW) continue;
          const d = segToSegDist(segA.a, segA.b, segB.a, segB.b).dist - segA.halfW - segB.halfW;
          if (d < minGap) { minGap = d; minGapLayer = segA.layer; }
        }
        for (const feat of copper) {
          if (feat.layers && !feat.layers.includes(segA.layer)) continue;
          if (feat.pcbTraceId && feat.pcbTraceId === segA.traceId) continue;
          if (ownKey && feat.connKey && ownKey === feat.connKey) continue;
          if (feat.pcbPortId && ownEndPorts?.has(feat.pcbPortId)) continue;
          if (Math.hypot(feat.x - pt.x, feat.y - pt.y) > feat.boundR + 2.0) continue;
          const g = segToPadEdgeGap(segA, feat.el);
          if (g !== null && g < minGap) { minGap = g; minGapLayer = segA.layer; }
        }
      }
      if (minGapLayer && Number.isFinite(minGap) && minGap <= out.requiredClearanceMm + 0.05) {
        out.layer = minGapLayer;
        out.actualClearanceMm ??= r3(minGap);
      } else if (bestSeg) {
        out.layer = bestSeg.layer;
      }
    }
    const loc = out.at ? `at (${out.at[0]}, ${out.at[1]}) mm${out.layer ? ` on ${out.layer}` : ""}` : "";
    const clr = out.actualClearanceMm !== undefined && out.requiredClearanceMm !== undefined
      ? `gap ${out.actualClearanceMm} mm < required ${out.requiredClearanceMm} mm`
      : "";
    const where = refs.length ? ` near ${refs.slice(0, 4).join(", ")}` : "";
    hint(loc, clr, `add routing room${where} or reduce trace thickness`);
  } else if (type === "pcb_via_clearance_error") {
    out.requiredClearanceMm ??= r3(viaClr);
    if (out.actualClearanceMm === undefined && Array.isArray(e.pcb_via_ids) && e.pcb_via_ids.length >= 2) {
      const a = ctx.viaById.get(e.pcb_via_ids[0]), b = ctx.viaById.get(e.pcb_via_ids[1]);
      if (a && b && Number.isFinite(a.x) && Number.isFinite(a.y) && Number.isFinite(b.x) && Number.isFinite(b.y)) {
        const useHole = /same_net|hole/i.test(errId) || /hole/i.test(message);
        const ra = useHole && finitePos(a.hole_diameter) ? a.hole_diameter / 2 : (padApproxRadius(a) ?? 0.15);
        const rb = useHole && finitePos(b.hole_diameter) ? b.hole_diameter / 2 : (padApproxRadius(b) ?? 0.15);
        out.actualClearanceMm = r3(Math.hypot(a.x - b.x, a.y - b.y) - ra - rb);
      }
    }
    const loc = out.at ? `at (${out.at[0]}, ${out.at[1]}) mm` : "";
    const clr = out.actualClearanceMm !== undefined ? `gap ${out.actualClearanceMm} mm < required ${out.requiredClearanceMm} mm` : "";
    hint(loc, clr, "increase spacing around these vias");
  } else if (type === "pcb_footprint_overlap_error") {
    const cids: string[] = Array.isArray(e.pcb_component_ids) ? e.pcb_component_ids : [];
    const parts = cids
      .map((id) => {
        const c = ctx.compByPcbId.get(id), name = ctx.compNameByPcbId.get(id);
        return name && Number.isFinite(c?.center?.x) && Number.isFinite(c?.center?.y) ? `${name} at (${r3(c!.center.x)}, ${r3(c!.center.y)}) mm` : name;
      })
      .filter((s): s is string => !!s);
    if (parts.length > 0) out.hint = `move overlapping footprints apart: ${parts.join(", ")}`;
  } else if (type === "pcb_component_outside_board_error") {
    const name = typeof e.pcb_component_id === "string" ? ctx.compNameByPcbId.get(e.pcb_component_id) : undefined;
    // tscircuit rounds the distance and the suggested shift independently to 0.01 mm.
    if (/by 0(?:\.0+)?mm\b/i.test(message)) {
      out.message = message.replace(/by 0(?:\.0+)?mm\b/i, "by less than 0.01 mm");
    }
    out.message = out.message.replace(/ Try moving it 0(?:\.0+)?mm\b.*$/i, " Move the footprint inside the outline.");
    if (name && out.at) out.hint = `move ${name} from (${out.at[0]}, ${out.at[1]}) mm inside the board outline`;
  }

  return out;
}

/**
 * Nets the board names differently that its traces join into one without saying so: a short.
 * tscircuit merges two named nets when a pin is traced (or labelled, or given `connections`) to
 * both, or when pin-to-pin traces lead from a pin of one to a pin of the other, and says nothing
 * unless a pin declares a voltage: 12 V traced into GND at a connector passes. A trace that names
 * both nets itself (`<trace from="net.AGND" to="net.GND" />`) is the design saying they are one,
 * and a jumper, a bridged solder jumper, a 0 ohm resistor or internally connected pins keep them
 * two nets: none of those is a short.
 */
function validateNetShorts(cj: CircuitJson): DrcError[] {
  const byKey = new Map<string, Map<string, string>>();
  for (const n of byType(cj, "source_net")) {
    if (typeof n.source_net_id !== "string" || typeof n.name !== "string") continue;
    const k = n.subcircuit_connectivity_map_key;
    if (typeof k === "string") byKey.set(k, (byKey.get(k) ?? new Map()).set(n.source_net_id, n.name));
  }
  if (![...byKey.values()].some((s) => s.size > 1)) return [];
  const traces = byType(cj, "source_trace");
  const portNames = new Map<string, string>();
  const compNames = new Map<string, string>(byType(cj, "source_component").map((c) => [c.source_component_id, c.name]));
  for (const p of byType(cj, "source_port")) portNames.set(p.source_port_id, `.${compNames.get(p.source_component_id) ?? "?"} > .${p.name}`);
  const errors: DrcError[] = [];
  for (const [key, local] of byKey) {
    const set = new Set(local.values());
    if (set.size < 2) continue;
    // Names are local to a subcircuit. Even a trace without a connectivity key
    // can declare a tie only for the source net IDs it actually names.
    const mine = traces.filter((t) => t.subcircuit_connectivity_map_key === key || t.subcircuit_connectivity_map_key === undefined);
    const netsOf = (t: El): string[] => [...new Set<string>((t.connected_source_net_ids ?? []).map((id: string) => local.get(id)).filter((n: unknown): n is string => typeof n === "string"))];
    const tied = new Map<string, string>();
    const cls = (n: string): string => { const up = tied.get(n); return up === undefined || up === n ? n : cls(up); };
    for (const t of mine) {
      const [first, ...others] = netsOf(t);
      for (const n of others) tied.set(cls(n), cls(first));
    }
    const said = (t: El) => `"${t.display_name ?? [...(t.connected_source_port_ids ?? []).map((p: string) => portNames.get(p) ?? p), ...netsOf(t).map((n) => `net.${n}`)].join(" to ")}"`;
    const classes = new Map<string, string[]>();
    for (const n of [...set].sort()) classes.set(cls(n), [...(classes.get(cls(n)) ?? []), n]);
    if (classes.size < 2) continue;
    // The traces that lead from one class to each other one: pins and net classes are the nodes, a trace joins all it names.
    const nodesOf = (t: El): string[] => [...(t.connected_source_port_ids ?? []).map((p: string) => `p:${p}`), ...netsOf(t).map((n) => `n:${cls(n)}`)];
    const [start, ...others] = [...classes.keys()].map((c) => `n:${c}`);
    const from = new Map<string, { node: string; trace: El } | null>([[start, null]]);
    for (const queue = [start]; queue.length;) {
      const node = queue.shift()!;
      for (const t of mine) {
        const ns = nodesOf(t);
        if (!ns.includes(node)) continue;
        for (const m of ns) if (!from.has(m)) { from.set(m, { node, trace: t }); queue.push(m); }
      }
    }
    const bridge = new Set<El>();
    for (const o of others) for (let step = from.get(o); step; step = from.get(step.node)) bridge.add(step.trace);
    const joining = mine.filter((t) => bridge.has(t)).map(said);
    const via = joining.length ? `: ${joining.length > 1 ? `${joining.slice(0, -1).join(", ")} and ${joining.at(-1)} join` : `${joining[0]} joins`} them` : "";
    const shown = [...classes.values()].map((ns) => (ns.length > 1 ? `${ns[0]} (tied to ${ns.slice(1).join(", ")})` : ns[0]));
    const [a, z] = [[...classes.values()][0][0], [...classes.values()][1][0]];
    errors.push({
      type: "source_net_short_error",
      message: `nets ${shown.join(", ")} are shorted into one${via}. Remove the trace that should not be there, or, if they are meant to be one, say so with <trace from="net.${a}" to="net.${z}" />`,
      refs: [...set].sort().map((n) => `net.${n}`),
    });
  }
  return errors;
}

/** Aggregate tscircuit DRC errors, pinout checks, net shorts, and copper-vs-board-geometry validation. */
export function drcOf(cj: CircuitJson): Drc {
  const all = cj.filter((e) => typeof e.type === "string" && e.type.endsWith("_error"));
  const pinout = validatePinouts(cj), landing = validateLanding(cj);
  const copperGeomErrors = [...validateNetShorts(cj), ...validateCopperAgainstBoardGeometry(cj)];
  const warnings = [...cj.filter((e) => typeof e.type === "string" && e.type.endsWith("_warning")).map((e) => ({ type: e.type, message: e.message ?? "" })), ...pinout.warnings, ...landing.warnings];
  for (const message of doNotBuild(cj)) warnings.push({ type: "pcb_do_not_build_warning", message });
  const fit = landing.unverified.length ? { fitUnverified: landing.unverified } : {};
  const sourceTraces = byType(cj, "source_trace").length;
  const pcbTraces = byType(cj, "pcb_trace").length;
  const unrouted = sourceTraces > 0 && pcbTraces === 0;
  const capped = all.find(e => e.type === "pcb_autorouting_error" && /over 50 traces remaining/i.test(e.message ?? ""));
  const skipped = capped || all.some((e) => e.type === "pcb_autorouting_error" && (String(e.pcb_error_id ?? "").includes("autorouting_skipped") || /autorouting was skipped/i.test(e.message ?? "")));
  const ctx = all.length > 0 ? buildDrcContext(cj) : null;
  const pick = (e: El): DrcError => e === capped
    ? { type: e.type, message: "Over 50 traces remain. Set routeRemaining={true} on <board> or split routing into <autoroutingphase> steps." }
    : (ctx ? enrichDrcError(e, ctx) : { type: e.type, message: e.message ?? "" });
  if (!skipped) {
    const errors = [...all.map(pick), ...pinout.errors, ...landing.errors, ...copperGeomErrors];
    if (unrouted && !all.some((e) => UNROUTED.has(e.type) || e.type === "pcb_autorouting_error")) {
      errors.push({
        type: "pcb_unrouted_board_error",
        message: `board is unrouted: ${sourceTraces} source trace(s) exist with 0 routed pcb_trace(s)`,
      });
    }
    return { ok: errors.length === 0, errors, warnings, ...fit, ...(unrouted ? { unrouted: true } : {}) };
  }
  const rank = (e: El) => (e === capped ? -1 : e.type === "pcb_placement_error" ? 0 : e.type === "pcb_autorouting_error" ? 2 : 1);
  const errors = [...all.filter((e) => !UNROUTED.has(e.type)).sort((a, b) => rank(a) - rank(b)).map(pick), ...pinout.errors, ...landing.errors, ...copperGeomErrors];
  const suppressed = all.filter((e) => UNROUTED.has(e.type)).map((e) => ({ type: e.type, message: e.message ?? "" }));
  return { ok: false, errors, warnings, ...fit, ...(unrouted ? { unrouted: true } : {}), autoroutingSkipped: true, suppressedRoutingErrors: suppressed.length, suppressed };
}
