// What the simulator works in: its public options and results, the circuit
// elements it solves, and SPICE's device models and their equations.

/** kT/q at ngspice's nominal 27 °C. */
export const VT = (1.380649e-23 * 300.15) / 1.602176634e-19;
/** Conductance from every node to ground and across every junction (ngspice's GMIN). */
export const GMIN = 1e-12;
/** A closed switch contact (tactile switches are specified at ≤100 mΩ). */
export const SWITCH_ON_OHMS = 0.1;
/** Every supply is an ideal source behind this resistance. */
export const SUPPLY_OHMS = 1e-3;
/** A fuse or inductor at DC. */
export const SHORT_OHMS = 0.01;

/** Forward voltage at 20 mA of a small indicator LED by colour (datasheet typicals). Green is the
 * common yellow-green (AlInGaP/GaP) part; a pure InGaN green is ~3 V: give it with ledForwardVoltage. */
export const LED_VF: Record<string, number> = {
  red: 2.0, orange: 2.0, amber: 2.0, yellow: 2.1, green: 2.2, blue: 3.0, white: 3.0, "warm white": 3.0, "cool white": 3.0,
  cyan: 3.0, pink: 3.0, purple: 3.2, violet: 3.2, uv: 3.3, ir: 1.3, infrared: 1.3, rgb: 2.0,
};
/** Absolute maximum continuous current of a small indicator LED (e.g. Everlight 19-217: 25 mA). */
export const LED_MAX_MA = 25;
/** An LED at or above this is lit; below it, down to LED_OFF_MA, dim; below LED_OFF_MA, off. */
export const LED_LIT_MA = 0.5;
export const LED_OFF_MA = 0.01;
export const LED_NOMINAL_A = 0.02;
const LED_N = 2;
export const LED_RS = 10;
/** Thick-film chip resistor power ratings (Yageo RC series), by size code. */
export const RESISTOR_MW: Record<string, number> = { "0201": 50, "0402": 62.5, "0603": 100, "0805": 125, "1206": 250, "1210": 500, "2010": 750, "2512": 1000 };

export interface DiodeModel { is: number; n: number; rs: number }
/** 1N4148 (the usual SPICE model's IS, N, RS) for a plain <diode>; a MOSFET's body diode is ngspice's default junction. */
export const SILICON_DIODE: DiodeModel = { is: 2.52e-9, n: 1.752, rs: 0.568 };
export const BODY_DIODE: DiodeModel = { is: 1e-14, n: 1, rs: 0 };
/** Logic-level small-signal MOSFETs (AO3400A / AO3401A: threshold, and KP from Rds(on) at 4.5 V). */
export const MOSFET = { n: { vto: 1.05, kp: 10 }, p: { vto: -0.9, kp: 5.5 } };
export const MOSFET_DEPLETION_VTO = 2;
/** MMBT3904 / MMBT3906 (IS, BF, BR of their standard SPICE models). */
export const BJT = { npn: { is: 6.734e-15, bf: 416.4, br: 0.7371 }, pnp: { is: 1.41e-15, bf: 180.7, br: 4.977 } };

export function ledModel(vf: number): DiodeModel {
  return { is: LED_NOMINAL_A / Math.exp((vf - LED_NOMINAL_A * LED_RS) / (LED_N * VT)), n: LED_N, rs: LED_RS };
}

export interface Supply { positive: string; negative?: string; voltage: number; maxCurrentMa?: number; name?: string }
export interface Load { positive: string; negative: string; resistanceOhms: number; name?: string }
/** What a part, or a supply on the board, is good for. `name` is the part's ("Q1"), a MOSFET's gate ("Q1.gate"),
 * a BJT's base backwards ("Q1.base"), or a supply's, or what may be pushed back into it ("supply1.in"). */
export interface PartLimit { name: string; maxCurrentMa?: number; maxVoltageV?: number; maxPowerMw?: number }
export interface SimulateOptions {
  /** DC sources across two pins or nets ("J1.pin1", "USB1.VBUS", "net.GND", "GND"). negative defaults to the GND net.
   * A <voltagesource> or <battery> already on the board is used as well. */
  supplies?: Supply[];
  /** true = pressed / thrown; false or absent = at rest (a normally-closed part is then closed).
   * An SPDT or DPDT takes the throw pin its common connects to ("pin2" or "pin3"). */
  switches?: Record<string, boolean | string>;
  /** External loads, e.g. a 12 Ω motor across M1.pin1 / M1.pin2. */
  loads?: Load[];
  /** Limits of parts no part number or rating gives one for. */
  ratings?: PartLimit[];
  /** The currents and voltages alone, for a caller that solves many states: no limit is judged, and it is never ok. */
  solveOnly?: boolean;
  /** An LED's forward voltage at 20 mA when its colour's typical is wrong for the part. */
  ledForwardVoltage?: Record<string, number>;
  /** "auto" and "dc-mna": the built-in solver. "ngspice": the same netlist in ngspice (downloads it; needs the network). */
  engine?: "auto" | "dc-mna" | "ngspice";
}

export type LedStatus = "lit" | "dim" | "off" | "reverse-biased" | "over-current" | "open-circuit";
export interface LedResult {
  name: string; sourceComponentId?: string; color: string; forwardVoltageV: number; voltageV: number; currentMa: number;
  lit: boolean; brightness: number; status: LedStatus; diagnostic: string;
}
export interface SwitchResult { name: string; kind: SwitchKind; actuated: boolean | string; closed: boolean; currentMa: number; voltageDropV: number }
export interface ResistorResult { name: string; resistanceOhms: number; voltageDropV: number; currentMa: number; powerMw: number; ratingMw: number | null; overPower: boolean }
export interface OutputResult { name: string; positive: string; negative: string; loadOhms: number | null; voltageV: number; currentMa: number; powerMw: number; powered: boolean; polarity: 1 | -1 | 0 }
export interface SupplyResult { name: string; positive: string; negative: string; voltageV: number; currentMa: number; powerMw: number; maxCurrentMa: number | null; overCurrent: boolean | null; from: "options" | "board" }
export interface TransistorResult { name: string; type: "nmos" | "pmos" | "npn" | "pnp"; on: boolean; currentMa: number; controlV: number }
export interface DiodeResult { name: string; voltageV: number; currentMa: number; conducting: boolean }
export type SimulateResult = {
  ok: boolean;
  solver: "dc-operating-point" | "ngspice";
  leds: LedResult[];
  switches: SwitchResult[];
  resistors: ResistorResult[];
  outputs: OutputResult[];
  supplies: SupplyResult[];
  transistors: TransistorResult[];
  diodes: DiodeResult[];
  /** Voltage of every powered net, by name (a named net's name, else its first pin). */
  nodes: Record<string, number>;
  /** Voltage at every pin on a powered net ("R1.pin2"). */
  pins: Record<string, number>;
  /** The circuit solved, as an ngspice netlist with an .OP analysis. */
  spice: string;
  warnings: string[];
  /** Why the circuit could not be solved. */
  errors: string[];
  /** Limits the solved circuit breaks: a shorted supply, or a supply, part or trace past what it
   *  is good for. The solve stands (every current and voltage is reported); the run fails. */
  failures: string[];
  /** What nobody gave a limit or a model for, each with what to pass. `ok` is false while any is left. */
  notChecked: string[];
  copper: { checked: boolean; note: string };
  ms: number;
};

export type SwitchKind = "spst" | "spst-nc" | "push" | "push-nc" | "spdt" | "spdt-nc" | "dpst" | "dpst-nc" | "dpdt" | "dpdt-nc";
export const isChangeover = (k: SwitchKind) => k === "spdt" || k === "spdt-nc" || k === "dpdt" || k === "dpdt-nc";

/** A circuit element between nets (indices into the board's nets). */
export type Elem = { /** The board's part it stands for, and which of its pins (source_port_id) where that matters. */ part?: string; pins?: [string, string] } & (
  | { kind: "R"; name: string; role: "resistor" | "switch" | "load" | "short"; a: number; b: number; ohms: number; nominalOhms?: number }
  | { kind: "V"; name: string; p: number; n: number; volts: number }
  | { kind: "D"; name: string; role: "led" | "diode" | "body"; a: number; k: number; m: DiodeModel }
  | { kind: "M"; name: string; type: "n" | "p"; d: number; g: number; s: number; vto: number; kp: number }
  | { kind: "Q"; name: string; type: "npn" | "pnp"; c: number; b: number; e: number; is: number; bf: number; br: number });
export type ElemOf<K extends Elem["kind"]> = Extract<Elem, { kind: K }>;

/** The nets an element touches. */
export const edgesOf = (e: Elem): number[] => (e.kind === "R" ? [e.a, e.b] : e.kind === "V" ? [e.p, e.n] : e.kind === "D" ? [e.a, e.k] : e.kind === "M" ? [e.d, e.g, e.s] : [e.c, e.b, e.e]);

// ---------------------------------------------------------------------------
// Device equations

export function pnjlim(vnew: number, vold: number, vt: number, vcrit: number): number {
  if (vnew > vcrit && Math.abs(vnew - vold) > 2 * vt) {
    if (vold > 0) {
      const arg = 1 + (vnew - vold) / vt;
      return arg > 0 ? vold + vt * Math.log(arg) : vcrit;
    }
    return vt * Math.log(vnew / vt);
  }
  return vnew;
}
export const expc = (x: number) => Math.exp(Math.min(x, 80));
export const vcrit = (is: number, nvt: number) => nvt * Math.log(nvt / (Math.SQRT2 * is));

/** Drain current of an n-channel level-1 MOSFET and its partials by vgs and vds (symmetric in drain and source). */
export function mosN(vgs: number, vds: number, vto: number, kp: number): [number, number, number] {
  if (vds < 0) {
    const [i, g1, g2] = mosN(vgs - vds, -vds, vto, kp);
    return [-i, -g1, g1 + g2];
  }
  const vov = vgs - vto;
  if (vov <= 0) return [0, 0, 0];
  if (vds < vov) return [kp * (vov * vds - (vds * vds) / 2), kp * vds, kp * (vov - vds)];
  return [(kp / 2) * vov * vov, kp * vov, 0];
}

/** Ebers-Moll (transport) collector and base currents of an NPN at vbe, vbc. */
export function bjtN(vbe: number, vbc: number, m: { is: number; bf: number; br: number }) {
  const ef = expc(vbe / VT), er = expc(vbc / VT);
  return {
    ic: m.is * (ef - er) - (m.is / m.br) * (er - 1),
    ib: (m.is / m.bf) * (ef - 1) + (m.is / m.br) * (er - 1),
    dic: [(m.is * ef) / VT, (-m.is * er) / VT - (m.is / m.br) * (er / VT)],
    dib: [((m.is / m.bf) * ef) / VT, ((m.is / m.br) * er) / VT],
  };
}

/** The current through a diode with series resistance at a terminal voltage (bisection: exact to double precision). */
export function diodeCurrent(v: number, m: DiodeModel): number {
  const nvt = m.n * VT;
  const f = (i: number) => m.is * (expc((v - i * m.rs) / nvt) - 1) + GMIN * (v - i * m.rs) - i;
  if (m.rs === 0) return f(0);
  let lo = Math.min(0, v / m.rs) - m.is - 1, hi = Math.max(0, v / m.rs) + 1;
  for (let k = 0; k < 200; k++) {
    const mid = (lo + hi) / 2;
    if (f(mid) > 0) lo = mid; else hi = mid;
  }
  return (lo + hi) / 2;
}

export const r3 = (x: number) => +x.toPrecision(4);

/** The list at `k` in a multimap, created empty on first use. */
export function listOf<K, V>(m: Map<K, V[]>, k: K): V[] {
  let l = m.get(k);
  if (!l) m.set(k, (l = []));
  return l;
}
