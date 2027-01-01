// The BOM's Comment for parts tscircuit leaves blank. Its writer takes a row's Comment from the
// part's manufacturer part number, else its value, and a <pinheader> or an <led> has neither:
// the row goes out as `"J1","","C2894925",...`, and an assembler's upload refuses a row with an
// empty field. Such a row is named here from what the part is (`2-pin header`, `red LED`).

/// <reference path="./papaparse.d.ts" />
import Papa from "papaparse";
import type { CircuitJson, El } from "../bridge.ts";

const WHAT: Record<string, string> = {
  simple_led: "LED", simple_diode: "diode", simple_push_button: "push button", simple_switch: "switch",
  simple_connector: "connector", simple_chip: "IC", simple_crystal: "crystal", simple_resonator: "resonator",
  simple_battery: "battery", simple_potentiometer: "potentiometer", simple_fuse: "fuse",
  simple_resistor: "resistor", simple_capacitor: "capacitor", simple_inductor: "inductor",
};

/** What a part is, in words, for a BOM row that has no part number or value to name it by. */
export function bomComment(sc: El): string {
  const display = typeof sc.display_value === "string" ? sc.display_value.trim() : "";
  let what: string;
  switch (sc.ftype) {
    case "simple_pin_header": {
      const n = Number(sc.pin_count);
      what = `${n > 0 ? `${n}-pin ` : ""}${sc.gender === "female" ? "female " : ""}header`;
      break;
    }
    case "simple_led": what = `${typeof sc.color === "string" && sc.color.trim() ? `${sc.color.trim().replace(/[_-]+/g, " ")} ` : ""}LED`; break;
    case "simple_mosfet": what = `${sc.channel_type === "p" ? "P" : "N"}-channel MOSFET`; break;
    case "simple_transistor": what = `${sc.transistor_type === "pnp" ? "PNP" : "NPN"} transistor`; break;
    default: what = WHAT[sc.ftype] ?? String(sc.ftype ?? "part").replace(/^simple_/, "").replace(/_/g, " ");
  }
  return display && !what.toLowerCase().includes(display.toLowerCase()) ? `${display} ${what}` : what;
}

/** Parse one BOM Designator cell into trimmed individual designators (handles both "R1" and grouped "R1, R2"). */
export function splitDesignators(cell: string | undefined): string[] {
  return (cell ?? "").split(",").map((s) => s.trim()).filter(Boolean);
}

/** Each source_component by its trimmed name; null where two share a name (no unique part to read). */
export function partsByName(circuit: CircuitJson): Map<string, El | null> {
  const parts = new Map<string, El | null>();
  for (const p of circuit) {
    if (p.type !== "source_component" || typeof p.name !== "string") continue;
    const name = p.name.trim();
    parts.set(name, parts.has(name) ? null : p);
  }
  return parts;
}

/**
 * tscircuit's bom.csv with each placed part's empty Comment filled by bomComment, written as
 * tscircuit writes it (every field quoted, CRLF), or null when no Comment was empty.
 */
export function fillBomComments(circuit: CircuitJson, bom: Uint8Array): Uint8Array | null {
  const parts = partsByName(circuit);
  const rows = Papa.parse<string[]>(new TextDecoder().decode(bom), { skipEmptyLines: true }).data;
  const [head, ...body] = rows;
  const at = (col: string) => head?.findIndex((h) => h.trim() === col) ?? -1;
  const comment = at("Comment"), designator = at("Designator");
  if (comment < 0 || designator < 0) return null;
  let filled = false;
  for (const row of body) {
    if (row[comment]?.trim()) continue;
    const names = splitDesignators(row[designator]);
    if (!names.length) continue;
    const comments = new Set<string>();
    let ok = true;
    for (const name of names) {
      const p = parts.get(name);
      if (!p) { ok = false; break; }
      comments.add(bomComment(p).replace(/[^\x20-\x7E]/g, ""));
    }
    if (!ok || comments.size !== 1) continue;
    // ASCII only, as tscircuit's writer keeps it.
    row[comment] = [...comments][0]!;
    filled = true;
  }
  return filled ? new TextEncoder().encode(Papa.unparse(rows, { quotes: true, newline: "\r\n" })) : null;
}

/**
 * Validate pick-and-place CSV structure (required columns, finite coordinates/rotations, valid layers,
 * unique designators) and BOM/CPL designator parity when bom.csv is also present.
 */
export function cplAndParityWarnings(cpl: Uint8Array | undefined, bom?: Uint8Array): string[] {
  if (!cpl) return ["Cannot verify pick-and-place coordinates: missing pick_and_place.csv."];
  const warnings: string[] = [];
  const parsed = Papa.parse<Record<string, string>>(new TextDecoder().decode(cpl), { header: true, skipEmptyLines: true });
  if (parsed.errors.length) warnings.push("Cannot fully read pick_and_place.csv.");
  const fields = (parsed.meta.fields ?? []).map((f) => f.trim());
  const required = ["Designator", "Mid X", "Mid Y", "Layer", "Rotation"];
  const missingCols = required.filter((col) => !fields.includes(col));
  if (missingCols.length) {
    warnings.push(`pick_and_place.csv is missing required column(s): ${missingCols.join(", ")}.`);
    return warnings;
  }
  const cplNames = new Set<string>();
  const duplicates = new Set<string>();
  for (const row of parsed.data) {
    const name = row.Designator?.trim() ?? "";
    if (!name) { warnings.push("pick_and_place.csv has a row with an empty Designator."); continue; }
    if (cplNames.has(name)) duplicates.add(name);
    cplNames.add(name);
    for (const col of ["Mid X", "Mid Y", "Rotation"] as const) {
      const raw = row[col]?.trim() ?? "";
      const num = Number(raw.replace(/mm$/i, ""));
      if (!raw || !Number.isFinite(num)) warnings.push(`${name}: pick_and_place.csv has non-numeric ${col} (${JSON.stringify(raw)}).`);
    }
    const layer = (row.Layer ?? "").trim().toLowerCase();
    if (layer !== "top" && layer !== "bottom") {
      warnings.push(`${name}: pick_and_place.csv has invalid Layer (${JSON.stringify(row.Layer ?? "")}); expected top or bottom.`);
    }
  }
  if (duplicates.size) warnings.push(`pick_and_place.csv has duplicate designator(s): ${[...duplicates].sort().join(", ")}.`);
  if (bom) {
    const bomParsed = Papa.parse<Record<string, string>>(new TextDecoder().decode(bom), { header: true, skipEmptyLines: true });
    if (!bomParsed.errors.length && (bomParsed.meta.fields ?? []).some((f) => f.trim() === "Designator")) {
      const bomNames = new Set<string>();
      for (const row of bomParsed.data) {
        for (const name of splitDesignators(row.Designator)) bomNames.add(name);
      }
      const missingFromCpl = [...bomNames].filter((n) => !cplNames.has(n)).sort();
      const missingFromBom = [...cplNames].filter((n) => !bomNames.has(n)).sort();
      if (missingFromCpl.length) warnings.push(`BOM/CPL parity mismatch: in bom.csv but missing from pick_and_place.csv: ${missingFromCpl.join(", ")}.`);
      if (missingFromBom.length) warnings.push(`BOM/CPL parity mismatch: in pick_and_place.csv but missing from bom.csv: ${missingFromBom.join(", ")}.`);
    }
  }
  return warnings;
}

/** Verify a KiCad export zip contains non-empty .kicad_pcb, .kicad_sch, and .kicad_pro files (and inner layers for >2L boards). */
export function kicadZipProblems(entries: Map<string, Uint8Array>, numLayers = 2): string[] {
  const problems: string[] = [];
  let pcbEntry: [string, Uint8Array] | undefined;
  for (const ext of [".kicad_pcb", ".kicad_sch", ".kicad_pro"] as const) {
    const match = [...entries.entries()].find(([k]) => k.endsWith(ext));
    if (!match) problems.push(`kicad: archive is missing a ${ext} file`);
    else if (match[1].byteLength === 0) problems.push(`kicad: ${match[0]} is empty`);
    else if (ext === ".kicad_pcb") pcbEntry = match;
  }
  if (pcbEntry && numLayers > 2) {
    const text = new TextDecoder().decode(pcbEntry[1]);
    for (let k = 1; k <= numLayers - 2; k++) {
      if (!text.includes(`"In${k}.Cu"`) && !text.includes(`In${k}.Cu`)) {
        problems.push(`kicad: ${pcbEntry[0]} is missing inner copper layer In${k}.Cu for a ${numLayers}-layer board`);
      }
    }
  }
  return problems;
}
