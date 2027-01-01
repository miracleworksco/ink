export type { BreadboardSpec, CheckTopperOptions, PathPiece, TopperCheckResult, TopperSpec, WriteTopperOptions } from "./topper/types.ts";
export { loadPresetRegistry } from "./topper/presets.ts";
export { isValidRailColumn } from "./topper/geometry.ts";
export { checkTopper, resolveAndCheckTopper } from "./topper/check.ts";
export { runTopper } from "./topper/emit.ts";
export { generateAssemblyHtml, generateAssemblySvg } from "./topper-sheet.ts";
