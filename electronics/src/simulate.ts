// Functional check of a tscircuit board at DC: give it power, press its
// switches, hang a load on an output, and read back which LEDs light (and how
// brightly), what each switch, resistor and transistor carries, and what each
// output port sees, straight from the compiled Circuit JSON. Nothing about how
// a board is written changes.
//
// The solver is a DC operating point by modified nodal analysis with Newton
// iteration (SPICE's method: junction-voltage limiting, then gmin and source
// stepping when plain Newton fails). Its device models are SPICE's own
// (Shockley diode with series resistance, level-1 MOSFET, Ebers-Moll BJT), so
// the netlist it prints (`spice`) is the same circuit in ngspice syntax and
// `engine: "ngspice"` solves exactly that netlist in ngspice for comparison.
//
// What tscircuit 0.0.3296 ships for this, and why it is not used directly:
//   - circuit-json-to-spice drops push buttons and connectors entirely and
//     gives every LED colour one model;
//   - spicey (tscircuit's default <analogsimulation> engine) clamps every
//     diode's linearisation at 0.8 V and never iterates, so an LED (Vf ~2 V)
//     reads as open: 0 mA where ngspice gives 2.9 mA;
//   - @tscircuit/ngspice-spice-engine downloads ngspice (WASM) from a CDN at
//     first use, so it needs the network: "auto" never picks it.

export { diodeCurrent, LED_LIT_MA, LED_OFF_MA, LED_VF, ledModel, SWITCH_ON_OHMS } from "./simulate/model.ts";
export type { DiodeResult, LedResult, LedStatus, Load, OutputResult, PartLimit, ResistorResult, SimulateOptions, SimulateResult, Supply, SupplyResult, SwitchResult, TransistorResult } from "./simulate/model.ts";
export { simulate, simulateBoard } from "./simulate/simulate.ts";
export { EMISSIVE_PEAK, GLOW_PEAK, ledVisuals, litBoardInk, type LedVisual } from "./simulate/viewport.ts";
