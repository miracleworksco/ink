// Electrical connections and voltage sources in tscircuit's Circuit JSON.

import { byType, type CircuitJson, type El } from "./bridge/types.ts";
import { parseValue } from "./value.ts";

/** A voltage given as a number, "5", "5V", "500mV" or "3V3". */
export function parseVolts(v: unknown): number | undefined {
  if (typeof v === "number") return Number.isFinite(v) ? v : undefined;
  return (typeof v === "string" ? parseValue(v, "V") : null) ?? undefined;
}

// tscircuit 0.0.3296 also marks plain DC supplies is_dc_source: false.
export const isAcVoltageSource = (e: El) => e.is_dc_source === false && Boolean(e.wave_shape || e.frequency || e.peak_to_peak_voltage || e.duty_cycle);

/** Number nets in port order, then include nets with no ports. */
export function circuitNets<P extends { id: string }>(cj: CircuitJson, ports: P[] | Map<string, P>) {
  const parent = new Map<string, string>();
  const find = (k: string): string => {
    let r = k;
    while (parent.has(r) && parent.get(r) !== r) r = parent.get(r)!;
    parent.set(k, r);
    return r;
  };
  const union = (a: string, b: string) => { const ra = find(a), rb = find(b); if (ra !== rb) parent.set(rb, ra); };
  for (const p of ports.values()) find(p.id);
  const nets = byType(cj, "source_net");
  for (const n of nets) find(n.source_net_id);
  for (const e of cj) {
    const ids: string[] = e.type === "source_trace" ? [...(e.connected_source_port_ids ?? []), ...(e.connected_source_net_ids ?? [])]
      : e.type === "source_component_internal_connection" ? e.source_port_ids ?? [] : [];
    const known = ids.filter((id) => parent.has(id));
    for (const id of known.slice(1)) union(known[0], id);
  }
  const index = new Map<string, number>();
  const netOf = new Map<string, number>();
  const netPorts: P[][] = [];
  const assign = (id: string) => {
    const root = find(id);
    let i = index.get(root);
    if (i === undefined) {
      i = netPorts.length;
      index.set(root, i);
      netPorts.push([]);
    }
    netOf.set(id, i);
    return i;
  };
  for (const p of ports.values()) netPorts[assign(p.id)].push(p);
  for (const n of nets) assign(n.source_net_id);
  return { netOf, netPorts, nets };
}
