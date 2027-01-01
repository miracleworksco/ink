import { INSERTION, rayToOutline } from "../bridge/ports.ts";
import { boardOf, boardRect, byType, type CircuitJson, type El } from "../bridge/types.ts";
import { copperGap, padOrPour } from "./copper.ts";
import type { ErcDiagnostic, ErcOptions } from "./types.ts";

/** PCB component dimensions and insertion directions are already in board coordinates. */
export function checkConnectorKeepouts(
  cj: CircuitJson, sources: Map<string, El>, board: string, opts: ErcOptions, errors: ErcDiagnostic[],
) {
  if (byType(cj, "pcb_board").length !== 1) return;
  const b = boardOf(cj), outline = b.outline ?? boardRect(b);
  const parts = byType(cj, "pcb_component").filter(p => !p.do_not_place && !sources.get(p.source_component_id)?.do_not_place
    && Number.isFinite(p.center?.x) && Number.isFinite(p.center?.y) && p.width > 0 && p.height > 0);
  const name = (p: El): string => sources.get(p.source_component_id)?.name ?? p.pcb_component_id;
  for (const p of parts) {
    const connector = name(p), boot = opts.connectorKeepouts?.[connector];
    if (boot && ![boot.widthMm, boot.depthMm].every(n => Number.isFinite(n) && n > 0)) {
      throw new Error(`${connector}: plug width and depth must be positive lengths in mm`);
    }
    const direction = INSERTION[p.insertion_direction];
    if (direction?.[2]) continue; // upright header
    const mouth = p.cable_insertion_center;
    const { x, y } = p.center;
    const dx = direction?.[0] ?? (mouth?.x - x), dy = direction?.[1] ?? (mouth?.y - y);
    if (!Number.isFinite(dx) || !Number.isFinite(dy) || (!dx && !dy)) continue;

    // A footprint may offset the opening laterally. Its dominant axis faces out.
    const horizontal = Math.abs(dx) > Math.abs(dy);
    const sign = Math.sign(horizontal ? dx : dy);
    const along = (part: El) => sign * (horizontal ? part.center.x : part.center.y);
    const across = (part: El) => horizontal ? part.center.y : part.center.x;
    const depth = (part: El) => horizontal ? part.width : part.height;
    const width = (part: El) => horizontal ? part.height : part.width;
    const center = (horizontal ? mouth?.y : mouth?.x) ?? across(p);
    const reach = rayToOutline(outline, horizontal ? x : center, horizontal ? center : y, horizontal ? sign : 0, horizontal ? 0 : sign);
    if (!Number.isFinite(reach)) continue;
    const front = along(p) + depth(p) / 2;
    const edge = along(p) + reach;
    // Inferred insertion points also occur on internal parts. Only infer an
    // edge exit within one footprint depth, unless a plug is explicitly given.
    if (!boot && edge - front > depth(p)) continue;
    const exit = Math.max(edge, front + (boot?.depthMm ?? 0));
    if (exit <= front) continue;
    const half = (boot?.widthMm ?? width(p)) / 2;
    for (const other of parts) {
      if (p === other || (other.layer ?? "top") !== (p.layer ?? "top")) continue;
      if (along(other) + depth(other) / 2 <= front || along(other) - depth(other) / 2 >= exit) continue;
      if (Math.abs(across(other) - center) >= half + width(other) / 2) continue;
      const component = name(other);
      errors.push({
        code: "ERC_CONNECTOR_KEEPOUT", severity: "error", category: "connector-keepout",
        board, connector, component,
        message: `${board}: ${component} blocks the cable exit of ${connector} on the ${p.layer ?? "top"} side`,
        fix: `Move ${component} outside the ${2 * half} mm wide plug path in front of ${connector}.`,
      });
    }
  }
}

/** Check the actual filled copper, including holes in a plane, on each affected layer. */
export function pourKeepoutWarnings(cj: CircuitJson, board: string, keepouts: ErcOptions["keepouts"] = []): ErcDiagnostic[] {
  const pours = byType(cj, "pcb_copper_pour");
  if (!pours.length) return [];
  const warnings: ErcDiagnostic[] = [];
  const zones: El[] = [...keepouts, ...byType(cj, "pcb_keepout").filter(k => !keepouts.some(z => z.name === k.ink_feature_name))];
  const fills = pours.map(pour => ({ pour, fill: padOrPour(pour) }));
  const check = (zone: El, label: string, component?: string) => {
    const shape = padOrPour(zone);
    if (!shape) return;
    for (const { pour, fill } of fills) {
      if (zone.layers && !zone.layers.includes(pour.layer)) continue;
      if (!fill || copperGap(shape, fill, 0) > 0) continue;
      const net = byType(cj, "source_net").find(n => n.source_net_id === pour.source_net_id)?.name;
      warnings.push({
        code: component ? "ERC_ANTENNA_COPPER" : "ERC_POUR_KEEPOUT", category: "copper-keepout", severity: "warning",
        board, component, layer: pour.layer, nets: net ? [net] : undefined, features: pour.pcb_copper_pour_id ? [pour.pcb_copper_pour_id] : undefined,
        message: `${board}: ${net ?? "copper"} pour on ${pour.layer} overlaps ${label}.`,
        fix: "Trim the pour or add a cutout and check the routed copper again.",
      });
    }
  };
  for (const k of zones) check({ ...k, layers: k.layers ?? ["top"] }, `keepout ${k.name ?? k.ink_feature_name ?? k.pcb_keepout_id}`);
  const sources = new Map(byType(cj, "source_component").map(s => [s.source_component_id, s]));
  for (const part of byType(cj, "pcb_component")) {
    const src = sources.get(part.source_component_id);
    if (!src || part.do_not_place || src.do_not_place || !/^ESP32-C3-MINI-1(?:-|$)/i.test(src.manufacturer_part_number ?? "")) continue;
    // ESP32-C3-MINI-1 land pattern (C2838502). The antenna occupies local
    // y=5.6..11 mm, between the divider and the 13.2 mm wide outer silk.
    // The -1U uses an external antenna and must not match.
    const origin = part.footprint_origin ?? part.center;
    if (!origin) continue;
    const rotation = part.rotation ?? 0, angle = rotation * Math.PI / 180;
    check({ shape: "rect", width: 13.2, height: 5.4, rotation,
      x: origin.x - 8.3 * Math.sin(angle), y: origin.y + 8.3 * Math.cos(angle) },
      `${src.name}'s ${src.manufacturer_part_number} antenna area`, src.name);
  }
  return warnings;
}
