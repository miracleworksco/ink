// Same Circuit JSON export as the pinned tsci CLI, without loading the other
// exporters. Keep this in a child for its warnings, deadline and isolation.
import { readFileSync, writeFileSync } from "node:fs";
import "./gerber-font.ts";
import { convertCircuitJsonToGerberFiles } from "circuit-json-to-gerber";
import { convertBomRowsToCsv, convertCircuitJsonToBomRows } from "circuit-json-to-bom-csv";
import { convertCircuitJsonToPickAndPlaceCsv } from "circuit-json-to-pnp-csv";
import { forPlacement } from "../placement.ts";
import { textAsStrokes } from "../pcb-sdf.ts";
import { EXPORT_DATE, writeZip } from "./outputs.ts";

const [input, output] = process.argv.slice(2);
const circuitJson = JSON.parse(readFileSync(input, "utf8"));
// LCSC's and JLCPCB's numbers are the same parts, whichever name the board writes them under.
for (const e of circuitJson) if (e.supplier_pin1_location_map?.lcsc) e.supplier_pin1_location_map = { jlcpcb: e.supplier_pin1_location_map.lcsc, ...e.supplier_pin1_location_map };
// The exporter stamps each Gerber and drill file with the time it ran (CreationDate, and a
// comment). No fabricator reads it, and it made two exports of one board two sets of bytes:
// each stamp is EXPORT_DATE instead, the date writeZip gives every entry.
const undated = (text: string) => text.replace(/(CreationDate,| date )\d{4}-\d\d-\d\dT[\d:.]+Z/g, `$1${EXPORT_DATE}`);
const files = {
  ...Object.fromEntries(Object.entries(convertCircuitJsonToGerberFiles(textAsStrokes(circuitJson), { flip_y_axis: false })).map(([name, text]) => [name, undated(text)])),
  "bom.csv": convertBomRowsToCsv(await convertCircuitJsonToBomRows({ circuitJson })),
  "pick_and_place.csv": convertCircuitJsonToPickAndPlaceCsv(forPlacement(circuitJson) as typeof circuitJson, { supplier: "jlcpcb" }),
};
const utf8 = new TextEncoder();
writeFileSync(output, writeZip(new Map(Object.entries(files).map(([name, contents]) => [name, utf8.encode(contents)]))));
