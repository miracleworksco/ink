// hw-contract (plugins/hw): the hardware-software contract, its extractor, bindings generator,
// drift catcher, board catalog and pin-safety linter.
export * as schema from "./schema.ts";
export * as extract from "./extract/index.ts";
export * as codegen from "./codegen.ts";
export * as check from "./check.ts";
export * as catalog from "./catalog.ts";
export * as lint from "./lint.ts";
export * as diagram from "./diagram.ts";
export * from "./schema.ts";
export { extractContract, extractContractWithWarnings, extractInkMechanics, extractPcbContract } from "./extract/index.ts";
export { generateAllBindings, generateC, generateEsphomeYaml, generatePython, generateRust, serializeContract, writeBindings } from "./codegen.ts";
export { checkBindings, diffContracts } from "./check.ts";
export { loadBoardCatalog } from "./catalog.ts";
export { lintContract } from "./lint.ts";
export { buildWiringModel, escapeMarkdownCell, escapeXml, generateDiagram, generatePinoutMarkdown, generatePinoutSvg, parseDiagramFormat } from "./diagram.ts";
