import { Point, Polygon } from "@flatten-js/core";
import { byType, type CircuitJson, type El } from "../bridge/types.ts";
import { r6 } from "../geom.ts";
import { UnionFind, type ConnectivityGraph } from "./board.ts";
import { netBranches, nodeOf, unknownPins, type Branch } from "./branch-current.ts";
import { copperGap, layerStack, type Copper } from "./copper.ts";
import { classifyNet } from "./nets.ts";
import { pourNeck } from "./pour.ts";
import { copperStackup, defaults, ipc2152, ipc2152Area, ipc2152Rise, validateThermal } from "./thermal.ts";
import type { CopperMetric, ErcDiagnostic, ErcOptions, TraceLocation, TraceMetrics } from "./types.ts";

interface Via {
  id: string;
  layers: string[];
  core: Point;
  radius: number;
  area: number;
}

// Circuit JSON can describe a hole both inline and as a pcb_via. Keep the
// finished bore, not the land diameter, and count a physical barrel once.
function barrels(elements: El[], plating: number, shapes: Copper[], cj: CircuitJson) {
  const holes = new Map<string, Via>();
  const vias = new Map<string, Via>();
  const missing = new Set<string>();
  function add(p: El, id: string, from: string, to: string) {
    const plated = p.type === "pcb_plated_hole";
    // For a slot, credit only the inscribed round bore. No solder or lead credit.
    const d = p.hole_diameter ?? p.via_hole_diameter ?? Math.min(p.hole_width, p.hole_height);
    const layers = [from, to].sort();
    const key = JSON.stringify([p.x, p.y, layers]);
    if (!from || !to || from === to || ![p.x, p.y, d].every(Number.isFinite) || d <= 0) {
      missing.add(key);
      return;
    }
    (plated ? holes : vias).set(key, {
      id, layers, core: new Point(p.x, p.y), radius: (p.outer_diameter ?? p.via_diameter ?? d) / 2,
      area: Math.PI * plating * (d + plating),
    });
  }
  for (const t of elements) {
    if (t.type === "pcb_plated_hole") {
      const id = t.pcb_plated_hole_id ?? `pcb_plated_hole-${cj.indexOf(t)}`;
      // A connector land with a route on just one face is not a layer
      // transition. Count contacts with actual wires and pours on this net.
      const contacts = shapes.filter(land => land.id === id && shapes.some(c =>
        (c.traceWidthMm || c.pour) && c.layer === land.layer && copperGap(land, c, 0) === 0));
      if (contacts.length >= 2) add(t, id, contacts[0].layer, contacts.at(-1)!.layer);
    } else if (t.type === "pcb_via") {
      add(t, t.pcb_via_id ?? `via at ${t.x},${t.y}`, t.from_layer ?? t.layers?.[0], t.to_layer ?? t.layers?.at(-1));
    } else {
      const points: El[] = t.route ?? [];
      for (const [i, p] of points.entries()) {
        if (p.route_type === "via") add(p, `${t.pcb_trace_id ?? t.source_trace_id}[${i}]`,
          p.from_layer ?? points[i - 1]?.layer, p.to_layer ?? points[i + 1]?.layer);
      }
    }
  }
  // Never pool component pins with stitching vias. A load can enter at the pin itself.
  for (const key of holes.keys()) vias.delete(key);
  return { vias: [...vias.values()], holes: [...holes.values()], incomplete: [...missing].some(key => !vias.has(key) && !holes.has(key)) };
}

// A down-and-back route has two series bottlenecks. Only combine barrels
// between the same two connected regions of planar copper, on both faces.
function parallelGroups(vias: Via[], copper: Copper[]) {
  if (vias.length < 2) return vias.map(v => [v]);
  const islands = new UnionFind();
  const faces = vias.map(v => v.layers.map(layer => ({ core: v.core, radius: v.radius, layer })));
  const sweep = [...faces.flat(), ...copper].map((f, i) => ({
    f, id: String(i), left: f.core.box.xmin - f.radius, right: f.core.box.xmax + f.radius,
  }))
    .sort((a, b) => a.left - b.left);
  for (const [i, a] of sweep.entries()) {
    for (let j = i + 1; j < sweep.length && sweep[j].left <= a.right; j++) {
      const b = sweep[j];
      if (a.f.layer === b.f.layer && copperGap(a.f, b.f, 0) === 0) islands.union(a.id, b.id);
    }
  }
  return Map.groupBy(vias, (_, i) => [2 * i, 2 * i + 1].map(id => islands.find(String(id))).join("/")).values();
}

/**
 * Split a group of parallel barrels into those that really share its current. Two vias share when,
 * on each face, one piece of copper touches both lands and the two faces' copper between them is
 * no more resistance than one barrel: a via 100 mm along a trace from another carries almost
 * nothing, and pooling its barrel would rate the near one at twice its copper. Resistances are
 * in units of resistivity (mm⁻¹): a wire is D/(w·t), a pour or pad the greater of a plane's
 * spreading (ln(D/r)/π)/t and D/(W·t), W its area over half its perimeter.
 */
function sharing(group: Via[], shapes: Copper[], foil: (layer: string) => number, barrelMm: (v: Via) => number): Via[][] {
  if (group.length < 2) return [group];
  const lands = group.map(v => ({ core: v.core, radius: v.radius }));
  const touching = group.map((_, i) => new Map(group[i].layers.map(layer => [layer,
    shapes.filter(c => c.layer === layer && copperGap(lands[i], c, 0) === 0)])));
  const width = (c: Copper) => {
    if (c.traceWidthMm) return c.traceWidthMm;
    const core = c.core;
    if (core instanceof Polygon) return 2 * Math.abs(core.area()) / Math.max(1e-9, [...core.edges].reduce((sum, e) => sum + (e as { length: number }).length, 0));
    return 2 * c.radius;
  };
  const along = (c: Copper, i: number, j: number, t: number) => {
    const d = group[i].core.distanceTo(group[j].core)[0];
    const plane = c.traceWidthMm ? 0 : Math.log(Math.max(1, d / Math.min(group[i].radius, group[j].radius))) / Math.PI;
    return Math.max(plane, d / width(c)) / t;
  };
  const near = group.map(() => new Array<boolean>(group.length).fill(false));
  for (let i = 0; i < group.length; i++) {
    for (let j = i + 1; j < group.length; j++) {
      let r = 0;
      for (const layer of group[i].layers) {
        const both = touching[i].get(layer)!.filter(c => touching[j].get(layer)?.includes(c));
        r += both.length ? Math.min(...both.map(c => along(c, i, j, foil(layer)))) : Infinity;
      }
      near[i][j] = near[j][i] = r <= Math.min(barrelMm(group[i]), barrelMm(group[j]));
    }
  }
  // Every two vias pooled share, not only neighbours: five along a trace, each a barrel's
  // resistance short of the next, are not one cluster, since the end ones are four barrels apart.
  // A via joins the first cluster it shares with every member of, else starts its own.
  const clusters: number[][] = [];
  for (let i = 0; i < group.length; i++) {
    const home = clusters.find(c => c.every(k => near[i][k]));
    if (home) home.push(i); else clusters.push([i]);
  }
  return clusters.map(c => c.map(i => group[i]));
}

export function checkBoardCurrent(
  cj: CircuitJson, g: ConnectivityGraph, board: string, opts: ErcOptions,
  errors: ErcDiagnostic[], warnings: ErcDiagnostic[], allCopper: Copper[], roots: Map<El, string>,
  /** What each wire and via carries, by its node or id, where it was solved (simulate); else a bound from the budgets. */
  solvedA?: Map<string, number>,
) {
  const pcb = byType(cj, "pcb_board")[0];
  const { foilMm, wallMm, weightOz, outerFoil } = copperStackup(cj, opts.copperWeightOz);
  // Outer and inner copper are ordered apart (a fab's "1 oz outer" leaves its 0.5 oz inner foil).
  const innerOz = opts.innerCopperWeightOz ?? pcb?.inner_copper_weight_oz;
  const isInner = (layer: string) => /^inner\d+$/.test(layer);
  const innerFoil = [...foilMm.keys()].some(isInner);
  // Preserve the distinction between a specified weight, layer-specific foil and an assumption.
  const copper = {
    copperWeightOz: weightOz ?? (foilMm.size ? null : defaults.copperWeightOz),
    copperWeightSource: opts.copperWeightOz !== undefined ? "board contract thermal.copperWeightOz"
      : pcb?.copper_weight_oz != null ? "pcb_board.copper_weight_oz"
      : pcb?.copper_oz != null ? "pcb_board.copper_oz"
      : foilMm.size ? "pcb_stackup.layers" : "ERC default",
    ...(layerStack(cj).length > 2 ? {
      innerCopperWeightOz: innerOz ?? (innerFoil ? null : defaults.innerCopperWeightOz),
      innerCopperWeightSource: opts.innerCopperWeightOz !== undefined ? "board contract thermal.innerCopperWeightOz"
        : pcb?.inner_copper_weight_oz != null ? "pcb_board.inner_copper_weight_oz"
        : innerFoil ? "pcb_stackup.layers" : "ERC default",
    } : {}),
  };
  const settings = {
    copperWeightOz: weightOz ?? defaults.copperWeightOz,
    innerCopperWeightOz: innerOz ?? defaults.innerCopperWeightOz,
    viaPlatingUm: opts.viaPlatingUm ?? pcb?.via_plating_um
      ?? (Number.isFinite(wallMm) && wallMm > 0 ? r6(wallMm * 1000) : defaults.viaPlatingUm),
    warnTempRiseC: opts.warnTempRiseC ?? pcb?.warn_temp_rise_c ?? defaults.warnTempRiseC,
    maxTempRiseC: opts.maxTempRiseC ?? pcb?.max_temp_rise_c ?? defaults.maxTempRiseC,
    netCurrentsA: opts.netCurrentsA ?? {},
    pinCurrentsA: opts.pinCurrentsA ?? {},
  };
  validateThermal(settings);
  const { copperWeightOz, viaPlatingUm, warnTempRiseC, maxTempRiseC, pinCurrentsA } = settings;
  for (const key of unknownPins(g, pinCurrentsA)) warnings.push({
    code: "ERC_PIN_CURRENT_UNKNOWN", category: "ampacity", severity: "warning", board, pins: [key],
    message: `${board}: thermal.pinCurrentsA names ${key}, which is no part or pin of this board, so it limits no branch.`,
    fix: "Name a part (J3) or one of its pins (J3.pin3, J3.3 or its label, J3.GND).",
  });
  const foilOn = (layer: string) => isInner(layer)
    ? (innerOz !== undefined ? innerOz * 0.035 : foilMm.get(layer) ?? defaults.innerCopperWeightOz * 0.035)
    : outerFoil(layer);
  const foilLabel = (layer: string) => isInner(layer)
    ? (innerOz === undefined && foilMm.has(layer) ? `${r6(foilMm.get(layer)! * 1000)} µm` : `${innerOz ?? defaults.innerCopperWeightOz} oz`)
    : (weightOz === undefined && foilMm.has(layer) ? `${r6(foilMm.get(layer)! * 1000)} µm` : `${copperWeightOz} oz`);
  const budgets = new Map<string, number>();
  if (pcb?.net_currents_a !== undefined) validateThermal({ netCurrentsA: pcb.net_currents_a });
  for (const map of [pcb?.net_currents_a ?? {}, settings.netCurrentsA]) {
    for (const [name, amps] of Object.entries<number>(map)) budgets.set(name.replace(/^net\./i, ""), amps);
  }
  const loads = new Map<string, number>();
  const rails = new Set<string>();
  const netNames = new Set<string>();
  for (const net of g.netById.values()) {
    const name = typeof net.name === "string" ? net.name : net.source_net_id;
    const root = g.uf.find(`n:${net.source_net_id}`);
    netNames.add(name.replace(/^net\./i, ""));
    const amps = budgets.get(name.replace(/^net\./i, "")) ?? net.continuous_current_a ?? net.current_a;
    if (amps === undefined) {
      const role = classifyNet(name, opts.netVoltages?.[name])?.role;
      if (net.is_power || net.is_ground || role === "power" || role === "ground") rails.add(root);
      continue;
    }
    if (!Number.isFinite(amps) || amps < 0) throw new Error(`${name} needs a finite nonnegative continuous current`);
    if (amps > (loads.get(root) ?? 0)) loads.set(root, amps);
  }
  // A budget that names no net held no copper to anything. Beside one that matched it passed
  // unseen: "V42" for V24 let a 10 A rail through on 0.3 mm copper, its currents marked checked.
  const matched = [...budgets.keys()].filter(name => netNames.has(name)).sort();
  const unmatched = [...budgets.keys()].filter(name => !netNames.has(name)).sort();
  for (const name of unmatched) {
    const near = nearest(name, netNames);
    errors.push({
      code: "ERC_NET_CURRENT_UNKNOWN", category: "ampacity", severity: "error", board, nets: [name], currentA: budgets.get(name),
      message: `${board}: thermal.netCurrentsA gives ${name} ${budgets.get(name)} A, but this board has no net of that name, so no copper is held to it. `
        + `${matched.length ? `Its other budgets name nets (${matched.join(", ")}). ` : ""}This board's nets: ${firstFew([...netNames].sort(), 12) || "none"}.`,
      fix: `${near ? `Name the net as the board does (${near}?)` : "Name one of the board's nets"}, or take the entry out.`,
    });
  }
  // Every declared budget, by whether it names a net: currents are checked only when all of them do.
  const netCurrents = budgets.size ? { netCurrents: { matched, unmatched } } : {};
  const traceMetrics: TraceMetrics[] = [];
  const copperMetrics: CopperMetric[] = [];
  const xy = (p: { x: number; y: number }): [number, number] => [r6(p.x), r6(p.y)];
  const location = (c: Copper): TraceLocation => ({
    trace: c.id, segment: c.segment!, layer: c.layer, from: xy(c.centreline!.start), to: xy(c.centreline!.end),
    widthMm: r6(c.traceWidthMm!), copperWeightOz: r6(foilOn(c.layer) / 0.035),
  });
  const unrated = new Map<string, Copper>();
  for (const c of allCopper) {
    if (!c.insidePad && c.centreline && c.traceWidthMm && rails.has(c.root) && !loads.has(c.root)
        && c.traceWidthMm < (unrated.get(c.root)?.traceWidthMm ?? Infinity)) unrated.set(c.root, c);
  }
  const unratedRails = [...unrated].map(([root, c]) => ({ board, nets: g.nodeNets.get(root) ?? [root], narrowest: location(c) }));
  if (!loads.size) return { traceMetrics, copperMetrics, unratedRails, current: { copper, currentsChecked: false, ...netCurrents } };

  const copperByRoot = Map.groupBy(allCopper, c => c.root);
  // Pads by the pin they belong to (J2.pin1), for saying what a wire runs between.
  const sourcePorts = new Map(byType(cj, "source_port").map(sp => [sp.source_port_id, sp]));
  const ports = new Map(byType(cj, "pcb_port").map(p => [p.pcb_port_id, sourcePorts.get(p.source_port_id)]));
  const padNames = new Map<string, string>();
  for (const p of cj) {
    if (p.type !== "pcb_smtpad" && p.type !== "pcb_plated_hole") continue;
    const port = ports.get(p.pcb_port_id);
    const part = port && g.compById.get(port.source_component_id)?.name;
    if (part && p[`${p.type}_id`]) padNames.set(p[`${p.type}_id`], `${part}.${port.name ?? `pin${port.pin_number}`}`);
  }
  const padClearance = Number.isFinite(pcb?.min_trace_to_pad_edge_clearance) ? pcb.min_trace_to_pad_edge_clearance : 0.1;
  /** The other nets' pads a wire of this width would not clear on both of its sides, and the copper width that does fit. */
  function squeezed(c: Copper, width: number): { pads: string[]; fitsMm: number } | undefined {
    const line = c.centreline!, reach = width / 2 + padClearance;
    const nearest = new Map<number, { name: string; gap: number }>();
    for (const o of allCopper) {
      if (o.layer !== c.layer || o.root === c.root || o.traceWidthMm || o.pour || !padNames.has(o.id)) continue;
      const gap = copperGap({ core: line, radius: 0 }, o, reach);
      if (!(gap < reach)) continue;
      const at = o.core.box.center;
      const side = Math.sign((line.end.x - line.start.x) * (at.y - line.start.y) - (line.end.y - line.start.y) * (at.x - line.start.x));
      if (side && gap < (nearest.get(side)?.gap ?? Infinity)) nearest.set(side, { name: padNames.get(o.id)!, gap });
    }
    const a = nearest.get(1), b = nearest.get(-1);
    if (a && b) return { pads: [a.name, b.name].sort(), fitsMm: Math.max(0, Math.floor((a.gap + b.gap - 2 * padClearance) * 1000) / 1000) };
  }
  const elements = Map.groupBy(roots.keys(), el => roots.get(el)!);
  for (const [root, currentA] of loads) {
    const nets = g.nodeNets.get(root) ?? [root];
    const shapes = copperByRoot.get(root) ?? [];
    // One wire per routed segment (a tapered one counts once, at its narrow end).
    const wires = shapes.filter(c => !c.insidePad && c.traceWidthMm && c.centreline);
    // Compute the graph once, including when its pins cannot all be located.
    let branches: ReturnType<typeof netBranches> | undefined;
    const branch = (nodes: string[]) => {
      if (branches === undefined) branches = netBranches(cj, g, root, shapes, currentA, pinCurrentsA);
      return branches?.through(nodes);
    };
    /** What these nodes carry: the net's budget, or less where its pins declare what they draw. */
    const loadOn = (nodes: string[]) => {
      const b = branch(nodes);
      return { b, load: b && branches!.declared ? Math.min(currentA, b.amps) : currentA };
    };

    const coefficient = (layer: string) => /^inner\d+$/.test(layer) ? 0.024 : 0.048;
    const factorOf = (area: number, layer: string) => coefficient(layer) * (area / 0.0254 ** 2) ** 0.725;
    // Supplement IPC-2221 only when IPC-2152 raises the severity. Compare
    // unrounded areas at both limits, including for the search and sharing cutoffs.
    const needsReport = (status: CopperMetric["status"], load: number, factor: number) =>
      (status === "error" && load <= factor * maxTempRiseC ** 0.44)
      || (status === "warning" && load <= factor * warnTempRiseC ** 0.44);
    const chartArea = pcb ? ipc2152Area(currentA, Math.max(2, Math.min(100, warnTempRiseC))) : 0;
    function screen(area: number, layer: string, features: string[], width: number | undefined,
      kind: "trace" | CopperMetric["kind"], loadA = currentA,
      more: { message?: string; fix?: string; fields?: Partial<ErcDiagnostic> } = {}) {
      const factor = factorOf(area, layer);
      const target = factor * warnTempRiseC ** 0.44;
      let requiredArea = area * (loadA / target) ** (1 / 0.725);
      // Wires already have individual estimates. Keep non-wire measurements
      // separate so a hole never gets a fictitious width or trace endpoints.
      let chart: ReturnType<typeof ipc2152Rise> | undefined;
      if (pcb && kind !== "trace") {
        const estimate = ipc2152Rise(loadA, area, warnTempRiseC, maxTempRiseC);
        if (warnTempRiseC >= 2) requiredArea = Math.max(requiredArea, ipc2152Area(loadA, Math.min(100, warnTempRiseC)));
        copperMetrics.push({
          board, nets, netCurrentA: currentA, model: "IPC-2152 Fig 5-2 estimate", warnTempRiseC, maxTempRiseC,
          kind, features, layer, currentA: loadA, copperAreaMm2: r6(area),
          requiredAreaMm2: warnTempRiseC < 2 ? null : Math.ceil(requiredArea * 1e6) / 1e6, ...estimate,
        });
        if (needsReport(estimate.status, loadA, factor)) chart = estimate;
      }
      if (!chart && loadA <= target) return;
      const error = chart ? chart.status === "error" : loadA > factor * maxTempRiseC ** 0.44;
      const limitRiseC = error ? maxTempRiseC : warnTempRiseC;
      const ampacityA = chart ? undefined : r6(factor * limitRiseC ** 0.44);
      const temperatureRiseC = chart ? chart.temperatureRiseC ?? undefined : r6((loadA / factor) ** (1 / 0.44));
      const requiredWidthMm = more.fields?.requiredWidthMm ?? (width && Math.ceil(requiredArea / foilOn(layer) * 1000) / 1000);
      const barrel = kind === "plated_hole" ? "plated hole" : "via";
      const label = width ? `${r6(width)} mm ${kind} (${foilLabel(layer)})`
        : `${features.length} ${barrel}${features.length === 1 ? "" : "s"} (${viaPlatingUm} µm plating)`;
      const rating = chart ? `at ${loadA} A, IPC-2152 ΔT ${temperatureRiseC ?? chart.riseRange} °C exceeds ${limitRiseC} °C.`
        : `rated for ${ampacityA} A at ΔT ${limitRiseC} °C, below the ${loadA} A load.`;
      const fix = chart && warnTempRiseC < 2 ? "Check the required copper against the board's thermal model."
        : width ? `Widen to at least ${requiredWidthMm} mm for ΔT ${warnTempRiseC} °C.`
        : `Increase total barrel copper to at least ${Math.ceil(requiredArea * 1e6) / 1e6} mm² with larger or parallel vias for ΔT ${warnTempRiseC} °C.`;
      (error ? errors : warnings).push({
        code: `ERC_${kind.toUpperCase()}_${chart ? "IPC2152" : "AMPACITY"}`, category: "ampacity", severity: error ? "error" : "warning",
        board, nets, layer, features, currentA: loadA, ampacityA, temperatureRiseC, limitRiseC, copperAreaMm2: r6(area),
        ...(width ? { traceWidthMm: r6(width), requiredWidthMm } : { viaCount: features.length }),
        ...(loadA < currentA ? { netCurrentA: currentA } : {}),
        ...more.fields,
        message: `${board}: ${nets.join("/")} on ${layer}, ${label} ${rating}${more.message ?? ""}`,
        fix: fix + (more.fix ?? ""),
      });
    }
    /** Said of copper rated at a branch's load, or charged the whole budget for want of a declaration. */
    const branchNote = (b: Branch | undefined, load: number) => {
      const some = (pins: string[]) => pins.length > 4 ? `${pins.slice(0, 4).join(", ")} and ${pins.length - 4} more` : pins.join(", ");
      if (b && load < currentA) return ` ${nets.join("/")} carries ${currentA} A, but no more than ${load} A reaches the pins past this branch (${some(b.pins)}).`;
      if (b?.undeclared && b.pins.length <= 6) return ` It is charged the net's whole ${currentA} A: if ${some(b.pins)} draw${b.pins.length === 1 ? "s" : ""} less, say so in thermal.pinCurrentsA.`;
      return "";
    };

    // Every wire over its rating, by layer. One diagnostic a layer, headed by the worst (the hottest;
    // the narrowest where each carries the net's whole budget), naming where each wire runs.
    const hot = new Map<string, { c: Copper; load: number; b?: Branch; rise: number; need: number }[]>();
    const metrics: TraceMetrics["segments"] = [];
    const additional: TraceMetrics["segments"] = [];
    const declared = Object.keys(pinCurrentsA).length > 0;
    let narrowest = 0;
    for (const [i, c] of wires.entries()) {
      const width = c.traceWidthMm!, foil = foilOn(c.layer);
      const factor = factorOf(width * foil, c.layer);
      // No graph walk for passing wires without pin declarations. For an
      // overloaded wire we also want the names of any undeclared loads.
      const solved = solvedA?.get(nodeOf(c));
      const { b, load } = solved !== undefined ? { b: undefined, load: Number(solved.toPrecision(4)) } : declared || currentA > factor * warnTempRiseC ** 0.44
        ? loadOn([nodeOf(c)]) : { b: undefined, load: currentA };
      if (width < wires[narrowest].traceWidthMm!) narrowest = i;
      const estimate = ipc2152(load, width, foil, warnTempRiseC, maxTempRiseC);
      const legacyWidth = Math.ceil(width * (load / (factor * warnTempRiseC ** 0.44)) ** (1 / 0.725) * 1000) / 1000;
      const metric: TraceMetrics["segments"][number] = {
        ...location(c), currentA: load, loadBasis: solved !== undefined ? "solved" : load < currentA ? "branch upper bound" : "net budget",
        currentDensityAperMm2: r6(load / (width * foil)), ...estimate,
        requiredWidthMm: estimate.requiredWidthMm === null ? null : Math.max(legacyWidth, estimate.requiredWidthMm),
      };
      metrics.push(metric);
      if (pcb && needsReport(metric.status, load, factor)) {
        additional.push(metric);
        continue;
      }
      if (load <= factor * warnTempRiseC ** 0.44) continue;
      const list = hot.get(c.layer) ?? [];
      list.push({ c, load, b, need: pcb ? metric.requiredWidthMm ?? legacyWidth : legacyWidth, rise: (load / factor) ** (1 / 0.44) });
      hot.set(c.layer, list);
    }
    if (metrics.length) traceMetrics.push({ board, nets, netCurrentA: currentA, model: "IPC-2152 Fig 5-2 estimate",
      warnTempRiseC, maxTempRiseC, narrowest, segments: metrics });
    for (const [layer, list] of hot) {
      list.sort((u, v) => v.rise - u.rise);
      const worst = list[0];
      // An error lists the wires that are errors; a warning, every wire over the lower rise.
      const listed = worst.rise > maxTempRiseC ? list.filter(w => w.rise > maxTempRiseC) : list;
      const segments = listed.map(w => ({
        trace: w.c.id, from: xy(w.c.centreline!.start), to: xy(w.c.centreline!.end), widthMm: r6(w.c.traceWidthMm!), currentA: w.load,
      }));
      const same = (seg: typeof segments[number]) => seg.widthMm === segments[0].widthMm && seg.currentA === segments[0].currentA;
      // Said as runs: wires of one trace that follow on, alike in width and load, are one path.
      const runs: (typeof segments)[] = [];
      for (const seg of segments) {
        const run = runs.at(-1), last = run?.at(-1);
        if (last && last.trace === seg.trace && last.widthMm === seg.widthMm && last.currentA === seg.currentA && last.to[0] === seg.from[0] && last.to[1] === seg.from[1]) run!.push(seg);
        else runs.push([seg]);
      }
      const mm = (p: [number, number]) => `(${Math.round(p[0] * 1000) / 1000}, ${Math.round(p[1] * 1000) / 1000})`;
      const at = (run: typeof segments) => `${[run[0].from, ...run.map(seg => seg.to)].map(mm).join(" → ")}${same(run[0]) ? "" : ` [${run[0].widthMm} mm, ${run[0].currentA} A]`}`;
      const where = ` Too narrow from ${runs.slice(0, 6).map(at).join("; ")}${runs.length > 6 ? `; and ${runs.length - 6} more runs (segments lists every one)` : ""}, in mm.`;
      // Where the widened wire would not clear the pads on both its sides, widening is no fix.
      const need = worst.need;
      const neck = listed.filter(w => w.c.traceWidthMm === worst.c.traceWidthMm && w.load === worst.load).map(w => squeezed(w.c, need)).find(n => n && n.fitsMm < need);
      const pour = neck ? ` That does not fit between ${neck.pads.join(" and ")} (room for ${neck.fitsMm} mm): give the net a copper pour, which fills round the pads (<copperpour connectsTo="net.${nets[0]}" layer="${layer}" />), or route it clear of them.` : "";
      // features: the traces rated in the headline; segments has every wire, wider ones too.
      const headline = [...new Set(segments.filter(same).map(seg => seg.trace))];
      screen(worst.c.traceWidthMm! * foilOn(layer), layer, headline, worst.c.traceWidthMm, "trace", worst.load, {
        message: where + branchNote(worst.b, worst.load), fix: pour, fields: { segments, requiredWidthMm: need, ...(neck ? { between: neck.pads } : {}) },
      });
    }
    // The board-level limit supplements the existing IPC-2221 diagnostics.
    // A loose collection of traces without a board gets the reference report only.
    for (const extra of Map.groupBy(additional, s => s.layer + "/" + s.status).values()) {
      extra.sort((a, b) => (b.temperatureRiseC ?? Infinity) - (a.temperatureRiseC ?? Infinity));
      const s = extra[0], error = s.status === "error";
      const limitRiseC = error ? maxTempRiseC : warnTempRiseC;
      (error ? errors : warnings).push({
        code: "ERC_TRACE_IPC2152", category: "ampacity", severity: error ? "error" : "warning", board, nets, layer: s.layer, segments: extra,
        features: [...new Set(extra.map(t => t.trace))], traceWidthMm: s.widthMm, currentA: s.currentA,
        requiredWidthMm: s.requiredWidthMm ?? undefined, limitRiseC, temperatureRiseC: s.temperatureRiseC ?? undefined,
        message: `${board}: ${nets.join("/")} ${s.trace} on ${s.layer} from (${s.from}) to (${s.to}), ${s.widthMm} mm at ${s.currentA} A (${s.loadBasis}), IPC-2152 ΔT ${s.temperatureRiseC ?? s.riseRange} °C exceeds ${limitRiseC} °C.`,
        fix: s.requiredWidthMm ? `Widen to at least ${s.requiredWidthMm} mm for ΔT ${warnTempRiseC} °C.` : "Check the required width against the board's thermal model.",
      });
    }
    // Only search a plane for webs too narrow for this load. Like traces,
    // each web is screened at full net current, without plane cooling.
    for (const c of shapes) {
      if (!c.pour || !(c.core instanceof Polygon)) continue;
      const foil = foilOn(c.layer), k = coefficient(c.layer);
      const limit = (currentA / (k * warnTempRiseC ** 0.44)) ** (1 / 0.725) * 0.0254 ** 2 / foil;
      const neck = pourNeck(c.core, Math.max(limit, chartArea / foil));
      if (neck) {
        const at = xy(neck.at);
        screen(neck.width * foil, c.layer, [c.id], neck.width, "pour", currentA, {
          message: ` Narrowest web at (${at.join(", ")}) mm.`, fields: { at },
        });
      }
    }
    for (const s of byType(cj, "pcb_thermal_spoke")) {
      const plane = byType(cj, "pcb_ground_plane").find(p => p.pcb_ground_plane_id === s.pcb_ground_plane_id);
      const net = plane?.source_net_id ?? s.source_net_id;
      if (!net || g.uf.find("n:" + net) !== root || !(s.spoke_count > 0 && s.spoke_thickness > 0)) continue;
      const layers = s.layer ? [s.layer] : byType(cj, "pcb_ground_plane_region")
        .filter(p => p.pcb_ground_plane_id === s.pcb_ground_plane_id).map(p => p.layer);
      const total = s.spoke_count * s.spoke_thickness;
      for (const layer of new Set<string>(layers)) screen(total * foilOn(layer), layer, [s.pcb_thermal_spoke_id], total, "spoke");
    }
    const { vias, holes, incomplete } = barrels(elements.get(root) ?? [], viaPlatingUm / 1000, shapes, cj);
    for (const hole of holes) screen(hole.area, hole.layers.join("–"), [hole.id], undefined, "plated_hole");
    if (incomplete || (!vias.length && !holes.length && !wires.length)) warnings.push({
      code: "ERC_COPPER_UNCHECKED", category: "ampacity", severity: "warning", board, nets, currentA,
      message: `${board}: cannot check ${nets.join("/")} at ${currentA} A without ${incomplete ? "complete barrel dimensions and layers" : "routed copper"}.`,
      fix: "Provide routed Circuit JSON with trace widths, via layers and finished hole diameters.",
    });
    // A barrel's resistance over its own copper: the board's thickness across the layers it joins.
    const stack = layerStack(cj), thickness = Number.isFinite(pcb?.thickness) && pcb.thickness > 0 ? pcb.thickness : 1.6;
    const barrelMm = (v: Via) => {
      const [a, b] = v.layers.map(l => stack.indexOf(l));
      return thickness * (a >= 0 && b >= 0 && stack.length > 1 ? Math.abs(a - b) / (stack.length - 1) : 1) / v.area;
    };
    const clusters = [...parallelGroups(vias, shapes)].flatMap(group => {
      // One barrel alone carries the whole load: nothing to share.
      const alone = Math.min(...group.map(v => factorOf(v.area, v.layers.join("–")) * warnTempRiseC ** 0.44));
      return currentA <= alone && group.every(v => v.area >= chartArea) ? [group] : sharing(group, shapes, foilOn, barrelMm);
    });
    for (const group of clusters) {
      const area = group.reduce((sum, v) => sum + v.area, 0), layer = group[0].layers.join("–");
      // A barrel is its pcb_via's node; one written only in a trace's route has none, and is charged the budget.
      const known = group.every(v => shapes.some(c => c.id === v.id));
      const over = area < chartArea || currentA > factorOf(area, layer) * warnTempRiseC ** 0.44;
      const { b, load } = solvedA && group.every(v => solvedA.has(v.id))
        ? { b: undefined, load: Number(group.reduce((sum, v) => sum + solvedA.get(v.id)!, 0).toPrecision(4)) }
        : over && known ? loadOn(group.map(v => v.id)) : { b: undefined, load: currentA };
      screen(area, layer, group.map(v => v.id), undefined, "via", load, { message: branchNote(b, load) });
    }
  }
  return { traceMetrics, copperMetrics, unratedRails, current: { copper, currentsChecked: !unmatched.length && !warnings.some(w => w.code === "ERC_COPPER_UNCHECKED"), ...netCurrents } };
}

/** The first few of a list, and how many more there are. */
const firstFew = (names: string[], most: number) => names.slice(0, most).join(", ") + (names.length > most ? `, and ${names.length - most} more` : "");

/** The name nearest to a mistyped one, when one is near: the same letters in another order (V42, V24), or an edit or two away. */
function nearest(name: string, names: Iterable<string>): string | undefined {
  const letters = (x: string) => [...x.toLowerCase()].sort().join("");
  const edits = (a: string, b: string) => {
    let row = Array.from({ length: b.length + 1 }, (_, j) => j);
    for (let i = 1; i <= a.length; i++) {
      const next = [i];
      for (let j = 1; j <= b.length; j++) next[j] = Math.min(row[j] + 1, next[j - 1] + 1, row[j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
      row = next;
    }
    return row[b.length];
  };
  let best: string | undefined, least = Infinity;
  for (const other of names) {
    const d = letters(other) === letters(name) ? 0.5 : edits(name.toLowerCase(), other.toLowerCase());
    if (d < least) [best, least] = [other, d];
  }
  return least <= Math.max(2, name.length / 3) ? best : undefined;
}
