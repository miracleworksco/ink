// The breadboard topper's wiring sheet: one top-down drawing of the real board with the
// parts and jumpers on it (svg.ts), laid out from the spec and the routed wires for any
// circuit (layout.ts, names.ts), and the page that adds the strip of jumpers to pick (html.ts).
// Printed at 100% the drawing lies on the printed topper hole for hole.

export { generateAssemblyHtml } from "./topper-sheet/html.ts";
export { humanNetNames, parseOhms, resistorBands } from "./topper-sheet/names.ts";
export { generateAssemblySvg, type AssemblySvgOptions } from "./topper-sheet/svg.ts";
