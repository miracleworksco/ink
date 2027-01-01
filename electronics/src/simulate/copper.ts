// The current in each routed trace and via of a net, solved: every wire is a resistor cut where
// other copper meets it, a via one from layer to layer, a pad, hole or pour is one potential, and each pin puts in what the circuit's
// solve says it does. A trace beside a wider one takes its share, and a stub to a spare pad none.

import { Point } from "@flatten-js/core";
import { byType, type CircuitJson } from "../bridge.ts";
import { nodeOf } from "../erc/branch-current.ts";
import { copperGap, layerStack, wireContacts, type Copper, type Shape } from "../erc/copper.ts";
import { copperStackup, defaults } from "../erc/thermal.ts";

/** One net's copper with `pins` (source_port_id, and the amps it puts in; `with` names a pin joined to it inside a part).
 * The most amps along each wire by its node and each via by its id, or null where the copper does not join the pins that carry current. */
export function traceCurrents(cj: CircuitJson, shapes: Copper[], pins: { port: string; amps: number; joined?: string }[]): Map<string, number> | null {
  const { foilMm, outerFoil } = copperStackup(cj);
  const foil = (layer: string) => (/^inner\d+$/.test(layer) ? foilMm.get(layer) ?? defaults.innerCopperWeightOz * 0.035 : outerFoil(layer));
  const parent: number[] = [];
  const add = () => parent.push(parent.length) - 1;
  const find = (x: number): number => { while (parent[x] !== x) x = parent[x] = parent[parent[x]]; return x; };
  const join = (a: number, b: number) => { parent[find(b)] = find(a); };

  // Pads, holes and pours are one node each, a via one on each layer; a wire is its points in order along it.
  const vias = new Map(byType(cj, "pcb_via").filter((v) => v.pcb_via_id && v.hole_diameter > 0).map((v) => [v.pcb_via_id as string, v]));
  const lands = new Map<string, number>();
  const land = (c: Copper) => {
    const key = vias.has(c.id) ? `${c.id}@${c.layer}` : c.id;
    return lands.get(key) ?? (lands.set(key, add()), lands.get(key)!);
  };
  /** `from`: how far along its trace it starts. */
  interface Wire { c: Copper; length: number; from: number; at: Map<number, number> }
  const wires = new Map<Copper, Wire>();
  const run = new Map<string, Wire>(); // each trace's last wire so far
  const bodies: { c: Copper; body: Shape }[] = [];
  for (const c of shapes) {
    if (c.segment === undefined) { land(c); bodies.push({ c, body: c }); }
    // A tapered wire's other shapes are not wires of their own: it is a stroke of its narrow width.
    if (!c.centreline || !c.traceWidthMm || !(c.centreline.length > 0)) continue;
    const last = run.get(c.id);
    const w: Wire = { c, length: c.centreline.length, from: last ? last.from + last.length : 0, at: new Map([[0, add()], [c.centreline.length, add()]]) };
    // One wire of a trace starts where the last ended, however short they are.
    if (last && last.c.layer === c.layer && last.c.centreline!.end.distanceTo(c.centreline.start)[0] < 1e-6) join(last.at.get(last.length)!, w.at.get(0)!);
    wires.set(c, w);
    run.set(c.id, w);
    bodies.push({ c, body: { core: c.centreline, radius: c.traceWidthMm / 2 } });
  }
  const point = (w: Wire, at: number) => {
    const t = Math.min(w.length, Math.max(0, at));
    return w.at.get(t) ?? (w.at.set(t, add()), w.at.get(t)!);
  };
  const sweep = bodies.map((x) => ({ ...x, left: x.body.core.box.xmin - x.body.radius, right: x.body.core.box.xmax + x.body.radius })).sort((a, b) => a.left - b.left);
  for (const [i, { c: a, body: sa, right }] of sweep.entries()) {
    for (let j = i + 1; j < sweep.length && sweep[j].left <= right; j++) {
      const { c: b, body: sb } = sweep[j];
      if (a.layer !== b.layer || nodeOf(a) === nodeOf(b) || copperGap(sa, sb, 0) !== 0) continue;
      const wa = wires.get(a), wb = wires.get(b);
      if (wa && wb) {
        // Wires of one trace a width or less apart along it touch by their round ends: it is joined there already.
        if (a.id === b.id && Math.max(wa.from, wb.from) - (wa.from < wb.from ? wa.from + wa.length : wb.from + wb.length) <= Math.max(a.traceWidthMm!, b.traceWidthMm!)) continue;
        const [ra, rb] = [wireContacts(a.centreline!, a.traceWidthMm! / 2, sb), wireContacts(b.centreline!, b.traceWidthMm! / 2, sa)];
        for (const [k, [from, to]] of ra.entries()) {
          const other = rb[k] ?? rb[0];
          if (!other) continue;
          // Side by side for a stretch: joined at both its ends, the way round they lie.
          const apart = to - from > 2 * (a.traceWidthMm! + b.traceWidthMm!);
          const same = (a.centreline!.end.x - a.centreline!.start.x) * (b.centreline!.end.x - b.centreline!.start.x) + (a.centreline!.end.y - a.centreline!.start.y) * (b.centreline!.end.y - b.centreline!.start.y) >= 0;
          if (apart) { join(point(wa, from), point(wb, other[same ? 0 : 1])); join(point(wa, to), point(wb, other[same ? 1 : 0])); }
          else join(point(wa, (from + to) / 2), point(wb, (other[0] + other[1]) / 2));
        }
      } else if (wa || wb) {
        const [w, shape] = wa ? [wa, b] : [wb!, a];
        for (const [from, to] of wireContacts(w.c.centreline!, w.c.traceWidthMm! / 2, shape)) { join(land(shape), point(w, from)); join(land(shape), point(w, to)); }
      } else join(land(a), land(b));
    }
  }
  // A pin's pads are one lead.
  const pads = new Map<string, number>();
  const ports = new Map(byType(cj, "pcb_port").map((p) => [p.pcb_port_id, p.source_port_id]));
  for (const p of cj) {
    if (p.type !== "pcb_smtpad" && p.type !== "pcb_plated_hole") continue;
    const port = ports.get(p.pcb_port_id), id = lands.get(p[`${p.type}_id`]);
    if (!port || id === undefined) continue;
    if (pads.has(port)) join(pads.get(port)!, id); else pads.set(port, id);
  }
  for (const p of pins) if (p.joined && pads.has(p.port) && pads.has(p.joined)) join(pads.get(p.port)!, pads.get(p.joined)!);

  const edges: { a: number; b: number; g: number; node: string }[] = [];
  /** Each wire's stretches, and the edge that is each (none where its ends are one potential). */
  const stretches = new Map<Wire, { from: number; to: number; edge?: number }[]>();
  for (const w of wires.values()) {
    const along = [...w.at].sort((x, y) => x[0] - y[0]);
    for (let i = 1; i < along.length; i++) {
      const [a, b] = [find(along[i - 1][1]), find(along[i][1])], mm = along[i][0] - along[i - 1][0];
      stretches.set(w, [...(stretches.get(w) ?? []), { from: along[i - 1][0], to: along[i][0], ...(a !== b ? { edge: edges.length } : {}) }]);
      if (a !== b) edges.push({ a, b, g: (w.c.traceWidthMm! * foil(w.c.layer)) / Math.max(mm, 1e-6), node: nodeOf(w.c) });
    }
  }
  const stack = layerStack(cj), thick = byType(cj, "pcb_board")[0]?.thickness || 1.6;
  const on = Map.groupBy(shapes.filter((c) => vias.has(c.id)), (c) => c.id);
  for (const [id, faces] of on) {
    const via = vias.get(id)!, order = faces.map((c) => c.layer).sort((x, y) => stack.indexOf(x) - stack.indexOf(y));
    for (let i = 1; i < order.length; i++) {
      const [a, b] = [order[i - 1], order[i]].map((layer) => find(lands.get(`${id}@${layer}`)!));
      const mm = (thick * (stack.indexOf(order[i]) - stack.indexOf(order[i - 1]))) / Math.max(1, stack.length - 1);
      if (a !== b) edges.push({ a, b, g: (Math.PI * (defaults.viaPlatingUm / 1000) * via.hole_diameter) / Math.max(mm, 1e-6), node: id });
    }
  }
  const inAmps = new Map<number, number>();
  let through = 0;
  for (const p of pins) {
    if (!p.amps) continue;
    const at = pads.get(p.port);
    if (at === undefined) return null;
    inAmps.set(find(at), (inAmps.get(find(at)) ?? 0) + p.amps);
    through += Math.abs(p.amps) / 2;
  }
  // What goes into each piece of copper must come out of it.
  const piece = parent.map((_, i) => i);
  const root = (x: number): number => { while (piece[x] !== x) x = piece[x] = piece[piece[x]]; return x; };
  for (const e of edges) piece[root(e.b)] = root(e.a);
  const left = new Map<number, number>();
  for (const [n, amps] of inAmps) left.set(root(n), (left.get(root(n)) ?? 0) + amps);
  if ([...left.values()].some((x) => Math.abs(x) > Math.max(0.05, 0.05 * through))) return null;

  // Laplace's equation on the graph, by conjugate gradients; what is left over drains evenly.
  const index = new Map<number, number>();
  for (const e of edges) for (const n of [e.a, e.b]) if (!index.has(n)) index.set(n, index.size);
  const N = index.size, size = new Map<number, number>();
  for (const n of index.keys()) size.set(root(n), (size.get(root(n)) ?? 0) + 1);
  const diag = new Float64Array(N), rhs = new Float64Array(N);
  for (const [n, i] of index) rhs[i] = (inAmps.get(n) ?? 0) - (left.get(root(n)) ?? 0) / size.get(root(n))!;
  const es = edges.map((e) => ({ i: index.get(e.a)!, j: index.get(e.b)!, g: e.g }));
  for (const { i, j, g } of es) { diag[i] += g; diag[j] += g; }
  const x = new Float64Array(N), r = rhs.slice(), z = r.map((v, i) => v / diag[i]), p = z.slice();
  const dot = (a: Float64Array, b: Float64Array) => a.reduce((t, v, i) => t + v * b[i], 0);
  let rz = dot(r, z);
  const small = 1e-20 * rz;
  for (let k = 0; k < 20 * N && rz > small; k++) {
    const q = new Float64Array(N);
    for (const { i, j, g } of es) { const f = g * (p[i] - p[j]); q[i] += f; q[j] -= f; }
    const step = rz / dot(p, q);
    for (let i = 0; i < N; i++) { x[i] += step * p[i]; r[i] -= step * q[i]; z[i] = r[i] / diag[i]; }
    const next = dot(r, z);
    for (let i = 0; i < N; i++) p[i] = z[i] + (next / rz) * p[i];
    rz = next;
  }
  const most = new Map<string, number>();
  for (const w of wires.values()) most.set(nodeOf(w.c), 0);
  for (const id of on.keys()) most.set(id, 0);
  const flow = edges.map((e, k) => e.g * (x[es[k].i] - x[es[k].j]));
  const seen = (node: string, amps: number) => { if (amps > most.get(node)!) most.set(node, amps); };
  edges.forEach((e, k) => { if (on.has(e.node)) seen(e.node, Math.abs(flow[k])); });
  // Wires drawn over each other are one piece of copper: what goes along it, over the width it has.
  const lying = Map.groupBy(wires.values(), (w) => w.c.layer);
  for (const [w, along] of stretches) {
    const { start: s, end } = w.c.centreline!, ux = (end.x - s.x) / w.length, uy = (end.y - s.y) / w.length, half = w.c.traceWidthMm! / 2;
    for (const part of along) {
      if (part.edge === undefined) continue;
      const t = (part.from + part.to) / 2, mid = new Point(s.x + ux * t, s.y + uy * t);
      let amps = flow[part.edge], low = -half, high = half;
      for (const o of lying.get(w.c.layer)!) {
        if (o === w) continue;
        const { start: p, end: q } = o.c.centreline!, vx = (q.x - p.x) / o.length, vy = (q.y - p.y) / o.length, turn = ux * vx + uy * vy;
        const at = (mid.x - p.x) * vx + (mid.y - p.y) * vy, off = (p.x + vx * at - mid.x) * -uy + (p.y + vy * at - mid.y) * ux, reach = o.c.traceWidthMm! / 2;
        if (Math.abs(turn) < 0.98 || at <= 0 || at >= o.length || Math.abs(off) >= half + reach) continue;
        const beside = stretches.get(o)?.find((y) => at >= y.from && at <= y.to);
        if (beside?.edge === undefined) continue;
        amps += Math.sign(turn) * flow[beside.edge];
        low = Math.min(low, off - reach);
        high = Math.max(high, off + reach);
      }
      seen(nodeOf(w.c), Math.abs(amps) * ((2 * half) / (high - low)));
    }
  }
  return most;
}
