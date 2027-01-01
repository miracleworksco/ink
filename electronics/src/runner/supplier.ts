import { createHash } from "node:crypto";
import Papa from "papaparse";
import type { CircuitJson, El } from "../bridge.ts";
import { partsByName, splitDesignators } from "./bom.ts";

// What the part is: not how near its pin the board wants it, which two of one part may differ in.
function partSpec(p: CircuitJson[number]) {
  return JSON.stringify(Object.fromEntries(Object.entries(p)
    .filter(([k]) => !["type", "name", "supplier_part_numbers", "ink_supplier_hash", "ink_supplier_part", "ink_imported", "ink_picked", "ink_switch_symbol", "max_decoupling_trace_length"].includes(k) && !k.endsWith("_id") && !k.startsWith("display_"))
    .sort(([a], [b]) => a.localeCompare(b))));
}

// A part's pins and actual copper live outside source_component. Bind the pin-to-pad
// links by their pin data, since IDs and nets change on every board. Undo placement
// before hashing, rounding only the floating point noise in local coordinates.
function packageSpec(p: El, circuit: CircuitJson) {
  const spec = (e: El) => Object.fromEntries(Object.entries(e)
    .filter(([k]) => !k.endsWith("_id") && k !== "subcircuit_connectivity_map_key")
    .sort(([a], [b]) => a.localeCompare(b)));
  const pins = new Map(circuit.filter(e => e.type === "source_port" && e.source_component_id === p.source_component_id)
    .map(e => [e.source_port_id, spec(e)]));
  const packages = circuit.filter(e => e.type === "pcb_component" && e.source_component_id === p.source_component_id).map(pc => {
    const origin = pc.footprint_origin ?? pc.center;
    const rotation = pc.rotation ?? 0;
    const angle = rotation * Math.PI / 180;
    const flip = pc.layer === "bottom" ? -1 : 1;
    const ports = new Map(circuit.filter(e => e.type === "pcb_port" && e.pcb_component_id === pc.pcb_component_id)
      .map(e => [e.pcb_port_id, pins.get(e.source_port_id)]));
    return circuit.filter(e => e.pcb_component_id === pc.pcb_component_id && ["pcb_smtpad", "pcb_plated_hole", "pcb_hole"].includes(e.type))
      .map(e => {
        const dx = e.x - origin.x, dy = e.y - origin.y;
        const x = +(flip * (dx * Math.cos(angle) + dy * Math.sin(angle))).toFixed(9);
        const y = +(dy * Math.cos(angle) - dx * Math.sin(angle)).toFixed(9);
        const pad = { ...e, x, y } as El;
        if (flip < 0 && ["top", "bottom"].includes(pad.layer)) pad.layer = pad.layer === "top" ? "bottom" : "top";
        // tscircuit swaps width and height at quarter turns, and emits
        // rotated_rect with a board-space angle at other rotations.
        if (pad.shape === "rect" || pad.shape === "rotated_rect") {
          const degrees = flip * ((pad.ccw_rotation ?? 0) - rotation);
          const turn = ((degrees % 180) + 180) % 180;
          if (turn >= 90) [pad.width, pad.height] = [pad.height, pad.width];
          pad.shape = "rect";
          pad.ccw_rotation = turn % 90;
        }
        return JSON.stringify([spec(pad), ports.get(e.pcb_port_id)]);
      }).sort();
  });
  return JSON.stringify([[...pins.values()].map(e => JSON.stringify(e)).sort(), packages]);
}

export function selectedSku(p: El) {
  const numbers = p.supplier_part_numbers;
  return [numbers?.lcsc, numbers?.jlcpcb].flat().map(v => String(v ?? "").replace(/\s+/g, "")).find(Boolean);
}

export function supplierHash(p: El, circuit: CircuitJson) {
  return createHash("sha256").update(partSpec(p)).update(JSON.stringify(p.supplier_part_numbers)).update(packageSpec(p, circuit)).digest("hex");
}

// Check recorded lookups even for exports without a BOM and when an edit
// removes the last supplier number (so there may be no supplier column).
export function staleLookups(circuit: CircuitJson) {
  const warnings: string[] = [];
  for (const p of circuit) {
    if (p.type !== "source_component" || !p.ink_supplier_hash) continue;
    const code = selectedSku(p);
    if (!code || p.ink_supplier_hash !== supplierHash(p, circuit)) {
      warnings.push(`${p.name}: stale lookup: ${code ? `the part changed since ${code} was looked up for it. Verify ${code}` : "the number that was looked up for it is gone. Verify the part"} against ${partSpec(p)}.`);
    }
  }
  return warnings;
}

// Check the rows actually going to the assembler. The writer picks the
// first nonempty LCSC or JLCPCB ID and omits unplaced PCB components.
export function supplierWarnings(circuit: CircuitJson, bom: Uint8Array | undefined) {
  if (!bom) return ["Cannot verify supplier selections: missing bom.csv."];
  const warnings = staleLookups(circuit);
  const parts = partsByName(circuit);
  const seen = new Map<string, { name: string; spec: string }>();
  const rows = Papa.parse(new TextDecoder().decode(bom), { header: true, skipEmptyLines: true });
  if (rows.errors.length) warnings.push("Cannot fully read supplier selections in bom.csv.");
  for (const row of rows.data) {
    const names = splitDesignators(row.Designator);
    const code = row["JLCPCB Part #"]?.trim();
    for (const name of names) {
      const p = parts.get(name);
      const expected = p && selectedSku(p);
      if (!code && !expected) continue;
      if (!p) {
        warnings.push(`${name}: BOM supplier ID ${code} has no unique source component.`);
        continue;
      }
      if (code !== expected) {
        warnings.push(`${name}: BOM supplier ID ${code || "(missing)"} differs from circuit selection ${expected || "(missing)"}.`);
        continue;
      }
      const spec = partSpec(p);
      const prev = seen.get(code);
      if (prev && prev.spec !== spec) warnings.push(`${code} has different specifications on ${prev.name} and ${name}.`);
      else seen.set(code, { name, spec });
      // The supplier's own record of that number names the part the board names: it was looked up.
      const record = p.ink_supplier_part, same = (v: unknown) => String(v ?? "").replace(/\s+/g, "").toUpperCase();
      const lookedUp = record?.number === code && same(record.mpn) !== "" && same(record.mpn) === same(p.manufacturer_part_number);
      // Two makers' numbers, neither of them the other with its packing left off, are two parts. ("Blue light 0603" is a record's description, and no number.)
      const [bought, drawn] = [record?.number === code && /\S*(?:[a-z]\S*\d|\d\S*[a-z])/i.test(record.mpn ?? "") ? record.mpn : "", p.manufacturer_part_number].map((v) => same(v).replace(/[^A-Z0-9]/g, ""));
      if (bought && drawn && !bought.startsWith(drawn) && !drawn.startsWith(bought)) {
        warnings.push(`${name}: ${code} is ${record.mpn}, and the board names ${p.manufacturer_part_number}. Write the number of the one you want`);
        continue;
      }
      if (!p.ink_supplier_hash && !lookedUp) warnings.push(`${name}: no recorded lookup. Verify ${code} against ${spec}.`);
    }
  }
  return warnings;
}
