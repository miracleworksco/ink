// What an export leaves open: what Ink found out of place short of a failure, or could not settle, of all that matters to making the
// board. Its connections, copper, holes and printed marks, whether each part's pads are those of the part ordered, and which way
// round each goes. Open is not wrong. And what no export looks at, which the person must.
//
// A remark is open unless it is listed here, so one nobody has thought about yet is.

/** What no export checks, whatever it says of the rest. */
export const NOT_CHECKED = [
  "Whether the circuit works and its parts can handle their actual voltage, current and heat.",
  "Currents on nets without a declared budget, including return paths.",
  "Whether JLCPCB's own drawing and record of a part are right, and what the pins they give no name do.",
  "Whether a part number is the value or type written beside it.",
  "How JLCPCB will place each part: look at its placement preview.",
  "Pin 1 marks on footprints you drew, and room between the parts' bodies.",
  "Stock, price, and the options chosen at the order.",
];

/** tscircuit's remarks on how the source or its schematic is written. They change nothing a factory is sent. */
export const NOTES = new Set([
  // Names, and what the author has not described.
  "source_unnamed_trace_warning", "source_refdes_convention_warning", "source_confusing_net_name_warning", "source_component_pins_underspecified_warning",
  "source_no_power_pin_defined_warning", "source_no_ground_pin_defined_warning",
  // A pin left open: a supply pin left open is an ERC error, and one that must be connected a DRC error.
  "source_pin_missing_trace_warning",
  // The schematic drawing.
  "schematic_missing_sheet_warning", "schematic_component_overlap_warning", "schematic_component_styling_warning", "schematic_element_outside_sheet_warning",
  "schematic_manual_edit_conflict_warning", "schematic_sheet_styling_warning",
  // A 3D model that could not be read: it is for the enclosure, and no factory is sent it.
  "model_unread_warning",
  // How a trace looks, a price, and what is in stock today, which is asked again at the order.
  "pcb_trace_style_warning", "pcb_fabricator_extra_charge_warning", "source_component_availability_warning",
  // Said better by Ink's own checks: no part to order (fitUnverified), the lookup's reasons (supplierPartsNotFound), and
  // tscircuit's comparison of two footprints' outer boxes, which Ink makes pad by pad.
  "source_missing_manufacturer_part_number_warning", "source_part_not_found_warning", "supplier_footprint_mismatch_warning",
]);

/** ERC's advice on how well the circuit will work, and of an acute corner in a trace, which fabs etch as they do any other. Everything else it warns of is of the copper, the marks or the solder. */
export const ADVICE = new Set(["ERC_MISSING_DECOUPLING", "ERC_DISTANT_DECOUPLING", "ERC_MISSING_I2C_PULLUP", "ERC_MISSING_BUS_TERMINATION", "ERC_ACUTE_TRACE",
  "ERC_DIFF_PAIR_MISSING_REFERENCE", "ERC_RETURN_PATH_GAP"]);

/** A connector whose way out tscircuit only inferred. One the author states is held to the edge. */
const INFERRED = /^pcb_connector_not_in_accessible_orientation_warning: .* is inferred to face /;
export const isNote = (type: string, message: string) => NOTES.has(type) || INFERRED.test(`${type}: ${message}`);

export interface Checked {
  /** Every part to be fitted: its supplier number, and whether that supplier's record of it was read, now or as its file was imported. */
  parts: { name: string; number?: string; read: boolean }[];
  /** Whether the supplier was asked at all. */
  asked: boolean;
  /** Warnings of the board and its files that are no notes. */
  warnings: string[];
  erc: { code: string; message: string }[];
  /** Limits of the board contract that rest on an estimate. */
  estimates: string[];
  fitUnverified?: string[]; polarityUnverified: string[]; marksNotChecked: string[]; notPrinted: string[];
  /** Placement angles the supplier's record could not confirm, where a placement file is written. */
  rotations: string[];
  /** The fab whose limits the board was held to. */
  fab?: string;
  /** Parts whose every wired pin the supplier's record calls by the board's name for it. */
  named: Set<string>;
  /** Parts joined to nothing, and ends of two-ended ones that are. */
  unwired: string[];
  /** Test points that name a part to order: a test point is bare copper, and the parts list has none. */
  leftOut: string[];
  /** Whether the answer lists numbers for the parts that name none. */
  listed: boolean;
}

/** The assembly drawing's lines past the board's edge, as every plug that overhangs it has. Nothing is made from that file. */
const OVERHANG = /^[FB]_Fab\.gbr: coordinate .* outside the board outline\.$/;

/** Of a file an earlier Ink wrote for this board, not of this one. */
const EARLIER = /^If you exported this board with an earlier Ink, /;

const names = (all: string[]) => all.join(", ");
/** A number written on the board for a part whose record was never read back. The part ordered is the one of that number: a remark, unless nobody asked. */
export const TYPED = /^(\S+): no recorded lookup\. /;

/** What an export leaves open, each with what would settle it, the ones that settle most first. */
export function stillOpen(c: Checked): string[] {
  const why: string[] = [], add = (all: string[], says: (all: string[]) => string) => { if (all.length) why.push(says([...new Set(all)])); };
  const without = c.parts.filter((p) => !p.number).map((p) => p.name), unread = c.parts.filter((p) => p.number && !p.read).map((p) => p.name), settled = new Set([...without, ...unread]);
  const they = (all: string[], many: string, one: string) => (all.length > 1 ? many : one);
  if (!c.asked) add([...without, ...unread], (all) => `Export the board's .tsx with the parts lookup on (--parts-engine): the pads of ${names(all)}, and which way round ${they(all, "they go", "it goes")} and where, are then compared with the ${they(all, "parts", "part")} you will order.`);
  else {
    add(without, (all) => `Write supplierPartNumbers={{ jlcpcb: ["C..."] }} on ${names(all)}: ${they(all, "their pads, which way round they go and their", "its pads, which way round it goes and its")} placement ${they(all, "angles", "angle")} are then compared with the ${they(all, "parts", "part")} you will order, all at once.${c.listed ? " supplierPartsNotFound lists numbers to choose from." : ""}`);
    add(unread, (all) => `JLCPCB's record of ${names(all.map((n) => `${n} (${c.parts.find((p) => p.name === n)!.number})`))} was not read. Check the number, and export the board's .tsx again.`);
  }
  if (!c.fab) why.push('Name the fab, as fabricatorPreset="jlcpcb_standard" on the <board>: its limits on holes, copper and print are then checked.');
  // What is left was compared with a part, and did not agree or could not be told.
  const part = (line: string) => line.split(/:| /)[0], left = (lines: string[]) => lines.filter((l) => !settled.has(part(l)));
  // The placement's line names those whose record says neither end.
  const guessed = c.warnings.filter((w) => w.startsWith("JLCPCB's drawing of these does not settle")).flatMap((w) => w.slice(w.lastIndexOf(": ") + 2).split(", "));
  const listed = /^\S+: .* on \d+ pads(?: \(.*\))?$|^Parts with two pads: /;
  why.push(...left((c.fitUnverified ?? []).filter((f) => !listed.test(f))).map((f) => `${f}. ${/has no pads to compare/.test(f) ? "Compare the footprint with its datasheet, or order a part whose record has them." : / here and .* on the part, by /.test(f) ? "One of the two is wrong, and its datasheet says which." : "It may still fit, and its datasheet decides. Drawing what the supplier draws, or ordering a part drawn like this one, settles it here."}`), ...c.polarityUnverified.filter(p => /: confirm the polarized capacitor/.test(p) || (!settled.has(part(p)) && !guessed.includes(part(p)))).map(p => p.endsWith(".") ? p : `${p}.`));
  add(left(c.rotations).map(part), (all) => `The placement file's angle for ${names(all)} could not be confirmed from JLCPCB's record; cplRotationWarnings says why. Look at ${they(all, "them", "it")} in JLCPCB's placement preview before you order.`);
  add(c.marksNotChecked.map(part), (all) => `The mark that says which way round ${names(all)} ${they(all, "go", "goes")} is drawn by ${they(all, "their", "its")} own footprint, and was not checked. Use a footprint Ink knows, or look at the print.`);
  add(c.notPrinted.filter((n) => / mark\b/.test(n)), (all) => `Not printed, so nothing on the board says which way round it goes: ${names(all)}. Leave room beside its pin 1, or name its pins.`);
  add(c.unwired, (all) => `Joined to nothing: ${names(all)}. Wire ${they(all, "each", "it")}, or say so with noConnect.`);
  add(c.leftOut, (all) => `Left off the parts list: ${names(all)}. A <testpoint> is bare copper; draw ${they(all, "each", "it")} as a <chip> to have its part fitted, or take the part number off.`);
  add(c.estimates, (all) => `The board contract rests on an estimate: ${names(all)}. Measure it, or state it from the datasheet.`);
  // A transistor whose pins the supplier's record calls what the board does needs no table to say so.
  const undrawn = (w: string) => {
    const at = w.lastIndexOf(": ") + 2, left = w.slice(at).split(", ").filter((n) => !settled.has(n));
    return !w.startsWith("Ink did not have JLCPCB's drawing") ? [w] : left.length ? [w.slice(0, at) + left.join(", ")] : [];
  };
  // The lines above say how to get JLCPCB's drawing of a part that was not looked up.
  why.push(...c.warnings.flatMap(undrawn).filter((w) => !TYPED.test(w) && !OVERHANG.test(w) && !EARLIER.test(w)).filter((w) => !(w.startsWith("pcb_pinout_unverified_warning: ") && c.named.has(part(w.slice("pcb_pinout_unverified_warning: ".length))))).map((w) => w.replace(/^[a-z]+(?:_[a-z0-9]+)*_warning: /, "")),
    ...c.erc.filter((w) => !ADVICE.has(w.code)).map((w) => w.message));
  return [...new Set(why)];
}
