// Copper is a filled planar shape expanded by a radius. This represents
// round traces, discs, pills and rounded pads without faceting their edges.
import { Arc, Box, Point, Polygon, Segment, type PolygonEdge } from "@flatten-js/core";
import { byType, type CircuitJson, type El } from "../bridge/types.ts";
import type { ConnectivityGraph } from "./board.ts";

export interface Shape { core: Point | Segment | Polygon; radius: number }
/** segment: which wire of its trace's route this is (a tapered wire's shapes share one); a pad, via or pour has none. */
export interface Copper extends Shape { id: string; root: string; layer: string; traceWidthMm?: number; centreline?: Segment; pour?: boolean; insidePad?: boolean; segment?: number }

// Signed distance to the *inside* of a land or board. The distance to a
// filled polygon would be zero everywhere inside. A capsule's end centres
// suffice for convex lands, but the centreline can cross a concave outline.
export function inset(outer: Shape, inner: Shape): number {
  const core = outer.core;
  if (core instanceof Polygon) {
    // Rounded rectangles have a shrunken polygonal core and a radius.
    // An endpoint outside that core can still lie inside the rounded land.
    const outside = inner.core.vertices.filter(p => !core.contains(p));
    if (outside.length) return outer.radius - inner.radius - Math.max(...outside.map(p => p.distanceTo(core)[0]));
    return inner.core.distanceTo(core)[0] + outer.radius - inner.radius;
  }
  return outer.radius - inner.radius - Math.max(...inner.core.vertices.map(v => v.distanceTo(core)[0]));
}

const LARGE_POLY_EDGES = 32;

/**
 * Point-in-polygon using FlattenJS's built-in edge R-tree (`poly.edges.search`, as `pour.ts` uses)
 * to avoid scanning thousands of pour cutout edges per query. Any curved edge, vertex-level ray,
 * horizontal edge, or point within 1e-9 of an edge falls back to exact `poly.contains(pt)`.
 */
function polyContains(poly: Polygon, pt: Point): boolean {
  const b = poly.box;
  if (pt.x < b.xmin || pt.x > b.xmax || pt.y < b.ymin || pt.y > b.ymax) return false;
  const hits = poly.edges.search(new Box(pt.x - 1e-9, pt.y - 1e-9, b.xmax + 1, pt.y + 1e-9)) as unknown as PolygonEdge[];
  let inside = false;
  for (const edge of hits) {
    const s = edge.shape;
    if (!(s instanceof Segment)) return poly.contains(pt);
    const ay = s.start.y, by = s.end.y;
    if (Math.abs(ay - pt.y) <= 1e-9 || Math.abs(by - pt.y) <= 1e-9) return poly.contains(pt);
    if ((ay > pt.y) !== (by > pt.y)) {
      const ix = s.start.x + ((s.end.x - s.start.x) * (pt.y - ay)) / (by - ay);
      if (Math.abs(ix - pt.x) <= 1e-9) return poly.contains(pt);
      if (pt.x < ix) inside = !inside;
    }
  }
  return inside;
}

export function copperGap(a: Shape, b: Shape, limit: number): number {
  const u = a.core.box, v = b.core.box, r = a.radius + b.radius;
  if (Math.max(u.xmin - v.xmax, v.xmin - u.xmax, u.ymin - v.ymax, v.ymin - u.ymax) > limit + r) return Infinity;
  const aLarge = a.core instanceof Polygon && a.core.edges.size > LARGE_POLY_EDGES;
  const bLarge = b.core instanceof Polygon && b.core.edges.size > LARGE_POLY_EDGES;
  if (aLarge !== bLarge && Number.isFinite(limit)) {
    const polyShape = aLarge ? a : b;
    const otherShape = aLarge ? b : a;
    const poly = polyShape.core as Polygon;
    const other = otherShape.core;
    const otherVerts = other.vertices;
    if (otherVerts.length > 0 && polyContains(poly, otherVerts[0])) return 0;
    if (other instanceof Polygon) {
      const polyVerts = poly.vertices;
      if (polyVerts.length > 0 && other.contains(polyVerts[0])) return 0;
    }
    const ob = other.box;
    const reach = Math.max(0, limit) + r + 1e-5;
    const near = poly.edges.search(new Box(ob.xmin - reach, ob.ymin - reach, ob.xmax + reach, ob.ymax + reach)) as unknown as PolygonEdge[];
    if (!near.length) return Infinity;
    let best = Infinity;
    for (const edge of near) {
      const d = edge.shape.distanceTo(other)[0];
      if (d < best) {
        best = d;
        if (best <= r) return 0;
      }
    }
    return best - r > limit + 1e-6 ? Infinity : Math.max(0, best - r);
  }
  // distanceTo measures boundaries. A trace entirely inside a pour has
  // zero gap even when neither boundary crosses the other.
  if ((a.core instanceof Polygon && a.core.contains(b.core.vertices[0])) ||
      (b.core instanceof Polygon && b.core.contains(a.core.vertices[0]))) return 0;
  return Math.max(0, a.core.distanceTo(b.core)[0] - r);
}

/**
 * Where a shape's copper meets a wire, as stretches [from, to] along the wire's centreline (mm from
 * its start): the wire's cross-sections (its width, square to the centreline) the shape reaches.
 * Stretches that do not overlap have a whole cross-section of the wire between them, which
 * anything passing from one to the other through the wire must cross. A shape that meets only a
 * rounded end of the wire is at that end. A curved pour edge counts as chords within a micron.
 */
export function wireContacts(line: Segment, half: number, shape: Shape): [number, number][] {
  const length = line.length, ux = (line.end.x - line.start.x) / length, uy = (line.end.y - line.start.y) / length;
  const local = (p: Point): [number, number] => {
    const dx = p.x - line.start.x, dy = p.y - line.start.y;
    return [dx * ux + dy * uy, dy * ux - dx * uy];
  };
  const r = shape.radius;
  // A stroke from p to q of radius r, cut to the wire's strip: discs along it, each reaching h to
  // either side of its centre along the wire. Its far end is a maximum of a concave function.
  const stroke = (p: Point, q: Point): [number, number] | undefined => {
    const [x0, y0] = local(p), [x1, y1] = local(q), reach = half + r;
    let lo = 0, hi = 1;
    if (y0 === y1) { if (Math.abs(y0) > reach) return; }
    else {
      const a = (-reach - y0) / (y1 - y0), b = (reach - y0) / (y1 - y0);
      lo = Math.max(0, Math.min(a, b)), hi = Math.min(1, Math.max(a, b));
      if (lo > hi) return;
    }
    const end = (sign: 1 | -1) => {
      const f = (s: number) => {
        const out = Math.max(0, Math.abs(y0 + s * (y1 - y0)) - half);
        return sign * (x0 + s * (x1 - x0)) + Math.sqrt(Math.max(0, r * r - out * out));
      };
      let a = lo, b = hi;
      for (let i = 0; i < 100; i++) {
        const m1 = a + (b - a) / 3, m2 = b - (b - a) / 3;
        if (f(m1) < f(m2)) a = m1; else b = m2;
      }
      return sign * f((a + b) / 2);
    };
    return [end(-1), end(1)];
  };
  const raw: [number, number][] = [];
  const add = (p: Point, q: Point) => { const s = stroke(p, q); if (s) raw.push(s); };
  const core = shape.core;
  if (core instanceof Point) add(core, core);
  else if (core instanceof Segment) add(core.start, core.end);
  else {
    const box = line.box, grow = half + r;
    for (const edge of core.edges.search(new Box(box.xmin - grow, box.ymin - grow, box.xmax + grow, box.ymax + grow)) as unknown as PolygonEdge[]) {
      const e = edge.shape;
      if (e instanceof Segment) { add(e.start, e.end); continue; }
      const n = Math.max(1, Math.ceil(e.length / Math.sqrt(8 * e.r * 1e-3)));
      for (let i = 0; i < n; i++) add(e.pointAtLength(e.length * i / n)!, e.pointAtLength(e.length * (i + 1) / n)!);
    }
  }
  // On the wire's own length: what lies past an end counts only within the end's rounding, at that end.
  const spans = raw.filter(([a, b]) => b >= -half && a <= length + half)
    .map(([a, b]): [number, number] => [Math.min(length, Math.max(0, a)), Math.min(length, Math.max(0, b))]);
  const merge = (list: [number, number][]) => {
    const out: [number, number][] = [];
    for (const [a, b] of list.sort((u, v) => u[0] - v[0])) {
      const last = out.at(-1);
      if (last && a <= last[1]) last[1] = Math.max(last[1], b);
      else out.push([a, b]);
    }
    return out;
  };
  let met = merge(spans);
  if (core instanceof Polygon) {
    // Where no edge reaches the wire, its cross-sections are wholly inside the polygon or wholly outside.
    const ends = [0, ...met.flat(), length];
    for (let i = 0; i < ends.length; i += 2) {
      const a = ends[i], b = ends[i + 1];
      if (b > a && core.contains(new Point(line.start.x + ux * (a + b) / 2, line.start.y + uy * (a + b) / 2))) met.push([a, b]);
    }
    met = merge(met);
  }
  if (met.length) return met;
  // Met off the wire's own strip (the wide end of a taper): at the nearest point of its centreline.
  const [, nearest] = line.distanceTo(core);
  const on = line.distanceTo(nearest.start)[0] <= line.distanceTo(nearest.end)[0] ? nearest.start : nearest.end;
  const t = Math.min(length, Math.max(0, local(on)[0]));
  return [[t, t]];
}

function polygon(rings: El[][], dx = 0, dy = 0): Shape | undefined {
  const core = new Polygon();
  for (const ring of rings) {
    const edges: (Segment | Arc)[] = [];
    for (let i = 0; i < ring.length; i++) {
      const p = ring[i], q = ring[(i + 1) % ring.length];
      const a = new Point(p.x + dx, p.y + dy), b = new Point(q.x + dx, q.y + dy);
      if (a.equalTo(b)) continue;
      if (!p.bulge) edges.push(new Segment(a, b));
      else {
        // Circuit JSON bulge = tan(signed included angle / 4).
        const k = (1 / p.bulge - p.bulge) / 4;
        const c = new Point((a.x + b.x) / 2 - k * (b.y - a.y), (a.y + b.y) / 2 + k * (b.x - a.x));
        const angle = (v: Point) => Math.atan2(v.y - c.y, v.x - c.x);
        edges.push(new Arc(c, c.distanceTo(a)[0], angle(a), angle(b), p.bulge > 0));
      }
    }
    if (edges.length) core.addFace(edges);
  }
  if (!core.isEmpty()) return { core, radius: 0 };
}

export function padOrPour(p: El): Shape | undefined {
  if (p.shape === "brep" && p.brep_shape?.outer_ring) {
    return polygon([p.brep_shape.outer_ring, ...(p.brep_shape.inner_rings ?? [])].map(r => r.vertices));
  }
  if (p.shape === "polygon") return polygon([p.points ?? []]);
  if (p.shape === "hole_with_polygon_pad") return polygon([p.pad_outline ?? []], p.x, p.y);
  const { x, y } = p.center ?? p;
  if (!Number.isFinite(x) || !Number.isFinite(y)) return;
  if (p.shape === "circle" || p.type === "pcb_via") {
    const radius = p.radius ?? p.outer_diameter / 2;
    if (radius > 0) return { core: new Point(x, y), radius };
    return;
  }
  const w = (p.rect_pad_width ?? p.outer_width ?? p.width) / 2;
  const h = (p.rect_pad_height ?? p.outer_height ?? p.height) / 2;
  if (!(w > 0 && h > 0)) return;
  const angle = (p.rect_ccw_rotation ?? p.ccw_rotation ?? p.rotation ?? 0) * Math.PI / 180;
  const at = (u: number, v: number) => new Point(u, v).rotate(angle).translate(x, y);
  const pill = ["pill", "rotated_pill", "oval"].includes(p.shape);
  const radius = Math.min(w, h, pill ? p.radius ?? Infinity : p.rect_border_radius ?? p.corner_radius ?? 0);
  const u = w - radius, v = h - radius;
  const core = !u && !v ? at(0, 0) : !u || !v ? new Segment(at(-u, -v), at(u, v))
    : new Polygon([at(-u, -v), at(u, -v), at(u, v), at(-u, v)]);
  return { core, radius };
}

/** The convex hull of discs of radius r0 at a and r1 at b: one capsule, or two discs and the quadrilateral of their outer tangents. */
function wireHull(a: Point, b: Point, r0: number, r1: number): Shape[] {
  if (r0 === r1) return [{ core: new Segment(a, b), radius: r0 }];
  const length = a.distanceTo(b)[0];
  if (length <= Math.abs(r0 - r1)) return [r0 > r1 ? { core: a, radius: r0 } : { core: b, radius: r1 }];
  const ex = (b.x - a.x) / length, ey = (b.y - a.y) / length;
  const s = (r0 - r1) / length, c = Math.sqrt(1 - s * s);
  const side = (k: number) => [s * ex - k * c * ey, s * ey + k * c * ex];
  const [[px, py], [qx, qy]] = [side(1), side(-1)];
  const quad = new Polygon([
    new Point(a.x + r0 * qx, a.y + r0 * qy), new Point(b.x + r1 * qx, b.y + r1 * qy),
    new Point(b.x + r1 * px, b.y + r1 * py), new Point(a.x + r0 * px, a.y + r0 * py),
  ]);
  return [{ core: a, radius: r0 }, { core: b, radius: r1 }, { core: quad, radius: 0 }];
}

function contact(p: El, side: "start" | "end"): El {
  if (p.route_type !== "through_pad") return p;
  return { route_type: "wire", ...p[side], width: p.width, layer: p[side + "_layer"] };
}

export function* traceSegments(route: El[]) {
  for (let i = 0; i + 1 < route.length; i++) {
    // through_pad owns two distinct contacts. Copper between them is
    // the pad itself, possibly on different layers, never a wire chord.
    const a = contact(route[i], "end"), b = contact(route[i + 1], "start");
    const wire = a.route_type === "via" ? b : a;
    if (![a, b].every(p => ["wire", "via"].includes(p.route_type) && Number.isFinite(p.x) && Number.isFinite(p.y))) continue;
    if (a.layer && b.layer && a.layer !== b.layer) continue;
    if (!wire.layer || !(wire.width > 0) || (a.x === b.x && a.y === b.y)) continue;
    yield { a, b, wire };
  }
}

/** Copper layer names from top to bottom. */
export function layerStack(cj: CircuitJson): string[] {
  const numLayers = byType(cj, "pcb_board")[0]?.num_layers ?? 2;
  return ["top", ...Array.from({ length: numLayers - 2 }, (_, i) => `inner${i + 1}`), "bottom"];
}

// A through via can join top to inner1 but still drill the full stack.
// Explicit drill endpoints take precedence over the listed layers.
export function viaLayers(p: El, stack: string[]): string[] {
  const span = Array.isArray(p.layers) && p.layers.length ? p.layers.map((l: string) => stack.indexOf(l)) : [];
  const from = stack.indexOf(p.topmost_drill_layer) >= 0 ? stack.indexOf(p.topmost_drill_layer)
    : span.length ? Math.min(...span) : stack.indexOf(p.from_layer);
  const to = stack.indexOf(p.bottommost_drill_layer) >= 0 ? stack.indexOf(p.bottommost_drill_layer)
    : span.length ? Math.max(...span) : stack.indexOf(p.to_layer);
  return from >= 0 && to >= 0 ? stack.slice(Math.min(from, to), Math.max(from, to) + 1) : stack;
}

export function boardCopper(cj: CircuitJson, g: ConnectivityGraph, roots?: Map<El, string>): Copper[] {
  const ports = new Map(byType(cj, "pcb_port").map(p => [p.pcb_port_id, p.source_port_id]));
  const traces = new Map<string, string>();
  const keys = new Map<string, string>();
  for (const [root, names] of g.nodeNets) {
    for (const name of names) keys.set(name, root);
  }
  for (const net of g.netById.values()) {
    if (net.subcircuit_connectivity_map_key) keys.set(net.subcircuit_connectivity_map_key, g.uf.find(`n:${net.source_net_id}`));
  }
  function resolve(p: El): string | undefined {
    const port = p.source_port_id ?? ports.get(p.pcb_port_id);
    const net = p.source_net_id ?? p.connection_name;
    const node = g.traceNodes.get(p.source_trace_id) ?? g.traceNodes.get(net) ?? (port ? `p:${port}` : g.netById.has(net) ? `n:${net}` : undefined);
    return node ? g.uf.find(node) : traces.get(p.pcb_trace_id) ?? keys.get(p.subcircuit_connectivity_map_key) ?? keys.get(net);
  }
  const copper: Copper[] = [];
  const stack = layerStack(cj);
  for (const t of byType(cj, "pcb_trace")) {
    const id = t.pcb_trace_id ?? t.source_trace_id ?? `trace-${copper.length}`;
    const root = resolve(t) ?? resolve({ pcb_port_id: t.connectsTo?.[0] ?? t.route?.[0]?.start_pcb_port_id }) ?? t.source_net_id ?? t.connection_name ?? id;
    if (t.pcb_trace_id) traces.set(t.pcb_trace_id, root);
    roots?.set(t, root);
    let segment = 0;
    for (const { a, b, wire } of traceSegments(t.route ?? [])) {
      // A tapered wire (teardrop) runs from its width to end_width: its copper lies inside the hull
      // of the two end discs, and its narrowest cross-section is the smaller width.
      const end = wire === a && a.width_interpolation_mode && a.end_width > 0 ? a.end_width : wire.width;
      const traceWidthMm = Math.min(wire.width, end);
      const start = new Point(a.x, a.y), finish = new Point(b.x, b.y);
      const hull = wireHull(start, finish, wire.width / 2, end / 2);
      // A tapered wire has several copper shapes but only one return path.
      const centreline = hull[0].core instanceof Segment ? hull[0].core : new Segment(start, finish);
      for (const shape of hull) {
        copper.push({ id, root, layer: wire.layer, ...shape, traceWidthMm, centreline: shape === hull[0] ? centreline : undefined, segment });
      }
      segment++;
    }
  }
  const pads = new Map<string, Copper[]>();
  for (const p of cj) {
    if (!["pcb_smtpad", "pcb_plated_hole", "pcb_via", "pcb_copper_pour"].includes(p.type)) continue;
    const resolved = resolve(p) ?? p.source_net_id ?? p.connection_name;
    if (resolved && (p.type === "pcb_via" || p.type === "pcb_plated_hole")) roots?.set(p, resolved);
    const shape = padOrPour(p);
    if (!shape) continue;
    const id = p[`${p.type}_id`] ?? `${p.type}-${cj.indexOf(p)}`;
    const root = resolved ?? id;
    const layers = p.type === "pcb_via" ? viaLayers(p, stack) : p.layers ?? (p.layer ? [p.layer] : stack);
    for (const layer of layers) {
      const land = { ...shape, id, root, layer, pour: p.type === "pcb_copper_pour" };
      copper.push(land);
      if (resolved && p.type === "pcb_smtpad") {
        const list = pads.get(root) ?? [];
        list.push(land);
        pads.set(root, list);
      }
    }
  }
  // Keep buried strokes in the connectivity and clearance geometry. Only their
  // standalone width is fictitious. Require the full stroke, including end caps.
  for (const c of copper) {
    if (!c.centreline || !(c.core instanceof Segment)) continue;
    const box = c.core.box;
    c.insidePad = pads.get(c.root)?.some(p => {
      if (p.layer !== c.layer) return false;
      const b = p.core.box, margin = c.radius - p.radius;
      return box.xmin >= b.xmin + margin && box.ymin >= b.ymin + margin &&
        box.xmax <= b.xmax - margin && box.ymax <= b.ymax - margin && inset(p, c) >= 0;
    });
  }
  return copper;
}
