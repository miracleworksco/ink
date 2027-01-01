// Catalog boards in pure SDF: a board's plate, its faces and every part drawn
// from package dimensions alone (no GLB, no meshes), in the parts
// catalog's board conventions (PCB underside z = 0, components +z, the USB end at x = 0, +x along
// the length, the width centred on y = 0), with the board's catalog record.
//
// Two ways in, one way out:
//   - generateCatalogBoardFromSpec (from-spec.ts): a declarative board (outline,
//     holes, traces, an antenna, labels, and parts by kind and package size);
//   - generateCatalogBoardFromTsx (from-tsx.ts): a tscircuit board compiled to
//     Circuit JSON (no GLB export), each part drawn by its kind around its own
//     pads, its LEDs lit by simulate() when asked.
// Both become a Board (model.ts): an outline and drills, a Circuit JSON of its faces
// for pcb-sdf.ts (copper, mask, silkscreen, plated barrels) and its parts, each with
// its pads in its own frame. parts.ts draws the parts and emit.ts writes the
// board as one .ink file and one catalog record.
//
// A part's own frame: origin at the centre of its body on the face it sits on, z
// out of the board, x along its length. A connector's mouth faces its -x (so at
// rotation 0 it opens out of the USB end); a two-pin part runs pin 1 to pin 2 along
// +x. On the bottom face the part is turned over about its x axis. Leads, legs and
// tails reach the part's own pads, so a part drawn from a spec and one read from
// tscircuit are the same code.

export { KINDS, type CatalogBoardSpec, type CatalogPort, type ComponentSpec, type GeneratedCatalogBoard, type HeaderStyle, type Kind, type PassiveType, type Rgb } from "./catalog-gen/model.ts";
export { generateCatalogBoardFromSpec, parseSpec, readSpec } from "./catalog-gen/from-spec.ts";
export { generateCatalogBoardFromTsx, type TsxOptions } from "./catalog-gen/from-tsx.ts";
export { writeCatalogBoard } from "./catalog-gen/emit.ts";
