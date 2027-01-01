import { Point, Polygon } from "@flatten-js/core";
import { byType, type CircuitJson } from "../bridge/types.ts";
import { r6 } from "../geom.ts";
import type { ConnectivityGraph } from "./board.ts";
import { copperGap, type Copper } from "./copper.ts";
import type { Drill } from "./dfm.ts";
import { EXPOSED_PAD } from "./nets.ts";
import { validateThermal } from "./thermal.ts";
import type { ErcDiagnostic, ErcOptions } from "./types.ts";

// Circuit JSON lists the perimeter first, then voids. In imported pours
// their winding need not be opposite, so subtract each void explicitly.
function pouredArea(poly: Polygon) {
  const [outer, ...holes] = [...poly.faces];
  return outer.area() - holes.reduce((sum, hole) => sum + hole.area(), 0);
}

const exposed = new RegExp(`^${EXPOSED_PAD.source}$`, "i");

export function checkExposedPads(
  cj: CircuitJson, g: ConnectivityGraph, copper: Copper[], drills: Drill[], board: string, opts: ErcOptions,
  errors: ErcDiagnostic[], warnings: ErcDiagnostic[],
) {
  if (opts.exposedPads !== undefined) validateThermal({ exposedPads: opts.exposedPads });
  const pending = new Map(Object.entries(opts.exposedPads ?? {}));
  const parts = new Map(byType(cj, "pcb_component").map(p => [p.pcb_component_id, p]));
  const pins = new Map(byType(cj, "source_port").map(p => [p.source_port_id, p]));
  const ports = new Map(byType(cj, "pcb_port").map(p => [p.pcb_port_id, p.source_port_id]));
  const lands = new Map(copper.map(c => [c.id, c]));
  const routed = copper.some(c => c.traceWidthMm || c.pour);

  for (const [id, pads] of Map.groupBy(byType(cj, "pcb_smtpad"), p => p.pcb_component_id)) {
    const part = parts.get(id);
    const sc = g.compById.get(part?.source_component_id);
    if (!sc) continue;
    const name = sc.name ?? sc.source_component_id;
    const requirement = opts.exposedPads?.[name];
    const footprint = String(sc.footprint ?? "");
    for (const pad of pads) {
      const land = lands.get(pad.pcb_smtpad_id);
      if (!land) continue;
      const pin = pins.get(pad.source_port_id ?? ports.get(pad.pcb_port_id));
      const labels = [pin?.name, ...(pin?.port_hints ?? []), ...(pad.port_hints ?? [])];
      if (pin?.pin_number != null) labels.push(String(pin.pin_number), `pin${pin.pin_number}`);
      const target = requirement && labels.includes(requirement.pin) ? requirement : undefined;
      // QFN/DFN slugs cover the package centre. A DPAK's tab is its
      // unique largest land and may be the drain or output, never assume GND.
      const centre = part?.center && /^(?:[VTW]?QFN|DFN)/i.test(footprint) &&
        copperGap(land, { core: new Point(part.center.x, part.center.y), radius: 0 }, 0) === 0;
      const tab = /^(?:D2?PAK|TO-?25[23])/i.test(footprint) && pads.length > 1 &&
        pads.every(p => p === pad || pad.width * pad.height > p.width * p.height);
      if (!centre && !tab && !labels.some(l => exposed.test(l)) && !target) continue;
      if (target) pending.delete(name);
      const nets = g.nodeNets.get(land.root) ?? [];
      const info = { category: "thermal-pad" as const, board, component: name, features: [land.id], layer: land.layer, nets };
      const same = copper.filter(c => c.root === land.root && c.id !== land.id);
      const pours = same.filter(c => c.pour && c.core instanceof Polygon);
      const connected = new Set(pours.filter(p => p.layer === land.layer && copperGap(p, land, 0) === 0));
      const barrels = new Set<string>();
      let traced = same.some(c => c.traceWidthMm && c.layer === land.layer && copperGap(c, land, 0) === 0);
      for (const via of drills) {
        if (!via.via || via.root !== land.root || !via.layers.includes(land.layer) || !via.land ||
            copperGap(land, via.land, 0) !== 0) continue;
        // A QFN slug enclosed by its pins often escapes through a via in the pad.
        traced ||= same.some(c => c.traceWidthMm && c.layer !== land.layer && via.layers.includes(c.layer) &&
          copperGap(via.land!, c, 0) === 0);
        for (const p of pours) {
          if (p.layer === land.layer || !via.layers.includes(p.layer) || copperGap(via.land, p, 0) !== 0) continue;
          connected.add(p);
          barrels.add(JSON.stringify(via.core.vertices[0]));
        }
      }
      const assigned = target ? nets.includes(target.net) : nets.length > 0 ||
        g.nodePorts.get(land.root)?.some(p => p.source_component_id !== sc.source_component_id);
      if (!assigned || ((routed || target) && !connected.size && !traced)) {
        errors.push({ ...info, code: "ERC_THERMAL_PAD_OPEN", severity: "error",
          message: `${board}: ${name} exposed pad ${land.id} lacks a connection to ${target?.net ?? "its net"}`,
          fix: "Check the tab assignment in the datasheet and connect the land to that net with copper." });
        continue;
      }
      const powerW = target?.powerW ?? sc.power_dissipation_w;
      if (!(powerW > 0)) continue;
      const viaCount = barrels.size;
      const copperAreaMm2 = Math.max(0, ...[...connected].map(p => pouredArea(p.core as Polygon)));
      const insufficient = target ? viaCount < (target.minVias ?? 0) || copperAreaMm2 < (target.minPourMm2 ?? 0) : !connected.size;
      if (!insufficient) continue;
      const need = target ? ` (requires ${target.minVias ?? 0} vias and ${target.minPourMm2 ?? 0} mm²)` : "";
      (target ? errors : warnings).push({ ...info, code: "ERC_THERMAL_PAD_COOLING", severity: target ? "error" : "warning",
        powerW, viaCount, copperAreaMm2: r6(copperAreaMm2),
        message: `${board}: ${name} at ${powerW} W has ${viaCount} thermal vias and ${r6(copperAreaMm2)} mm² of directly connected pour${need}`,
        fix: "Review the thermal layout at this dissipation. Connect the exposed land to a larger pour or add thermal vias to a plane." });
    }
  }
  for (const [name, target] of pending) errors.push({
    code: "ERC_THERMAL_PAD_MISSING", category: "thermal-pad", severity: "error", board, component: name,
    message: `${board}: no exposed land found for ${name}.${target.pin}`,
    fix: "Check the footprint, pin mapping and exposedPads contract." });
}
