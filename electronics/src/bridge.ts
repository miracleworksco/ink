export {
  boardOf,
  boardRect,
  byType,
  CONNECTOR_ROLES,
  ESTIMATED_HEIGHT_MM,
  GENERATED_MARK,
  ident,
  isMeasured,
  ledColor,
  mountingHoles,
  type BoardInfo,
  type Box,
  type CircuitJson,
  type Drc,
  type DrcError,
  type El,
  type HeightSource,
  type InkOptions,
  type InkResult,
  type MeasureOptions,
  type Part,
  type Port,
  PORT_DIRECTIONS,
  type PortDirection,
  type PortSource,
} from "./bridge/types.ts";
export { cutout2d, hole2d } from "./bridge/cutouts.ts";
export { validateCopperAgainstBoardGeometry } from "./bridge/copper-check.ts";
export { drcOf } from "./bridge/drc.ts";
export { heightBudget, measureParts } from "./bridge/measure.ts";
export { drawParts, portFrame, rayToOutline } from "./bridge/ports.ts";
export { circuitJsonToInk, turnOf, warpFromPart } from "./bridge/emit.ts";
