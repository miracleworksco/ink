import { Polygon, type Segment } from "@flatten-js/core";
import { byType, type CircuitJson, type El } from "../bridge/types.ts";
import type { ConnectivityGraph } from "./board.ts";
import { type Copper, layerStack } from "./copper.ts";
import type { Drill } from "./dfm.ts";
import { classifyNet } from "./nets.ts";
import { checkPair, pairLine, type Member, type Pair, type PairLine } from "./pairs.ts";
import type { ErcDiagnostic, ErcOptions } from "./types.ts";

// Use the router's length when supplied. Otherwise measure the planar centreline
// plus each via barrel between the layers it joins, never a chord across a
// missing point, jumper, or an unmeasured layer change. A through via on 1.6 mm
// stock alone exceeds the 1.27 mm USB budget, so an unmatched via must count.
function traceLength(trace: El, depth: (layer: string) => number | undefined): number | undefined {
  if (Number.isFinite(trace.trace_length) && trace.trace_length > 0) return trace.trace_length;
  const points: El[] = trace.route;
  if (!Array.isArray(points) || points.length < 2) return;
  let length = 0;
  for (let i = 1; i < points.length; i++) {
    const a = points[i - 1], b = points[i];
    if (![a, b].every(p => Number.isFinite(p?.x) && Number.isFinite(p?.y) &&
      (p.route_type === "wire" || p.route_type === "via"))) return;
    if (a.route_type === "wire" && b.route_type === "wire" && a.layer !== b.layer) return;
    length += Math.hypot(a.x - b.x, a.y - b.y);
  }
  for (const [i, p] of points.entries()) {
    if (p.route_type !== "via") continue;
    const from = depth(p.from_layer ?? points[i - 1]?.layer), to = depth(p.to_layer ?? points[i + 1]?.layer);
    if (from === undefined || to === undefined) return;
    length += Math.abs(from - to);
  }
  return length || undefined;
}

export function checkBoardPairs(
  cj: CircuitJson, g: ConnectivityGraph, copper: Copper[], drills: Drill[], board: string, opts: ErcOptions,
  errors: ErcDiagnostic[], warnings: ErcDiagnostic[],
) {
  const detected = new Map<string, Pair & Pick<PairLine, "kind" | "id">>();
  const declared = byType(cj, "source_bus").filter(b => b.differential_pair);
  for (const net of g.netById.values()) {
    const line = typeof net.name === "string" && pairLine(net.name);
    if (!line) continue;
    const key = JSON.stringify([net.subcircuit_id, line.id]);
    const pair = detected.get(key) ?? { id: line.id, kind: line.kind };
    pair[line.side] = { name: net.name, root: g.uf.find(`n:${net.source_net_id}`) };
    detected.set(key, pair);
  }
  if (!detected.size && !declared.length) return;

  // A net can have several routed sections under distinct source_trace IDs.
  const lengths = new Map<string, number>();
  const incomplete = new Set<string>();
  const stack = layerStack(cj), thickness = byType(cj, "pcb_board")[0]?.thickness ?? 1.4;
  const depth = (layer: string) => {
    const i = stack.indexOf(layer);
    return i < 0 ? undefined : thickness * i / (stack.length - 1);
  };
  for (const t of byType(cj, "pcb_trace")) {
    const netId = t.source_net_id ?? t.connection_name;
    const node = g.traceNodes.get(t.source_trace_id) ?? (g.netById.has(netId) ? `n:${netId}` : undefined);
    if (!node) continue;
    const root = g.uf.find(node), length = traceLength(t, depth);
    if (length === undefined) incomplete.add(root);
    else lengths.set(root, (lengths.get(root) ?? 0) + length);
  }

  const planes = copper.filter(c => c.pour && c.core instanceof Polygon && !c.radius &&
    g.nodeNets.get(c.root)?.some(n => classifyNet(n, opts.netVoltages?.[n])?.role === "ground"));
  const checked = new Set<string>();
  function check(id: string, pair: Pair, limit: number, kind: PairLine["kind"] | "declared") {
    const { high, low } = pair;
    for (const line of [high, low]) {
      if (line && !incomplete.has(line.root)) line.length = lengths.get(line.root);
    }
    const issue = checkPair(board, id, pair, limit);
    if (issue) errors.push(issue);
    if (!high || !low || high.root === low.root) return;

    // Screen external USB routing and explicitly declared high-speed buses.
    // A pour across the stack or on a different ground cannot bridge a slot.
    if (kind === "usb" || kind === "declared") {
      for (const [face, adjacent] of [["top", stack[1]], ["bottom", stack.at(-2)!]]) {
        const refs = planes.filter(c => c.layer === adjacent);
        if (!refs.length) continue;
        const sections = copper.filter(c => c.layer === face && c.centreline &&
          (c.root === high.root || c.root === low.root));
        if (!sections.length) continue;
        // The clearance void around the pair's own via or pin is its layer
        // change, which the guide leaves to manual review, not a split.
        const own = drills.filter(d => d.layers.includes(adjacent) && (d.root === high.root || d.root === low.root));
        const grounds = Map.groupBy(refs, c => c.root);
        if ([...grounds.values()].some(group => sections.every(s => covered(s.centreline!, group, own)))) continue;
        warnings.push({
          code: "ERC_RETURN_PATH_GAP", category: "differential-pair", severity: "warning",
          board, nets: [high.name, low.name], layer: adjacent,
          features: [...new Set(sections.map(s => s.id))],
          message: `${board}: ${id} on ${face} lacks continuous ground copper on ${adjacent} beneath the pair`,
          fix: "Route both members over one continuous reference or review the return path across the split.",
        });
      }
    }

    // A USB data connector needs a return at that connector. Ground elsewhere
    // on the PCB is insufficient. Do not require it on isolated Ethernet pairs.
    if (kind !== "usb") return;
    for (const [cid, pins] of g.compPortNodes) {
      const sc = g.compById.get(cid);
      if (!sc || !["simple_connector", "simple_pin_header"].includes(sc.ftype)) continue;
      if (!pins.some(p => p.root === high.root) || !pins.some(p => p.root === low.root)) continue;
      if (pins.some(p => g.nodeNets.get(p.root)?.some(n => classifyNet(n, opts.netVoltages?.[n])?.role === "ground"))) continue;
      warnings.push({
        code: "ERC_DIFF_PAIR_MISSING_REFERENCE", category: "differential-pair", severity: "warning",
        board, connector: sc.name, nets: [high.name, low.name],
        message: `${board}: ${sc.name} carries ${high.name}/${low.name} without a ground reference`,
        fix: "Connect the USB ground contact to the bus reference.",
      });
    }
  }

  const traces = new Map(byType(cj, "source_trace").map(t => [t.source_trace_id, t]));
  function member(traceId: string): Member | undefined {
    const node = g.traceNodes.get(traceId);
    if (!node) return;
    const root = g.uf.find(node);
    checked.add(root);
    return { root, name: g.nodeNets.get(root)?.[0] ?? traces.get(traceId)?.name ?? traceId };
  }
  for (const bus of declared) {
    const high = member(bus.differential_pair.positive_source_trace_id);
    const low = member(bus.differential_pair.negative_source_trace_id);
    const kind = pairLine(high?.name ?? "")?.kind ?? "declared";
    check(bus.name ?? bus.source_bus_id, { high, low }, bus.max_length_skew ?? opts.maxPairSkewMm ?? 1.27, kind);
  }
  for (const pair of detected.values()) {
    if (checked.has(pair.high?.root ?? "") || checked.has(pair.low?.root ?? "")) continue;
    // TI SPRAAR7 (USB2) and SNLA387 (10/100 MDI) both give 50 mil.
    // For lower speed field buses use a 100 mil PCB screening budget.
    const fallback = pair.kind === "usb" || pair.kind === "eth" ? 1.27 : 2.54;
    check(pair.id, pair, opts.maxPairSkewMm ?? fallback, pair.kind);
  }
}

// Classify every interval between exact boundary crossings. Endpoint checks
// miss inner rings, sampling misses narrow splits, and pours can overlap.
function covered(line: Segment, pours: Copper[], own: Drill[]): boolean {
  const polygons = pours.map(p => p.core as Polygon);
  // Circuit JSON lists a pour's perimeter first, then its voids.
  const antipads = polygons.flatMap(p => [...p.faces].slice(1).map(f => new Polygon(f.shapes)))
    .filter(v => own.some(d => v.contains(d.core.vertices[0])));
  const cuts = [0, line.length, ...polygons.flatMap(p => line.intersect(p).map(q => line.start.distanceTo(q)[0]))];
  cuts.sort((a, b) => a - b);
  for (let i = 1; i < cuts.length; i++) {
    if (cuts[i] === cuts[i - 1]) continue;
    const mid = line.pointAtLength((cuts[i - 1] + cuts[i]) / 2);
    if (mid && !polygons.some(p => p.contains(mid)) && !antipads.some(v => v.contains(mid))) return false;
  }
  return true;
}
